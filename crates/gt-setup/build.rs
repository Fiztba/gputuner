//! Build script of `gt-setup`: writes each dialog program's Windows
//! resources (its manifest, its version, its icon) as an object file and
//! links it into that program alone.
//!
//! | Program | Manifest | Version's FileDescription | Icon |
//! |---|---|---|---|
//! | `gputuner-setup` | `manifests/setup.manifest` | GPUTuner Setup | yes |
//! | `gputuner-remove` | `manifests/remove.manifest` | Remove GPUTuner | yes |
//! | `gputuner-setup-preview` | `manifests/preview.manifest` | GPUTuner Setup preview | yes |
//! | `gputuner-pack` | none | none | none |
//!
//! The GNU toolchain brings no resource compiler the build may rely on, so
//! the resources are written here, from Microsoft Learn's "PE Format" and
//! resource reference, by the modules in `build/` (each says what it
//! follows): `rsrc.rs` the resource directory tree, `version.rs` the
//! `VS_VERSIONINFO`, `ico.rs` the icon group, `coff.rs` the object file,
//! `programs.rs` which program gets what. Those modules read no file and
//! print nothing, so `tests/resources.rs` includes the same files and
//! tests them in memory. The icon is `assets/gputuner.ico` at the
//! repository's root; a missing or malformed one fails the build.
//!
//! Each object is named for one program (`cargo:rustc-link-arg-bin=`): the
//! GNU linker takes its `.rsrc` section as the program's resources.
//!
//! The MinGW-w64 compiler driver adds a default manifest of its own
//! (`default-manifest.o`, from its `endfile` spec) to every program, with
//! the same id and language as ours: the linker then keeps both ("multiple
//! non-default manifests"). For the programs that carry a manifest of
//! their own, a folder holding an empty object of that name is put first in
//! the driver's search (`-B`), so the driver finds that one instead. The
//! empty object is a COFF file header with no sections and no symbols
//! (Microsoft Learn, "PE Format", COFF File Header:
//! <https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#coff-file-header-object-and-image>).
//! The test `tests/image.rs` reads the built programs' resources and fails
//! unless each holds exactly one manifest, its own, and the version and
//! icons written here.

use std::path::{Path, PathBuf};

#[path = "build/coff.rs"]
mod coff;
#[path = "build/ico.rs"]
mod ico;
#[path = "build/programs.rs"]
mod programs;
#[path = "build/rsrc.rs"]
mod rsrc;
#[path = "build/version.rs"]
mod version;

/// The build script's own files, for `rerun-if-changed`.
const OWN_FILES: [&str; 6] =
    ["build.rs", "build/coff.rs", "build/ico.rs", "build/programs.rs", "build/rsrc.rs", "build/version.rs"];

fn main() {
    for file in OWN_FILES {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-env-changed=GPUTUNER_SETUP_PAYLOAD");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let cargo_version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let gnu = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "gnu");

    let icon_path = manifest_dir.join("..").join("..").join(programs::ICON_FILE);
    println!("cargo:rerun-if-changed={}", icon_path.display());
    let icon = read(&icon_path, "the programs' icon");

    let no_default = out_dir.join("no-default-manifest");
    if gnu {
        std::fs::create_dir_all(&no_default).expect("create the folder");
        std::fs::write(no_default.join("default-manifest.o"), coff::empty_object()).expect("write the empty object");
    }
    for program in &programs::PROGRAMS {
        let manifest_path = manifest_dir.join(program.manifest);
        println!("cargo:rerun-if-changed={}", manifest_path.display());
        let manifest = read(&manifest_path, "a program's manifest");
        let object = programs::object(program, &manifest, &icon, &cargo_version)
            .unwrap_or_else(|e| panic!("the resources of {} could not be written: {e}", program.bin));
        let object_path = out_dir.join(format!("{}-resources.o", program.bin));
        std::fs::write(&object_path, object).unwrap_or_else(|e| panic!("{}: {e}", object_path.display()));
        println!("cargo:rustc-link-arg-bin={}={}", program.bin, object_path.display());
        if gnu {
            // A trailing separator: the driver joins the prefix and the
            // file name as they are.
            println!("cargo:rustc-link-arg-bin={}=-B{}\\", program.bin, no_default.display());
        }
    }
}

/// The bytes of a file the build needs; its absence fails the build.
fn read(path: &Path, what: &str) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("{what}, {}, could not be read: {e}", path.display()))
}
