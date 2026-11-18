use super::*;

const HASH: &str = "5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn piece(gpu: &str, total: u32, offset: u32, data: &[u8], sha256: &str) -> PutFirmwareImageParams {
    PutFirmwareImageParams {
        gpu: GpuId::new(gpu),
        total_bytes: total,
        offset,
        data_hex: hex(data),
        sha256: sha256.to_owned(),
    }
}

#[test]
fn hexadecimal_text_decodes_in_either_case() {
    assert_eq!(decode_hex("").unwrap(), Vec::<u8>::new());
    assert_eq!(decode_hex("00ff7F80aB").unwrap(), [0x00, 0xff, 0x7f, 0x80, 0xab]);
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(decode_hex(&hex(&all)).unwrap(), all);
    assert_eq!(decode_hex(&hex(&all).to_uppercase()).unwrap(), all);
}

#[test]
fn text_that_is_not_hexadecimal_is_refused_with_a_sentence() {
    for odd in ["0", "abc", "00112"] {
        let why = decode_hex(odd).unwrap_err();
        assert!(why.contains("even number"), "{odd}: {why}");
    }
    for bad in ["0g", "zz", "00 1", "0x00", "1234-6", "é0"] {
        assert!(decode_hex(bad).is_err(), "{bad}");
    }
    assert!(decode_hex("00zz").unwrap_err().contains("byte 1 of the piece"));
}

#[test]
fn a_hash_is_exactly_64_hexadecimal_digits() {
    assert!(is_sha256_hex(HASH));
    assert!(is_sha256_hex(&HASH.to_uppercase()));
    assert!(!is_sha256_hex(&HASH[1..]));
    assert!(!is_sha256_hex(&format!("{HASH}0")));
    assert!(!is_sha256_hex(&HASH.replace('5', "g")));
    assert!(!is_sha256_hex(""));
}

#[test]
fn one_piece_is_the_whole_image() {
    let mut making = None;
    let taken = take_piece(&mut making, &piece("g", 3, 0, &[1, 2, 3], &HASH.to_uppercase()));
    let Piece::Complete(image) = taken.unwrap() else { panic!("not complete") };
    assert_eq!(image.bytes, [1, 2, 3]);
    assert_eq!(image.total, 3);
    assert_eq!(image.sha256, HASH, "the hash is kept in lowercase");
    assert_eq!(image.gpu.as_str(), "g");
    assert!(making.is_none());
}

#[test]
fn pieces_in_order_make_the_image_and_a_piece_at_zero_starts_over() {
    let mut making = None;
    let first = take_piece(&mut making, &piece("g", 5, 0, &[1, 2], HASH)).unwrap();
    assert_eq!(first, Piece::Owed { received: 2, total: 5 });
    // The hash is compared without regard to case.
    let second = take_piece(&mut making, &piece("g", 5, 2, &[3], &HASH.to_uppercase())).unwrap();
    assert_eq!(second, Piece::Owed { received: 3, total: 5 });
    // Offset 0 again: what was held is dropped, whatever it was.
    let again = take_piece(&mut making, &piece("g", 4, 0, &[9], HASH)).unwrap();
    assert_eq!(again, Piece::Owed { received: 1, total: 4 });
    assert_eq!(making.as_ref().unwrap().bytes, [9]);
    take_piece(&mut making, &piece("g", 4, 1, &[8, 7], HASH)).unwrap();
    let last = take_piece(&mut making, &piece("g", 4, 3, &[6], HASH)).unwrap();
    assert_eq!(last, Piece::Complete(ImageInMaking {
        gpu: GpuId::new("g"),
        total: 4,
        sha256: HASH.into(),
        bytes: vec![9, 8, 7, 6],
    }));
    assert!(making.is_none());
}

#[test]
fn a_piece_that_does_not_follow_is_refused_and_drops_the_image() {
    let other_hash = HASH.replace('5', "6");
    let cases: [(&str, PutFirmwareImageParams, &str); 5] = [
        ("out of order", piece("g", 6, 3, &[1], HASH), "must start at 2"),
        ("a gap behind", piece("g", 6, 1, &[1], HASH), "must start at 2"),
        ("another GPU", piece("h", 6, 2, &[1], HASH), "another GPU"),
        ("another size", piece("g", 7, 2, &[1], HASH), "size of 7 bytes"),
        ("another hash", piece("g", 6, 2, &[1], &other_hash), "another SHA-256"),
    ];
    for (case, bad, says) in cases {
        let mut making = None;
        take_piece(&mut making, &piece("g", 6, 0, &[1, 2], HASH)).unwrap();
        let why = take_piece(&mut making, &bad).unwrap_err();
        assert!(why.contains(says), "{case}: {why}");
        assert!(making.is_none(), "{case}: the image in the making is dropped");
        // So even the piece that would have followed is refused now.
        let next = take_piece(&mut making, &piece("g", 6, 2, &[3], HASH)).unwrap_err();
        assert!(next.contains("no firmware image is being sent"), "{case}: {next}");
    }
}

#[test]
fn sizes_are_checked_before_anything_is_kept() {
    let max = u32::try_from(FIRMWARE_IMAGE_MAX_BYTES).unwrap();
    let piece_max = FIRMWARE_PIECE_MAX_BYTES;
    let too_big_piece = vec![0u8; piece_max + 1];
    let cases: Vec<(&str, PutFirmwareImageParams, &str)> = vec![
        ("a total of 0", piece("g", 0, 0, &[1], HASH), "0 bytes"),
        ("a total above the most", piece("g", max + 1, 0, &[1], HASH), "more than the 2097152"),
        ("an empty piece", piece("g", 4, 0, &[], HASH), "empty"),
        ("a piece too large", piece("g", max, 0, &too_big_piece, HASH), "more than the 262144"),
        ("past the total", piece("g", 4, 0, &[1, 2, 3, 4, 5], HASH), "runs past the end"),
        ("past the total later", piece("g", 4, 3, &[1, 2], HASH), "runs past the end"),
        ("at the end of u32", piece("g", 4, u32::MAX, &[1], HASH), "runs past the end"),
        ("a short hash", piece("g", 4, 0, &[1], &HASH[2..]), "64 hexadecimal digits"),
        ("a hash not hex", piece("g", 4, 0, &[1], &HASH.replace('5', "x")), "64 hexadecimal"),
    ];
    for (case, bad, says) in cases {
        let mut making = None;
        take_piece(&mut making, &piece("g", 4, 0, &[1], HASH)).unwrap();
        let why = take_piece(&mut making, &bad).unwrap_err();
        assert!(why.contains(says), "{case}: {why}");
        assert!(making.is_none(), "{case}");
    }
    // Exactly the most is accepted, in pieces of exactly the most.
    let mut making = None;
    let whole = vec![0xa5u8; piece_max];
    let mut offset = 0u32;
    let pieces = FIRMWARE_IMAGE_MAX_BYTES / piece_max;
    for index in 0..pieces {
        let taken = take_piece(&mut making, &piece("g", max, offset, &whole, HASH)).unwrap();
        offset += u32::try_from(piece_max).unwrap();
        if index + 1 < pieces {
            assert!(matches!(taken, Piece::Owed { .. }));
        } else {
            let Piece::Complete(image) = taken else { panic!("not complete") };
            assert_eq!(image.bytes.len(), FIRMWARE_IMAGE_MAX_BYTES);
        }
    }
}

#[test]
fn bad_hexadecimal_in_a_piece_drops_the_image() {
    let mut making = None;
    take_piece(&mut making, &piece("g", 4, 0, &[1], HASH)).unwrap();
    let mut bad = piece("g", 4, 1, &[2], HASH);
    bad.data_hex = "zz".into();
    assert!(take_piece(&mut making, &bad).unwrap_err().contains("not hexadecimal"));
    assert!(making.is_none());
    bad.data_hex = "012".into();
    assert!(take_piece(&mut making, &bad).unwrap_err().contains("even number"));
}
