//! Tests of the messages and notes of the sources.

use std::path::PathBuf;

use gt_platform::secure_dir::SecureDirError;

use super::*;

fn denied() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::PermissionDenied)
}

#[test]
fn unreadable_stored_state_is_worded_as_needing_rights_and_said_once() {
    let path = PathBuf::from(r"C:\ProgramData\GPUTuner2\baselines.json");
    let store = [StoreError::Io { path, source: SecureDirError::Open(denied()) }];
    let notes = stored_state_notes(&store, Some(true));
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("only with administrator rights"), "{notes:?}");
    assert!(notes[0].contains("built now, in memory"), "{notes:?}");
    assert!(!notes[0].contains("trusted"), "{notes:?}");
    // Settings alone being unreadable says the same.
    assert_eq!(stored_state_notes(&[], Some(true)), notes);
}

#[test]
fn an_untrusted_data_folder_is_reported_with_its_reason_and_never_as_repairable() {
    let path = PathBuf::from(r"C:\ProgramData\GPUTuner2");
    let source = SecureDirError::Owner { sid: "S-1-5-21-1-2-3-1001".to_owned() };
    let notes = stored_state_notes(&[StoreError::Untrusted { path, source }], Some(false));
    assert_eq!(notes.len(), 1, "{notes:?}");
    for part in ["is not trusted", "S-1-5-21-1-2-3-1001", "gputuner service install", "in memory"]
    {
        assert!(notes[0].contains(part), "{part:?} missing from {notes:?}");
    }
    assert!(!notes[0].to_lowercase().contains("repair"), "{notes:?}");
}

#[test]
fn nothing_is_said_when_everything_could_be_read_or_nothing_is_stored() {
    assert!(stored_state_notes(&[], None).is_empty());
    assert!(stored_state_notes(&[], Some(false)).is_empty());
}

#[test]
fn the_messages_about_a_missing_service_point_to_service_install() {
    for text in [
        CliError::ServiceNotRunning.to_string(),
        CliError::ServiceNotElevated.to_string(),
        CliError::NeedsService("adapter set".into()).to_string(),
        CliError::TuningNeedsService("tune set").to_string(),
        CliError::TuningServiceNotElevated.to_string(),
        CliError::ServiceTooOld { method: "get_controls".into() }.to_string(),
    ] {
        assert!(text.contains("gputuner service install"), "{text}");
        assert!(text.contains("administrator terminal"), "{text}");
        assert!(text.contains("--direct"), "{text}");
        assert!(!text.contains("  "), "{text}");
    }
}
