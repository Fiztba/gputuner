//! What each dialog program's resources must be, written out here as the
//! design gives them (not taken from the build script's table), and the
//! one function that judges a program's resources against them. Used by
//! `tests/image.rs` on the built programs and by `tests/resources.rs` on
//! objects made in memory.

use crate::read;

/// One program's expected resources.
pub struct Expected {
    pub bin: &'static str,
    pub manifest: &'static str,
    pub description: &'static str,
    pub original_filename: &'static str,
}

pub const SETUP: Expected = Expected {
    bin: "gputuner-setup",
    manifest: "manifests/setup.manifest",
    description: "GPUTuner Setup",
    original_filename: "GPUTuner-Setup.exe",
};

pub const REMOVE: Expected = Expected {
    bin: "gputuner-remove",
    manifest: "manifests/remove.manifest",
    description: "Remove GPUTuner",
    original_filename: "gputuner-remove.exe",
};

pub const PREVIEW: Expected = Expected {
    bin: "gputuner-setup-preview",
    manifest: "manifests/preview.manifest",
    description: "GPUTuner Setup preview",
    original_filename: "gputuner-setup-preview.exe",
};

/// The icon's sizes, in the file's order.
pub const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// A resource read back: (type, id, language, bytes).
pub type Resource = (u32, u32, u32, Vec<u8>);

pub fn crate_file(relative: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn icon_file() -> Vec<u8> {
    crate_file("../../assets/gputuner.ico")
}

/// The four numbers of the crate's version, "0.1.0" as [0, 1, 0, 0].
pub fn version_numbers() -> [u32; 4] {
    let version = env!("CARGO_PKG_VERSION");
    let core = version.split(['-', '+']).next().unwrap();
    let parts: Vec<u32> = core.split('.').map(|p| p.parse().unwrap()).collect();
    assert_eq!(parts.len(), 3, "{version}");
    [parts[0], parts[1], parts[2], 0]
}

/// The program's resources of one type.
pub fn of_type(resources: &[Resource], kind: u32) -> Vec<&Resource> {
    resources.iter().filter(|r| r.0 == kind).collect()
}

/// Judges every resource of a dialog program; `what` names it in messages.
pub fn judge(what: &str, resources: &[Resource], expected: &Expected) {
    let mut kinds: Vec<u32> = resources.iter().map(|r| r.0).collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(kinds, [read::RT_ICON, read::RT_GROUP_ICON, read::RT_VERSION, read::RT_MANIFEST], "{what}: resource types");
    for r in resources {
        assert_eq!(r.2, 0x0409, "{what}: type {} id {} language", r.0, r.1);
    }

    // The manifest: exactly one, id 1, the program's own file byte for byte.
    let manifests = of_type(resources, read::RT_MANIFEST);
    assert_eq!(manifests.len(), 1, "{what}: {} manifests", manifests.len());
    assert_eq!(manifests[0].1, 1, "{what}: the manifest's id");
    let own = crate_file(expected.manifest);
    assert!(manifests[0].3 == own, "{what}: the manifest is not {}", expected.manifest);

    // The version.
    let versions = of_type(resources, read::RT_VERSION);
    assert_eq!(versions.len(), 1, "{what}: version resources");
    assert_eq!(versions[0].1, 1, "{what}: the version's id");
    judge_version(what, &versions[0].3, expected);

    // The icons.
    let groups = of_type(resources, read::RT_GROUP_ICON);
    assert_eq!(groups.len(), 1, "{what}: icon groups");
    assert_eq!(groups[0].1, 1, "{what}: the icon group's id");
    let group = read::icon_group(&groups[0].3);
    let file = read::icon_file(&icon_file());
    assert_eq!(group.len(), file.len(), "{what}: the group's images");
    let widths: Vec<u32> = group.iter().map(|(entry, _)| read::icon_width(entry)).collect();
    assert_eq!(widths, ICON_SIZES, "{what}: the icon's sizes");
    let icons = of_type(resources, read::RT_ICON);
    assert_eq!(icons.len(), file.len(), "{what}: RT_ICON resources");
    for ((entry, id), (file_entry, image)) in group.iter().zip(&file) {
        assert_eq!(entry, file_entry, "{what}: the group entry of icon {id} differs from the file's");
        let icon: Vec<&&Resource> = icons.iter().filter(|r| r.1 == u32::from(*id)).collect();
        assert_eq!(icon.len(), 1, "{what}: RT_ICON {id}");
        assert!(icon[0].3 == *image, "{what}: RT_ICON {id} is not the file's image");
    }
}

/// Judges a version resource's fixed part, strings and translation.
pub fn judge_version(what: &str, bytes: &[u8], expected: &Expected) {
    let info = read::version(bytes);
    let [a, b, c, d] = version_numbers();
    let ms = a << 16 | b;
    let ls = c << 16 | d;
    assert_eq!(info.fixed[0], 0xFEEF_04BD, "{what}: signature");
    assert_eq!(info.fixed[1], 0x0001_0000, "{what}: structure version");
    assert_eq!(&info.fixed[2..6], &[ms, ls, ms, ls], "{what}: file and product version");
    assert_eq!(info.fixed[8], 0x0004_0004, "{what}: VOS_NT_WINDOWS32");
    assert_eq!(info.fixed[9], 1, "{what}: VFT_APP");
    assert_eq!(info.string_tables.len(), 1, "{what}: string tables");
    let (key, strings) = &info.string_tables[0];
    assert!(key.eq_ignore_ascii_case("040904b0"), "{what}: string table {key}");
    let version = env!("CARGO_PKG_VERSION");
    let mut found: Vec<(String, String)> = strings.clone();
    found.sort();
    let mut wanted: Vec<(String, String)> = [
        ("CompanyName", "Fiztba"),
        ("FileDescription", expected.description),
        ("FileVersion", version),
        ("InternalName", expected.bin),
        ("LegalCopyright", "Copyright (C) 2026 Fiztba. GNU GPL, version 3 or later."),
        ("OriginalFilename", expected.original_filename),
        ("ProductName", "GPUTuner"),
        ("ProductVersion", version),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    wanted.sort();
    assert_eq!(found, wanted, "{what}: the version's strings");
    assert_eq!(info.translations, [0x04B0_0409], "{what}: the translation");
}
