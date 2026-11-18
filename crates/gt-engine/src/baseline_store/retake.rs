//! When an untrusted baseline is taken again. Pure: the rule only, with
//! what it reads handed in.
//!
//! From "Baseline" in `docs/ARCHITECTURE.md`: an untrusted baseline is not
//! for ever, but a clean key alone does not end it, because the driver keeps
//! what it loaded: values that were deleted stay in effect until the driver
//! loads again. A new baseline is taken for the same key, and the untrusted
//! one is kept behind it, when a discovery reads everything, finds no
//! modification, and one of these holds:
//!
//! - an earlier run of Windows already had a discovery that found none, so
//!   the driver has loaded since with nothing in the key. The run is told by
//!   the boot session; when that cannot be read, this does not hold;
//! - the firmware image held for the GPU gives a map that reconciles with
//!   nothing in the key: the driver reports what the image holds.
//!
//! A discovery that finds a modification again forgets that the key was
//! seen clean. One that could not read everything proves nothing either
//! way: it takes no baseline and forgets nothing, so a start that raced the
//! GPU driver does not set the wait back.

use super::Built;

/// What shows that the machine is back at factory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Proof {
    /// An earlier run of Windows already found no modification.
    EarlierRun,
    /// The firmware image's map: nothing in the key, and the driver reports
    /// what the image holds.
    Map,
}

/// What a look at a key whose baseline is untrusted comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Something could not be read, or a check did not run: nothing is
    /// known that was not known before, and nothing changes.
    Unchanged,
    /// A modification is found. That the key was seen clean before, if it
    /// was, no longer counts.
    Modified,
    /// No modification, and the machine is shown to be back at factory: a
    /// new baseline is taken.
    Retake(Proof),
    /// No modification, for the first time: this run of Windows is
    /// remembered, and a later one decides.
    FirstSeenClean(u64),
    /// No modification, as earlier in this same run of Windows.
    Waiting,
    /// No modification, but this run of Windows cannot be told from
    /// another, so nothing can be remembered or concluded from the runs.
    RunUnknown,
}

/// Judges one look. `builds` are the baselines built just now for every GPU
/// that shares the key: all of them must have read everything and found
/// nothing. `seen_clean_in` is the run of Windows that first saw the key
/// clean, when one did; `boot_session` is this run, when it can be told.
/// `map_proves_factory` is asked only when everything else allows a new
/// baseline and the runs of Windows do not already prove it.
pub(crate) fn judge(
    builds: &[&Built],
    seen_clean_in: Option<u64>,
    boot_session: Option<u64>,
    map_proves_factory: impl FnOnce() -> bool,
) -> Verdict {
    if builds.iter().any(|built| built.modification_found) {
        return Verdict::Modified;
    }
    let clean = |built: &&Built| built.is_complete() && built.baseline.is_trusted();
    if builds.is_empty() || !builds.iter().all(clean) {
        return Verdict::Unchanged;
    }
    if let (Some(first), Some(now)) = (seen_clean_in, boot_session) {
        if first != now {
            return Verdict::Retake(Proof::EarlierRun);
        }
    }
    if map_proves_factory() {
        return Verdict::Retake(Proof::Map);
    }
    match (seen_clean_in, boot_session) {
        (_, None) => Verdict::RunUnknown,
        (None, Some(now)) => Verdict::FirstSeenClean(now),
        (Some(_), Some(_)) => Verdict::Waiting,
    }
}

/// What the log says about a baseline that was taken again, and why.
pub(crate) fn retaken(proof: Proof) -> String {
    let because = match proof {
        Proof::EarlierRun => {
            "an earlier run of Windows had found none either, so the driver has loaded since \
             with nothing in the GPU's driver key"
        }
        Proof::Map => {
            "the firmware image held for this GPU shows that the driver reports factory values"
        }
    };
    format!(
        "taken again: no modification is found, and {because}; the untrusted baseline recorded \
         before is kept behind it"
    )
}

/// What the log says while a key that was seen clean waits for the next run
/// of Windows.
pub(crate) const WAITING: &str = "no modification is found any more, first in this run of \
    Windows; a new baseline is taken when a later run of Windows finds none either, or as soon \
    as a firmware image shows that the driver reports factory values";

/// What the log says when the key is clean and the runs of Windows cannot
/// be told apart.
pub(crate) const RUN_UNKNOWN: &str = "no modification is found any more, but this run of \
    Windows cannot be told from the last one; a new baseline is taken only when a firmware \
    image shows that the driver reports factory values";

/// What the log says when a key that was seen clean is found modified.
pub(crate) const MODIFIED_AGAIN: &str = "a modification is found again, so that none was found \
    earlier no longer counts towards a new baseline";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline_store::build_baseline;
    use crate::testing::{identity, Fake};
    use gt_core::baseline::ModificationKind;
    use gt_core::{ExternalModification, GpuError};

    const MONDAY: u64 = 134_072_352_000_000_123;
    const TUESDAY: u64 = 134_073_216_000_000_456;

    fn built(fake: &Fake, fallback: Option<&GpuError>) -> Built {
        build_baseline(fake, &identity("g0", 0x10de, "1"), fallback, None, 42)
    }

    fn clean() -> Built {
        built(&Fake::default(), None)
    }

    fn modified() -> Built {
        let found = ExternalModification {
            kind: ModificationKind::RomOverridePresent,
            description: "override values are in the key".into(),
            evidence: "2 value(s)".into(),
        };
        built(&Fake { modifications: vec![found], ..Fake::default() }, None)
    }

    /// The map is not asked: a test that reaches it fails.
    fn unasked() -> bool {
        panic!("the map must not be asked for this")
    }

    #[test]
    fn a_clean_key_waits_for_a_later_run_of_windows() {
        let clean = clean();
        let no_map = || false;
        // Never seen clean before: this run is remembered.
        assert_eq!(judge(&[&clean], None, Some(MONDAY), no_map), Verdict::FirstSeenClean(MONDAY));
        // Seen clean in this same run: still waiting, however often.
        assert_eq!(judge(&[&clean], Some(MONDAY), Some(MONDAY), no_map), Verdict::Waiting);
        // Seen clean in another run: the driver has loaded since.
        let later = judge(&[&clean], Some(MONDAY), Some(TUESDAY), unasked);
        assert_eq!(later, Verdict::Retake(Proof::EarlierRun));
        // "Another" is all that counts: a clock set back still names another run.
        let earlier = judge(&[&clean], Some(TUESDAY), Some(MONDAY), unasked);
        assert_eq!(earlier, Verdict::Retake(Proof::EarlierRun));
    }

    #[test]
    fn without_a_boot_session_the_runs_prove_nothing() {
        let clean = clean();
        assert_eq!(judge(&[&clean], None, None, || false), Verdict::RunUnknown);
        // Not even with a sighting from a run that could be told.
        assert_eq!(judge(&[&clean], Some(MONDAY), None, || false), Verdict::RunUnknown);
        // The map still can.
        assert_eq!(judge(&[&clean], None, None, || true), Verdict::Retake(Proof::Map));
    }

    #[test]
    fn a_map_that_proves_factory_takes_the_baseline_at_once() {
        let clean = clean();
        assert_eq!(judge(&[&clean], None, Some(MONDAY), || true), Verdict::Retake(Proof::Map));
        let same_run = judge(&[&clean], Some(MONDAY), Some(MONDAY), || true);
        assert_eq!(same_run, Verdict::Retake(Proof::Map));
    }

    #[test]
    fn a_modification_is_never_a_reason_and_is_not_asked_about_twice() {
        let modified = modified();
        assert!(modified.modification_found && modified.is_complete());
        for seen in [None, Some(MONDAY)] {
            assert_eq!(judge(&[&modified], seen, Some(TUESDAY), unasked), Verdict::Modified);
        }
        // One GPU of the key clean and another modified: modified.
        let clean = clean();
        let mixed = judge(&[&clean, &modified], Some(MONDAY), Some(TUESDAY), unasked);
        assert_eq!(mixed, Verdict::Modified);
    }

    #[test]
    fn a_build_that_could_not_read_everything_changes_nothing() {
        // A read that may succeed later: the build is held back.
        let racing = built(&Fake { limits_error: Some(GpuError::DeviceNotFound), ..Fake::default() }, None);
        assert!(!racing.is_complete() && racing.baseline.is_trusted() && !racing.modification_found);
        // The check for modifications itself failed.
        let unchecked =
            built(&Fake { modification_error: Some(GpuError::other("denied")), ..Fake::default() }, None);
        assert!(!unchecked.baseline.is_trusted() && !unchecked.modification_found);
        // The GPU runs on the generic backend: the check did not run.
        let reason = GpuError::LibraryUnavailable { library: "nvml.dll".into() };
        let fallback = built(&Fake::default(), Some(&reason));
        assert!(!fallback.is_complete() && !fallback.baseline.is_trusted());
        for held_back in [&racing, &unchecked, &fallback] {
            // Not with an earlier run, and not with a map that would prove it.
            assert_eq!(judge(&[held_back], Some(MONDAY), Some(TUESDAY), unasked), Verdict::Unchanged);
            assert_eq!(judge(&[held_back], None, Some(MONDAY), unasked), Verdict::Unchanged);
        }
        // One GPU of the key read everything and the other did not.
        let clean = clean();
        let partly = judge(&[&clean, &racing], Some(MONDAY), Some(TUESDAY), unasked);
        assert_eq!(partly, Verdict::Unchanged);
        // No look at all is no reason either.
        assert_eq!(judge(&[], Some(MONDAY), Some(TUESDAY), unasked), Verdict::Unchanged);
    }

    #[test]
    fn the_sentences_say_why_and_are_one_line_each() {
        let earlier = retaken(Proof::EarlierRun);
        assert!(earlier.starts_with("taken again: no modification is found, and an earlier run"));
        assert!(earlier.ends_with("the untrusted baseline recorded before is kept behind it"));
        assert!(retaken(Proof::Map).contains("the firmware image held for this GPU"));
        for text in [earlier.as_str(), WAITING, RUN_UNKNOWN, MODIFIED_AGAIN] {
            assert!(!text.contains('\n') && !text.contains("  "), "{text}");
        }
    }
}
