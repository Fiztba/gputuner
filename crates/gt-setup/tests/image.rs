//! Reads the built programs' files: the setup's import table may name only
//! the libraries of the design's list ("What it cannot close", under "The
//! setup program" in docs/ARCHITECTURE.md), its delay-import table must be
//! empty, and each dialog program carries exactly one manifest, its own.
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
//!   hold the data's relative virtual address and size. Type 24 is
//!   RT_MANIFEST.
//!
//! Which build is judged. The setup that ships is built with
//! `cargo build --release` (the root's release profile has thin LTO).
//! Without LTO, a debug build links in every Windows library that the
//! objects it uses from Rust's standard library and from `gt-platform`
//! name, whether the setup calls those functions or not (`USERENV.dll` and
//! `WS2_32.dll` from the standard library, `bcrypt.dll`, `cfgmgr32.dll`,
//! `pdh.dll`, `powrprof.dll`, `setupapi.dll` from `gt-platform`, even for an
//! empty `main`). So when this test is itself a debug build, it builds the
//! setup in release, in a target folder of its own beside this build's,
//! and judges that file; the debug build's table is printed for reading
//! and not judged. Run with `--release`, it judges
//! `CARGO_BIN_EXE_gputuner-setup` itself.
//!
//! The setup that is shipped, built with its payload, is judged as well
//! when its path is given in `GT_SETUP_VERIFY_IMAGE`: the same import
//! rules, an empty delay-import table and exactly one manifest, the
//! setup's. `gputuner-pack` prints that command after the build command.

use std::path::{Path, PathBuf};
use std::process::Command;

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

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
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

    /// The (id, language, contents) of every RT_MANIFEST resource.
    fn manifests(&self) -> Vec<(u32, u32, String)> {
        let (rva, size) = self.directory(2);
        if rva == 0 || size == 0 {
            return Vec::new();
        }
        let base = self.offset(rva);
        let entries = |table: usize| -> Vec<(u32, u32)> {
            let at = base + table;
            let count = usize::from(u16_at(&self.bytes, at + 12)) + usize::from(u16_at(&self.bytes, at + 14));
            (0..count)
                .map(|i| (u32_at(&self.bytes, at + 16 + 8 * i), u32_at(&self.bytes, at + 20 + 8 * i)))
                .collect()
        };
        let mut found = Vec::new();
        for (kind, types) in entries(0) {
            if kind != 24 || types & 0x8000_0000 == 0 {
                continue;
            }
            for (id, names) in entries((types & 0x7fff_ffff) as usize) {
                assert!(names & 0x8000_0000 != 0, "a manifest without a language level");
                for (language, data) in entries((names & 0x7fff_ffff) as usize) {
                    let data = base + data as usize;
                    let (data_rva, data_size) = (u32_at(&self.bytes, data), u32_at(&self.bytes, data + 4));
                    let start = self.offset(data_rva);
                    let text = String::from_utf8_lossy(&self.bytes[start..start + data_size as usize]);
                    found.push((id, language, text.into_owned()));
                }
            }
        }
        found
    }
}

/// Whether a library may be named in the setup's import table.
fn allowed(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("api-ms-win-") || ALLOWED.contains(&name.as_str())
}

/// The setup program that is judged (see the module's documentation).
fn setup_to_judge() -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_gputuner-setup"));
    if !cfg!(debug_assertions) {
        return built;
    }
    let profile_dir = built.parent().unwrap();
    let target = profile_dir.parent().unwrap().join("setup-import-check");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "-p", "gt-setup", "--bin", "gputuner-setup", "--target-dir"])
        .arg(&target)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_remove("GPUTUNER_SETUP_PAYLOAD")
        .status()
        .expect("cargo could not be started");
    assert!(status.success(), "the release build of the setup failed");
    target.join("release").join("gputuner-setup.exe")
}

/// Judges the import table and the delay imports of the setup at `path`,
/// printing what it found.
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

#[test]
fn the_setups_import_table_names_only_the_allowed_libraries_and_it_delays_none() {
    let debug = PathBuf::from(env!("CARGO_BIN_EXE_gputuner-setup"));
    let judged = setup_to_judge();
    if judged != debug {
        let names = Image::read(&debug).imports();
        println!("For reading only, the import table of this debug build {}:", debug.display());
        for name in &names {
            println!("  {name}{}", if allowed(name) { "" } else { "   (outside the list)" });
        }
    }
    judge_imports(&judged);
}

/// The file named in `GT_SETUP_VERIFY_IMAGE` (the setup that is to ship,
/// built with its payload) is judged as the release copy is: import table,
/// delay imports and manifest. Without the variable it does nothing.
#[test]
fn the_setup_named_in_the_environment_passes_every_check_on_its_file() {
    let Some(path) = std::env::var_os("GT_SETUP_VERIFY_IMAGE") else {
        println!("GT_SETUP_VERIFY_IMAGE is not set; no shipped file was judged.");
        return;
    };
    let path = PathBuf::from(path);
    judge_imports(&path);
    judge_setup_manifest(&Image::read(&path));
    println!("{} passes.", path.display());
}

/// The setup's manifest: exactly one, id 1, asking for administrator
/// rights, naming common controls 6, per-monitor aware.
fn judge_setup_manifest(image: &Image) {
    let manifests = image.manifests();
    assert_eq!(manifests.len(), 1, "{:?}", manifests.iter().map(|(id, lang, _)| (id, lang)).collect::<Vec<_>>());
    let (id, _, text) = &manifests[0];
    assert_eq!(*id, 1);
    assert!(text.contains(r#"level="requireAdministrator""#), "{text}");
    assert!(text.contains(r#"name="Microsoft.Windows.Common-Controls" version="6.0.0.0""#), "{text}");
    assert!(text.contains("PerMonitorV2"), "{text}");
}

#[test]
fn the_setup_carries_one_manifest_that_asks_for_administrator_rights() {
    judge_setup_manifest(&Image::read(Path::new(env!("CARGO_BIN_EXE_gputuner-setup"))));
}

#[test]
fn the_preview_carries_one_manifest_that_asks_for_no_rights() {
    let image = Image::read(Path::new(env!("CARGO_BIN_EXE_gputuner-setup-preview")));
    let manifests = image.manifests();
    assert_eq!(manifests.len(), 1);
    let text = &manifests[0].2;
    assert!(text.contains(r#"level="asInvoker""#), "{text}");
    assert!(!text.contains("requireAdministrator"), "{text}");
    assert!(text.contains(r#"name="Microsoft.Windows.Common-Controls" version="6.0.0.0""#), "{text}");
}

#[test]
fn the_pack_tool_does_not_carry_a_dialog_programs_manifest() {
    let image = Image::read(Path::new(env!("CARGO_BIN_EXE_gputuner-pack")));
    for (_, _, text) in image.manifests() {
        assert!(!text.contains("GPUTuner.Setup"), "{text}");
        assert!(!text.contains("requireAdministrator"), "{text}");
    }
}

#[test]
fn neither_dialog_program_names_the_late_loaded_libraries() {
    for path in [env!("CARGO_BIN_EXE_gputuner-setup-preview"), env!("CARGO_BIN_EXE_gputuner-pack")] {
        let image = Image::read(Path::new(path));
        let names = image.imports();
        for late in ["comctl32.dll", "cabinet.dll"] {
            assert!(!names.iter().any(|name| name.eq_ignore_ascii_case(late)), "{path}: {late}");
        }
        assert!(image.delay_imports().is_empty(), "{path}");
    }
}
