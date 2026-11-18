//! Tests of the platform controller's packet: decoding it, and building the
//! buffer a write of the envelope would send. The buffers are built in
//! memory. The tests that ask this machine open the client and read; no
//! test calls `PlatformClient::write`, so the set call is never made.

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

/// The same packet with what else its first 0x60 bytes held when the probe
/// example printed them on 2026-11-18: values this build does not know.
fn laptop() -> Vec<u8> {
    let mut buf = recorded();
    put(&mut buf, 0x08, 1);
    put(&mut buf, 0x3C, 0x1000_0E66);
    put(&mut buf, 0x40, 250);
    put(&mut buf, 0x44, 0x0101);
    buf
}

/// What a write of the envelope `envelope_mw` would send for the packet
/// `read`, as bytes.
fn to_send(read: &[u8], envelope_mw: u32) -> NvapiResult<Vec<u8>> {
    packet_to_send(read, envelope_mw).map(|packet| packet.as_bytes().to_vec())
}

fn refused(refusal: PacketRefusal) -> NvapiResult<Vec<u8>> {
    Err(NvapiError::PacketRefused(refusal))
}

fn below(envelope_mw: u32, target_mw: u32) -> NvapiResult<Vec<u8>> {
    refused(PacketRefusal::EnvelopeBelowTarget { envelope_mw, target_mw })
}

/// The positions at which two buffers of one length differ.
fn differing(a: &[u8], b: &[u8]) -> Vec<usize> {
    assert_eq!(a.len(), b.len());
    (0..a.len()).filter(|&i| a[i] != b[i]).collect()
}

/// True when `send` equals `read` everywhere outside the envelope field.
fn same_outside_the_envelope(read: &[u8], send: &[u8]) -> bool {
    differing(read, send).iter().all(|i| (0x2C..0x30).contains(i))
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
    assert_eq!(decode_packet(&laptop()), Ok(want));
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

#[test]
fn only_the_envelope_differs_from_what_was_read() {
    let read = laptop();
    let before = decode_packet(&read).unwrap();

    // 305 W to 250 W: 68 A7 04 00 becomes 90 D0 03 00.
    let send = to_send(&read, 250_000).unwrap();
    assert_eq!(differing(&read, &send), [0x2C, 0x2D, 0x2E]);
    assert_eq!(&send[0x2C..0x30], &[0x90, 0xD0, 0x03, 0x00]);
    let after = PlatformPacket { envelope_mw: Some(250_000), ..before };
    assert_eq!(decode_packet(&send), Ok(after));

    // Whatever the value, nothing outside its own four bytes moves: the GPU
    // target and the two values beside it stay as they were read.
    for envelope_mw in [175_000, 175_001, 230_000, 304_999, 305_001, 1_000_000, u32::MAX] {
        let send = to_send(&read, envelope_mw).unwrap();
        assert!(same_outside_the_envelope(&read, &send), "{envelope_mw}");
        let after = decode_packet(&send).unwrap();
        assert_eq!(after, PlatformPacket { envelope_mw: Some(envelope_mw), ..before });
    }
}

#[test]
fn unknown_bytes_anywhere_go_back_exactly_as_they_were_read() {
    // Whatever a controller puts in the bytes this app does not know: the
    // rest of the header, the two values between envelope and target, the
    // target, and everything behind it, to the last byte of the buffer.
    let mut read = recorded();
    for (i, byte) in read.iter_mut().enumerate().skip(8) {
        *byte = 0xA0 ^ (i as u8) ^ ((i >> 8) as u8);
    }
    put(&mut read, 0x2C, 305_000);
    put(&mut read, 0x38, 175_000);
    assert_ne!(read[0x1FFF], 0);
    for envelope_mw in [175_000, 250_000, 400_000] {
        let send = to_send(&read, envelope_mw).unwrap();
        assert_eq!(send[..0x2C], read[..0x2C], "{envelope_mw}");
        assert_eq!(send[0x30..], read[0x30..], "{envelope_mw}");
        let after = decode_packet(&send).unwrap();
        assert_eq!(after.envelope_mw, Some(envelope_mw));
        assert_eq!(after.target_mw, Some(175_000));
    }
}

#[test]
fn writing_the_envelope_that_is_there_sends_the_packet_unchanged() {
    for read in [recorded(), laptop()] {
        let send = to_send(&read, 305_000).unwrap();
        assert_eq!(differing(&read, &send), [0usize; 0]);
    }
}

#[test]
fn a_buffer_that_is_not_the_packet_this_build_knows_is_refused() {
    let bad = Err(NvapiError::MalformedData);
    // Another version word: the one the library also accepts, and none.
    for version in [0x0002_1640, 0, 0x0001_0D88, 0x0002_0C88] {
        let mut other = laptop();
        put(&mut other, 0x04, version);
        assert_eq!(to_send(&other, 250_000), bad, "{version:#x}");
    }
    // Other controllers than the one this build asks for.
    for controllers in [0, 2, 3, 0xFFFF_FFFF] {
        let mut other = laptop();
        put(&mut other, 0x00, controllers);
        assert_eq!(to_send(&other, 250_000), bad, "{controllers:#x}");
    }
    // The wrong length, either way: a write sends the whole buffer the read
    // filled, never a part of it.
    let read = laptop();
    assert_eq!(to_send(&read[..read.len() - 1], 250_000), bad);
    assert_eq!(to_send(&read[..0x3C], 250_000), bad);
    assert_eq!(to_send(&[], 250_000), bad);
    let mut longer = read.clone();
    longer.push(0);
    assert_eq!(to_send(&longer, 250_000), bad);
    // The same buffer with nothing wrong is taken.
    assert!(to_send(&read, 250_000).is_ok());
}

#[test]
fn an_envelope_of_zero_is_refused_before_the_buffer_is_looked_at() {
    let zero = refused(PacketRefusal::Zero);
    assert_eq!(to_send(&laptop(), 0), zero);
    // Even with a buffer that would be refused for its own reasons.
    assert_eq!(to_send(&[], 0), zero);
    assert_eq!(to_send(&[], 1), Err(NvapiError::MalformedData));
}

#[test]
fn a_packet_whose_envelope_or_target_reads_zero_is_never_written_to() {
    let unknown = refused(PacketRefusal::StateUnknown);
    // Whichever value is missing, also with an envelope that would fit.
    for missing in [vec![0x2C], vec![0x38], vec![0x2C, 0x38]] {
        let mut read = laptop();
        for offset in &missing {
            put(&mut read, *offset, 0);
        }
        for envelope_mw in [175_000, 250_000, 400_000] {
            assert_eq!(to_send(&read, envelope_mw), unknown, "{missing:?} {envelope_mw}");
        }
    }
    // A packet the controller filled with nothing.
    let empty = PacketBuffer::prepared();
    assert_eq!(to_send(empty.as_bytes(), 250_000), unknown);
    // The two values between envelope and target are not this app's: a
    // packet without them is written to like any other.
    let mut bare = laptop();
    put(&mut bare, 0x30, 0);
    put(&mut bare, 0x34, 0);
    assert!(to_send(&bare, 250_000).is_ok());
}

#[test]
fn an_envelope_below_the_target_is_refused_and_equal_is_taken() {
    let read = laptop();
    // The laptop's target is 175 W: the lowest envelope the controller keeps.
    assert_eq!(to_send(&read, 174_999), below(174_999, 175_000));
    assert_eq!(to_send(&read, 150_000), below(150_000, 175_000));
    assert_eq!(to_send(&read, 1), below(1, 175_000));
    assert!(to_send(&read, 175_000).is_ok());
    // The target that counts is the one in the same packet.
    let mut lower = laptop();
    put(&mut lower, 0x38, 150_000);
    assert!(to_send(&lower, 150_000).is_ok());
    assert_eq!(to_send(&lower, 149_000), below(149_000, 150_000));
    // The two values beside the target do not count.
    let mut high = laptop();
    put(&mut high, 0x34, 250_000);
    assert!(to_send(&high, 200_000).is_ok());
}

#[test]
fn a_packet_that_already_breaks_the_rule_is_mended_or_left_alone() {
    // Somebody else left the target above the envelope.
    let mut read = laptop();
    put(&mut read, 0x2C, 100_000);
    put(&mut read, 0x38, 150_000);
    // Nothing that leaves it broken is sent, not even the envelope that is
    // there.
    assert_eq!(to_send(&read, 100_000), below(100_000, 150_000));
    assert_eq!(to_send(&read, 149_999), below(149_999, 150_000));
    // An envelope at or above the target is taken, and the target is left
    // where it is.
    for mends in [150_000, 200_000] {
        let send = to_send(&read, mends).unwrap();
        assert!(same_outside_the_envelope(&read, &send), "{mends}");
        assert_eq!(decode_packet(&send).unwrap().target_mw, Some(150_000));
    }
}

#[test]
fn the_refusals_read_as_plain_sentences() {
    let cases = [
        (PacketRefusal::Zero, "a platform power budget of 0 W is never set"),
        (
            PacketRefusal::StateUnknown,
            "the platform power controller reports no platform power budget or no GPU target \
             right now, so what it holds is not known",
        ),
        (
            PacketRefusal::EnvelopeBelowTarget { envelope_mw: 170_500, target_mw: 175_000 },
            "a platform power budget of 170.5 W would be below the 175.0 W the platform power \
             controller grants the GPU, which is the lowest budget it keeps",
        ),
    ];
    for (refusal, sentence) in cases {
        assert_eq!(refusal.to_string(), sentence);
        // The error that carries it says the same and nothing more.
        assert_eq!(NvapiError::from(refusal).to_string(), sentence);
    }
}

#[test]
fn the_statuses_of_the_set_call_are_told_apart() {
    // "Invalid user privilege": what the set call answered on the
    // development laptop on 2026-11-18 to a process that was not elevated.
    assert_eq!(map_status(-137), Err(NvapiError::NoPermission));
    // "Not initialised": what it answers until the client is open.
    assert_eq!(map_status(-4), Err(NvapiError::LibraryUnavailable));
    assert_eq!(map_status(0), Ok(()));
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

/// Reads this machine's packet and builds, in memory, what a write of the
/// envelope it holds would send. Nothing is sent: the set call is looked
/// up when the client is opened and never made.
#[test]
fn a_write_of_the_envelope_this_machine_holds_would_send_its_packet_unchanged() {
    let Some(api) = library_of_a_single_gpu() else { return };
    let Ok(client) = PlatformClient::open(&api) else { return };
    // Asking whether the set call is offered calls nothing.
    let offered = client.can_write();
    assert_eq!(client.can_write(), offered);
    let Ok(read) = client.read_buffer() else { return };
    let Ok(now) = decode_packet(read.as_bytes()) else { return };
    let Some(envelope_mw) = now.envelope_mw else { return };
    // A packet this build would not write to is refused, which is fine
    // here; one it would write to must go back byte for byte.
    if let Ok(send) = packet_to_send(read.as_bytes(), envelope_mw) {
        assert!(send.as_bytes() == read.as_bytes());
    }
}
