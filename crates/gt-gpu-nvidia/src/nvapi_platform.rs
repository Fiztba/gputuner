//! The platform power controller's client: opening it, reading the
//! controller's packet through it, setting the one value this app owns in
//! that packet (the envelope), and closing it.
//!
//! On a laptop that shares one power budget between CPU and GPU, NVIDIA's
//! platform controller decides the GPU's power limit from moment to moment.
//! Its packet holds the budget for CPU and GPU together (the envelope) and
//! what it grants the GPU (the target).
//!
//! The interface facts are those of `docs/ARCHITECTURE.md`, "Opening the
//! platform controller", "The platform power budget" and, under "Controls",
//! "Who may set":
//!
//! - The library has a function id that initialises it *with a mode*, and
//!   the inverse of it. Each takes the mode as its one 32-bit argument. Mode
//!   1 is the platform controller's client, and it is the only mode this
//!   module ever passes. The library counts the uses of a mode, so every
//!   initialise is paired with one inverse.
//! - Initialising mode 1 returns "device not found" (-6) on a machine that
//!   has no platform controller.
//! - The calls that read and set the packet answer "not initialised" (-4)
//!   until the client is open.
//! - The call that sets the packet takes it in the form the read call
//!   returns it: the controllers asked for at offset 0, the version word at
//!   4, the envelope at 0x2C, the GPU target at 0x38, and whatever else the
//!   read returned. The controller keeps its envelope at or above its GPU
//!   target: an envelope written below the target reads back as the target
//!   (2026-11-18). The target written alone is answered with success and
//!   ignored, which is one reason this app never writes it.
//!
//! Seen on the development laptop (RTX 4090 Laptop GPU, driver 621.14,
//! 2026-11-14), from an ordinary process: a second client that was opened
//! and closed beside the first left the first answering; after the last
//! client was closed the read answered -4 again, and a new client could be
//! opened; and a client opened on one thread was read and closed on others.
//!
//! None of the four calls takes a GPU handle, so nothing in them says which
//! GPU they are about. Callers use them only on a machine with exactly one
//! NVIDIA GPU.
//!
//! # The write
//!
//! This file holds one of the three function ids of this crate that change
//! driver state: the call that sets the controller's packet. The others set
//! the GPU temperature limit (see [`crate::nvapi::tuning`]) and a power
//! policy's limit (see [`crate::nvapi::power::write`]).
//!
//! This app changes the envelope and nothing else in the packet: the GPU
//! target and the two values beside it are the controller's, and are left
//! alone ("The platform power budget" in `docs/ARCHITECTURE.md`). The write
//! is a read-modify-write (hard rule 4): the packet is read with the read
//! call immediately before, the four bytes of the envelope are replaced,
//! and that same buffer is sent to the set call. Every other byte goes back
//! exactly as it was read, so fields this app does not know keep whatever
//! the controller put in them. It refuses rather than repairs: an envelope
//! below the GPU target read in the same packet is never sent (the
//! controller would answer such a write by raising the envelope to the
//! target), and the target is never moved to make room (see
//! [`crate::nvapi::platform::packet_to_send`]).
//!
//! Beyond that one rule, nothing here judges whether a value is allowed.
//! The engine's apply does that: it validates against the range read at
//! that moment, writes its journal first, and reads the packet back
//! afterwards. `PlatformClient::write` is called by the backend's
//! `write_controls`, for the engine's apply, and by nothing else: it cannot
//! be reached from outside this crate, and no test or example calls it.
//!
//! Seen on the development laptop on 2026-11-18: to a process that is not
//! elevated the set call answered "invalid user privilege" (-137) for a
//! packet sent back exactly as read, and the packet read afterwards was
//! unchanged. To the service's account and to an elevated administrator it
//! answered success, and an envelope written that way read back exactly.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gt_core::control::ControlUnit;
use gt_core::decode::read_u32_le;

use super::{map_status, Nvapi, NvapiError, NvapiResult};

// Function ids: initialise with a mode, its inverse, and the packet read.
const ID_INITIALIZE_MODE: u32 = 0xAD29_8D3F;
const ID_UNINITIALIZE_MODE: u32 = 0xD7C6_1344;
const ID_READ_PACKET: u32 = 0x9345_6591;
/// The function id that sets the packet: the only one in this file that
/// writes, and one of the three in this crate.
const ID_SET_PACKET: u32 = 0xB787_34AB;

// What the four calls are called in errors.
const INITIALIZE_NAME: &str = "platform controller open";
const UNINITIALIZE_NAME: &str = "platform controller close";
const READ_PACKET_NAME: &str = "platform controller packet read";
const SET_PACKET_NAME: &str = "platform controller packet set";

/// The mode of the platform controller's client. No other mode is ever
/// passed to the library.
const MODE_PLATFORM_CLIENT: u32 = 1;

/// Size of the buffer handed to the packet read and to the packet set. The
/// sizes claimed for the packet differ (3 464 bytes in the contract, 0xC88
/// in its version word); this is larger than both, so the library stays
/// inside the buffer whichever is true.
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

/// The buffer the packet read fills and the packet set is given. It is
/// aligned for the 32-bit and 64-bit fields a vendor structure may hold,
/// and small enough for the stack: the one-second sample reads the packet,
/// and allocates nothing.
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

/// Milliwatts as text for a message: `175.0 W`.
fn watts(milliwatts: u32) -> String {
    ControlUnit::Milliwatts.format(i64::from(milliwatts))
}

/// Why a new envelope for the controller's packet is refused. Nothing is
/// sent then. The texts are plain sentences for whoever asked: they call the
/// envelope the platform power budget, as the app does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PacketRefusal {
    /// The new envelope is zero. Zero is how the packet says "no value", so
    /// it is never sent as one.
    #[error("a platform power budget of 0 W is never set")]
    Zero,
    /// The envelope or the GPU target reads zero now. What the controller
    /// holds is then not known, and the rule that the envelope is never
    /// below the target cannot be checked.
    #[error(
        "the platform power controller reports no platform power budget or no GPU target right \
         now, so what it holds is not known"
    )]
    StateUnknown,
    /// The new envelope is below the GPU target the packet holds.
    #[error(
        "a platform power budget of {} would be below the {} the platform power controller \
         grants the GPU, which is the lowest budget it keeps",
        watts(*.envelope_mw), watts(*.target_mw)
    )]
    EnvelopeBelowTarget {
        /// The envelope that was asked for.
        envelope_mw: u32,
        /// The GPU target the packet holds.
        target_mw: u32,
    },
}

/// Builds the buffer to send to the set call from the buffer the read call
/// returned and a new envelope, in milliwatts. Pure.
///
/// Only the four bytes of the envelope differ from `read`; every other byte
/// goes back as it was (hard rule 4), the GPU target included. An envelope
/// that is already there gives the packet back unchanged.
///
/// It refuses, and nothing may then be sent:
///
/// - an envelope of zero, before the buffer is looked at;
/// - a buffer that is not the packet this build prepares and reads: its
///   length, the controllers asked for, and the version word
///   ([`NvapiError::MalformedData`]);
/// - a packet whose envelope or GPU target reads zero now: what the
///   controller holds is not known;
/// - an envelope below the GPU target read in the same packet. Nothing is
///   repaired: the target is never moved to make the envelope fit.
pub fn packet_to_send(read: &[u8], envelope_mw: u32) -> NvapiResult<PacketBuffer> {
    if envelope_mw == 0 {
        return Err(PacketRefusal::Zero.into());
    }
    let bytes: [u8; PACKET_BUFFER_LEN] = read.try_into().map_err(|_| NvapiError::MalformedData)?;
    if read_u32_le(&bytes, CONTROLLERS_OFFSET) != Some(PACKET_CONTROLLERS) {
        return Err(NvapiError::MalformedData);
    }
    // Checks the version word as well.
    let now = decode_packet(&bytes)?;
    let (Some(_), Some(target_mw)) = (now.envelope_mw, now.target_mw) else {
        return Err(PacketRefusal::StateUnknown.into());
    };
    if envelope_mw < target_mw {
        return Err(PacketRefusal::EnvelopeBelowTarget { envelope_mw, target_mw }.into());
    }
    let mut send = PacketBuffer(bytes);
    let field = send.0.get_mut(ENVELOPE_OFFSET..ENVELOPE_OFFSET + 4);
    field.ok_or(NvapiError::MalformedData)?.copy_from_slice(&envelope_mw.to_le_bytes());
    Ok(send)
}

type FnMode = unsafe extern "C" fn(u32) -> i32;
type FnPacket = unsafe extern "C" fn(*mut c_void) -> i32;

/// Lets one platform-controller call of this process run at a time.
///
/// Several sets of the vendor libraries can be alive at once (a discovery
/// that is repeated, tests that run side by side), each with its own client
/// and its own lock. The library counts the clients; this gate keeps this
/// process from opening, reading, setting and closing them at the same
/// moment, so that nothing here depends on how the library guards that
/// count. A call lasts microseconds, and the gate is held for one call
/// only, with one exception: a write holds it from its read of the packet
/// to its set call, so that no other call comes between the two.
static CALLS: Mutex<()> = Mutex::new(());

/// The gate, held: proof that no other platform-controller call of this
/// process runs.
type OneCall = MutexGuard<'static, ()>;

fn one_call_at_a_time() -> OneCall {
    CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The library's platform-controller client, open. It reads the
/// controller's packet, sets it where the driver offers that, and closes
/// the client again when it is dropped.
///
/// It keeps the resolved function pointers and no borrow of the [`Nvapi`]
/// it was opened through, so that it can be stored beside it. The client is
/// the library's, not a thread's: one opened on one thread can be read and
/// dropped on another.
pub struct PlatformClient {
    read_packet: FnPacket,
    /// The call that sets the packet; `None` on a driver that does not
    /// offer it.
    set_packet: Option<FnPacket>,
    uninitialize: FnMode,
}

impl PlatformClient {
    /// Opens the platform controller's client.
    ///
    /// Every function is resolved before anything is opened, so a client
    /// that could not be read or closed again is never opened. A driver
    /// without the three it needs for that answers
    /// [`NvapiError::FunctionUnavailable`], and a machine without a platform
    /// controller [`NvapiError::DeviceNotFound`]. The call that sets the
    /// packet is looked up as well, and only looked up: a driver without it
    /// still gives a client that reads ([`PlatformClient::can_write`]).
    ///
    /// The calls take no GPU handle: open it only on a machine with exactly
    /// one NVIDIA GPU.
    pub fn open(api: &Nvapi) -> NvapiResult<Self> {
        let initialize = api.resolve(ID_INITIALIZE_MODE, INITIALIZE_NAME)?;
        let uninitialize = api.resolve(ID_UNINITIALIZE_MODE, UNINITIALIZE_NAME)?;
        let read_packet = api.resolve(ID_READ_PACKET, READ_PACKET_NAME)?;
        let set_packet = api.resolve(ID_SET_PACKET, SET_PACKET_NAME).ok();
        // SAFETY: non-null; the id maps to `int (u32 mode)`.
        let initialize: FnMode = unsafe { std::mem::transmute::<*mut c_void, FnMode>(initialize) };
        // SAFETY: non-null; the id maps to `int (u32 mode)`.
        let uninitialize: FnMode =
            unsafe { std::mem::transmute::<*mut c_void, FnMode>(uninitialize) };
        // SAFETY: non-null; the id maps to `int (void* packet)`.
        let read_packet: FnPacket =
            unsafe { std::mem::transmute::<*mut c_void, FnPacket>(read_packet) };
        // SAFETY: non-null, because `resolve` gives no null pointer; the id
        // maps to `int (void* packet)`. Nothing is called here.
        let set_packet: Option<FnPacket> =
            set_packet.map(|p| unsafe { std::mem::transmute::<*mut c_void, FnPacket>(p) });
        let _one = one_call_at_a_time();
        // SAFETY: `api` is a loaded library whose ordinary initialise
        // succeeded, and the signature matches. Mode 1 is a mode the library
        // knows: it opens the platform controller's device and registers a
        // client with it. The call is given nothing but the mode.
        map_status(unsafe { initialize(MODE_PLATFORM_CLIENT) })?;
        Ok(Self { read_packet, set_packet, uninitialize })
    }

    /// Reads the controller's packet and returns the whole buffer as the
    /// library left it (read only).
    pub fn read_buffer(&self) -> NvapiResult<PacketBuffer> {
        let one = one_call_at_a_time();
        self.read_buffer_while(&one)
    }

    /// The packet read itself, for a caller that holds the gate already.
    fn read_buffer_while(&self, _one: &OneCall) -> NvapiResult<PacketBuffer> {
        let mut packet = PacketBuffer::prepared();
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

    /// Whether this driver offers the call that sets the packet. The
    /// function was looked up when the client was opened; nothing is called
    /// or changed.
    pub fn can_write(&self) -> bool {
        self.set_packet.is_some()
    }

    /// Sets the envelope in the controller's packet, in milliwatts.
    /// **Writes to the platform controller.**
    ///
    /// A client whose driver does not offer the set call answers
    /// [`NvapiError::FunctionUnavailable`], and an envelope of zero is
    /// refused, before anything is called. The packet is then read with the
    /// read call, only the envelope is replaced ([`packet_to_send`]), and
    /// that buffer is sent to the set call. No other platform-controller
    /// call of this process comes between that read and the set.
    ///
    /// No range is checked here beyond the rule that the envelope is never
    /// below the GPU target, and the packet is not read back: both are the
    /// caller's job (the engine's apply). To a process that is not elevated
    /// the driver answers status -137, which comes back as
    /// [`NvapiError::NoPermission`].
    ///
    /// Only the backend's `write_controls` calls this, for the engine's
    /// apply. It is visible inside this crate alone, so no example and no
    /// other crate can call it; and no test does.
    pub(crate) fn write(&self, envelope_mw: u32) -> NvapiResult<()> {
        let set_packet = self.set_packet.ok_or(NvapiError::FunctionUnavailable(SET_PACKET_NAME))?;
        if envelope_mw == 0 {
            return Err(PacketRefusal::Zero.into());
        }
        let one = one_call_at_a_time();
        // Read immediately before the write, so that whatever the
        // controller holds in the fields this app does not own is what goes
        // back.
        let read = self.read_buffer_while(&one)?;
        let mut send = packet_to_send(read.as_bytes(), envelope_mw)?;
        // SAFETY: `set_packet` was resolved from a library that is never
        // unloaded (see `Nvapi`), so it is still valid, and the id maps to
        // `int (void* packet)`, the signature of the read call for the same
        // packet. The pointer is to a live, writable, 8-byte aligned buffer
        // of `PACKET_BUFFER_LEN` bytes. It holds the packet as the read
        // call left it a moment ago, with the version word this build
        // prepares (`packet_to_send` checked it) and nothing changed but
        // the envelope; the buffer is larger than either size claimed
        // for the packet with that version word, so the library reads and
        // writes inside it. The gate `one` is still held, so no other
        // platform-controller call of this process runs during this one.
        map_status(unsafe { set_packet((&raw mut send).cast()) })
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
#[path = "nvapi_platform_tests.rs"]
mod tests;
