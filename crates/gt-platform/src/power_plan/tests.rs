//! The power plan's cap: the ids and the parameters as built, the refusals,
//! and, reading only, the machine's own plan. No test writes a power
//! setting: a test build cannot reach the calls that do.

use super::*;

#[test]
fn the_ids_are_windows_own() {
    assert_eq!(plan_text(&PROCESSOR_SUBGROUP), "54533251-82be-4824-96c1-47b60b740d00");
    let ids: Vec<String> = FREQUENCY_MAXIMUM.iter().map(plan_text).collect();
    assert_eq!(
        ids,
        [
            "75b0ae3f-bce0-45a7-8c89-c9611c25e100",
            "75b0ae3f-bce0-45a7-8c89-c9611c25e101",
            "75b0ae3f-bce0-45a7-8c89-c9611c25e102",
        ]
    );
}

#[test]
fn a_write_is_the_mains_value_of_each_class_in_turn() {
    let writes = mains_writes(&[3_000, 2_500, 0]);
    assert_eq!(writes.len(), CPU_CAP_CLASSES);
    for (class, (subgroup, setting, value)) in writes.iter().enumerate() {
        assert_eq!(*subgroup, PROCESSOR_SUBGROUP);
        assert_eq!(*setting, FREQUENCY_MAXIMUM[class]);
        assert_eq!(*value, [3_000, 2_500, 0][class]);
    }
}

#[test]
fn a_plan_id_is_a_guid_and_reads_as_windows_writes_it() {
    let balanced = "381b4222-f694-41f0-9685-ff5bb260df2e";
    let guid = parse_plan(balanced).unwrap();
    assert_eq!(guid, GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e));
    assert_eq!(plan_text(&guid), balanced);
    // Either letter case, with or without braces, is the same plan.
    assert_eq!(parse_plan("381B4222-F694-41F0-9685-FF5BB260DF2E"), Some(guid));
    assert_eq!(parse_plan("{381b4222-f694-41f0-9685-ff5bb260df2e}"), Some(guid));
    for bad in [
        "",
        "balanced",
        "381b4222f69441f09685ff5bb260df2e",
        "381b4222-f694-41f0-9685-ff5bb260df2",
        "381b4222-f694-41f0-9685-ff5bb260df2e0",
        "381b4222-f694-41f0-9685_ff5bb260df2e",
        "381b4222-f694-41f0-9685-ff5bb260dfzz",
        "+81b4222-f694-41f0-9685-ff5bb260df2e",
        "{381b4222-f694-41f0-9685-ff5bb260df2e",
        "381b4222-f694-41f0-9685-ff5bb260df2e}",
        "{{381b4222-f694-41f0-9685-ff5bb260df2e}}",
    ] {
        assert_eq!(parse_plan(bad), None, "{bad:?}");
    }
}

#[test]
fn a_plan_that_is_no_guid_or_not_on_the_machine_is_refused_before_anything() {
    let refused = |plan: &str| match check_plan(plan) {
        Err(DeviceError::Refused(text)) => text,
        other => panic!("{plan:?} was not refused: {other:?}"),
    };
    let text = refused("balanced");
    assert!(text.contains("\"balanced\"") && text.contains("not the id of a power plan"), "{text}");
    // A GUID that no power plan has: the nil GUID, and one made up here.
    let text = refused("00000000-0000-0000-0000-000000000000");
    assert!(text.contains("there is no power plan 00000000-0000-0000-0000-000000000000"), "{text}");
    let made_up = "0badc0de-1234-4321-8888-a1b2c3d4e5f6";
    assert!(refused(made_up).contains(made_up));
    // Reading a plan that is no GUID is refused as well.
    assert!(matches!(read_frequency_caps("balanced"), Err(DeviceError::Refused(_))));
}

#[test]
fn the_highest_max_mhz_is_the_nominal_frequency() {
    let info = |max| PROCESSOR_POWER_INFORMATION { MaxMhz: max, ..Default::default() };
    assert_eq!(highest_max_mhz(&[info(2_200), info(2_200), info(2_400), info(1_600)]), Some(2_400));
    assert_eq!(highest_max_mhz(&[info(0), info(0)]), None);
    assert_eq!(highest_max_mhz(&[]), None);
}

/// Reads only: the active plan, the list of plans, the caps of the active
/// plan, the processor's nominal frequency.
#[test]
fn the_machines_active_plan_and_its_caps_can_be_read() {
    let active = active_plan().expect("the active power plan can be read");
    assert!(parse_plan(&active).is_some(), "{active}");
    assert_eq!(active, active.to_lowercase());
    let plans = plans().expect("the power plans can be listed");
    assert!(plans.contains(&active), "{active} is not among {plans:?}");
    assert_eq!(check_plan(&active).ok().map(|guid| plan_text(&guid)), Some(active.clone()));
    let caps = read_frequency_caps(&active).expect("the active plan's caps can be read");
    // Megahertz, or 0 for no cap: never a number no processor runs at.
    for mhz in caps.mains_mhz.iter().chain(&caps.battery_mhz) {
        assert!(*mhz <= gt_core::cpu_cap::CPU_CAP_SANITY_MHZ, "{caps:?}");
    }
    let nominal = nominal_mhz().expect("Windows reports the processor's frequency");
    assert!((400..=10_000).contains(&nominal), "{nominal} MHz");
}
