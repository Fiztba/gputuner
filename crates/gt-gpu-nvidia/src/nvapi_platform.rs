//! The platform power controller's client: opening it, reading the
//! controller's packet through it, and closing it. Nothing here sets
//! anything.
//!
//! On a laptop that shares one power budget between CPU and GPU, NVIDIA's
//! platform controller decides the GPU's power limit from moment to moment.
//! Its packet holds the budget for CPU and GPU together (the envelope) and
//! what it grants the GPU (the target).
//!
//! The interface facts are those of `docs/ARCHITECTURE.md`, "Opening the
//! platform controller":
//!
//! - The library has a function id that initialises it *with a mode*, and
//!   the inverse of it. Each takes the mode as its one 32-bit argument. Mode
//!   1 is the platform controller's client, and it is the only mode this
//!   module ever passes. The library counts the uses of a mode, so every
//!   initialise is paired with one inverse.
//! - Initialising mode 1 returns "device not found" (-6) on a machine that
//!   has no platform controller.
//! - The call that reads the packet answers "not initialised" (-4) until the
//!   client is open.
//!
//! Seen on the development laptop (RTX 4090 Laptop GPU, driver 621.14,
//! 2026-11-14), from an ordinary process: a second client that was opened
//! and closed beside the first left the first answering; after the last
//! client was closed the read answered -4 again, and a new client could be
//! opened; and a client opened on one thread was read and closed on others.
//!
//! None of the three calls takes a GPU handle, so nothing in them says which
//! GPU they are about. Callers use them only on a machine with exactly one
//! NVIDIA GPU. The call that sets the packet is not resolved anywhere in
//! this crate.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::decode::read_u32_le;

use super::{map_status, Nvapi, NvapiError, NvapiResult};

// Function ids: initialise with a mode, its inverse, and the packet read.
const ID_INITIALIZE_MODE: u32 = 0xAD29_8D3F;
const ID_UNINITIALIZE_MODE: u32 = 0xD7C6_1344;
const ID_READ_PACKET: u32 = 0x9345_6591;

// What the three calls are called in errors.
const INITIALIZE_NAME: &str = "platform controller open";
const UNINITIALIZE_NAME: &str = "platform controller close";
const READ_PACKET_NAME: &str = "platform controller packet read";

/// The mode of the platform controller's client. No other mode is ever
/// passed to the library.
const MODE_PLATFORM_CLIENT: u32 = 1;

/// Size of the buffer handed to the packet read. The sizes claimed for the
/// packet differ (3 464 bytes in the contract, 0xC88 in its version word);
/// this is larger than both, so the library stays inside the buffer
/// whichever is true.
pub const PACKET_BUFFER_LEN: usize = 0x2000;
/// The mask of the controllers asked for, at offset 0 of the packet: bit 0.
const PACKET_CONTROLLERS: u32 = 1;
/// The packet's version word, at offset 4.
const PACKET_VERSION: u32 = 0x0001_0C88;

const CONTROLLERS_OFFSET: usize = 0x00;
const VERSION_OFFSET: usize = 0x04;
const ENVELOPE_OFFSET: usize = 0x2C;
const TARGET_LOW_OFFSET: usize = 0x30;
const TARGET_HIGH_OFFSET: usize = 0x34;
const TARGET_OFFSET: usize = 0x38;

/// The values this build knows in the platform controller's packet, all in
/// milliwatts. A field that reads zero is `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlatformPacket {
    /// The budget the controller shares between CPU and GPU.
    pub envelope_mw: Option<u32>,
    /// The lower of the two values the packet holds between the envelope
    /// and the target. What it means is not confirmed.
    pub target_low_mw: Option<u32>,
    /// The higher of those two values. What it means is not confirmed.
    pub target_high_mw: Option<u32>,
    /// What the controller grants the GPU right now.
    pub target_mw: Option<u32>,
}

/// The buffer the packet read fills. It is aligned for the 32-bit and
/// 64-bit fields a vendor structure may hold, and small enough for the
/// stack: the one-second sample reads the packet, and allocates nothing.
#[repr(C, align(8))]
pub struct PacketBuffer([u8; PACKET_BUFFER_LEN]);

impl PacketBuffer {
    /// The packet as the caller prepares it for a read: the controllers
    /// asked for, the version word, and zeros everywhere else. Pure.
    pub fn prepared() -> Self {
        let mut bytes = [0u8; PACKET_BUFFER_LEN];
        let fields = [(CONTROLLERS_OFFSET, PACKET_CONTROLLERS), (VERSION_OFFSET, PACKET_VERSION)];
        for (offset, value) in fields {
            if let Some(field) = bytes.get_mut(offset..offset + 4) {
                field.copy_from_slice(&value.to_le_bytes());
            }
        }
        Self(bytes)
    }

    /// The whole buffer.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Decodes the packet the read returned. Pure.
///
/// The buffer must carry the version word this build prepares, and must be
/// long enough to hold the four values: anything else is refused. A value of
/// zero is `None`.
pub fn decode_packet(buf: &[u8]) -> NvapiResult<PlatformPacket> {
    let field = |offset: usize| read_u32_le(buf, offset).ok_or(NvapiError::MalformedData);
    if field(VERSION_OFFSET)? != PACKET_VERSION {
        return Err(NvapiError::MalformedData);
    }
    let milliwatts = |offset: usize| field(offset).map(|raw| (raw != 0).then_some(raw));
    Ok(PlatformPacket {
        envelope_mw: milliwatts(ENVELOPE_OFFSET)?,
        target_low_mw: milliwatts(TARGET_LOW_OFFSET)?,
        target_high_mw: milliwatts(TARGET_HIGH_OFFSET)?,
        target_mw: milliwatts(TARGET_OFFSET)?,
    })
}

type FnMode = unsafe extern "C" fn(u32) -> i32;
type FnPacket = unsafe extern "C" fn(*mut c_void) -> i32;

/// Lets one platform-controller call of this process run at a time.
///
/// Several sets of the vendor libraries can be alive at once (a discovery
/// that is repeated, tests that run side by side), each with its own client
/// and its own lock. The library counts the clients; this gate keeps this
/// process from opening, reading and closing them at the same moment, so
/// that nothing here depends on how the library guards that count. A call
/// lasts microseconds, and the gate is held for one call only.
static CALLS: Mutex<()> = Mutex::new(());

fn one_call_at_a_time() -> MutexGuard<'static, ()> {
    CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The library's platform-controller client, open. It reads the
/// controller's packet, and closes the client again when it is dropped.
///
/// It keeps the resolved function pointers and no borrow of the [`Nvapi`]
/// it was opened through, so that it can be stored beside it. The client is
/// the library's, not a thread's: one opened on one thread can be read and
/// dropped on another.
pub struct PlatformClient {
    read_packet: FnPacket,
    uninitialize: FnMode,
}

impl PlatformClient {
    /// Opens the platform controller's client.
    ///
    /// All three functions are resolved before anything is opened, so a
    /// client that could not be read or closed again is never opened. A
    /// driver without them answers [`NvapiError::FunctionUnavailable`], and
    /// a machine without a platform controller [`NvapiError::DeviceNotFound`].
    ///
    /// The calls take no GPU handle: open it only on a machine with exactly
    /// one NVIDIA GPU.
    pub fn open(api: &Nvapi) -> NvapiResult<Self> {
        let initialize = api.resolve(ID_INITIALIZE_MODE, INITIALIZE_NAME)?;
        let uninitialize = api.resolve(ID_UNINITIALIZE_MODE, UNINITIALIZE_NAME)?;
        let read_packet = api.resolve(ID_READ_PACKET, READ_PACKET_NAME)?;
        // SAFETY: non-null; the id maps to `int (u32 mode)`.
        let initialize: FnMode = unsafe { std::mem::transmute::<*mut c_void, FnMode>(initialize) };
        // SAFETY: non-null; the id maps to `int (u32 mode)`.
        let uninitialize: FnMode =
            unsafe { std::mem::transmute::<*mut c_void, FnMode>(uninitialize) };
        // SAFETY: non-null; the id maps to `int (void* packet)`.
        let read_packet: FnPacket =
            unsafe { std::mem::transmute::<*mut c_void, FnPacket>(read_packet) };
        let _one = one_call_at_a_time();
        // SAFETY: `api` is a loaded library whose ordinary initialise
        // succeeded, and the signature matches. Mode 1 is a mode the library
        // knows: it opens the platform controller's device and registers a
        // client with it. The call is given nothing but the mode.
        map_status(unsafe { initialize(MODE_PLATFORM_CLIENT) })?;
        Ok(Self { read_packet, uninitialize })
    }

    /// Reads the controller's packet and returns the whole buffer as the
    /// library left it (read only).
    pub fn read_buffer(&self) -> NvapiResult<PacketBuffer> {
        let mut packet = PacketBuffer::prepared();
        let _one = one_call_at_a_time();
        // SAFETY: `read_packet` was resolved from a library that is never
        // unloaded (see `Nvapi`), so it is still valid. The pointer is to a
        // live, writable, 8-byte aligned buffer of `PACKET_BUFFER_LEN`
        // bytes, which is larger than either size claimed for the packet
        // with this version word, so the library reads and writes inside it.
        map_status(unsafe { (self.read_packet)((&raw mut packet).cast()) })?;
        Ok(packet)
    }

    /// Reads the controller's packet: the envelope, the GPU target and the
    /// two values between them (read only).
    pub fn read(&self) -> NvapiResult<PlatformPacket> {
        decode_packet(self.read_buffer()?.as_bytes())
    }

    /// Gives back this client's one use of the platform-controller mode:
    /// the inverse of the initialise in [`PlatformClient::open`]. It must
    /// run once for a client and never twice; `drop` is what runs it.
    fn close(&self) -> NvapiResult<()> {
        let _one = one_call_at_a_time();
        // SAFETY: `uninitialize` was resolved from the library that `open`
        // initialised. That library is never unloaded: `Nvapi` keeps the
        // module loaded for the life of the process, so the pointer is
        // valid whenever this runs, also after the `Nvapi` value it was
        // resolved through is gone. The signature is `int (u32 mode)`.
        // The call undoes exactly one initialise of mode 1: a
        // `PlatformClient` exists only when that initialise returned
        // success, and this runs once for it, so the library's count of the
        // mode goes back by the one use this client added and by no more.
        map_status(unsafe { (self.uninitialize)(MODE_PLATFORM_CLIENT) })
    }
}

impl Drop for PlatformClient {
    /// Closes the client, once. A close that fails leaves nothing to do:
    /// the client is given up either way.
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(buf: &mut [u8], offset: usize, value: u32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// The packet of the development laptop as it read on 2026-11-14.
    fn recorded() -> Vec<u8> {
        let mut buf = PacketBuffer::prepared().as_bytes().to_vec();
        put(&mut buf, 0x2C, 305_000);
        put(&mut buf, 0x30, 150_000);
        put(&mut buf, 0x34, 175_000);
        put(&mut buf, 0x38, 175_000);
        buf
    }

    #[test]
    fn the_prepared_packet_is_the_mask_the_version_word_and_zeros() {
        let packet = PacketBuffer::prepared();
        let bytes = packet.as_bytes();
        assert_eq!(bytes.len(), 0x2000);
        assert_eq!(&bytes[..4], &[0x01, 0x00, 0x00, 0x00]);
        assert_eq!(&bytes[4..8], &[0x88, 0x0C, 0x01, 0x00]);
        assert!(bytes[8..].iter().all(|&b| b == 0));
        // The buffer is larger than both sizes claimed for the packet.
        assert!(bytes.len() > 0xD88 && bytes.len() > 0xC88);
        assert_eq!(std::mem::align_of::<PacketBuffer>(), 8);
        assert_eq!(std::mem::size_of::<PacketBuffer>(), 0x2000);
    }

    #[test]
    fn the_packet_decodes_to_envelope_target_and_the_two_values_between() {
        let want = PlatformPacket {
            envelope_mw: Some(305_000),
            target_low_mw: Some(150_000),
            target_high_mw: Some(175_000),
            target_mw: Some(175_000),
        };
        assert_eq!(decode_packet(&recorded()), Ok(want));
        // Whatever else the packet holds is not looked at.
        let mut noisy = recorded();
        for (i, byte) in noisy.iter_mut().enumerate().skip(0x3C) {
            *byte = 0xA5 ^ (i as u8);
        }
        put(&mut noisy, 0x08, 0xDEAD_BEEF);
        put(&mut noisy, 0x28, 0xDEAD_BEEF);
        assert_eq!(decode_packet(&noisy), Ok(want));
    }

    #[test]
    fn a_field_that_reads_zero_is_none() {
        let mut buf = recorded();
        put(&mut buf, 0x30, 0);
        put(&mut buf, 0x38, 0);
        let packet = decode_packet(&buf).unwrap();
        assert_eq!(packet.envelope_mw, Some(305_000));
        assert_eq!((packet.target_low_mw, packet.target_mw), (None, None));
        assert_eq!(packet.target_high_mw, Some(175_000));
        // A packet the controller filled with nothing has no value at all.
        let empty = decode_packet(PacketBuffer::prepared().as_bytes()).unwrap();
        assert_eq!(empty, PlatformPacket::default());
    }

    #[test]
    fn a_short_buffer_or_another_version_is_refused() {
        let bad = Err(NvapiError::MalformedData);
        let buf = recorded();
        // The four values end at 0x3C.
        assert!(decode_packet(&buf[..0x3C]).is_ok());
        assert_eq!(decode_packet(&buf[..0x3B]), bad);
        assert_eq!(decode_packet(&buf[..0x30]), bad);
        assert_eq!(decode_packet(&buf[..7]), bad);
        assert_eq!(decode_packet(&[]), bad);
        // The library accepts one more version word. The offsets this build
        // knows are those of its own version word, so no other is decoded.
        let mut other = recorded();
        put(&mut other, 0x04, 0x0002_1640);
        assert_eq!(decode_packet(&other), bad);
        let mut zeroed = recorded();
        put(&mut zeroed, 0x04, 0);
        assert_eq!(decode_packet(&zeroed), bad);
    }

    /// The library of this machine, when it has exactly one NVIDIA GPU: the
    /// calls take no GPU handle, so they are made on no other machine.
    fn library_of_a_single_gpu() -> Option<Nvapi> {
        let api = Nvapi::load().ok()?;
        let gpus = api.physical_gpus().ok()?.len();
        (gpus == 1).then_some(api)
    }

    /// Opening must never panic. Whatever this machine has, an open client
    /// answers a read or says why not, and closes again when dropped.
    #[test]
    fn opening_reading_and_closing_do_not_panic() {
        let Some(api) = library_of_a_single_gpu() else { return };
        if let Ok(client) = PlatformClient::open(&api) {
            let first = client.read();
            // A second client beside the first does not take it away.
            drop(PlatformClient::open(&api));
            assert_eq!(client.read().is_ok(), first.is_ok());
        }
    }

    /// A client belongs to the library, not to the thread that opened it:
    /// it is read on a second thread and closed on a third. The inverse of
    /// the initialise answers success for a client that is open; `drop`
    /// ignores that answer, so it is looked at here.
    #[test]
    fn a_client_is_read_and_closed_on_other_threads_than_the_one_that_opened_it() {
        let Some(api) = library_of_a_single_gpu() else { return };
        let Ok(client) = PlatformClient::open(&api) else { return };
        let here = client.read();
        let (there, client) = std::thread::spawn(move || (client.read(), client)).join().unwrap();
        // The values may move between two reads; whether it answers may not.
        assert_eq!(there.is_ok(), here.is_ok());
        let closing = std::thread::spawn(move || {
            let closed = client.close();
            // It was closed by hand, so `drop` must not close it again.
            std::mem::forget(client);
            closed
        });
        assert_eq!(closing.join().unwrap(), Ok(()));
    }
}
