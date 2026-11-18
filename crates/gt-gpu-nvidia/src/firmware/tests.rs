//! Tests of the walk where it arrives: the images, the information table,
//! the firmware version, the pointer and the table. The files that are
//! refused are in `tests_refused`. Every file is assembled in memory: no
//! test needs a real firmware file or an NVIDIA GPU.

use gt_core::ceiling::MapError;

use super::fixture::{put_image, Built, Parts, TablePlace, TokenSpec, PC_STRUCTURE_AT};
use super::*;

/// Walks `bytes` for the GPU and firmware version `parts` describe.
pub(super) fn walk_as(parts: &Parts, bytes: &[u8]) -> Result<Walk, WalkError> {
    walk(bytes, parts.device_id, &parts.version_text())
}

/// Builds the file of `parts` and walks it for the GPU they describe.
pub(super) fn walked(parts: &Parts) -> Result<Walk, WalkError> {
    walk_as(parts, &parts.build().bytes)
}

/// The small file with its tokens replaced.
pub(super) fn with_tokens(tokens: &[TokenSpec]) -> Parts {
    Parts { tokens: tokens.to_vec(), ..Parts::small() }
}

/// The small file after `change` has been made to its bytes.
pub(super) fn changed(change: impl FnOnce(&mut Built)) -> Result<Walk, WalkError> {
    let parts = Parts::small();
    let mut built = parts.build();
    change(&mut built);
    walk_as(&parts, &built.bytes)
}

/// An image of NVIDIA's for device 0x1234.
fn image(start: usize, len: usize, code_type: u8, last: bool) -> RomImage {
    RomImage { start, len, vendor_id: 0x10DE, device_id: 0x1234, code_type, last }
}

#[test]
fn a_file_is_walked_from_its_first_byte_to_the_table() {
    let parts = Parts::small();
    let built = parts.build();
    let found = walk_as(&parts, &built.bytes).unwrap();
    let pc = image(0, 0x2000, 0, true);
    assert_eq!(found.firmware.images, [pc]);
    assert_eq!((found.firmware.pc, found.firmware.following), (pc, None));
    assert!(pc.is_pc_compatible() && !pc.is_uefi());
    let table = &found.firmware.table;
    assert_eq!((table.header_offset, table.header_bytes, table.token_bytes), (0x1B0, 12, 6));
    let ids: Vec<u8> = table.tokens.iter().map(|token| token.id).collect();
    assert_eq!(ids, [0x32, 0x42, 0x50]);
    let bios = Token { id: 0x42, data_version: 2, data_size: 0x20, data_pointer: 0x300 };
    assert_eq!(table.token(0x42), Some(&bios));
    assert_eq!(table.token(0x99), None);
    assert_eq!(found.firmware.version, "11.22.33.44.5A");
    let pointer = found.firmware.table_pointer(&built.bytes).unwrap();
    assert_eq!(pointer, TablePointer { stored: 0x1000, moved: 0x1000 });
    let expected = PolicyTable { offset: 0x1000, header_bytes: 8, entry_bytes: 16, entries: 4 };
    assert_eq!(found.table, expected);
    assert_eq!(found.table.total_bytes(), 72);
    assert_eq!(found.table.entry_offset(0), Some(0x1008));
    assert_eq!(found.table.entry_offset(3), Some(0x1038));
    assert_eq!(found.table.entry_offset(4), None);
    // The version text is five bytes as uppercase hexadecimal, the most
    // significant first.
    assert_eq!(bit::version_text(0x9503_4000, 0x12), "95.03.40.00.12");
    assert_eq!(bit::version_text(0x0000_000A, 0x00), "00.00.00.0A.00");
}

#[test]
fn bytes_before_the_first_image_are_passed_over_and_offsets_count_from_the_image() {
    let parts = Parts { blocks_before: 3, ..Parts::small() };
    let mut built = parts.build();
    assert_eq!(built.pc_start, 0x600);
    // Something that starts like an image and has no data structure is not
    // one, and neither is a signature that is not on a boundary.
    built.bytes[0x200..0x202].copy_from_slice(&[0x55, 0xAA]);
    built.bytes[0x433..0x435].copy_from_slice(&[0x55, 0xAA]);
    let found = walk_as(&parts, &built.bytes).unwrap();
    assert_eq!(found.firmware.pc.start, 0x600);
    assert_eq!(found.firmware.images.len(), 1);
    // The header's place and the table's count from the image's start.
    assert_eq!(found.firmware.table.header_offset, 0x1B0);
    assert_eq!(found.table.offset, 0x1000);
    let image = from_image_start(&built.bytes, &found.firmware.pc);
    assert_eq!(image.len(), built.bytes.len() - 0x600);
    assert_eq!(&image[0x1000..0x1004], &[0x10, 8, 16, 4]);
    // An image that is said to start past the end of the file has no bytes.
    let nowhere = RomImage { start: built.bytes.len() + 1, ..found.firmware.pc };
    assert!(from_image_start(&built.bytes, &nowhere).is_empty());
}

#[test]
fn a_pointer_past_the_first_image_is_moved_by_the_uefi_images_length() {
    let parts = Parts::with_uefi();
    let built = parts.build();
    assert_eq!((built.stored_pointer, built.table_offset), (0x2123, 0x3123));
    let found = walk_as(&parts, &built.bytes).unwrap();
    assert_eq!(found.firmware.images, [image(0, 0x2000, 0, false), image(0x2000, 0x1000, 3, true)]);
    let uefi = found.firmware.following.unwrap();
    assert!(uefi.is_uefi() && uefi.start == 0x2000);
    let pointer = found.firmware.table_pointer(&built.bytes).unwrap();
    assert_eq!(pointer, TablePointer { stored: 0x2123, moved: 0x3123 });
    assert_eq!(found.table.offset, 0x3123);

    // The same with bytes before the first image: still counted from it.
    let before = Parts { blocks_before: 2, ..Parts::with_uefi() };
    let found = walked(&before).unwrap();
    assert_eq!((found.firmware.pc.start, found.table.offset), (0x400, 0x3123));

    // A pointer inside the first image stays, UEFI image or not.
    let mut inside = Parts::with_uefi();
    inside.table.place = TablePlace::Inside(0x1000);
    assert_eq!(walked(&inside).unwrap().table.offset, 0x1000);
}

#[test]
fn the_pointer_is_moved_from_the_first_images_length_on_and_only_for_a_uefi_image() {
    // Exactly the image's length is the first byte past it: moved.
    let mut at_the_end = Parts::with_uefi();
    at_the_end.table.place = TablePlace::Past(0);
    assert_eq!(walked(&at_the_end).unwrap().table.offset, 0x3000);
    // The last table that still ends inside the first image: not moved.
    let mut just_inside = Parts::with_uefi();
    just_inside.table.place = TablePlace::Inside(0x2000 - 72);
    assert_eq!(walked(&just_inside).unwrap().table.offset, 0x2000 - 72);

    let pc = image(0, 0x2000, 0, false);
    let uefi = image(0x2000, 0x1000, 3, true);
    assert_eq!(moved_pointer(0x1FFF, &pc, Some(&uefi)), 0x1FFF);
    assert_eq!(moved_pointer(0x2000, &pc, Some(&uefi)), 0x3000);
    assert_eq!(moved_pointer(0x8_2227, &pc, Some(&uefi)), 0x8_3227);
    assert_eq!(moved_pointer(0x2000, &pc, None), 0x2000);
    let other = RomImage { code_type: 0xE0, ..uefi };
    assert_eq!(moved_pointer(0x2000, &pc, Some(&other)), 0x2000);
    // Nothing overflows, whatever the numbers.
    let huge = RomImage { len: usize::MAX, ..uefi };
    assert_eq!(moved_pointer(u32::MAX, &pc, Some(&huge)), u64::MAX);
}

#[test]
fn without_a_uefi_image_the_pointer_is_used_as_it_is() {
    let mut parts = Parts::small();
    parts.table.place = TablePlace::Past(0x123);
    let built = parts.build();
    assert_eq!((built.stored_pointer, built.table_offset), (0x2123, 0x2123));
    let found = walk_as(&parts, &built.bytes).unwrap();
    assert_eq!((found.firmware.following, found.table.offset), (None, 0x2123));

    // An image of another kind after the first one moves nothing: the
    // pointer then points into that image, where no table is.
    let parts = Parts::with_uefi();
    let mut built = parts.build();
    let code_type = built.at(0x2000 + 0x1C + 0x14);
    built.bytes[code_type] = 0xE0;
    let refused = walk_as(&parts, &built.bytes).unwrap_err();
    assert_eq!(refused, WalkError::TableForm { header_bytes: 0, entry_bytes: 0, entries: 0 });
}

#[test]
fn an_image_of_another_vendor_device_or_version_is_refused() {
    let other_vendor = Parts { vendor_id: 0x1002, ..Parts::small() };
    let refused = walked(&other_vendor).unwrap_err();
    assert_eq!(refused, WalkError::NotNvidia { vendor_id: 0x1002 });
    assert!(refused.refuses_image());

    let parts = Parts::small();
    let bytes = parts.build().bytes;
    let refused = walk(&bytes, 0x1235, &parts.version_text()).unwrap_err();
    assert_eq!(refused, WalkError::AnotherDevice { image: 0x1234, gpu: 0x1235 });
    assert!(refused.refuses_image());
    assert!(refused.to_string().contains("1234") && refused.to_string().contains("1235"));

    let refused = walk(&bytes, 0x1234, "11.22.33.44.5B").unwrap_err();
    let (image, gpu) = ("11.22.33.44.5A".to_owned(), "11.22.33.44.5B".to_owned());
    assert_eq!(refused, WalkError::AnotherVersion { image, gpu });
    assert!(refused.refuses_image());
    // The device id is judged before the version.
    assert!(matches!(walk(&bytes, 1, "x").unwrap_err(), WalkError::AnotherDevice { .. }));
    // The driver's text is compared without regard to case or to the
    // blanks around it.
    assert!(walk(&bytes, 0x1234, " 11.22.33.44.5a ").is_ok());
    assert!(walk(&bytes, 0x1234, "").is_err());

    // What a refusal becomes for the caller: the image is not kept.
    let refused = MapError::from(walk(&bytes, 0x1235, "x").unwrap_err());
    assert!(matches!(&refused, MapError::NotThisGpu(text) if text.contains("another GPU")));
}

#[test]
fn the_pc_compatible_image_is_the_first_of_nvidias_wherever_it_is_in_the_chain() {
    // A UEFI image first, then the PC-compatible one, then a third image.
    let parts = Parts { blocks_before: 8, ..Parts::small() };
    let mut built = parts.build();
    put_image(&mut built.bytes, 0, 0x30, (0x10DE, 0x1234), 0x1000, 3, false);
    let pc_last = built.at(PC_STRUCTURE_AT + 0x15);
    built.bytes[pc_last] = 0x00;
    let third = built.bytes.len();
    built.bytes.resize(third + 0x400, 0);
    put_image(&mut built.bytes, third, 0x20, (0x10DE, 0x1234), 0x400, 0xE0, true);
    let found = walk_as(&parts, &built.bytes).unwrap();
    let chain =
        [image(0, 0x1000, 3, false), image(0x1000, 0x2000, 0, false), image(0x3000, 0x400, 0xE0, true)];
    assert_eq!(found.firmware.images, chain);
    assert_eq!(found.firmware.pc.start, 0x1000);
    assert_eq!(found.firmware.following.map(|image| image.code_type), Some(0xE0));
    assert_eq!(found.table.offset, 0x1000);

    // No PC-compatible image at all.
    let code_type = built.at(PC_STRUCTURE_AT + 0x14);
    built.bytes[code_type] = 3;
    assert_eq!(walk_as(&parts, &built.bytes).unwrap_err(), WalkError::NoPcImage);

    // A PC-compatible image of another vendor before NVIDIA's is passed
    // over.
    let parts = Parts { blocks_before: 1, ..Parts::small() };
    let mut built = parts.build();
    put_image(&mut built.bytes, 0, 0x30, (0x8086, 0x1234), 0x200, 0, false);
    let found = walk_as(&parts, &built.bytes).unwrap();
    assert_eq!((found.firmware.images.len(), found.firmware.pc.start), (2, 0x200));
}

#[test]
fn a_geometry_like_the_development_laptops_is_walked_to_its_table() {
    let parts = Parts::laptop();
    let built = parts.build();
    let found = walk(&built.bytes, 0x1234, "95.03.40.00.12").unwrap();
    assert_eq!(found.firmware.images, [image(0, 0xFE00, 0, false), image(0xFE00, 0x1_5000, 3, true)]);
    assert_eq!(found.firmware.table.header_offset, 0x1B0);
    assert_eq!(found.firmware.version, "95.03.40.00.12");
    let pointer = found.firmware.table_pointer(&built.bytes).unwrap();
    assert_eq!(pointer, TablePointer { stored: 0x8_2227, moved: 0x9_7227 });
    let expected = PolicyTable { offset: 0x9_7227, header_bytes: 52, entry_bytes: 91, entries: 20 };
    assert_eq!(found.table, expected);
    assert_eq!(found.table.entry_offset(2), Some(0x9_7311));
    assert_eq!(found.table.entry_offset(19), Some(0x9_7227 + 52 + 19 * 91));
    assert_eq!(found.table.entry_offset(20), None);
}
