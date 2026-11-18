//! Tests of `override image`: the file, the pieces, what the service's
//! answers come to, and direct mode over the engine's fake backend. The
//! image files are this test run's own, built in memory and written under
//! the temp directory; no real firmware image is used, and nothing reaches
//! a service or any hardware.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gt_core::{CpuInfo, MachineInfo, MapError, PowerSource, SystemInfo, FIRMWARE_IMAGE_MAX_BYTES};
use gt_engine::discovery::{DiscoveredGpu, Discovery, Guarded};
use gt_engine::testing::{fake_map, identity, Fake as FakeBackend, FakeCeiling, FakeSystem};
use gt_engine::{BaselineStore, Engine, JournalFinding, SamplerConfig};
use gt_ipc::methods::FIRMWARE_PIECE_MAX_BYTES;
use gt_platform::secure_dir::Trust;

use super::image::{hex, load};
use super::tests::{clean_state, example_state, reply};
use super::*;
use crate::failure_code;
use crate::source::{Direct, OnSample};
use crate::tune::tests::{example, NVIDIA};

/// A file of this test run's own under the temp directory, holding `bytes`
/// (or nothing at all for `None`). It is removed when the guard goes.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, bytes: Option<&[u8]>) -> Self {
        let path = std::env::temp_dir().join(format!("gt-cli-image-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        if let Some(bytes) = bytes {
            std::fs::write(&path, bytes).unwrap();
        }
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An "image" of `len` bytes that is no firmware at all: a counting pattern.
fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// A service with one GPU that takes pieces and answers the last one with
/// `last`, or refuses every piece with `refuse`.
struct Pieces {
    system: Value,
    last: Value,
    refuse: Option<(&'static str, &'static str)>,
    calls: Vec<(Method, Value)>,
}

impl Pieces {
    fn new(last: Value) -> Self {
        let mut system = example("get_system.response.json")["result"].clone();
        system["gpus"].as_array_mut().unwrap().truncate(1);
        Self { system, last, refuse: None, calls: Vec::new() }
    }

    fn pieces(&self) -> Vec<&Value> {
        self.calls.iter().filter(|(m, _)| *m == Method::PutFirmwareImage).map(|(_, p)| p).collect()
    }
}

impl Source for Pieces {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        self.calls.push((method, params.clone()));
        match method {
            Method::GetSystem => Ok(self.system.clone()),
            Method::PutFirmwareImage => {
                if let Some((code, message)) = self.refuse {
                    return Err(CliError::Service {
                        method: method.name().into(),
                        code: code.into(),
                        message: message.into(),
                    });
                }
                let total = params["total_bytes"].as_u64().unwrap();
                let held = params["offset"].as_u64().unwrap()
                    + params["data_hex"].as_str().unwrap().len() as u64 / 2;
                if held == total {
                    let mut answer = self.last.clone();
                    answer["received_bytes"] = json!(held);
                    answer["total_bytes"] = json!(total);
                    return Ok(answer);
                }
                Ok(json!({ "received_bytes": held, "total_bytes": total, "state": null }))
            }
            other => panic!("'{}' was not expected", other.name()),
        }
    }

    fn stream(&mut self, _: Duration, _: OnSample<'_>) -> Result<u64, CliError> {
        Ok(0)
    }
}

fn image_command(path: &Path) -> Override {
    Override { action: Action::Image(path.to_path_buf()), gpu: None }
}

#[test]
fn the_pieces_are_cut_at_the_limit_and_carry_the_same_total_and_hash() {
    let bytes = pattern(FIRMWARE_PIECE_MAX_BYTES * 2 + 5);
    let file = TempFile::new("pieces.rom", Some(&bytes));
    let mut service = Pieces::new(reply(&example_state()));
    let text = run(&mut service, &image_command(&file.0), false).unwrap();
    let pieces = service.pieces();
    assert_eq!(pieces.len(), 3);
    let sha = gt_platform::hash::sha256_hex(&bytes).unwrap();
    let mut joined = String::new();
    for (index, piece) in pieces.iter().enumerate() {
        assert_eq!(piece["gpu"], NVIDIA);
        assert_eq!(piece["total_bytes"], bytes.len());
        assert_eq!(piece["sha256"], sha.as_str());
        assert_eq!(piece["offset"], index * FIRMWARE_PIECE_MAX_BYTES);
        let data = piece["data_hex"].as_str().unwrap();
        let expected = if index < 2 { FIRMWARE_PIECE_MAX_BYTES } else { 5 };
        assert_eq!(data.len(), expected * 2);
        joined.push_str(data);
    }
    assert_eq!(joined, hex(&bytes));
    // The answer to the last piece is what is printed.
    assert!(
        text.starts_with(
            "The firmware image was taken and kept in the data folder.\n\
             It gives a map: the factory values are below.\n"
        ),
        "{text}"
    );
    assert!(text.contains("    romOverride00: sets the maximum of the total board power policy"));
    // One piece is enough for a small image, and --json is the state.
    let small = TempFile::new("small.rom", Some(&[0x55, 0xAA, 0x00]));
    let mut service = Pieces::new(reply(&clean_state()));
    let out: Value =
        serde_json::from_str(&run(&mut service, &image_command(&small.0), true).unwrap()).unwrap();
    assert_eq!(service.pieces().len(), 1);
    assert_eq!(service.pieces()[0]["data_hex"], "55aa00");
    assert_eq!(service.pieces()[0]["offset"], 0);
    assert_eq!(out, json!({ "gpus": [clean_state()] }));
}

#[test]
fn hex_is_lowercase_and_two_digits_a_byte() {
    assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    assert_eq!(hex(&[]), "");
}

#[test]
fn a_file_that_is_missing_empty_or_too_large_is_refused_before_anything_is_sent() {
    let missing = TempFile::new("missing.rom", None);
    let empty = TempFile::new("empty.rom", Some(&[]));
    let large = TempFile::new("large.rom", Some(&pattern(FIRMWARE_IMAGE_MAX_BYTES + 1)));
    let at_limit = TempFile::new("limit.rom", Some(&pattern(FIRMWARE_IMAGE_MAX_BYTES)));
    assert_eq!(load(&at_limit.0).unwrap().len(), FIRMWARE_IMAGE_MAX_BYTES);
    for (file, said) in [
        (&missing, "could not be read: "),
        (&empty, "is empty, so it holds no firmware image"),
        (&large, "is longer than a firmware image file may be: at most 2097152 bytes (2 MiB)"),
    ] {
        let mut service = Pieces::new(reply(&example_state()));
        let error = run(&mut service, &image_command(&file.0), false).unwrap_err();
        assert!(matches!(error, CliError::Image(_)), "{error:?}");
        let text = error.to_string();
        assert!(text.contains(said) && text.contains(&*file.0.to_string_lossy()), "{text}");
        assert!(service.pieces().is_empty(), "{said}");
        assert_eq!(failure_code(&error), 1);
    }
}

#[test]
fn what_the_service_refuses_is_said() {
    let file = TempFile::new("refused.rom", Some(&[1, 2, 3]));
    let refused = |code: &'static str, message: &'static str| {
        let mut service = Pieces::new(reply(&example_state()));
        service.refuse = Some((code, message));
        run(&mut service, &image_command(&file.0), false).unwrap_err()
    };
    // Not an elevated administrator, as the service sees it: exit code 3.
    let error = refused("access_denied", "this needs an elevated administrator");
    assert!(matches!(error, CliError::OverrideNeedsElevation { said: Some(_), .. }), "{error:?}");
    assert_eq!(failure_code(&error), 3);
    let text = error.to_string();
    assert!(text.contains("Run it from an administrator terminal"), "{text}");
    assert!(text.ends_with("(the service said: this needs an elevated administrator)"), "{text}");
    // The service's own sentence about the image.
    let sentence = "the firmware image is for another GPU: its device id is 0x2820";
    let error = refused("invalid_params", sentence);
    assert!(matches!(error, CliError::Refused(_)), "{error:?}");
    assert_eq!(error.to_string(), sentence);
    // An older service.
    let error = refused("unknown_method", "unknown method");
    assert!(matches!(error, CliError::ImageServiceTooOld { .. }), "{error:?}");
    let text = error.to_string();
    for part in [
        "an older version than this program",
        "'put_firmware_image'",
        "'gputuner service install' again from an administrator terminal",
        "'gputuner --direct override image <file>' shows what the image gives",
    ] {
        assert!(text.contains(part), "{part:?} missing from: {text}");
    }
    // A last answer without a state is not taken for one.
    let mut service = Pieces::new(json!({ "state": null }));
    let error = run(&mut service, &image_command(&file.0), false).unwrap_err();
    assert!(matches!(error, CliError::Data(_)), "{error:?}");
}

#[test]
fn with_several_gpus_one_has_to_be_named() {
    let file = TempFile::new("which.rom", Some(&[1, 2, 3]));
    let mut service = Pieces::new(reply(&example_state()));
    service.system = example("get_system.response.json")["result"].clone();
    let error = run(&mut service, &image_command(&file.0), false).unwrap_err();
    assert!(matches!(error, CliError::WhichGpu(_)), "{error:?}");
    assert!(error.to_string().contains("'override image' has to be told which one"), "{error}");
    assert!(service.pieces().is_empty());
    let named = Override { gpu: Some(NVIDIA.into()), ..image_command(&file.0) };
    run(&mut service, &named, false).unwrap();
    assert_eq!(service.pieces().len(), 1);
}

/// Direct mode over one GPU, `g0`, whose backend's override side is
/// `ceiling`, with `dir` as a data folder that does not exist.
fn direct(dir: &Path, ceiling: &FakeCeiling) -> Direct {
    let backend =
        FakeBackend { name: "fake", ceiling: Some(ceiling.clone()), ..FakeBackend::default() };
    let gpu = DiscoveredGpu {
        identity: identity("g0", 0x10de, "1.0"),
        backend: Guarded::new(Box::new(backend)),
        fallback_reason: None,
        identity_errors: Vec::new(),
    };
    let cpu = CpuInfo { vendor: None, name: None, physical_cores: None, logical_processors: None };
    let system = SystemInfo {
        machine: MachineInfo::default(),
        cpu,
        power_source: PowerSource::Unknown,
        gpus: vec![gpu.identity.clone()],
    };
    let discovery = Discovery { system, gpus: vec![gpu], errors: Vec::new() };
    let trust = Trust::with_current_user().unwrap();
    let store = BaselineStore::Dir { dir: dir.to_path_buf(), trust: trust.clone() };
    let (journal, config) = (JournalFinding::default(), SamplerConfig::new(5_000));
    let engine =
        Engine::read_only_with(discovery, store, journal, config, Arc::new(FakeSystem::default()))
            .unwrap();
    Direct::over(engine, &trust)
}

#[test]
fn direct_mode_builds_the_map_and_stores_nothing() {
    let dir = std::env::temp_dir().join(format!("gt-cli-image-{}-data", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bytes = pattern(FIRMWARE_PIECE_MAX_BYTES + 10);
    let file = TempFile::new("direct.rom", Some(&bytes));
    let ceiling = FakeCeiling::new();
    ceiling.set_map(&bytes, Ok(fake_map()));
    let mut source = direct(&dir, &ceiling);

    let before = run(&mut source, &show_command(), false).unwrap();
    assert!(before.contains("  firmware image: none has been given; "), "{before}");

    let text = run(&mut source, &image_command(&file.0), false).unwrap();
    assert!(
        text.starts_with(
            "Nothing was stored and the service was not asked: the in-process engine built what \
             this firmware image gives, in memory, for this command only.\n\
             The firmware image was taken and is held in memory only.\n\
             It gives a map: the factory values are below.\n\nGPU g0 (g0)\n"
        ),
        "{text}"
    );
    assert!(text.contains(", held in memory only, not stored\n"), "{text}");
    let board = "    total board power: minimum 5.0 W, default 150.0 W, maximum 175.0 W\n";
    assert!(text.contains(board), "{text}");
    assert!(text.contains("    core rail: minimum 0.001 A, default 189.0 A, maximum 189.0 A\n"));
    // The backend got the bytes whole (to take the image, and to build the
    // state after it); nothing was written anywhere.
    let handed = ceiling.handed();
    assert!(!handed.is_empty() && handed.iter().all(|image| *image == bytes), "{}", handed.len());
    assert!(!dir.exists(), "direct mode created {}", dir.display());

    // An image that is not this GPU's is refused with the backend's sentence.
    ceiling.set_map_for_other_images(Err(MapError::NotThisGpu("it is another GPU's".into())));
    let other = TempFile::new("other.rom", Some(&[9, 9, 9]));
    let error = run(&mut source, &image_command(&other.0), false).unwrap_err();
    assert_eq!(error.to_string(), "the firmware image was not taken: it is another GPU's");
    assert!(!dir.exists());
}

fn show_command() -> Override {
    Override { action: Action::Show, gpu: None }
}
