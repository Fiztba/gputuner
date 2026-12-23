//! The pack tool: a folder holding a build becomes a payload; anything else
//! is refused.

use gt_platform::{
    CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WINDOW_EXE_NAME, WINDOW_LIBRARY_NAMES,
};

use super::{cabinet, sample_bytes, Temp};
use crate::pack::{build_files, pack, report};
use crate::payload::Payload;
use crate::sha256;

/// A folder holding the three programs, and the window with its libraries
/// when `window`.
fn build_folder(temp: &Temp, window: bool) -> std::path::PathBuf {
    let dir = temp.dir("build");
    std::fs::write(dir.join(SERVICE_EXE_NAME), sample_bytes(1, 3000)).unwrap();
    std::fs::write(dir.join(CLI_EXE_NAME), sample_bytes(2, 2000)).unwrap();
    std::fs::write(dir.join(REMOVE_EXE_NAME), sample_bytes(4, 1700)).unwrap();
    std::fs::write(dir.join(LOAD_EXE_NAME), sample_bytes(6, 1600)).unwrap();
    std::fs::write(dir.join(OVERLAY_EXE_NAME), sample_bytes(8, 1800)).unwrap();
    if window {
        std::fs::write(dir.join(WINDOW_EXE_NAME), sample_bytes(3, 4000)).unwrap();
        for (seed, name) in WINDOW_LIBRARY_NAMES.into_iter().enumerate() {
            std::fs::write(dir.join(name), sample_bytes(20 + seed as u8, 700)).unwrap();
        }
    }
    dir
}

#[test]
fn a_build_is_packed_and_the_payload_reads_back() {
    let temp = Temp::new("pack");
    let dir = build_folder(&temp, true);
    let out = temp.root.join("payload.bin");
    let codec = cabinet();
    let packed = pack(&dir, &out, &codec, 1500).unwrap();
    assert_eq!(packed.files.len(), 11);
    assert_eq!(packed.files[0].name, SERVICE_EXE_NAME);
    assert_eq!(packed.files[1].name, CLI_EXE_NAME);
    assert_eq!(packed.files[2].name, REMOVE_EXE_NAME);
    assert_eq!(packed.files[3].name, LOAD_EXE_NAME);
    assert_eq!(packed.files[4].name, OVERLAY_EXE_NAME);
    assert_eq!(packed.files[5].name, WINDOW_EXE_NAME);
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(packed.payload_len, bytes.len() as u64);
    let payload = Payload::parse(&bytes).unwrap();
    payload.verify(&codec).unwrap();
    for file in &packed.files {
        let contents = std::fs::read(dir.join(file.name)).unwrap();
        assert_eq!(file.length, contents.len() as u64);
        assert_eq!(file.sha256, sha256::hex(&sha256::digest(&contents)));
        assert_eq!(payload.file(file.name).unwrap().sha256_hex(), file.sha256);
    }
    let lines = report(&packed);
    assert!(lines[0].contains(SERVICE_EXE_NAME) && lines[0].contains(&packed.files[0].sha256));
    assert!(lines.iter().any(|line| line.contains("--features payload")
        && line.contains("GPUTUNER_SETUP_PAYLOAD")
        && line.contains(&out.display().to_string())));
}

#[test]
fn a_build_without_a_window_is_packed() {
    let temp = Temp::new("pack-nowindow");
    let dir = build_folder(&temp, false);
    let names: Vec<&str> = build_files(&dir).unwrap().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME]);
}

#[test]
fn a_name_that_is_not_a_program_or_a_library_is_refused() {
    let temp = Temp::new("pack-stranger");
    let dir = build_folder(&temp, false);
    std::fs::write(dir.join("gputuner.pdb"), b"symbols").unwrap();
    let refused = build_files(&dir).unwrap_err();
    assert!(refused.contains("gputuner.pdb"), "{refused}");
    // A sub-folder too.
    std::fs::remove_file(dir.join("gputuner.pdb")).unwrap();
    std::fs::create_dir(dir.join("deps")).unwrap();
    assert!(build_files(&dir).unwrap_err().contains("deps"));
}

#[test]
fn a_build_without_any_of_the_three_programs_is_refused() {
    // The remove program among them: gputuner-pack refuses a folder
    // without it, as one without the command line program.
    for missing in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME] {
        let temp = Temp::new("pack-missing");
        let dir = build_folder(&temp, true);
        std::fs::remove_file(dir.join(missing)).unwrap();
        let refused = build_files(&dir).unwrap_err();
        assert!(refused.contains(missing), "{refused}");
    }
}

#[test]
fn libraries_without_a_window_are_refused() {
    let temp = Temp::new("pack-nowin");
    let dir = build_folder(&temp, true);
    std::fs::remove_file(dir.join(WINDOW_EXE_NAME)).unwrap();
    assert!(build_files(&dir).unwrap_err().contains("not the window"));
}

#[test]
fn a_partial_set_of_libraries_is_refused() {
    let temp = Temp::new("pack-partial");
    let dir = build_folder(&temp, true);
    std::fs::remove_file(dir.join(WINDOW_LIBRARY_NAMES[4])).unwrap();
    let refused = build_files(&dir).unwrap_err();
    assert!(refused.contains("4 of the window's 5"), "{refused}");
}

#[test]
fn an_existing_payload_file_is_not_overwritten() {
    let temp = Temp::new("pack-exists");
    let dir = build_folder(&temp, false);
    let out = temp.root.join("payload.bin");
    std::fs::write(&out, b"older").unwrap();
    assert!(pack(&dir, &out, &cabinet(), 1500).is_err());
    assert_eq!(std::fs::read(&out).unwrap(), b"older");
}

#[test]
fn a_window_without_any_of_its_libraries_is_refused() {
    // What a publish that skipped them leaves (2026-12-22): it would have
    // made a setup whose window does not start.
    let temp = Temp::new("pack-bare-window");
    let dir = build_folder(&temp, true);
    WINDOW_LIBRARY_NAMES.iter().for_each(|name| std::fs::remove_file(dir.join(name)).unwrap());
    let refused = build_files(&dir).unwrap_err();
    assert!(refused.contains("the window without its libraries"), "{refused}");
}
