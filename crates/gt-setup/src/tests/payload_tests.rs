//! The payload written by the pack code and read back, and each way a
//! payload is refused.

use gt_platform::{
    CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME, WINDOW_LIBRARY_NAMES,
};

use super::{cabinet, payload_of, raw_payload, sample_bytes, required_programs};
use crate::payload::{
    judge_names, write_payload, Payload, PayloadError, MAGIC, MAX_FILE, MAX_PIECE, PIECE_SIZE,
};
use crate::sha256;

/// The offset of the first piece's compressed bytes: the payload's length
/// less every piece's.
fn first_piece_offset(bytes: &[u8]) -> usize {
    let payload = Payload::parse(bytes).unwrap();
    let packed: usize =
        payload.files.iter().flat_map(|file| &file.pieces).map(|piece| piece.data.len()).sum();
    bytes.len() - packed
}

#[test]
fn a_payload_is_read_back_with_its_names_lengths_hashes_and_pieces() {
    let files = required_programs();
    let bytes = payload_of(&files);
    let payload = Payload::parse(&bytes).unwrap();
    assert_eq!(payload.files.len(), 5);
    let codec = cabinet();
    for (entry, (name, contents)) in payload.files.iter().zip(&files) {
        assert_eq!(entry.name, *name);
        assert_eq!(entry.length, contents.len() as u64);
        assert_eq!(entry.sha256, sha256::digest(contents));
        // Pieces of 1000 bytes: 5000 bytes are 5 pieces, 2500 and 1800 are
        // 3 and 2.
        assert_eq!(entry.pieces.len(), contents.len().div_ceil(1000));
        assert!(entry.pieces.iter().all(|piece| piece.raw_len <= 1000));
        let mut out = Vec::new();
        let mut buffer = Vec::new();
        entry
            .read(&codec, &mut buffer, &mut |piece| {
                out.extend_from_slice(piece);
                Ok(())
            })
            .unwrap();
        assert_eq!(&out, contents);
    }
    payload.verify(&codec).unwrap();
}

#[test]
fn a_build_with_the_window_and_all_five_libraries_is_a_payload() {
    let mut files = required_programs();
    files.push((WINDOW_EXE_NAME, sample_bytes(3, 1200)));
    for (seed, name) in WINDOW_LIBRARY_NAMES.into_iter().enumerate() {
        files.push((name, sample_bytes(10 + seed as u8, 300)));
    }
    let bytes = payload_of(&files);
    let payload = Payload::parse(&bytes).unwrap();
    assert_eq!(payload.files.len(), 11);
    payload.verify(&cabinet()).unwrap();
}

#[test]
fn a_corrupted_piece_is_refused() {
    let mut bytes = payload_of(&required_programs());
    let offset = first_piece_offset(&bytes);
    // Every byte of the first piece's middle turned over.
    let payload_len = Payload::parse(&bytes).unwrap().files[0].pieces[0].data.len();
    for byte in &mut bytes[offset + 8..offset + payload_len] {
        *byte ^= 0x5a;
    }
    let payload = Payload::parse(&bytes).expect("the layout is still whole");
    match payload.verify(&cabinet()) {
        Err(PayloadError::Piece { name, index: 0, .. } | PayloadError::Hash { name }) => {
            assert_eq!(name, SERVICE_EXE_NAME)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_wrong_hash_is_refused() {
    let mut bytes = payload_of(&required_programs());
    // The first file's SHA-256 follows magic (8), count (4), the name's
    // length (1), the name and the file's length (8).
    let at = 8 + 4 + 1 + SERVICE_EXE_NAME.len() + 8;
    bytes[at] ^= 1;
    let payload = Payload::parse(&bytes).unwrap();
    assert_eq!(payload.verify(&cabinet()), Err(PayloadError::Hash { name: SERVICE_EXE_NAME }));
}

#[test]
fn a_truncated_payload_is_refused() {
    let bytes = payload_of(&required_programs());
    for cut in [1, 10, bytes.len() / 2, bytes.len() - 5, bytes.len() - 1] {
        match Payload::parse(&bytes[..cut]) {
            Err(PayloadError::Malformed(_)) => {}
            other => panic!("cut at {cut}: {other:?}"),
        }
    }
}

#[test]
fn bytes_after_the_last_piece_are_refused() {
    let mut bytes = payload_of(&required_programs());
    bytes.push(0);
    assert!(matches!(Payload::parse(&bytes), Err(PayloadError::Malformed(_))));
}

#[test]
fn a_payload_of_another_format_is_refused() {
    let mut bytes = payload_of(&required_programs());
    bytes[7] = 2;
    assert!(matches!(Payload::parse(&bytes), Err(PayloadError::Malformed(_))));
}

#[test]
fn an_unknown_name_is_refused() {
    let mut files: Vec<(&str, Vec<u8>)> =
        required_programs().into_iter().map(|(name, bytes)| (name, bytes)).collect();
    files.push(("evil.dll", b"not ours".to_vec()));
    match Payload::parse(&raw_payload(&files)) {
        Err(PayloadError::Names(why)) => assert!(why.contains("evil.dll"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_missing_required_program_is_refused() {
    for missing in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME] {
        let files: Vec<(&str, Vec<u8>)> =
            required_programs().into_iter().filter(|(name, _)| *name != missing).collect();
        match Payload::parse(&raw_payload(&files)) {
            Err(PayloadError::Names(why)) => assert!(why.contains(missing), "{why}"),
            other => panic!("{missing}: {other:?}"),
        }
    }
}

#[test]
fn a_raw_payload_with_good_names_is_read() {
    // The hand-made layout of the tests above is the real one.
    let files: Vec<(&str, Vec<u8>)> = required_programs().into_iter().collect();
    Payload::parse(&raw_payload(&files)).unwrap().verify(&cabinet()).unwrap();
}

/// A payload made by the pack tool from a real build, named in the
/// variable `GT_SETUP_VERIFY_PAYLOAD`, is parsed and verified as the setup
/// does it before it changes anything. Without the variable it does
/// nothing.
#[test]
fn a_real_payload_named_in_the_environment_verifies() {
    let Some(path) = std::env::var_os("GT_SETUP_VERIFY_PAYLOAD") else {
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let started = std::time::Instant::now();
    let payload = Payload::parse(&bytes).unwrap();
    payload.verify(&cabinet()).unwrap();
    println!(
        "{} files, {} bytes unpacked, verified in {:?}",
        payload.files.len(),
        payload.files.iter().map(|file| file.length).sum::<u64>(),
        started.elapsed()
    );
}

/// A payload's index laid out by hand: each file's name, stated length and
/// piece lengths (before and after compression), then `data` zero bytes.
/// The hashes are zero: these layouts are refused before any is compared.
fn layout(count: u32, files: &[(&str, u64, &[(u32, u32)])], data: usize) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&count.to_le_bytes());
    for (name, length, pieces) in files {
        bytes.push(name.len() as u8);
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 32]);
        bytes.extend_from_slice(&(pieces.len() as u32).to_le_bytes());
        for (raw, packed) in *pieces {
            bytes.extend_from_slice(&raw.to_le_bytes());
            bytes.extend_from_slice(&packed.to_le_bytes());
        }
    }
    bytes.resize(bytes.len() + data, 0);
    bytes
}

/// Asserts that `bytes` are refused as malformed, with `why` in the reason.
fn refused_as(bytes: &[u8], why: &str) {
    match Payload::parse(bytes) {
        Err(PayloadError::Malformed(reason)) => assert!(reason.contains(why), "{reason}"),
        other => panic!("{why}: {other:?}"),
    }
}

#[test]
fn the_parsers_limits_hold() {
    let cli: (&str, u64, &[(u32, u32)]) = (CLI_EXE_NAME, 10, &[(10, 10)]);
    let remove: (&str, u64, &[(u32, u32)]) = (REMOVE_EXE_NAME, 10, &[(10, 10)]);
    let load: (&str, u64, &[(u32, u32)]) = (LOAD_EXE_NAME, 10, &[(10, 10)]);
    let overlay: (&str, u64, &[(u32, u32)]) = (OVERLAY_EXE_NAME, 10, &[(10, 10)]);
    // The layout itself is whole: with good lengths it gets as far as the
    // pieces' decompression.
    let good = layout(5, &[(SERVICE_EXE_NAME, 10, &[(10, 10)]), cli, remove, load, overlay], 50);
    assert!(Payload::parse(&good).is_ok());

    let over_piece = (MAX_PIECE + 1) as u32;
    let piece =
        layout(5, &[(SERVICE_EXE_NAME, u64::from(over_piece), &[(over_piece, 10)]), cli, remove, load, overlay], 50);
    refused_as(&piece, &format!("{over_piece} bytes long"));
    // A piece exactly at the maximum passes this check (and fails only on
    // the sums, here the file's stated length).
    let at_piece = layout(5, &[(SERVICE_EXE_NAME, 1, &[(MAX_PIECE as u32, 10)]), cli, remove, load, overlay], 50);
    refused_as(&at_piece, "add up to");

    let over_file = MAX_FILE + 1;
    let file = layout(5, &[(SERVICE_EXE_NAME, over_file, &[(10, 10)]), cli, remove, load, overlay], 50);
    refused_as(&file, &format!("{over_file} bytes long"));

    let empty_file = layout(5, &[(SERVICE_EXE_NAME, 0, &[]), cli, remove, load, overlay], 40);
    refused_as(&empty_file, "said to be 0 bytes long");
    let empty_piece = layout(5, &[(SERVICE_EXE_NAME, 10, &[(0, 10)]), cli, remove, load, overlay], 50);
    refused_as(&empty_piece, "said to be 0 bytes long, 10 compressed");
    let empty_packed = layout(5, &[(SERVICE_EXE_NAME, 10, &[(10, 0)]), cli, remove, load, overlay], 40);
    refused_as(&empty_packed, "10 bytes long, 0 compressed");

    // Six programs and five libraries at most.
    refused_as(&layout(0, &[], 0), "holds 0 files");
    refused_as(&layout(12, &[], 0), "holds 12 files");

    // A piece count far beyond what the payload holds ends at its end,
    // without reserving room for it first.
    let mut counted = MAGIC.to_vec();
    counted.extend_from_slice(&2u32.to_le_bytes());
    counted.push(SERVICE_EXE_NAME.len() as u8);
    counted.extend_from_slice(SERVICE_EXE_NAME.as_bytes());
    counted.extend_from_slice(&10u64.to_le_bytes());
    counted.extend_from_slice(&[0u8; 32]);
    counted.extend_from_slice(&u32::MAX.to_le_bytes());
    counted.extend_from_slice(&[1u8; 64]);
    assert!(matches!(Payload::parse(&counted), Err(PayloadError::Malformed(_))));
}

#[test]
fn a_round_trip_at_the_real_piece_size_keeps_every_byte() {
    // About 10 MiB: two whole pieces of 4 MiB and a shorter last one.
    let len = 2 * PIECE_SIZE + 1_234_567;
    let files = [
        (SERVICE_EXE_NAME, sample_bytes(21, len)),
        (CLI_EXE_NAME, sample_bytes(22, 300_000)),
        (REMOVE_EXE_NAME, sample_bytes(23, 200_000)),
        (LOAD_EXE_NAME, sample_bytes(24, 100_000)),
        (OVERLAY_EXE_NAME, sample_bytes(25, 150_000)),
    ];
    let codec = cabinet();
    let mut readers: Vec<(&'static str, std::io::Cursor<&[u8]>)> =
        files.iter().map(|(name, bytes)| (*name, std::io::Cursor::new(&bytes[..]))).collect();
    let mut dyn_readers: Vec<(&'static str, &mut dyn std::io::Read)> = readers
        .iter_mut()
        .map(|(name, reader)| (*name, reader as &mut dyn std::io::Read))
        .collect();
    let mut bytes = Vec::new();
    write_payload(&mut dyn_readers, &codec, PIECE_SIZE, &mut bytes).unwrap();
    let payload = Payload::parse(&bytes).unwrap();
    let service = payload.file(SERVICE_EXE_NAME).unwrap();
    let raw: Vec<u32> = service.pieces.iter().map(|piece| piece.raw_len).collect();
    assert_eq!(raw, vec![PIECE_SIZE as u32, PIECE_SIZE as u32, 1_234_567]);
    assert_eq!(payload.file(CLI_EXE_NAME).unwrap().pieces.len(), 1);
    for (name, contents) in &files {
        let mut out = Vec::with_capacity(contents.len());
        let mut buffer = Vec::new();
        payload
            .file(name)
            .unwrap()
            .read(&codec, &mut buffer, &mut |piece| {
                out.extend_from_slice(piece);
                Ok(())
            })
            .unwrap();
        assert!(out == *contents, "{name} differs after the round trip");
    }
}

#[test]
fn the_names_make_a_build_or_are_refused() {
    let base = [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME];
    assert!(judge_names(&base).is_ok());
    assert!(judge_names(&[SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME]).is_ok());
    // Names compare without regard to case.
    assert!(judge_names(&[
        "GPUTuner-Service.EXE",
        "GPUTUNER.exe",
        "GPUTuner-Remove.Exe",
        "GPUTUNER-LOAD.exe",
        "GpuTuner-Overlay.exe",
    ]).is_ok());
    // The remove program, the load and the overlay are required, as the
    // command line program is.
    let without_load =
        judge_names(&[SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME]).unwrap_err();
    assert!(without_load.contains(&format!("no {LOAD_EXE_NAME}")), "{without_load}");
    let without_overlay =
        judge_names(&[SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, WINDOW_EXE_NAME]).unwrap_err();
    assert!(without_overlay.contains(&format!("no {OVERLAY_EXE_NAME}")), "{without_overlay}");
    let without_remove = judge_names(&[SERVICE_EXE_NAME, CLI_EXE_NAME, WINDOW_EXE_NAME]).unwrap_err();
    assert!(without_remove.contains(&format!("no {REMOVE_EXE_NAME}")), "{without_remove}");
    let mut full = base.to_vec();
    full.push(WINDOW_EXE_NAME);
    full.extend(WINDOW_LIBRARY_NAMES);
    assert!(judge_names(&full).is_ok());
    // Libraries without a window.
    let mut no_window = base.to_vec();
    no_window.extend(WINDOW_LIBRARY_NAMES);
    assert!(judge_names(&no_window).unwrap_err().contains("not the window"));
    // A partial set of libraries.
    let partial: Vec<&str> = full.iter().copied().filter(|name| *name != WINDOW_LIBRARY_NAMES[2]).collect();
    assert!(judge_names(&partial).unwrap_err().contains(WINDOW_LIBRARY_NAMES[2]));
    // A name twice.
    let twice = [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, "gputuner-REMOVE.exe"];
    assert!(judge_names(&twice).unwrap_err().contains("twice"));
    // Not a program or a library.
    assert!(judge_names(&[SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, "readme.txt"]).is_err());
    let alone = judge_names(&[SERVICE_EXE_NAME]).unwrap_err();
    assert!(alone.contains(CLI_EXE_NAME) && alone.contains(REMOVE_EXE_NAME), "{alone}");
}
