//! The packets a write to the platform controller would send, built from the
//! packet the read call returned. Pure: nothing here calls the library.
//!
//! Each of the two writes this app makes changes one field of the packet:
//! the envelope ([`packet_to_send`]) or the GPU target
//! ([`target_packet_to_send`]). Everything else goes back exactly as it was
//! read (hard rule 4), and each refuses rather than repairs.

use gt_core::control::ControlUnit;
use gt_core::decode::read_u32_le;

use super::{
    decode_packet, PacketBuffer, CONTROLLERS_OFFSET, ENVELOPE_OFFSET, PACKET_BUFFER_LEN,
    PACKET_CONTROLLERS, TARGET_OFFSET,
};
use crate::nvapi::{NvapiError, NvapiResult};

/// Milliwatts as text for a message: `175.0 W`.
fn watts(milliwatts: u32) -> String {
    ControlUnit::Milliwatts.format(i64::from(milliwatts))
}

/// Why a new envelope or a new GPU target for the controller's packet is
/// refused. Nothing is sent then. The texts are plain sentences for whoever
/// asked: they call the envelope the platform power budget, as the app does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PacketRefusal {
    /// The new envelope is zero. Zero is how the packet says "no value", so
    /// it is never sent as one.
    #[error("a platform power budget of 0 W is never set")]
    Zero,
    /// The envelope or the GPU target reads zero now. What the controller
    /// holds is then not known, and neither the rule that the envelope is
    /// never below the target nor the rule that the target is never above
    /// the envelope can be checked.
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
    /// The new GPU target is zero. Zero is how the packet says "no value",
    /// so it is never sent as one.
    #[error("a GPU target of 0 W is never set in the platform power controller")]
    TargetZero,
    /// The new GPU target is above the envelope the packet holds.
    #[error(
        "a GPU target of {} would be above the platform power budget of {} that the platform \
         power controller holds now, and the target is never set above it",
        watts(*.target_mw), watts(*.envelope_mw)
    )]
    TargetAboveEnvelope {
        /// The GPU target that was asked for.
        target_mw: u32,
        /// The envelope the packet holds.
        envelope_mw: u32,
    },
}

/// What the packet that was read holds now: the envelope and the GPU target.
struct Held {
    envelope_mw: u32,
    target_mw: u32,
}

/// Takes the packet that was read as the one this build prepares and reads,
/// or refuses it. Pure.
///
/// The buffer must be exactly as long as the one this build hands to the
/// read call, ask for the controllers this build asks for, and carry its
/// version word ([`NvapiError::MalformedData`] otherwise). Its envelope and
/// its GPU target must both read a value ([`PacketRefusal::StateUnknown`]
/// otherwise). Returns the bytes as they were read and the two values.
fn known_packet(read: &[u8]) -> NvapiResult<([u8; PACKET_BUFFER_LEN], Held)> {
    let bytes: [u8; PACKET_BUFFER_LEN] = read.try_into().map_err(|_| NvapiError::MalformedData)?;
    if read_u32_le(&bytes, CONTROLLERS_OFFSET) != Some(PACKET_CONTROLLERS) {
        return Err(NvapiError::MalformedData);
    }
    // Checks the version word as well.
    let now = decode_packet(&bytes)?;
    let (Some(envelope_mw), Some(target_mw)) = (now.envelope_mw, now.target_mw) else {
        return Err(PacketRefusal::StateUnknown.into());
    };
    Ok((bytes, Held { envelope_mw, target_mw }))
}

/// The packet `bytes` with the four bytes at `offset` replaced by `value`,
/// little-endian, and nothing else changed. Pure.
fn with_field(bytes: [u8; PACKET_BUFFER_LEN], offset: usize, value: u32) -> NvapiResult<PacketBuffer> {
    let mut send = PacketBuffer(bytes);
    let field = send.0.get_mut(offset..offset + 4);
    field.ok_or(NvapiError::MalformedData)?.copy_from_slice(&value.to_le_bytes());
    Ok(send)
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
    let (bytes, now) = known_packet(read)?;
    if envelope_mw < now.target_mw {
        let target_mw = now.target_mw;
        return Err(PacketRefusal::EnvelopeBelowTarget { envelope_mw, target_mw }.into());
    }
    with_field(bytes, ENVELOPE_OFFSET, envelope_mw)
}

/// Builds the buffer to send to the set call from the buffer the read call
/// returned and a new GPU target, in milliwatts. Pure.
///
/// Only the four bytes of the GPU target differ from `read`; every other
/// byte goes back as it was (hard rule 4), the envelope and the two values
/// beside the target included. A target that is already there gives the
/// packet back unchanged.
///
/// It refuses, and nothing may then be sent:
///
/// - a target of zero, before the buffer is looked at;
/// - a buffer that is not the packet this build prepares and reads: its
///   length, the controllers asked for, and the version word
///   ([`NvapiError::MalformedData`]);
/// - a packet whose envelope or GPU target reads zero now: what the
///   controller holds is not known;
/// - a target above the envelope read in the same packet. A target equal
///   to the envelope is taken. Nothing is repaired: the envelope is never
///   moved to make the target fit.
///
/// Whether the target lies within what the GPU's power policy allows is
/// not judged here: the backend checks that before it calls the write.
pub fn target_packet_to_send(read: &[u8], target_mw: u32) -> NvapiResult<PacketBuffer> {
    if target_mw == 0 {
        return Err(PacketRefusal::TargetZero.into());
    }
    let (bytes, now) = known_packet(read)?;
    if target_mw > now.envelope_mw {
        let envelope_mw = now.envelope_mw;
        return Err(PacketRefusal::TargetAboveEnvelope { target_mw, envelope_mw }.into());
    }
    with_field(bytes, TARGET_OFFSET, target_mw)
}
