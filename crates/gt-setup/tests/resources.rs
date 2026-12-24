//! Tests of the resource writer in `build/` without building anything: the
//! build script's own modules are included here as they are, each
//! program's object is made in memory from the real manifests and icon,
//! and read back with readers written apart from the writer
//! (`tests/support/read.rs`): the COFF header, section, relocations and
//! symbols (Microsoft Learn, "PE Format"), the resource directory tree, each
//! data entry's bytes, the version resource's strings, and the icon group
//! against the icon file's own directory.

// Each test file uses a part of the included modules.
#[allow(dead_code)]
#[path = "../build/coff.rs"]
mod coff;
#[allow(dead_code)]
#[path = "../build/ico.rs"]
mod ico;
#[allow(dead_code)]
#[path = "../build/programs.rs"]
mod programs;
#[allow(dead_code)]
#[path = "../build/rsrc.rs"]
mod rsrc;
#[allow(dead_code)]
#[path = "../build/version.rs"]
mod version;

#[allow(dead_code)]
#[path = "support/expect.rs"]
mod expect;
#[allow(dead_code)]
#[path = "support/read.rs"]
mod read;

use read::{u16_at, u32_at};

/// A COFF object read back.
struct Object {
    machine: u16,
    sections: u16,
    optional_size: u16,
    symbol_count: u32,
    section_name: [u8; 8],
    characteristics: u32,
    raw: Vec<u8>,
    /// (offset in the section, symbol index, type).
    relocations: Vec<(u32, u32, u16)>,
    /// The symbol table's records, 18 bytes each, as they are.
    symbols: Vec<[u8; 18]>,
    string_table_size: u32,
}

fn parse_object(bytes: &[u8]) -> Object {
    let machine = u16_at(bytes, 0);
    let sections = u16_at(bytes, 2);
    let symbols_at = u32_at(bytes, 8) as usize;
    let symbol_count = u32_at(bytes, 12);
    let optional_size = u16_at(bytes, 16);
    let header = 20 + usize::from(optional_size);
    let mut section_name = [0u8; 8];
    section_name.copy_from_slice(&bytes[header..header + 8]);
    let raw_size = u32_at(bytes, header + 16) as usize;
    let raw_at = u32_at(bytes, header + 20) as usize;
    let relocations_at = u32_at(bytes, header + 24) as usize;
    let relocation_count = usize::from(u16_at(bytes, header + 32));
    let characteristics = u32_at(bytes, header + 36);
    let raw = bytes[raw_at..raw_at + raw_size].to_vec();
    let relocations = (0..relocation_count)
        .map(|i| {
            let at = relocations_at + 10 * i;
            (u32_at(bytes, at), u32_at(bytes, at + 4), u16_at(bytes, at + 8))
        })
        .collect();
    let symbols = (0..symbol_count as usize)
        .map(|i| {
            let mut record = [0u8; 18];
            record.copy_from_slice(&bytes[symbols_at + 18 * i..symbols_at + 18 * (i + 1)]);
            record
        })
        .collect();
    let strings_at = symbols_at + 18 * symbol_count as usize;
    let string_table_size = u32_at(bytes, strings_at);
    assert_eq!(bytes.len(), strings_at + string_table_size as usize, "bytes after the string table");
    Object {
        machine,
        sections,
        optional_size,
        symbol_count,
        section_name,
        characteristics,
        raw,
        relocations,
        symbols,
        string_table_size,
    }
}

fn object_of(program: &programs::Program) -> Vec<u8> {
    let manifest = expect::crate_file(program.manifest);
    programs::object(program, &manifest, &expect::icon_file(), env!("CARGO_PKG_VERSION")).unwrap()
}

fn expected_of(bin: &str) -> &'static expect::Expected {
    [&expect::SETUP, &expect::REMOVE, &expect::PREVIEW].into_iter().find(|e| e.bin == bin).unwrap()
}

#[test]
fn the_build_scripts_names_equal_gt_platforms() {
    assert_eq!(programs::PRODUCT_NAME, gt_platform::PRODUCT_NAME);
    assert_eq!(programs::COMPANY_NAME, gt_platform::PUBLISHER);
}

#[test]
fn the_build_scripts_table_is_the_designs() {
    let bins: Vec<&str> = programs::PROGRAMS.iter().map(|p| p.bin).collect();
    assert_eq!(bins, ["gputuner-setup", "gputuner-remove", "gputuner-setup-preview"]);
    for program in &programs::PROGRAMS {
        let expected = expected_of(program.bin);
        assert_eq!(program.manifest, expected.manifest);
        assert_eq!(program.description, expected.description);
        assert_eq!(program.original_filename, expected.original_filename);
    }
}

#[test]
fn each_object_has_one_rsrc_section_its_symbol_and_a_relocation_per_data_entry() {
    for program in &programs::PROGRAMS {
        let bytes = object_of(program);
        let object = parse_object(&bytes);
        let what = program.bin;
        assert_eq!(object.machine, 0x8664, "{what}");
        assert_eq!(object.sections, 1, "{what}");
        assert_eq!(object.optional_size, 0, "{what}");
        assert_eq!(&object.section_name, b".rsrc\0\0\0", "{what}");
        // Initialized data, readable, 4-byte alignment; not code, not
        // writable, not discardable.
        assert_eq!(object.characteristics, 0x4030_0040, "{what}: {:#x}", object.characteristics);
        assert_eq!(object.raw.len() % 4, 0, "{what}");

        // The symbols: `.rsrc` and its auxiliary record.
        assert_eq!(object.symbol_count, 2, "{what}");
        let symbol = &object.symbols[0];
        assert_eq!(&symbol[0..8], b".rsrc\0\0\0", "{what}");
        assert_eq!(u32_at(symbol, 8), 0, "{what}: value");
        assert_eq!(u16_at(symbol, 12), 1, "{what}: section number");
        assert_eq!(u16_at(symbol, 14), 0, "{what}: type");
        assert_eq!(symbol[16], 3, "{what}: IMAGE_SYM_CLASS_STATIC");
        assert_eq!(symbol[17], 1, "{what}: one auxiliary record");
        let aux = &object.symbols[1];
        assert_eq!(u32_at(aux, 0) as usize, object.raw.len(), "{what}: aux length");
        assert_eq!(usize::from(u16_at(aux, 4)), object.relocations.len(), "{what}: aux relocations");
        assert_eq!(object.string_table_size, 4, "{what}: an empty string table");

        // The tree and the relocations.
        let tree = read::tree(&object.raw);
        let mut kinds: Vec<u32> = tree.leaves.iter().map(|l| l.kind).collect();
        kinds.dedup();
        assert_eq!(kinds, [3, 14, 16, 24], "{what}");
        assert_eq!(tree.leaves.len(), 3 + expect::ICON_SIZES.len(), "{what}: leaves");
        let mut relocated: Vec<u32> = object.relocations.iter().map(|r| r.0).collect();
        relocated.sort();
        let mut fields: Vec<u32> = tree.leaves.iter().map(|l| l.data_entry as u32).collect();
        fields.sort();
        assert_eq!(relocated, fields, "{what}: a relocation at every data entry's RVA field, and nowhere else");
        for &(_, symbol, kind) in &object.relocations {
            assert_eq!(symbol, 0, "{what}: relocated against the section's symbol");
            assert_eq!(kind, 0x0003, "{what}: IMAGE_REL_AMD64_ADDR32NB");
        }

        // The layout: tables, then data entries, then the data, on 8-byte
        // boundaries, not overlapping, within the section.
        let tables_end = tree.tables.iter().map(|&(at, n)| at + 16 + 8 * n).max().unwrap();
        let entries_start = tree.leaves.iter().map(|l| l.data_entry).min().unwrap();
        assert!(tables_end <= entries_start, "{what}");
        let mut spans: Vec<(usize, usize)> =
            tree.leaves.iter().map(|l| (l.data_field as usize, l.data_field as usize + l.size as usize)).collect();
        spans.sort();
        let entries_end = tree.leaves.iter().map(|l| l.data_entry + 16).max().unwrap();
        assert!(spans[0].0 >= entries_end, "{what}");
        for pair in spans.windows(2) {
            assert!(pair[0].1 <= pair[1].0, "{what}: data overlaps");
        }
        for &(start, end) in &spans {
            assert_eq!(start % 8, 0, "{what}: data at {start:#x}");
            assert!(end <= object.raw.len(), "{what}");
        }
        for leaf in &tree.leaves {
            assert_eq!(leaf.code_page, 0, "{what}");
            assert_eq!(u32_at(&object.raw, leaf.data_entry + 12), 0, "{what}: reserved");
        }

        // Each data entry's bytes, judged as the built program's are.
        let resources: Vec<expect::Resource> = tree
            .leaves
            .iter()
            .map(|l| {
                let start = l.data_field as usize;
                (l.kind, l.id, l.language, object.raw[start..start + l.size as usize].to_vec())
            })
            .collect();
        expect::judge(what, &resources, expected_of(program.bin));
    }
}

#[test]
fn the_same_inputs_give_the_same_object() {
    let program = &programs::PROGRAMS[0];
    assert_eq!(object_of(program), object_of(program));
}

#[test]
fn the_version_resource_reads_back_to_its_strings() {
    let program = &programs::PROGRAMS[1];
    let info = version::Version {
        numbers: version::numbers("2.30.400").unwrap(),
        strings: programs::version_strings(program, "2.30.400"),
    };
    let bytes = version::resource(&info).unwrap();
    let back = read::version(&bytes);
    assert_eq!(back.fixed[2], 2 << 16 | 30);
    assert_eq!(back.fixed[3], 400 << 16);
    assert_eq!(back.fixed[4], 2 << 16 | 30);
    assert_eq!(back.fixed[5], 400 << 16);
    assert_eq!(back.fixed[6], 0x3F);
    assert_eq!(back.fixed[7], 0);
    assert_eq!(&back.fixed[10..13], &[0, 0, 0]);
    assert_eq!(back.string_tables.len(), 1);
    assert_eq!(back.string_tables[0].0, "040904B0");
    let strings = &back.string_tables[0].1;
    let get = |key: &str| strings.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    assert_eq!(get("FileDescription"), Some("Remove GPUTuner"));
    assert_eq!(get("OriginalFilename"), Some("gputuner-remove.exe"));
    assert_eq!(get("InternalName"), Some("gputuner-remove"));
    assert_eq!(get("FileVersion"), Some("2.30.400"));
    assert_eq!(get("ProductVersion"), Some("2.30.400"));
    assert_eq!(get("ProductName"), Some("GPUTuner"));
    assert_eq!(get("CompanyName"), Some("Fiztba"));
    assert_eq!(get("LegalCopyright"), Some(programs::COPYRIGHT));
    assert_eq!(strings.len(), 8);
    assert_eq!(back.translations, [0x04B0_0409]);
}

#[test]
fn cargo_versions_turn_into_four_numbers() {
    assert_eq!(version::numbers("0.1.0"), Ok([0, 1, 0, 0]));
    assert_eq!(version::numbers("1.2.3-beta.1"), Ok([1, 2, 3, 0]));
    assert_eq!(version::numbers("1.2.3+build"), Ok([1, 2, 3, 0]));
    assert_eq!(version::numbers("65535.0.1"), Ok([65535, 0, 1, 0]));
    assert!(version::numbers("1.2").is_err());
    assert!(version::numbers("1.2.3.4").is_err());
    assert!(version::numbers("65536.0.0").is_err());
    assert!(version::numbers("a.b.c").is_err());
}

#[test]
fn the_icon_group_lists_the_icon_files_own_directory() {
    let file = expect::icon_file();
    let images = ico::read(&file).unwrap();
    let directory = read::icon_file(&file);
    assert_eq!(images.len(), directory.len());
    let widths: Vec<u32> = directory.iter().map(|(entry, _)| read::icon_width(entry)).collect();
    assert_eq!(widths, expect::ICON_SIZES);
    for (image, (entry, data)) in images.iter().zip(&directory) {
        assert_eq!(&image.entry, entry);
        assert!(image.data == *data);
    }
    let group = read::icon_group(&ico::group(&images, 7).unwrap());
    for (i, ((entry, id), (file_entry, _))) in group.iter().zip(&directory).enumerate() {
        assert_eq!(entry, file_entry);
        assert_eq!(usize::from(*id), 7 + i);
    }
}

/// A one-image icon file whose image is `image`.
fn icon_with(image: &[u8]) -> Vec<u8> {
    let mut file = vec![0, 0, 1, 0, 1, 0];
    file.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
    file.extend_from_slice(&(image.len() as u32).to_le_bytes());
    file.extend_from_slice(&22u32.to_le_bytes());
    file.extend_from_slice(image);
    file
}

#[test]
fn a_malformed_icon_file_is_refused_with_a_reason() {
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
    assert_eq!(ico::read(&icon_with(&png)).unwrap().len(), 1);
    let mut dib = vec![0u8; 48];
    dib[0] = 40;
    assert_eq!(ico::read(&icon_with(&dib)).unwrap().len(), 1);

    let refused = |bytes: &[u8]| ico::read(bytes).unwrap_err();
    assert!(refused(&[]).contains("too few"));
    assert!(refused(&[0, 0, 2, 0, 1, 0]).contains("not an icon file"));
    assert!(refused(&[0, 0, 1, 0, 0, 0]).contains("no image"));
    assert!(refused(&[0, 0, 1, 0, 1, 0, 16, 16]).contains("too short"));
    let mut cut = icon_with(&png);
    cut.truncate(cut.len() - 1);
    assert!(refused(&cut).contains("outside"));
    assert!(refused(&icon_with(b"GIF89a-not-an-icon-image")).contains("neither PNG nor a bitmap"));
    let mut overlapping = icon_with(&png);
    overlapping[18..22].copy_from_slice(&0u32.to_le_bytes());
    assert!(refused(&overlapping).contains("overlaps"));

    // Through the program's function, the message names the file.
    let program = &programs::PROGRAMS[0];
    let error = programs::object(program, b"<x/>", &[0, 0, 2, 0], "0.1.0").unwrap_err();
    assert!(error.contains("assets/gputuner.ico"), "{error}");
}

#[test]
fn the_tree_is_sorted_and_duplicates_are_refused() {
    let resource = |kind, id, language| rsrc::Resource { kind, id, language, data: vec![kind as u8; 3] };
    let section = rsrc::section(&[
        resource(24, 1, 0x409),
        resource(3, 2, 0x409),
        resource(3, 1, 0x409),
        resource(3, 1, 0x407),
    ])
    .unwrap();
    // `read::tree` panics on ids out of order.
    let tree = read::tree(&section.bytes);
    let order: Vec<(u32, u32, u32)> = tree.leaves.iter().map(|l| (l.kind, l.id, l.language)).collect();
    assert_eq!(order, [(3, 1, 0x407), (3, 1, 0x409), (3, 2, 0x409), (24, 1, 0x409)]);
    for leaf in &tree.leaves {
        let start = leaf.data_field as usize;
        assert_eq!(&section.bytes[start..start + leaf.size as usize], &[leaf.kind as u8; 3]);
    }
    assert_eq!(section.relocations.len(), 4);

    assert!(rsrc::section(&[resource(3, 1, 0x409), resource(3, 1, 0x409)]).is_err());
    assert!(rsrc::section(&[resource(0x8000_0003, 1, 0)]).is_err());
}

#[test]
fn a_relocation_outside_the_section_is_refused() {
    assert!(coff::rsrc_object(&[0u8; 8], &[4]).is_ok());
    assert!(coff::rsrc_object(&[0u8; 8], &[5]).is_err());
}

#[test]
fn the_stand_in_for_mingws_default_manifest_is_a_bare_header() {
    let empty = coff::empty_object();
    assert_eq!(empty.len(), 20);
    assert_eq!(u16_at(&empty, 0), 0x8664);
    assert!(empty[2..].iter().all(|&b| b == 0));
}
