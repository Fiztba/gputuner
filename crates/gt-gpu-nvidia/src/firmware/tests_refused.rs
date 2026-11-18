//! Tests of the files the walk refuses: no image, a broken chain, no
//! information table, unreadable tokens, no table, and files that are cut
//! short or hostile. A refusal is an error, never a panic. Every file is
//! assembled in memory.

use gt_core::ceiling::{MapError, FIRMWARE_IMAGE_MAX_BYTES};

use super::fixture::{
    put_header, put_image, put_u16, Built, Parts, TablePlace, TokenSpec, BIOS_TOKEN, OTHER_TOKEN,
    PC_STRUCTURE_AT, PERFORMANCE_DATA_AT, PERFORMANCE_TOKEN,
};
use super::tests::{changed, walk_as, walked, with_tokens};
use super::*;
use crate::nvapi::power::fixture::put_u32;

/// Where the small file's information table header is.
const HEADER: usize = 0x1B0;
/// Where the builder puts the Power Policy Table pointer.
const POINTER: usize = PERFORMANCE_DATA_AT as usize + 0x2C;

/// Walks the small file with the length field of its image set to `blocks`.
fn with_length(blocks: u16) -> Result<Walk, WalkError> {
    changed(|built| put_u16(&mut built.bytes, PC_STRUCTURE_AT + 0x10, blocks))
}

#[test]
fn a_chain_of_images_that_does_not_end_as_it_says_is_refused() {
    assert_eq!(walk(&[], 1, "x").unwrap_err(), WalkError::NoImage);
    assert_eq!(walk(&[0x55], 1, "x").unwrap_err(), WalkError::NoImage);
    assert_eq!(walk(&[0x55, 0xAA], 1, "x").unwrap_err(), WalkError::NoImage);
    assert_eq!(walk(&vec![0u8; 0x3000], 1, "x").unwrap_err(), WalkError::NoImage);
    assert!(WalkError::NoImage.refuses_image());

    // Not marked as the last, and nothing follows.
    let refused = changed(|built| built.bytes[PC_STRUCTURE_AT + 0x15] = 0).unwrap_err();
    assert_eq!(refused, WalkError::NoFollowingImage { start: 0 });
    // A length of zero, and a length too short for the data structure.
    let refused = with_length(0).unwrap_err();
    assert_eq!(refused, WalkError::ImageCutShort { start: 0, len: 0, available: 0x2000 });
    let far = |built: &mut Built| {
        put_image(&mut built.bytes, 0, 0x1F0, (0x10DE, 0x1234), 0x200, 0, true);
    };
    let refused = changed(far).unwrap_err();
    assert_eq!(refused, WalkError::ImageCutShort { start: 0, len: 0x200, available: 0x2000 });
    // A length that runs past the end of the file.
    let refused = with_length(0x11).unwrap_err();
    assert_eq!(refused, WalkError::ImageCutShort { start: 0, len: 0x2200, available: 0x2000 });
    assert!(refused.refuses_image());
    // A pointer to a data structure that is not there.
    let refused = changed(|built| put_u16(&mut built.bytes, 0x18, 0xFFF0)).unwrap_err();
    assert_eq!(refused, WalkError::NoImage);

    // More images than are followed: seventeen of one block each.
    let mut chain = vec![0u8; 17 * 0x200];
    for place in 0..17 {
        put_image(&mut chain, place * 0x200, 0x20, (0x10DE, 1), 0x200, 3, place == 16);
    }
    assert_eq!(walk(&chain, 1, "x").unwrap_err(), WalkError::TooManyImages);
    let sixteen = images::find_images(&chain[..16 * 0x200]).unwrap_err();
    assert_eq!(sixteen, WalkError::NoFollowingImage { start: 15 * 0x200 });
    put_image(&mut chain, 15 * 0x200, 0x20, (0x10DE, 1), 0x200, 3, true);
    assert_eq!(images::find_images(&chain).unwrap().len(), 16);
}

#[test]
fn a_file_larger_than_an_image_may_be_is_refused_before_it_is_parsed() {
    let parts = Parts::small();
    let mut bytes = parts.build().bytes;
    bytes.resize(FIRMWARE_IMAGE_MAX_BYTES, 0);
    assert!(walk_as(&parts, &bytes).is_ok());
    bytes.push(0);
    let refused = walk_as(&parts, &bytes).unwrap_err();
    assert_eq!(refused, WalkError::TooLarge { bytes: FIRMWARE_IMAGE_MAX_BYTES + 1 });
    assert!(refused.refuses_image());
    assert!(refused.to_string().contains("2097152"), "{refused}");
}

#[test]
fn the_information_table_is_the_one_place_with_the_signature_and_a_good_checksum() {
    let none_passes = |signatures: usize| WalkError::NoInformationTable { signatures };
    // No signature at all.
    let no_signature = changed(|built| built.bytes[HEADER..HEADER + 6].fill(0)).unwrap_err();
    assert_eq!(no_signature, none_passes(0));
    assert!(no_signature.refuses_image());
    // The signature with a checksum that does not hold.
    let bad_sum = changed(|built| built.bytes[HEADER + 11] ^= 1).unwrap_err();
    assert_eq!(bad_sum, none_passes(1));
    // A header that says it has no bytes, or fewer than a header has, would
    // pass any checksum: it is not a header.
    for size in [0u8, 1, 11] {
        let short = changed(|built| built.bytes[HEADER + 8] = size).unwrap_err();
        assert_eq!(short, none_passes(1), "{size}");
    }
    // A header that says it runs past the end of the image.
    let parts = Parts { header_at: 0x2000 - 14, tokens: Vec::new(), ..Parts::small() };
    let mut built = parts.build();
    built.bytes[0x2000 - 14 + 8] = 200;
    assert_eq!(walk_as(&parts, &built.bytes).unwrap_err(), none_passes(1));

    // Two headers that both pass.
    let two = changed(|built| put_header(&mut built.bytes, 0x800, 3)).unwrap_err();
    assert_eq!(two, WalkError::SeveralInformationTables { count: 2 });
    assert!(two.refuses_image());
    // A second signature whose checksum does not hold is not a header.
    let stray = |built: &mut Built| {
        put_header(&mut built.bytes, 0x800, 3);
        built.bytes[0x800 + 11] ^= 0x40;
    };
    assert!(changed(stray).is_ok());

    // A header outside the PC-compatible image is not looked for.
    let parts = Parts::with_uefi();
    let mut built = parts.build();
    built.bytes[HEADER..HEADER + 6].fill(0);
    put_header(&mut built.bytes, 0x2000 + 0x800, 3);
    assert_eq!(walk_as(&parts, &built.bytes).unwrap_err(), none_passes(0));
}

#[test]
fn tokens_that_cannot_be_read_are_refused() {
    // Tokens shorter than a token is.
    let short = changed(|built| {
        built.bytes[HEADER + 9] = 5;
        built.bytes[HEADER + 11] = built.bytes[HEADER + 11].wrapping_add(1);
    });
    assert_eq!(short.unwrap_err(), WalkError::TokenSizeTooSmall { token_bytes: 5 });
    // Longer tokens are read by their first six bytes.
    let parts = Parts::small();
    let mut built = parts.build();
    let tokens: Vec<u8> = built.bytes[HEADER + 12..HEADER + 30].to_vec();
    built.bytes[HEADER + 9] = 8;
    built.bytes[HEADER + 11] = built.bytes[HEADER + 11].wrapping_sub(2);
    for (place, token) in tokens.chunks(6).enumerate() {
        let at = HEADER + 12 + place * 8;
        built.bytes[at..at + 6].copy_from_slice(token);
        built.bytes[at + 6..at + 8].fill(0x77);
    }
    assert_eq!(walk_as(&parts, &built.bytes).unwrap().firmware.table.token_bytes, 8);

    // A token count that runs past the end of the image.
    let header = 0x2000 - 30;
    let parts = Parts { header_at: header, ..Parts::small() };
    let mut built = parts.build();
    built.bytes[header + 10] = 4;
    built.bytes[header + 11] = built.bytes[header + 11].wrapping_sub(1);
    let refused = walk_as(&parts, &built.bytes).unwrap_err();
    assert_eq!(refused, WalkError::InformationTableCutShort { header_offset: header });
    assert!(refused.refuses_image());

    // A table with every token a count of one byte allows is read whole.
    let many: Vec<TokenSpec> =
        vec![OTHER_TOKEN; 253].into_iter().chain([BIOS_TOKEN, PERFORMANCE_TOKEN]).collect();
    let parts = Parts { header_at: 0x500, ..with_tokens(&many) };
    let found = walked(&parts).unwrap();
    assert_eq!(found.firmware.table.tokens.len(), bit::MAX_TOKENS);
}

#[test]
fn an_image_without_readable_bios_data_is_refused() {
    // The reason an image with this BIOS data token is refused with.
    let refused = |bios: Option<TokenSpec>| {
        let tokens: Vec<TokenSpec> = bios.into_iter().chain([PERFORMANCE_TOKEN]).collect();
        match walked(&with_tokens(&tokens)).unwrap_err() {
            error @ WalkError::NoBiosData(_) => {
                assert!(error.refuses_image());
                error.to_string()
            }
            other => panic!("{other:?}"),
        }
    };
    // No such token.
    let missing = refused(None);
    assert!(missing.contains("no token for the BIOS data"), "{missing}");
    // Another data version, no data, too little data, data outside the image.
    let other_version = refused(Some(TokenSpec { data_version: 1, ..BIOS_TOKEN }));
    assert!(other_version.contains("version 1"), "{other_version}");
    let nothing = refused(Some(TokenSpec { data_pointer: 0, ..BIOS_TOKEN }));
    assert!(nothing.contains("points at nothing"), "{nothing}");
    let small = refused(Some(TokenSpec { data_size: 4, ..BIOS_TOKEN }));
    assert!(small.contains("4 bytes long"), "{small}");
    let outside = refused(Some(TokenSpec { data_pointer: 0x1FFC, ..BIOS_TOKEN }));
    assert!(outside.contains("outside the PC-compatible image"), "{outside}");
    // Exactly five bytes that end with the image are enough.
    let last_five = TokenSpec { data_pointer: 0x1FFB, data_size: 5, ..BIOS_TOKEN };
    let mut built = with_tokens(&[last_five, PERFORMANCE_TOKEN]).build();
    put_u32(&mut built.bytes, 0x1FFB, 0xA1B2_C3D4);
    built.bytes[0x1FFF] = 0xE5;
    assert_eq!(Firmware::read(&built.bytes).unwrap().version, "A1.B2.C3.D4.E5");
    // The first token with the id is the one that counts.
    let nowhere = TokenSpec { data_pointer: 0, ..BIOS_TOKEN };
    let first = walked(&with_tokens(&[nowhere, BIOS_TOKEN, PERFORMANCE_TOKEN])).unwrap_err();
    assert!(matches!(&first, WalkError::NoBiosData(text) if text.contains("points at nothing")));
}

#[test]
fn an_image_that_names_no_power_policy_table_is_this_gpus_and_gives_no_map() {
    let no_table = |parts: &Parts| {
        let error = walked(parts).unwrap_err();
        assert!(!error.refuses_image(), "{error:?}");
        assert!(matches!(MapError::from(error.clone()), MapError::DoesNotReconcile(_)));
        error
    };
    let performance = |token: TokenSpec| with_tokens(&[OTHER_TOKEN, BIOS_TOKEN, token]);
    // No performance token.
    let missing = no_table(&with_tokens(&[OTHER_TOKEN, BIOS_TOKEN]));
    assert!(matches!(&missing, WalkError::NoPerformanceData(text) if text.contains("no token")));
    // Another data version, no data, too little data, data outside the image.
    for token in [
        TokenSpec { data_version: 1, ..PERFORMANCE_TOKEN },
        TokenSpec { data_pointer: 0, ..PERFORMANCE_TOKEN },
        TokenSpec { data_size: 0x2F, ..PERFORMANCE_TOKEN },
        TokenSpec { data_pointer: 0x1FD1, ..PERFORMANCE_TOKEN },
    ] {
        let error = no_table(&performance(token));
        assert!(matches!(error, WalkError::NoPerformanceData(_)), "{token:?}: {error:?}");
    }
    // Exactly 0x30 bytes are enough.
    assert!(walked(&performance(TokenSpec { data_size: 0x30, ..PERFORMANCE_TOKEN })).is_ok());
    // A pointer of zero.
    let error = changed(|built| put_u32(&mut built.bytes, POINTER, 0)).unwrap_err();
    assert_eq!(error, WalkError::NoPolicyTable);
    assert!(!error.refuses_image());
    // The version was read before the table was looked for.
    let parts = with_tokens(&[OTHER_TOKEN, BIOS_TOKEN]);
    let bytes = parts.build().bytes;
    assert_eq!(Firmware::read(&bytes).unwrap().version, "11.22.33.44.5A");
    // Another GPU's image is refused as such, table or no table.
    assert!(walk(&bytes, 0x9999, "11.22.33.44.5A").unwrap_err().refuses_image());
}

#[test]
fn a_table_that_does_not_lie_inside_the_file_is_refused() {
    // The table is the last thing in the file: one byte less cuts it.
    let parts = Parts::with_uefi();
    let built = parts.build();
    let whole = built.bytes.len();
    let refused = walk_as(&parts, &built.bytes[..whole - 1]).unwrap_err();
    assert_eq!(refused, WalkError::TableOutsideFile { offset: 0x3123, needed: 72 });
    assert!(!refused.refuses_image());
    // Not even its four header bytes are there.
    let refused = walk_as(&parts, &built.bytes[..0x3000 + 0x123 + 3]).unwrap_err();
    assert_eq!(refused, WalkError::TableOutsideFile { offset: 0x3123, needed: 4 });
    // A pointer far past the end of the file, and the largest there is.
    for pointer in [0x00F0_0000, u32::MAX] {
        let refused = changed(|built| put_u32(&mut built.bytes, POINTER, pointer)).unwrap_err();
        assert_eq!(refused, WalkError::TableOutsideFile { offset: u64::from(pointer), needed: 4 });
    }
    // More entries than the file has room for.
    let mut parts = Parts::small();
    parts.table.place = TablePlace::Inside(0x2000 - 72);
    let mut built = parts.build();
    built.bytes[0x2000 - 72 + 3] = 5;
    let refused = walk_as(&parts, &built.bytes).unwrap_err();
    assert_eq!(refused, WalkError::TableOutsideFile { offset: 0x2000 - 72, needed: 88 });
}

#[test]
fn a_table_whose_header_bytes_describe_nothing_comparable_is_refused() {
    let form = |head: [u8; 4]| {
        let mut parts = Parts::small();
        parts.table.head = head;
        parts.table.rows.clear();
        walked(&parts)
    };
    // The table with this head is refused for its form, and the image kept.
    let refused = |head: [u8; 4]| {
        let error = form(head).unwrap_err();
        assert!(!error.refuses_image());
        let [_, header_bytes, entry_bytes, entries] = head;
        assert_eq!(error, WalkError::TableForm { header_bytes, entry_bytes, entries }, "{head:?}");
    };
    // An entry size under 12.
    refused([0x10, 8, 11, 4]);
    refused([0x10, 8, 0, 4]);
    // A header size under 4, and no entry.
    refused([0x10, 3, 16, 4]);
    refused([0x10, 0, 16, 4]);
    refused([0x10, 8, 16, 0]);
    // The smallest table there is, and the largest: whatever the version.
    let smallest = form([0xFF, 4, 12, 1]).unwrap().table;
    let expected = PolicyTable { offset: 0x1000, header_bytes: 4, entry_bytes: 12, entries: 1 };
    assert_eq!((smallest, smallest.total_bytes()), (expected, 16));
    let mut parts = Parts::small();
    parts.table.place = TablePlace::Past(0);
    parts.table.head = [0x00, 255, 255, 255];
    parts.table.rows.clear();
    assert_eq!(walked(&parts).unwrap().table.total_bytes(), 255 + 255 * 255);
}

/// Cuts `bytes` at every length in `lengths` and requires each cut to be
/// refused, with the kind of refusal `kept` says: true for a cut that
/// leaves this GPU's image whole and only loses the table.
fn refused_at(
    parts: &Parts,
    bytes: &[u8],
    lengths: impl Iterator<Item = usize>,
    kept: impl Fn(usize) -> bool,
) {
    for len in lengths {
        let refused = walk_as(parts, &bytes[..len]);
        let Err(error) = refused else { panic!("a file cut at {len:#x} was walked") };
        assert_eq!(!error.refuses_image(), kept(len), "cut at {len:#x}: {error:?}");
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn a_file_cut_short_anywhere_is_refused_and_never_panics() {
    // One image with the table inside it: every cut loses part of the image.
    let parts = Parts::small();
    let bytes = parts.build().bytes;
    refused_at(&parts, &bytes, 0..bytes.len(), |_| false);

    // Bytes before the image, a UEFI image after it, and the table last:
    // a cut inside the images refuses the file, a cut after them only
    // loses the table.
    let parts = Parts { blocks_before: 1, ..Parts::with_uefi() };
    let bytes = parts.build().bytes;
    let images_end = 0x200 + 0x2000 + 0x1000;
    refused_at(&parts, &bytes, 0..bytes.len(), |len| len >= images_end);
    assert!(walk_as(&parts, &bytes).is_ok());
}

#[test]
fn a_laptop_sized_file_cut_at_every_stage_is_refused() {
    let parts = Parts::laptop();
    let bytes = parts.build().bytes;
    let (pc_end, images_end, whole) = (0xFE00, 0xFE00 + 0x1_5000, bytes.len());
    // Inside the first image: its start, its data structure, the header,
    // the tokens, the BIOS data and the pointer.
    let first = [0, 1, 2, 0x18, 0x1A, 0x40, 0x44, 0x56, 0x1B0, 0x1B6, 0x1BC, 0x1CE, 0x200, 0x300];
    let pointer = [0x305, 0x42C, 0x430, 0x7FFF, pc_end - 1];
    // Inside the UEFI image, and after both images up into the table.
    let uefi = [pc_end, pc_end + 1, pc_end + 2, pc_end + 0x1C, pc_end + 0x32, pc_end + 0x200];
    let table = [images_end - 1, images_end, images_end + 1, 0x8_2227, 0x9_7227, 0x9_7228, 0x9_725B];
    let stages = first.into_iter().chain(pointer).chain(uefi).chain(table).chain([whole - 1]);
    refused_at(&parts, &bytes, stages, |len| len >= images_end);
    assert!(walk_as(&parts, &bytes).is_ok());
}

/// A small generator of the same bytes on every run.
fn noise(seed: &mut u32) -> u8 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 24) as u8
}

#[test]
fn a_damaged_or_hostile_file_never_panics() {
    // Every byte of everything the walk reads, set to three other values.
    let parts = Parts { blocks_before: 1, ..Parts::with_uefi() };
    let built = parts.build();
    let table = built.at(0x3123)..built.bytes.len();
    let read = (0x200..0x200 + 0x4A0).chain(0x2200..0x2240).chain(table);
    let mut bytes = built.bytes.clone();
    for at in read {
        let original = bytes[at];
        for other in [0x00, 0xFF, original ^ 0x80] {
            bytes[at] = other;
            let _ = walk_as(&parts, &bytes);
        }
        bytes[at] = original;
    }
    assert!(walk_as(&parts, &bytes).is_ok());
    // Noise, with and without the start of an image in front of it.
    let mut seed = 7;
    for len in [1usize, 2, 25, 511, 512, 513, 1024, 4096, 70_000] {
        let mut bytes: Vec<u8> = (0..len).map(|_| noise(&mut seed)).collect();
        assert!(walk(&bytes, 0x1234, "x").is_err());
        if len >= 1024 {
            put_image(&mut bytes, 0, 0x40, (0x10DE, 0x1234), len / 512 * 512, 0, true);
            assert!(walk(&bytes, 0x1234, "x").is_err());
            put_header(&mut bytes, 0x100, 255);
            let _ = walk(&bytes, 0x1234, "x");
        }
    }
    // The worst pointers a token can hold.
    for pointer in [0x0001u16, 0x1FFF, 0xFFFF] {
        let hostile = |token: TokenSpec| TokenSpec { data_pointer: pointer, data_size: 0xFFFF, ..token };
        let _ = walked(&with_tokens(&[hostile(BIOS_TOKEN), PERFORMANCE_TOKEN]));
        let _ = walked(&with_tokens(&[BIOS_TOKEN, hostile(PERFORMANCE_TOKEN)]));
        let _ = walked(&with_tokens(&[hostile(BIOS_TOKEN), hostile(PERFORMANCE_TOKEN)]));
    }
}
