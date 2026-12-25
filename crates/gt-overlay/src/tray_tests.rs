use super::*;
use crate::settings::ProfileKeys;
use crate::switch::tests::{gpu, incident, profile};
use gt_core::{ProfileState, TelemetrySample};

fn seen() -> Seen {
    Seen {
        connected: true,
        gpus: vec![gpu("a", "Large", 1, Some("p-1")), gpu("b", "Small", 2, None)],
        profiles: vec![
            profile("p-1", "Quiet", 1, ProfileState::Kept),
            profile("p-2", "On trial", 1, ProfileState::OnTrial),
            profile("p-3", "Fast", 1, ProfileState::Kept),
        ],
    }
}

fn settings() -> TraySettings {
    TraySettings {
        enabled: true,
        shortcuts: vec![ProfileKeys { profile: "p-3".into(), keys: "Ctrl+Shift+3".into() }],
        not_tuned: Some("Ctrl+Shift+0".into()),
    }
}

/// The menu as one could read it aloud: ticks, words and shortcuts.
fn read(lines: &[Line]) -> Vec<String> {
    let line = |line: &Line| {
        let tick = if line.ticked { "* " } else { "" };
        let end = if line.does.is_none() && !line.is_rule() { " -" } else { "" };
        let words = format!("{tick}{} {}", line.text, line.keys);
        format!("{}{end}", words.trim_end())
    };
    lines.iter().map(line).collect()
}

#[test]
fn the_menu_lists_the_kept_profiles_and_ticks_what_is_applied() {
    let mut seen = seen();
    let lines = menu(&seen, &settings(), Some(true), true);
    assert_eq!(
        read(&lines),
        [
            "Open GPUTuner", "", "* Quiet", "Fast Ctrl+Shift+3", "Not tuned Ctrl+Shift+0", "",
            "* Overlay in games", "", "Exit",
        ]
    );
    assert!(lines[0].strong && lines.iter().filter(|line| line.strong).count() == 1);
    let fast = Wish::Profile("p-3".into(), Some(GpuId::new("a")));
    assert_eq!(lines[3].does, Some(Does::Switch(fast)));
    // By hand: no tick at all.
    seen.gpus[0].state.profile = None;
    let lines = menu(&seen, &settings(), Some(false), true);
    assert!(lines.iter().all(|line| !line.ticked));
    seen.gpus[0] = gpu("a", "Large", 1, None);
    assert_eq!(read(&menu(&seen, &settings(), None, true))[4], "* Not tuned Ctrl+Shift+0");
    // Two GPUs with profiles have their names over them.
    seen.profiles.push(profile("p-4", "Cool", 2, ProfileState::Kept));
    let lines = read(&menu(&seen, &TraySettings::default(), None, true));
    assert_eq!(
        lines,
        [
            "Open GPUTuner", "", "Large -", "Quiet", "Fast", "* Not tuned", "", "Small -", "Cool",
            "* Not tuned", "", "Exit",
        ]
    );
}

#[test]
fn without_profiles_rights_or_a_service_the_rest_of_the_menu_stays() {
    let none = Seen { profiles: vec![], gpus: vec![gpu("a", "Large", 1, None)], ..seen() };
    for (seen, may_tune) in [(none, true), (seen(), false)] {
        let lines = read(&menu(&seen, &settings(), Some(false), may_tune));
        assert_eq!(lines, ["Open GPUTuner", "", "Overlay in games", "", "Exit"]);
    }
    let lines = read(&menu(&Seen::default(), &settings(), None, true));
    assert_eq!(lines, ["Open GPUTuner", "", "Service not answering -", "", "Exit"]);
}

#[test]
fn the_tip_says_what_is_applied_and_the_readings_of_now() {
    let mut seen = seen();
    let sample = TelemetrySample {
        timestamp_ms: 9_000,
        core_temp_mc: Some(53_600),
        power_mw: Some(38_400),
        ..TelemetrySample::default()
    };
    seen.gpus[0].sample = Some(sample.clone());
    assert_eq!(tip(&seen, 10_000), "Quiet\n54 °C · 38 W");
    assert_eq!(tip(&seen, 30_000), "Quiet");
    seen.gpus[0].sample = Some(TelemetrySample { state: GpuState::PoweredDown, ..sample });
    assert_eq!(tip(&seen, 10_000), "Quiet\nAsleep");
    seen.gpus[0].state.profile = None;
    assert_eq!(tip(&seen, 10_000), "Set by hand\nAsleep");
    seen.profiles.push(profile("p-4", "Cool", 2, ProfileState::Kept));
    assert_eq!(tip(&seen, 10_000), "Large: Set by hand · Asleep\nSmall: Not tuned");
    assert_eq!(tip(&Seen { profiles: vec![], gpus: vec![], ..seen }, 0), "GPUTuner");
    assert_eq!(tip(&Seen::default(), 0), "GPUTuner\nService not answering");
}

#[test]
fn an_incident_is_told_once_and_by_the_name_of_what_was_applied() {
    let (mut seen, mut told, mut before) = (seen(), Vec::new(), Before::default());
    assert!(news(&seen, &mut told, &mut before).is_empty() && told.is_empty());
    seen.gpus[0] = gpu("a", "Large", 1, None);
    seen.gpus[0].state.last_incident = Some(incident(IncidentKind::Dropped, 100));
    let first = news(&seen, &mut told, &mut before);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].title, "Quiet is no longer applied");
    assert!(news(&seen, &mut told, &mut before).is_empty());
    // The same thing later is another incident; what was applied is not
    // known this time.
    seen.gpus[0].state.last_incident = Some(incident(IncidentKind::Dropped, 200));
    assert_eq!(news(&seen, &mut told, &mut before)[0].title, "The tune is no longer applied");
    // Whoever's apply failed was told by the one it asked.
    seen.gpus[0].state.last_incident = Some(incident(IncidentKind::ApplyFailed, 300));
    assert!(news(&seen, &mut told, &mut before).is_empty());
    assert_eq!((told.len(), told[0].at_unix_s), (1, 300));
    // Found again and again, with the time of each look.
    seen.gpus[0].state.last_incident = Some(incident(IncidentKind::JournalUnreadable, 400));
    assert_eq!(news(&seen, &mut told, &mut before).len(), 1);
    seen.gpus[0].state.last_incident = Some(incident(IncidentKind::JournalUnreadable, 410));
    assert!(news(&seen, &mut told, &mut before).is_empty());
}

#[test]
fn the_words_fit_where_windows_shows_them() {
    use IncidentKind::*;
    let name = "n".repeat(64);
    for kind in [
        Dropped, Lost, RevertedAtStart, UnresolvedAtStart, PutBackFailed, UnknownAtStart,
        JournalUnreadable, StartApplyRefused, SwitchRefused, SuspectAtStart, SetAside, TestFailed,
    ] {
        let notice = words(kind, Some("Everyday")).unwrap();
        assert!(notice.title.len() < 48 && notice.text.len() < 80, "{notice:?}");
        // A long name is cut by the icon, not here.
        assert!(!words(kind, Some(&name)).unwrap().title.is_empty());
    }
}
