//! Reads the built programs' files: the import tables of the setup and of
//! the remove program may name only the libraries of the design's list
//! ("What it cannot close", under "The setup program" in
//! docs/ARCHITECTURE.md; the remove program "holds the setup's rules for
//! itself"), their delay-import tables must be empty, and each dialog
//! program (`gputuner-setup`, `gputuner-remove`, `gputuner-setup-preview`)
//! carries exactly one manifest, its own, the version resource and the icon
//! group the build script writes (`tests/support/expect.rs` says what they
//! must be). `gputuner-pack` carries none of these.
//!
//! The PE format, as Microsoft Learn's "PE Format" documents it:
//! <https://learn.microsoft.com/en-us/windows/win32/debug/pe-format>
//! - the MS-DOS stub's offset 0x3C holds the offset of the "PE\0\0"
//!   signature, which the COFF file header (20 bytes) follows; then the
//!   optional header, magic 0x20B for PE32+, whose data directories start
//!   at its offset 112 ("Optional Header Data Directories"): index 1 the
//!   import table, 2 the resource table, 13 the delay import descriptor;
//! - the section table, 40 bytes per section, after the optional header,
//!   with each section's virtual address, size of raw data and pointer to
//!   raw data, which turn a relative virtual address into a file offset;
//! - "The .idata Section": import directory entries of 20 bytes, the name
//!   of the library at offset 12, ended by an entry of zeros;
//! - "Delay-Load Import Tables";
//! - "The .rsrc Section": directory tables of 16 bytes with the number of
//!   name entries at offset 12 and of id entries at 14, followed by entries
//!   of 8 bytes (name or id, then an offset whose high bit marks a
//!   subdirectory), offsets counted from the section's start; data entries
//!   hold the data's relative virtual address and size (the reader is
//!   `tests/support/read.rs`, shared with `tests/resources.rs`).
//!
//! Which build is judged. The setup that ships is built with
//! `cargo build --release` (the root's release profile has thin LTO).
//! Without LTO, a debug build links in every Windows library that the
//! objects it uses from Rust's standard library and from `gt-platform`
//! name, whether the setup calls those functions or not (`USERENV.dll` and
//! `WS2_32.dll` from the standard library, `bcrypt.dll`, `cfgmgr32.dll`,
//! `pdh.dll`, `powrprof.dll`, `setupapi.dll` from `gt-platform`, even for an
//! empty `main`). So when this test is itself a debug build, it builds the
//! setup and the remove program in release, in a target folder of its own
//! beside this build's, and judges those files; the debug build's tables
//! are printed for reading and not judged. Run with `--release`, it judges
//! `CARGO_BIN_EXE_gputuner-setup` and `CARGO_BIN_EXE_gputuner-remove`
//! themselves. The resources are judged on both builds.
//!
//! The setup that is shipped, built with its payload, is judged as well
//! when its path is given in `GT_SETUP_VERIFY_IMAGE`: the same import
//! rules, an empty delay-import table, exactly one manifest, the setup's,
//! and the setup's version and icons. `gputuner-pack` prints that command
//! after the build command.
//!
//! No program is started: every judgement reads the file.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

#[allow(dead_code)]
#[path = "support/expect.rs"]
mod expect;
#[allow(dead_code)]
#[path = "support/read.rs"]
mod read;

use expect::Expected;
use read::{u16_at, u32_at};

/// The libraries the setup's import table may name, in lower case; and
/// every API set (`api-ms-win-*`).
const ALLOWED: [&str; 10] = [
    "ntdll.dll",
    "kernel32.dll",
    "advapi32.dll",
    "user32.dll",
    "gdi32.dll",
    "shell32.dll",
    "ole32.dll",
    "combase.dll",
    "oleaut32.dll",
    "bcryptprimitives.dll",
];

/// A PE image read into memory.
struct Image {
    bytes: Vec<u8>,
    /// (virtual address, virtual size, raw size, raw pointer) per section.
    sections: Vec<(u32, u32, u32, u32)>,
    /// (RVA, size) per data directory.
    directories: Vec<(u32, u32)>,
}

impl Image {
    fn read(path: &Path) -> Self {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let pe = u32_at(&bytes, 0x3c) as usize;
        assert_eq!(&bytes[pe..pe + 4], b"PE\0\0", "not a PE image");
        let coff = pe + 4;
        let section_count = usize::from(u16_at(&bytes, coff + 2));
        let optional_size = usize::from(u16_at(&bytes, coff + 16));
        let optional = coff + 20;
        assert_eq!(u16_at(&bytes, optional), 0x20b, "not PE32+");
        let directory_count = u32_at(&bytes, optional + 108) as usize;
        let directories = (0..directory_count)
            .map(|i| {
                let at = optional + 112 + 8 * i;
                (u32_at(&bytes, at), u32_at(&bytes, at + 4))
            })
            .collect();
        let table = optional + optional_size;
        let sections = (0..section_count)
            .map(|i| {
                let at = table + 40 * i;
                (
                    u32_at(&bytes, at + 12),
                    u32_at(&bytes, at + 8),
                    u32_at(&bytes, at + 16),
                    u32_at(&bytes, at + 20),
                )
            })
            .collect();
        Self { bytes, sections, directories }
    }

    /// The file offset of a relative virtual address.
    fn offset(&self, rva: u32) -> usize {
        for &(address, virtual_size, raw_size, raw) in &self.sections {
            if rva >= address && rva < address + virtual_size.max(raw_size) {
                return (rva - address + raw) as usize;
            }
        }
        panic!("RVA {rva:#x} is in no section");
    }

    fn directory(&self, index: usize) -> (u32, u32) {
        self.directories.get(index).copied().unwrap_or((0, 0))
    }

    /// The NUL-terminated text at a relative virtual address.
    fn text(&self, rva: u32) -> String {
        let start = self.offset(rva);
        let end = self.bytes[start..].iter().position(|&b| b == 0).unwrap() + start;
        String::from_utf8_lossy(&self.bytes[start..end]).into_owned()
    }

    /// The names in the import table, in order.
    fn imports(&self) -> Vec<String> {
        let (rva, size) = self.directory(1);
        if rva == 0 || size == 0 {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut at = self.offset(rva);
        loop {
            let entry = &self.bytes[at..at + 20];
            if entry.iter().all(|&b| b == 0) {
                break;
            }
            names.push(self.text(u32_at(entry, 12)));
            at += 20;
        }
        names
    }

    /// The names in the delay-import table.
    fn delay_imports(&self) -> Vec<String> {
        let (rva, size) = self.directory(13);
        if rva == 0 || size == 0 {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut at = self.offset(rva);
        loop {
            let entry = &self.bytes[at..at + 32];
            if entry.iter().all(|&b| b == 0) {
                break;
            }
            names.push(self.text(u32_at(entry, 4)));
            at += 32;
        }
        names
    }

    /// Every resource: (type, id, language, bytes).
    fn resources(&self) -> Vec<expect::Resource> {
        let (rva, size) = self.directory(2);
        if rva == 0 || size == 0 {
            return Vec::new();
        }
        let base = self.offset(rva);
        let section = &self.bytes[base..base + size as usize];
        read::tree(section)
            .leaves
            .into_iter()
            .map(|leaf| {
                let start = self.offset(leaf.data_field);
                (leaf.kind, leaf.id, leaf.language, self.bytes[start..start + leaf.size as usize].to_vec())
            })
            .collect()
    }

    /// The (id, language, contents) of every RT_MANIFEST resource.
    fn manifests(&self) -> Vec<(u32, u32, String)> {
        self.resources()
            .into_iter()
            .filter(|r| r.0 == read::RT_MANIFEST)
            .map(|(_, id, language, data)| (id, language, String::from_utf8_lossy(&data).into_owned()))
            .collect()
    }
}

/// Whether a library may be named in the setup's import table.
fn allowed(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("api-ms-win-") || ALLOWED.contains(&name.as_str())
}

/// The setup and the remove program as built for this test run.
const SETUP_EXE: &str = env!("CARGO_BIN_EXE_gputuner-setup");
const REMOVE_EXE: &str = env!("CARGO_BIN_EXE_gputuner-remove");
const PREVIEW_EXE: &str = env!("CARGO_BIN_EXE_gputuner-setup-preview");
const PACK_EXE: &str = env!("CARGO_BIN_EXE_gputuner-pack");

/// The release builds of the setup and of the remove program that are
/// judged (see the module's documentation), built once for every test.
fn release_builds() -> &'static (PathBuf, PathBuf) {
    static BUILT: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    BUILT.get_or_init(|| {
        if !cfg!(debug_assertions) {
            return (PathBuf::from(SETUP_EXE), PathBuf::from(REMOVE_EXE));
        }
        let profile_dir = Path::new(SETUP_EXE).parent().unwrap();
        let target = profile_dir.parent().unwrap().join("setup-import-check");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--release", "-p", "gt-setup", "--bin", "gputuner-setup", "--bin", "gputuner-remove"])
            .arg("--target-dir")
            .arg(&target)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env_remove("GPUTUNER_SETUP_PAYLOAD")
            .status()
            .expect("cargo could not be started");
        assert!(status.success(), "the release build of the setup and the remove program failed");
        let release = target.join("release");
        (release.join("gputuner-setup.exe"), release.join("gputuner-remove.exe"))
    })
}

/// Judges the import table and the delay imports of the program at
/// `path`, printing what it found.
fn judge_imports(path: &Path) {
    let image = Image::read(path);
    let names = image.imports();
    println!("The import table of {}:", path.display());
    for name in &names {
        println!("  {name}");
    }
    let delayed = image.delay_imports();
    println!("Its delay-import table: {delayed:?}");
    assert!(!names.is_empty());
    let outside: Vec<&String> = names.iter().filter(|name| !allowed(name)).collect();
    assert!(outside.is_empty(), "outside the list: {outside:?}");
    assert!(delayed.is_empty(), "delay imports: {delayed:?}");
    for late in ["comctl32.dll", "cabinet.dll", "bcrypt.dll"] {
        assert!(!names.iter().any(|name| name.eq_ignore_ascii_case(late)), "{late}");
    }
}

/// Judges the import table of a release build, printing the table of this
/// test run's own build of the same program for reading when it differs.
fn judge_release_imports(own: &str, release: &Path) {
    let own = Path::new(own);
    if release != own {
        let names = Image::read(own).imports();
        println!("For reading only, the import table of this debug build {}:", own.display());
        for name in &names {
            println!("  {name}{}", if allowed(name) { "" } else { "   (outside the list)" });
        }
    }
    judge_imports(release);
}

#[test]
fn the_setups_import_table_names_only_the_allowed_libraries_and_it_delays_none() {
    judge_release_imports(SETUP_EXE, &release_builds().0);
}

/// The remove program holds the setup's rules for itself: the same list.
#[test]
fn the_remove_programs_import_table_names_only_the_allowed_libraries_and_it_delays_none() {
    judge_release_imports(REMOVE_EXE, &release_builds().1);
}

/// The file named in `GT_SETUP_VERIFY_IMAGE` (the setup that is to ship,
/// built with its payload) is judged as the release copy is: import table,
/// delay imports, manifest, version and icons. Without the variable it
/// does nothing.
#[test]
fn the_setup_named_in_the_environment_passes_every_check_on_its_file() {
    let Some(path) = std::env::var_os("GT_SETUP_VERIFY_IMAGE") else {
        println!("GT_SETUP_VERIFY_IMAGE is not set; no shipped file was judged.");
        return;
    };
    let path = PathBuf::from(path);
    judge_imports(&path);
    judge_dialog_program(&path, &expect::SETUP);
    judge_administrator_manifest(&Image::read(&path));
    println!("{} passes.", path.display());
}

/// A manifest that asks for administrator rights: exactly one, id 1,
/// naming common controls 6, per-monitor aware.
fn judge_administrator_manifest(image: &Image) {
    let manifests = image.manifests();
    assert_eq!(manifests.len(), 1, "{:?}", manifests.iter().map(|(id, lang, _)| (id, lang)).collect::<Vec<_>>());
    let (id, _, text) = &manifests[0];
    assert_eq!(*id, 1);
    assert!(text.contains(r#"level="requireAdministrator""#), "{text}");
    assert!(text.contains(r#"name="Microsoft.Windows.Common-Controls" version="6.0.0.0""#), "{text}");
    assert!(text.contains("PerMonitorV2"), "{text}");
}

/// Every resource of a dialog program's file: exactly one manifest, its
/// own; the version; the icon group and its images.
fn judge_dialog_program(path: &Path, expected: &Expected) {
    let resources = Image::read(path).resources();
    let what = path.display().to_string();
    println!("The resources of {what}:");
    for (kind, id, language, data) in &resources {
        println!("  type {kind:2}, id {id}, language {language:#06x}, {} bytes", data.len());
    }
    expect::judge(&what, &resources, expected);
}

#[test]
fn the_setup_carries_its_own_manifest_version_and_icon() {
    judge_dialog_program(Path::new(SETUP_EXE), &expect::SETUP);
    judge_dialog_program(&release_builds().0, &expect::SETUP);
}

#[test]
fn the_remove_program_carries_its_own_manifest_version_and_icon() {
    judge_dialog_program(Path::new(REMOVE_EXE), &expect::REMOVE);
    judge_dialog_program(&release_builds().1, &expect::REMOVE);
}

#[test]
fn the_preview_carries_its_own_manifest_version_and_icon() {
    judge_dialog_program(Path::new(PREVIEW_EXE), &expect::PREVIEW);
}

#[test]
fn the_setup_and_the_remove_program_ask_for_administrator_rights() {
    for path in [SETUP_EXE, REMOVE_EXE] {
        judge_administrator_manifest(&Image::read(Path::new(path)));
    }
}

#[test]
fn the_preview_carries_one_manifest_that_asks_for_no_rights() {
    let image = Image::read(Path::new(PREVIEW_EXE));
    let manifests = image.manifests();
    assert_eq!(manifests.len(), 1);
    let text = &manifests[0].2;
    assert!(text.contains(r#"level="asInvoker""#), "{text}");
    assert!(!text.contains("requireAdministrator"), "{text}");
    assert!(text.contains(r#"name="Microsoft.Windows.Common-Controls" version="6.0.0.0""#), "{text}");
}

/// The pack tool is a console program for the developer: no version, no
/// icon, and no manifest of ours (the toolchain's default one may be
/// there).
#[test]
fn the_pack_tool_carries_no_resources_of_ours() {
    let resources = Image::read(Path::new(PACK_EXE)).resources();
    for (kind, id, language, data) in &resources {
        println!("  type {kind:2}, id {id}, language {language:#06x}, {} bytes", data.len());
        assert!(
            ![read::RT_VERSION, read::RT_ICON, read::RT_GROUP_ICON].contains(kind),
            "the pack tool carries a resource of type {kind}"
        );
    }
    let ours: Vec<Vec<u8>> =
        [&expect::SETUP, &expect::REMOVE, &expect::PREVIEW].iter().map(|e| expect::crate_file(e.manifest)).collect();
    for (_, _, _, data) in expect::of_type(&resources, read::RT_MANIFEST).into_iter().cloned() {
        assert!(!ours.contains(&data), "the pack tool carries one of the dialog programs' manifests");
        let text = String::from_utf8_lossy(&data);
        assert!(!text.contains("GPUTuner."), "{text}");
        assert!(!text.contains("requireAdministrator"), "{text}");
    }
}

#[test]
fn neither_dialog_program_names_the_late_loaded_libraries() {
    for path in [PREVIEW_EXE, PACK_EXE] {
        let image = Image::read(Path::new(path));
        let names = image.imports();
        for late in ["comctl32.dll", "cabinet.dll"] {
            assert!(!names.iter().any(|name| name.eq_ignore_ascii_case(late)), "{path}: {late}");
        }
        assert!(image.delay_imports().is_empty(), "{path}");
    }
}
