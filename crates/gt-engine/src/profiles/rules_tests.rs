use gt_core::{is_profile_id, profile_id_from, PROFILE_NAME_MAX_CHARS};

use super::*;

fn model(device_id: u16) -> PciIds {
    PciIds {
        vendor_id: 0x10de,
        device_id,
        subsystem_vendor_id: None,
        subsystem_device_id: None,
        revision_id: None,
    }
}

fn limit(mc: i32) -> TuningValues {
    TuningValues { gpu_temp_limit_mc: Some(mc), ..TuningValues::default() }
}

fn gpu(id: &str, device_id: u16) -> DraftGpu {
    DraftGpu { id: GpuId::new(id), pci: Some(model(device_id)) }
}

fn draft(name: &str, mc: i32) -> ProfileDraft {
    ProfileDraft {
        id: None,
        name: name.into(),
        gpu: Some(GpuId::new("g0")),
        values: limit(mc),
        automatic: gt_core::Automatic::NONE,
    }
}

/// Ids that count up, so that a test can tell them apart.
fn ids() -> impl FnMut() -> String {
    let mut next = 0u64;
    move || {
        next += 1;
        profile_id_from(next)
    }
}

/// Stores `draft` for `g0` (model 1) with values that are always accepted.
/// New ids count up from 100 for the whole test run and never repeat.
fn put_ok(list: &mut Vec<Profile>, draft: &ProfileDraft, now: u64) -> Result<Put, ProfileError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(100);
    let fresh = || profile_id_from(NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    put(list, draft, Some(&gpu("g0", 1)), |_, _| Ok(()), fresh, now)
}

/// The draft that changes `profile` into itself: nothing changes.
fn as_draft(profile: &Profile) -> ProfileDraft {
    ProfileDraft {
        id: Some(profile.id.clone()),
        name: profile.name.clone(),
        gpu: None,
        values: profile.values,
        automatic: profile.automatic,
    }
}

fn invalid(result: Result<Put, ProfileError>) -> String {
    match result {
        Err(ProfileError::Invalid(text)) => text,
        other => panic!("expected an invalid draft, got {other:?}"),
    }
}

#[test]
fn a_new_profile_gets_an_id_the_gpus_model_and_starts_untested() {
    let mut list = Vec::new();
    let stored = put_ok(&mut list, &draft("  Quiet ", 80_000), 50).unwrap();
    assert!(stored.changed && !stored.values_changed);
    let profile = &stored.profile;
    assert!(is_profile_id(&profile.id));
    assert_eq!(profile.name, "Quiet", "the name is stored trimmed");
    assert_eq!((profile.gpu_model, profile.values), (model(1), limit(80_000)));
    assert_eq!((profile.state, profile.state_detail.clone()), (ProfileState::Untested, None));
    assert_eq!((profile.created_at_unix_s, profile.updated_at_unix_s), (50, 50));
    assert_eq!(profile.last_applied_at_unix_s, None);
    assert!(profile.can_apply_automatically && !profile.automatic.any());
    assert_eq!(list, [stored.profile.clone()]);
}

#[test]
fn an_id_that_is_taken_is_asked_for_again() {
    let mut list = Vec::new();
    let mut next = ids();
    let first = put(&mut list, &draft("A", 80_000), Some(&gpu("g0", 1)), |_, _| Ok(()), &mut next, 1);
    assert_eq!(first.unwrap().profile.id, profile_id_from(1));
    // The source hands out the same id twice before a new one.
    let mut repeats = [1u64, 1, 7].into_iter();
    let again = move || profile_id_from(repeats.next().unwrap());
    let second = put(&mut list, &draft("B", 80_000), Some(&gpu("g0", 1)), |_, _| Ok(()), again, 2);
    assert_eq!(second.unwrap().profile.id, profile_id_from(7));
}

#[test]
fn a_name_is_checked_trimmed_and_is_unique_within_one_gpu_model() {
    let mut list = Vec::new();
    put_ok(&mut list, &draft("Quiet", 80_000), 1).unwrap();
    assert_eq!(invalid(put_ok(&mut list, &draft("   ", 80_000), 2)), "a profile needs a name");
    let long = "x".repeat(PROFILE_NAME_MAX_CHARS + 1);
    assert!(invalid(put_ok(&mut list, &draft(&long, 80_000), 2)).contains("at most 64"));
    assert!(invalid(put_ok(&mut list, &draft("a\tb", 80_000), 2)).contains("control characters"));
    // Capitals and outer space do not make a name new.
    let taken = invalid(put_ok(&mut list, &draft(" QUIET ", 79_000), 2));
    assert_eq!(taken, "this GPU model already has a profile named `QUIET`");
    assert_eq!(list.len(), 1, "nothing was added by a refusal");
    // Another GPU model may use the name.
    let other = put(&mut list, &draft("Quiet", 80_000), Some(&gpu("g1", 2)), |_, _| Ok(()), ids(), 3);
    assert_eq!(other.unwrap().profile.gpu_model, model(2));
    // A profile may keep its own name, and take a new one that is free.
    let quiet = list[0].clone();
    assert!(!put_ok(&mut list, &as_draft(&quiet), 4).unwrap().changed);
    let renamed = ProfileDraft { name: "Evening".into(), ..as_draft(&quiet) };
    let stored = put_ok(&mut list, &renamed, 5).unwrap();
    assert!(stored.changed && !stored.values_changed);
    assert_eq!((stored.profile.name.as_str(), stored.profile.updated_at_unix_s), ("Evening", 5));
    // ...but not the name of another profile of its model.
    put_ok(&mut list, &draft("Cool", 78_000), 6).unwrap();
    let clash = ProfileDraft { name: "cool".into(), ..as_draft(&list[0]) };
    assert!(invalid(put_ok(&mut list, &clash, 7)).contains("already has a profile named `cool`"));
}

#[test]
fn renaming_keeps_the_state_and_changing_the_values_makes_it_untested() {
    for state in ProfileState::ALL {
        let mut list = Vec::new();
        put_ok(&mut list, &draft("Quiet", 80_000), 1).unwrap();
        list[0].state = state;
        list[0].state_detail = Some("why".into());
        list[0].last_applied_at_unix_s = Some(1);
        let renamed = ProfileDraft { name: "Evening".into(), ..as_draft(&list[0]) };
        let stored = put_ok(&mut list, &renamed, 2).unwrap().profile;
        assert_eq!((stored.state, stored.state_detail.as_deref()), (state, Some("why")), "{state}");

        let other_values = ProfileDraft { values: limit(79_000), ..as_draft(&list[0]) };
        let stored = put_ok(&mut list, &other_values, 3).unwrap();
        assert!(stored.changed && stored.values_changed, "{state}");
        let profile = stored.profile;
        assert_eq!((profile.state, profile.state_detail), (ProfileState::Untested, None), "{state}");
        assert_eq!((profile.values, profile.updated_at_unix_s), (limit(79_000), 3));
        assert_eq!(profile.last_applied_at_unix_s, Some(1), "when it was applied stays true");
    }
}

#[test]
fn values_are_checked_only_when_they_are_new() {
    let mut list = Vec::new();
    let refuse = |_: &PciIds, _: &TuningValues| Err(ProfileError::OutOfRange("too hot".into()));
    let g0 = gpu("g0", 1);
    let refused = put(&mut list, &draft("Quiet", 90_000), Some(&g0), refuse, ids(), 1);
    assert!(matches!(refused, Err(ProfileError::OutOfRange(text)) if text == "too hot"));
    assert!(list.is_empty());
    // The check is given the model and the values.
    let seen = std::cell::Cell::new(None);
    let look = |model: &PciIds, values: &TuningValues| {
        seen.set(Some((*model, *values)));
        Ok(())
    };
    put(&mut list, &draft("Quiet", 80_000), Some(&g0), look, ids(), 1).unwrap();
    assert_eq!(seen.take(), Some((model(1), limit(80_000))));
    // A new name or a new mark asks nothing of the hardware.
    let renamed = ProfileDraft { name: "Evening".into(), automatic: gt_core::Automatic::BOTH, ..as_draft(&list[0]) };
    put(&mut list, &renamed, None, refuse, ids(), 2).unwrap();
    // Changed values are checked again, and a refusal changes nothing.
    let before = list.clone();
    let hotter = ProfileDraft { values: limit(90_000), ..as_draft(&list[0]) };
    assert!(matches!(put(&mut list, &hotter, None, refuse, ids(), 3), Err(ProfileError::OutOfRange(_))));
    assert_eq!(list, before);
    // A profile sets at least one value, and the hardware is not asked about none.
    let empty = ProfileDraft { values: TuningValues::default(), ..as_draft(&list[0]) };
    assert_eq!(invalid(put(&mut list, &empty, None, refuse, ids(), 3)), "a profile has to set at least one value");
}

#[test]
fn a_new_profile_needs_a_gpu_whose_model_is_known() {
    let mut list = Vec::new();
    let no_gpu = put(&mut list, &draft("Quiet", 80_000), None, |_, _| Ok(()), ids(), 1);
    assert_eq!(invalid(no_gpu), "a new profile has to name the GPU it is for");
    let nameless = DraftGpu { id: GpuId::new("g0"), pci: None };
    let unknown = put(&mut list, &draft("Quiet", 80_000), Some(&nameless), |_, _| Ok(()), ids(), 1);
    assert!(matches!(unknown, Err(ProfileError::NotAvailable(text)) if text.contains("PCI ids of GPU g0")));
    assert!(list.is_empty());
}

#[test]
fn a_change_names_a_profile_that_is_there_and_a_gpu_of_its_model() {
    let mut list = Vec::new();
    let quiet = put_ok(&mut list, &draft("Quiet", 80_000), 1).unwrap().profile;
    let missing = ProfileDraft { id: Some(profile_id_from(999)), ..as_draft(&quiet) };
    let refused = put_ok(&mut list, &missing, 2).unwrap_err();
    assert!(matches!(&refused, ProfileError::NotFound(id) if *id == profile_id_from(999)));
    assert_eq!(refused.to_string(), "there is no profile with the id p-00000000000003e7");
    // The GPU may be left out, or be one of the profile's model.
    let change = ProfileDraft { values: limit(79_000), ..as_draft(&quiet) };
    assert!(put(&mut list, &change, None, |_, _| Ok(()), ids(), 2).is_ok());
    let same = as_draft(&list[0]);
    assert!(put(&mut list, &same, Some(&gpu("g0", 1)), |_, _| Ok(()), ids(), 2).is_ok());
    // A GPU of another model, or of no known model, is a mismatch.
    for other in [gpu("g1", 2), DraftGpu { id: GpuId::new("g1"), pci: None }] {
        let refused = put(&mut list, &change, Some(&other), |_, _| Ok(()), ids(), 3).unwrap_err();
        assert!(matches!(&refused, ProfileError::GpuMismatch(_)), "{refused:?}");
        assert_eq!(
            refused.to_string(),
            "the profile `Quiet` was made for a different GPU model than GPU g1"
        );
    }
}

#[test]
fn there_are_at_most_64_profiles() {
    let mut list = Vec::new();
    for index in 0..MAX_PROFILES {
        put_ok(&mut list, &draft(&format!("profile {index}"), 80_000), 1).unwrap();
    }
    assert_eq!(list.len(), 64);
    let refused = invalid(put_ok(&mut list, &draft("one too many", 80_000), 2));
    assert_eq!(
        refused,
        "there are already 64 profiles, which is the most that are kept; delete one first"
    );
    // Changing one of them is still possible, and deleting one makes room.
    let renamed = ProfileDraft { name: "renamed".into(), ..as_draft(&list[10]) };
    assert!(put_ok(&mut list, &renamed, 3).is_ok());
    let oldest = list[0].id.clone();
    let removed = remove(&mut list, &oldest).unwrap();
    assert_eq!(removed.name, "profile 0");
    assert!(put_ok(&mut list, &draft("one more", 80_000), 4).is_ok());
    assert!(matches!(remove(&mut list, "p-0000000000000000"), Err(ProfileError::NotFound(_))));
    assert_eq!(list.len(), 64);
}

#[test]
fn at_most_one_profile_per_gpu_model_is_applied_at_start() {
    let mut list = Vec::new();
    let at_start = |name: &str| ProfileDraft { automatic: gt_core::Automatic::BOTH, ..draft(name, 80_000) };
    let first = put_ok(&mut list, &at_start("First"), 1).unwrap().profile;
    assert!(first.automatic.any() && first.can_apply_automatically);
    // Another model's mark is its own.
    let other = put(&mut list, &at_start("Other"), Some(&gpu("g1", 2)), |_, _| Ok(()), ids(), 2);
    assert!(other.unwrap().profile.automatic.any());
    // Marking a second profile of the model clears the mark on the first.
    let second = put_ok(&mut list, &at_start("Second"), 3).unwrap();
    assert!(second.changed && second.profile.automatic.any());
    let marks: Vec<(&str, bool)> = list.iter().map(|p| (p.name.as_str(), p.automatic.any())).collect();
    assert_eq!(marks, [("First", false), ("Other", true), ("Second", true)]);
    assert_eq!(list[0].updated_at_unix_s, 3, "the profile that lost the mark changed too");
    assert_eq!(list[0].state, first.state, "and nothing else about it did");
    // Taking the mark off changes that profile alone.
    let unmarked = ProfileDraft { automatic: gt_core::Automatic::NONE, ..as_draft(&list[2]) };
    assert!(!put_ok(&mut list, &unmarked, 4).unwrap().profile.automatic.any());
    assert!(list.iter().filter(|p| p.gpu_model == model(1)).all(|p| !p.automatic.any()));
    assert!(list[1].automatic.any());
}

#[test]
fn the_profile_applied_at_start_is_marked_kept_and_safe() {
    let mut list = Vec::new();
    let marked = ProfileDraft { automatic: gt_core::Automatic::BOTH, ..draft("Quiet", 80_000) };
    put_ok(&mut list, &marked, 1).unwrap();
    put_ok(&mut list, &draft("Cool", 78_000), 1).unwrap();
    // Marked, and not kept yet: nothing is applied at start.
    for state in [ProfileState::Untested, ProfileState::OnTrial, ProfileState::Failed, ProfileState::Suspect] {
        list[0].state = state;
        assert_eq!(marked_for(&list, &model(1), Supply::Mains), None, "{state}");
    }
    list[0].state = ProfileState::Kept;
    assert_eq!(marked_for(&list, &model(1), Supply::Mains).map(|p| p.name.as_str()), Some("Quiet"));
    assert_eq!(marked_for(&list, &model(2), Supply::Mains), None, "not for another GPU model");
    // Kept and not marked is not applied at start either.
    list[1].state = ProfileState::Kept;
    list[0].automatic = gt_core::Automatic::NONE;
    assert_eq!(marked_for(&list, &model(1), Supply::Mains), None);
    // A mark on values that are not of the safe kind is never honoured,
    // even if a file carried one: here, a profile that names nothing.
    list[0].automatic = gt_core::Automatic::BOTH;
    list[0].values = TuningValues::default();
    assert_eq!(marked_for(&list, &model(1), Supply::Mains), None);
}

#[test]
fn applied_values_carry_a_profile_until_its_values_change() {
    let mut list = Vec::new();
    let quiet = put_ok(&mut list, &draft("Quiet", 80_000), 1).unwrap().profile;
    assert!(carries(&limit(80_000), None, &quiet));
    assert!(!carries(&limit(79_000), None, &quiet));
    assert!(!carries(&TuningValues::default(), None, &quiet));
    let mut nothing = quiet.clone();
    nothing.values = TuningValues::default();
    assert!(!carries(&limit(80_000), None, &nothing), "a profile that names nothing is carried by nothing");
}

#[test]
fn a_curve_applied_from_a_shape_carries_the_profile_that_holds_that_shape_asked_or_taken() {
    use gt_core::{VfOffset, VfOffsets};
    let shape = |offset_khz: i32, limit_uv: Option<u32>| VfShapeSetting { offset_khz, limit_uv };
    let points = VfOffsets::new(&[VfOffset { index: 1, offset_khz: 45_000 }]).unwrap();
    let curve = |setting: VfSetting| TuningValues { vf_curve: Some(setting), ..limit(80_000) };
    let mut profile = put_ok(&mut Vec::new(), &draft("Limit", 80_000), 1).unwrap().profile;
    // The profile asked 905 mV; the offsets were taken at the point at 900.
    profile.values = curve(VfSetting::of_shape(shape(45_000, Some(905_000))));
    let applied = curve(VfSetting::made(points, shape(45_000, Some(900_000))));
    assert!(carries(&applied, Some(shape(45_000, Some(905_000))), &profile));
    // Another shape asked, or none: not this profile. An entry of the build
    // before, which knows no asked shape, compares the shape it holds.
    assert!(!carries(&applied, Some(shape(45_000, Some(950_000))), &profile));
    assert!(!carries(&applied, None, &profile));
    profile.values = curve(VfSetting::of_shape(shape(45_000, Some(900_000))));
    assert!(carries(&applied, None, &profile));
    // A profile that names the point's own voltage is carried by an apply
    // asked a little above it and taken at that point.
    assert!(carries(&applied, Some(shape(45_000, Some(905_000))), &profile));
    // A profile of points is carried by those points applied as points,
    // never by the offsets a shape made.
    profile.values = curve(VfSetting::of_points(points));
    assert!(carries(&curve(VfSetting::of_points(points)), None, &profile));
    assert!(!carries(&applied, Some(shape(45_000, Some(900_000))), &profile));
}
