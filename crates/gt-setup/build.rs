//! Build script of `gt-setup`: embeds each program's manifest into that
//! program alone.
//!
//! - `gputuner-setup` gets `manifests/setup.manifest` (administrator rights
//!   asked for, common controls 6, per-monitor DPI awareness).
//! - `gputuner-setup-preview` gets `manifests/preview.manifest` (the same
//!   without the request for rights).
//! - `gputuner-pack` gets none of its own.
//!
//! The crate `embed-manifest` turns a manifest file into an object file and
//! tells Cargo to link it into every program of the package. One package
//! with two manifests needs each object linked into one program only, so
//! the object is made by a second run of this same build script, as a
//! child process, with its own output folder: what that run prints for
//! Cargo is caught and dropped, and this run names each object for its
//! program alone (`cargo:rustc-link-arg-bin=`).
//!
//! The MinGW-w64 compiler driver adds a default manifest of its own
//! (`default-manifest.o`, from its `endfile` spec) to every program, with
//! the same id and language as ours: the linker then keeps both ("multiple
//! non-default manifests"). For the two programs that carry a manifest of
//! their own, a folder holding an empty object of that name is put first in
//! the driver's search (`-B`), so the driver finds that one instead. The
//! empty object is a COFF file header with no sections and no symbols
//! (Microsoft Learn, "PE Format", COFF File Header:
//! <https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#coff-file-header-object-and-image>).
//! The test `tests/image.rs` reads the built setup's resources and fails
//! unless it holds exactly one manifest, ours.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Set in the child run: the manifest file to embed.
const CHILD_VARIABLE: &str = "GT_SETUP_EMBED_ONE_MANIFEST";

/// Each program with a manifest of its own, and its file.
const PROGRAMS: [(&str, &str); 2] = [
    ("gputuner-setup", "manifests/setup.manifest"),
    ("gputuner-setup-preview", "manifests/preview.manifest"),
];

/// The file name the object made by `embed-manifest` has in its output
/// folder (read from its output on this toolchain).
const OBJECT_NAME: &str = "embed-manifest.o";

fn main() {
    if let Some(manifest) = std::env::var_os(CHILD_VARIABLE) {
        embed_manifest::embed_manifest_file(PathBuf::from(manifest))
            .expect("embed-manifest could not make the manifest's object");
        return;
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GPUTUNER_SETUP_PAYLOAD");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("dir"));
    let gnu = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "gnu");
    let no_default = out_dir.join("no-default-manifest");
    if gnu {
        std::fs::create_dir_all(&no_default).expect("create the folder");
        std::fs::write(no_default.join("default-manifest.o"), empty_coff_object())
            .expect("write the empty object");
    }
    for (program, manifest) in PROGRAMS {
        let manifest = manifest_dir.join(manifest);
        println!("cargo:rerun-if-changed={}", manifest.display());
        let folder = out_dir.join(program);
        std::fs::create_dir_all(&folder).expect("create the folder");
        let object = embed_in_child(&manifest, &folder);
        println!("cargo:rustc-link-arg-bin={program}={}", object.display());
        if gnu {
            // A trailing separator: the driver joins the prefix and the
            // file name as they are.
            println!("cargo:rustc-link-arg-bin={program}=-B{}\\", no_default.display());
        }
    }
}

/// Runs this build script again with `manifest` and its own output folder,
/// drops what that run prints for Cargo, and returns the object it made.
fn embed_in_child(manifest: &Path, folder: &Path) -> PathBuf {
    let me = std::env::current_exe().expect("the build script's own path");
    let done = Command::new(me)
        .env(CHILD_VARIABLE, manifest)
        .env("OUT_DIR", folder)
        .stdin(Stdio::null())
        .output()
        .expect("the build script's second run");
    assert!(
        done.status.success(),
        "embedding {} failed: {}",
        manifest.display(),
        String::from_utf8_lossy(&done.stderr)
    );
    let object = folder.join(OBJECT_NAME);
    if object.is_file() {
        return object;
    }
    // On a toolchain where the crate links through the linker's own
    // options instead of an object, pass on exactly what it asked for.
    panic!(
        "embed-manifest made no {OBJECT_NAME} in {}; it printed: {}",
        folder.display(),
        String::from_utf8_lossy(&done.stdout)
    );
}

/// A COFF object file with no sections and no symbols: the 20-byte file
/// header alone, for x64 (`IMAGE_FILE_MACHINE_AMD64`, 0x8664).
fn empty_coff_object() -> Vec<u8> {
    let mut header = vec![0u8; 20];
    header[0..2].copy_from_slice(&0x8664u16.to_le_bytes());
    header
}
