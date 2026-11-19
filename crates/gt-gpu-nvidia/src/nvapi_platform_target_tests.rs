//! Tests of the packet a write of the GPU target would send. The buffers are
//! built in memory. No test here opens a client, and none calls
//! `PlatformClient::write_target`, so the set call is never made.

use super::*;

fn put(buf: &mut [u8], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// The development laptop's packet as it read on 2026-11-14 and 2026-11-18,
/// with values this build does not know beside the four it does.
fn laptop() -> Vec<u8> {
    let mut buf = PacketBuffer::prepared().as_bytes().to_vec();
    put(&mut buf, 0x2C, 305_000);
    put(&mut buf, 0x30, 150_000);
    put(&mut buf, 0x34, 175_000);
    put(&mut buf, 0x38, 175_000);
    put(&mut buf, 0x08, 1);
    put(&mut buf, 0x3C, 0x1000_0E66);
    put(&mut buf, 0x40, 250);
    put(&mut buf, 0x44, 0x0101);
    buf
}

/// What a write of the target `target_mw` would send for the packet `read`.
fn to_send(read: &[u8], target_mw: u32) -> NvapiResult<Vec<u8>> {
    target_packet_to_send(read, target_mw).map(|packet| packet.as_bytes().to_vec())
}

fn refused(refusal: PacketRefusal) -> NvapiResult<Vec<u8>> {
    Err(NvapiError::PacketRefused(refusal))
}

fn above(target_mw: u32, envelope_mw: u32) -> NvapiResult<Vec<u8>> {
    refused(PacketRefusal::TargetAboveEnvelope { target_mw, envelope_mw })
}

/// The positions at which two buffers of one length differ.
fn differing(a: &[u8], b: &[u8]) -> Vec<usize> {
    assert_eq!(a.len(), b.len());
    (0..a.len()).filter(|&i| a[i] != b[i]).collect()
}

#[test]
fn only_the_target_differs_from_what_was_read() {
    let read = laptop();
    let before = decode_packet(&read).unwrap();

    // 175 W to 180 W: 98 AB 02 00 becomes 20 BF 02 00.
    let send = to_send(&read, 180_000).unwrap();
    assert_eq!(&read[0x38..0x3C], &[0x98, 0xAB, 0x02, 0x00]);
    assert_eq!(&send[0x38..0x3C], &[0x20, 0xBF, 0x02, 0x00]);
    assert_eq!(differing(&read, &send), [0x38, 0x39]);
    let after = PlatformPacket { target_mw: Some(180_000), ..before };
    assert_eq!(decode_packet(&send), Ok(after));

    // Whatever the value, nothing outside its own four bytes moves: the
    // envelope and the two values beside the target stay as they were read.
    for target_mw in [1, 150_000, 174_999, 175_001, 185_000, 304_999, 305_000] {
        let send = to_send(&read, target_mw).unwrap();
        let moved = differing(&read, &send);
        assert!(moved.iter().all(|i| (0x38..0x3C).contains(i)), "{target_mw}: {moved:?}");
        let after = decode_packet(&send).unwrap();
        assert_eq!(after, PlatformPacket { target_mw: Some(target_mw), ..before });
    }
}

#[test]
fn unknown_bytes_anywhere_go_back_exactly_as_they_were_read() {
    let mut read = laptop();
    for (i, byte) in read.iter_mut().enumerate().skip(8) {
        *byte = 0x5A ^ (i as u8) ^ ((i >> 8) as u8);
    }
    put(&mut read, 0x2C, 305_000);
    put(&mut read, 0x38, 175_000);
    assert_ne!(read[0x1FFF], 0);
    for target_mw in [150_000, 180_000, 305_000] {
        let send = to_send(&read, target_mw).unwrap();
        assert_eq!(send[..0x38], read[..0x38], "{target_mw}");
        assert_eq!(send[0x3C..], read[0x3C..], "{target_mw}");
        let after = decode_packet(&send).unwrap();
        assert_eq!(after.target_mw, Some(target_mw));
        assert_eq!(after.envelope_mw, Some(305_000));
    }
}

#[test]
fn writing_the_target_that_is_there_sends_the_packet_unchanged() {
    let read = laptop();
    let send = to_send(&read, 175_000).unwrap();
    assert_eq!(differing(&read, &send), [0usize; 0]);
}

#[test]
fn a_target_of_zero_is_refused_before_the_buffer_is_looked_at() {
    let zero = refused(PacketRefusal::TargetZero);
    assert_eq!(to_send(&laptop(), 0), zero);
    assert_eq!(to_send(&[], 0), zero);
    assert_eq!(to_send(&[], 1), Err(NvapiError::MalformedData));
}

#[test]
fn a_buffer_that_is_not_the_packet_this_build_knows_is_refused() {
    let bad = Err(NvapiError::MalformedData);
    for version in [0x0002_1640, 0, 0x0001_0D88, 0x0002_0C88] {
        let mut other = laptop();
        put(&mut other, 0x04, version);
        assert_eq!(to_send(&other, 180_000), bad, "{version:#x}");
    }
    for controllers in [0, 2, 3, 0xFFFF_FFFF] {
        let mut other = laptop();
        put(&mut other, 0x00, controllers);
        assert_eq!(to_send(&other, 180_000), bad, "{controllers:#x}");
    }
    let read = laptop();
    assert_eq!(to_send(&read[..read.len() - 1], 180_000), bad);
    assert_eq!(to_send(&read[..0x3C], 180_000), bad);
    assert_eq!(to_send(&[], 180_000), bad);
    let mut longer = read.clone();
    longer.push(0);
    assert_eq!(to_send(&longer, 180_000), bad);
    assert!(to_send(&read, 180_000).is_ok());
}

#[test]
fn a_packet_whose_envelope_or_target_reads_zero_is_never_written_to() {
    let unknown = refused(PacketRefusal::StateUnknown);
    for missing in [vec![0x2C], vec![0x38], vec![0x2C, 0x38]] {
        let mut read = laptop();
        for offset in &missing {
            put(&mut read, *offset, 0);
        }
        for target_mw in [150_000, 175_000, 180_000] {
            assert_eq!(to_send(&read, target_mw), unknown, "{missing:?} {target_mw}");
        }
    }
    assert_eq!(to_send(PacketBuffer::prepared().as_bytes(), 180_000), unknown);
    // The two values beside the target are not looked at.
    let mut bare = laptop();
    put(&mut bare, 0x30, 0);
    put(&mut bare, 0x34, 0);
    assert!(to_send(&bare, 180_000).is_ok());
}

#[test]
fn a_target_above_the_envelope_is_refused_and_equal_is_taken() {
    let read = laptop();
    assert_eq!(to_send(&read, 305_001), above(305_001, 305_000));
    assert_eq!(to_send(&read, u32::MAX), above(u32::MAX, 305_000));
    let send = to_send(&read, 305_000).unwrap();
    assert_eq!(decode_packet(&send).unwrap().target_mw, Some(305_000));
    // The envelope that counts is the one in the same packet.
    let mut lower = laptop();
    put(&mut lower, 0x2C, 180_000);
    assert!(to_send(&lower, 180_000).is_ok());
    assert_eq!(to_send(&lower, 180_001), above(180_001, 180_000));
    // The two values beside the target do not count.
    let mut low_high = laptop();
    put(&mut low_high, 0x34, 100_000);
    assert!(to_send(&low_high, 200_000).is_ok());
}

#[test]
fn a_packet_that_already_breaks_the_rule_is_left_alone_or_mended() {
    // Somebody else left the target above the envelope.
    let mut read = laptop();
    put(&mut read, 0x2C, 150_000);
    put(&mut read, 0x38, 200_000);
    // The target that is there is not sent again, nor any other above it.
    assert_eq!(to_send(&read, 200_000), above(200_000, 150_000));
    // A target at or below the envelope is taken; the envelope stays.
    for mends in [100_000, 150_000] {
        let send = to_send(&read, mends).unwrap();
        assert!(differing(&read, &send).iter().all(|i| (0x38..0x3C).contains(i)), "{mends}");
        assert_eq!(decode_packet(&send).unwrap().envelope_mw, Some(150_000));
    }
}

#[test]
fn the_envelope_s_packet_is_built_as_before() {
    // The two builders share their checks; the envelope's rules hold.
    let read = laptop();
    let send = packet_to_send(&read, 250_000).unwrap();
    assert_eq!(differing(&read, send.as_bytes()), [0x2C, 0x2D, 0x2E]);
    let below = PacketRefusal::EnvelopeBelowTarget { envelope_mw: 174_999, target_mw: 175_000 };
    assert_eq!(packet_to_send(&read, 174_999).err(), Some(NvapiError::PacketRefused(below)));
    assert_eq!(packet_to_send(&read, 0).err(), Some(NvapiError::PacketRefused(PacketRefusal::Zero)));
}

#[test]
fn the_target_s_refusals_read_as_plain_sentences() {
    let cases = [
        (PacketRefusal::TargetZero, "a GPU target of 0 W is never set in the platform power controller"),
        (
            PacketRefusal::TargetAboveEnvelope { target_mw: 310_500, envelope_mw: 305_000 },
            "a GPU target of 310.5 W would be above the platform power budget of 305.0 W that \
             the platform power controller holds now, and the target is never set above it",
        ),
    ];
    for (refusal, sentence) in cases {
        assert_eq!(refusal.to_string(), sentence);
        assert_eq!(NvapiError::from(refusal).to_string(), sentence);
    }
}
