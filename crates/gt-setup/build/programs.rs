//! Which program carries which resources, and the one function that turns
//! a program's inputs into its object file. No file is read here: the
//! build script reads the files and hands their bytes in, so that the
//! tests can call the same function.

use crate::{coff, ico, rsrc, version};

/// The product name in the version resources. Equals
/// `gt_platform::PRODUCT_NAME`; a build script cannot depend on that crate
/// cheaply, so it is repeated here and `tests/resources.rs` fails when the
/// two differ.
pub const PRODUCT_NAME: &str = "GPUTuner";

/// The company name in the version resources. Equals
/// `gt_platform::PUBLISHER` (checked by the same test).
pub const COMPANY_NAME: &str = "Fiztba";

/// The copyright line in the version resources; the window carries the same.
pub const COPYRIGHT: &str = "Copyright (C) 2026 Fiztba. GNU GPL, version 3 or later.";

/// The language of every resource: U.S. English, as the version's
/// translation says.
pub const LANGUAGE: u32 = version::LANGUAGE as u32;

/// The id of a program's manifest (`CREATEPROCESS_MANIFEST_RESOURCE_ID`).
pub const MANIFEST_ID: u32 = 1;
/// The id of the icon group.
pub const ICON_GROUP_ID: u32 = 1;
/// The id of the version resource.
pub const VERSION_ID: u32 = 1;
/// The id of the first image's `RT_ICON`; the others follow.
pub const FIRST_ICON_ID: u16 = 1;

/// The icon file, from the repository's root.
pub const ICON_FILE: &str = "assets/gputuner.ico";

/// One program that carries resources of its own.
pub struct Program {
    /// The bin's name.
    pub bin: &'static str,
    /// Its manifest, from the crate's folder.
    pub manifest: &'static str,
    /// The version's FileDescription (Windows shows it in its prompt).
    pub description: &'static str,
    /// The version's OriginalFilename.
    pub original_filename: &'static str,
}

/// Every program with resources. `gputuner-pack` has none.
pub const PROGRAMS: [Program; 3] = [
    Program {
        bin: "gputuner-setup",
        manifest: "manifests/setup.manifest",
        description: "GPUTuner Setup",
        original_filename: "GPUTuner-Setup.exe",
    },
    Program {
        bin: "gputuner-remove",
        manifest: "manifests/remove.manifest",
        description: "Remove GPUTuner",
        original_filename: "gputuner-remove.exe",
    },
    Program {
        bin: "gputuner-setup-preview",
        manifest: "manifests/preview.manifest",
        description: "GPUTuner Setup preview",
        original_filename: "gputuner-setup-preview.exe",
    },
];

/// The version resource's strings for a program, in order.
pub fn version_strings(program: &Program, cargo_version: &str) -> Vec<(&'static str, String)> {
    vec![
        ("CompanyName", COMPANY_NAME.to_string()),
        ("FileDescription", program.description.to_string()),
        ("FileVersion", cargo_version.to_string()),
        ("InternalName", program.bin.to_string()),
        ("LegalCopyright", COPYRIGHT.to_string()),
        ("OriginalFilename", program.original_filename.to_string()),
        ("ProductName", PRODUCT_NAME.to_string()),
        ("ProductVersion", cargo_version.to_string()),
    ]
}

/// Every resource of a program: its manifest, its version, its icons.
pub fn resources(program: &Program, manifest: &[u8], icon_file: &[u8], cargo_version: &str) -> Result<Vec<rsrc::Resource>, String> {
    let images = ico::read(icon_file).map_err(|e| format!("{ICON_FILE}: {e}"))?;
    let info = version::Version { numbers: version::numbers(cargo_version)?, strings: version_strings(program, cargo_version) };
    let mut out = vec![
        rsrc::Resource { kind: rsrc::RT_MANIFEST, id: MANIFEST_ID, language: LANGUAGE, data: manifest.to_vec() },
        rsrc::Resource { kind: rsrc::RT_VERSION, id: VERSION_ID, language: LANGUAGE, data: version::resource(&info)? },
        rsrc::Resource { kind: rsrc::RT_GROUP_ICON, id: ICON_GROUP_ID, language: LANGUAGE, data: ico::group(&images, FIRST_ICON_ID)? },
    ];
    for (i, image) in images.into_iter().enumerate() {
        out.push(rsrc::Resource { kind: rsrc::RT_ICON, id: u32::from(FIRST_ICON_ID) + i as u32, language: LANGUAGE, data: image.data });
    }
    Ok(out)
}

/// A program's object file: one `.rsrc` section with all its resources.
pub fn object(program: &Program, manifest: &[u8], icon_file: &[u8], cargo_version: &str) -> Result<Vec<u8>, String> {
    let section = rsrc::section(&resources(program, manifest, icon_file, cargo_version)?)?;
    coff::rsrc_object(&section.bytes, &section.relocations)
}
