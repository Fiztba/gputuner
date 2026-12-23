//! Build script of `gt-overlay`: gives `gputuner-overlay.exe` its manifest,
//! its version (the name Task Manager and the list of programs that start
//! at sign-in show) and the app's icon, with the modules `gt-setup`'s own
//! build script writes resources with, which say how and from which pages.

use std::path::{Path, PathBuf};

#[path = "../gt-setup/build/coff.rs"]
mod coff;
#[path = "../gt-setup/build/ico.rs"]
mod ico;
#[allow(dead_code)]
#[path = "../gt-setup/build/programs.rs"]
mod programs;
#[path = "../gt-setup/build/rsrc.rs"]
mod rsrc;
#[path = "../gt-setup/build/version.rs"]
mod version;

const OVERLAY: programs::Program = programs::Program {
    bin: "gputuner-overlay",
    manifest: "manifests/overlay.manifest",
    description: "GPUTuner Overlay",
    original_filename: "gputuner-overlay.exe",
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../gt-setup/build");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let cargo_version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let icon = read(&here.join("..").join("..").join(programs::ICON_FILE));
    let manifest = read(&here.join(OVERLAY.manifest));

    let object = programs::object(&OVERLAY, &manifest, &icon, &cargo_version)
        .unwrap_or_else(|e| panic!("the overlay's resources could not be written: {e}"));
    let object_path = out_dir.join("gputuner-overlay-resources.o");
    std::fs::write(&object_path, object).expect("write the resources");
    println!("cargo:rustc-link-arg-bins={}", object_path.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "gnu") {
        // In place of the manifest the compiler driver adds by itself.
        let no_default = out_dir.join("no-default-manifest");
        std::fs::create_dir_all(&no_default).expect("create the folder");
        std::fs::write(no_default.join("default-manifest.o"), coff::empty_object())
            .expect("write the empty object");
        println!("cargo:rustc-link-arg-bins=-B{}\\", no_default.display());
    }
}

/// The bytes of a file the build needs; its absence fails the build.
fn read(path: &Path) -> Vec<u8> {
    println!("cargo:rerun-if-changed={}", path.display());
    std::fs::read(path).unwrap_or_else(|e| panic!("{} could not be read: {e}", path.display()))
}
