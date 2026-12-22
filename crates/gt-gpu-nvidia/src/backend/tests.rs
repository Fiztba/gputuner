use gt_core::limiter::LimiterReason;

use super::*;

#[test]
fn limiter_mask_uses_published_bits_and_keeps_raw() {
    let none = decode_limiter_mask(0);
    assert_eq!(none.reasons(), &[LimiterReason::None]);
    assert!(!none.is_limiting());
    let r = decode_limiter_mask(0x4 | 0x20 | 0x80);
    assert!(r.contains(LimiterReason::Power));
    assert!(r.contains(LimiterReason::Thermal));
    assert!(r.contains(LimiterReason::PowerBrake));
    assert_eq!(r.raw_mask(), 0xA4);
    assert!(decode_limiter_mask(0x1).contains(LimiterReason::Idle));
    assert!(decode_limiter_mask(0x40).contains(LimiterReason::ThermalHardware));
    let unknown = decode_limiter_mask(1 << 40);
    assert_eq!(unknown.reasons(), &[LimiterReason::Other]);
    assert_eq!(unknown.raw_mask(), 1 << 40);
}

#[test]
fn limiter_mask_decodes_reliability_and_board_limit() {
    // What this machine reports while boosting at full voltage.
    let reliability = decode_limiter_mask(0x400);
    assert_eq!(reliability.reasons(), &[LimiterReason::VoltageReliability]);
    assert_eq!(reliability.raw_mask(), 0x400);
    assert!(reliability.is_limiting());

    let board = decode_limiter_mask(0x200);
    assert_eq!(board.reasons(), &[LimiterReason::BoardLimit]);
    assert_eq!(board.raw_mask(), 0x200);

    let both = decode_limiter_mask(0x200 | 0x400 | 0x4);
    assert_eq!(
        both.reasons(),
        &[LimiterReason::Power, LimiterReason::VoltageReliability, LimiterReason::BoardLimit]
    );
    assert_eq!(both.raw_mask(), 0x604);
    assert!(!both.contains(LimiterReason::Other));
}

#[test]
fn limiter_mask_reports_unknown_higher_bits_as_other() {
    // The first bit above everything this build has a name for.
    let next = decode_limiter_mask(0x800);
    assert_eq!(next.reasons(), &[LimiterReason::Other]);
    assert_eq!(next.raw_mask(), 0x800);
    // An unknown bit beside known ones keeps both, and the raw mask.
    let mixed = decode_limiter_mask(0x800 | 0x400);
    assert_eq!(mixed.reasons(), &[LimiterReason::VoltageReliability, LimiterReason::Other]);
    assert_eq!(mixed.raw_mask(), 0xC00);
}

#[test]
fn hardware_slowdown_umbrella_defers_to_its_named_cause() {
    // Umbrella plus hardware thermal slowdown: only the cause is reported.
    let thermal = decode_limiter_mask(0x008 | 0x040);
    assert_eq!(thermal.reasons(), &[LimiterReason::ThermalHardware]);
    assert_eq!(thermal.raw_mask(), 0x048);
    // Umbrella plus power brake.
    let brake = decode_limiter_mask(0x008 | 0x080);
    assert_eq!(brake.reasons(), &[LimiterReason::PowerBrake]);
    // The umbrella alone names no cause, so it is still reported, as Other.
    let alone = decode_limiter_mask(0x008);
    assert_eq!(alone.reasons(), &[LimiterReason::Other]);
    assert!(alone.is_limiting());
    assert_eq!(alone.raw_mask(), 0x008);
}

#[test]
fn bus_match_never_guesses() {
    let buses = |v: &[Option<u32>]| v.to_vec().into_iter();
    assert_eq!(pick_by_bus(buses(&[Some(1), Some(2)]), 2), Some(1));
    assert_eq!(pick_by_bus(buses(&[Some(1), Some(2)]), 3), None);
    assert_eq!(pick_by_bus(buses(&[None, None]), 0), None);
    assert_eq!(pick_by_bus(buses(&[Some(1), Some(1)]), 1), None);
    assert_eq!(pick_by_bus(buses(&[]), 1), None);
}

#[test]
fn a_board_power_of_nothing_or_of_kilowatts_is_no_reading() {
    assert_eq!(plausible_board_power_mw(0), None);
    assert_eq!(plausible_board_power_mw(1), Some(1));
    assert_eq!(plausible_board_power_mw(8_400), Some(8_400), "an idle GPU");
    assert_eq!(plausible_board_power_mw(BOARD_POWER_SANITY_MW), Some(BOARD_POWER_SANITY_MW));
    assert_eq!(plausible_board_power_mw(BOARD_POWER_SANITY_MW + 1), None);
    assert_eq!(plausible_board_power_mw(u32::MAX), None);
    // What is not plausible is an error for the sample's item, never a zero.
    let read: Result<u32, GpuError> = Ok(0);
    let error = plausible(read.map(plausible_board_power_mw), "board power").unwrap_err();
    assert!(error.to_string().contains("no plausible board power value"), "{error}");
}

#[test]
fn failed_fan_count_is_recorded_not_zero() {
    let mut errors = Vec::new();
    let dev: Result<(), GpuError> = Err(GpuError::DeviceNotFound);
    let n: Option<u32> =
        keep(&mut errors, CapabilityId::Fans, via(&dev, |_| Ok::<u32, GpuError>(0)));
    assert_eq!(n, None);
    assert_eq!(errors.len(), 1);
}

#[test]
fn rom_override_evidence_is_names_and_count_only() {
    assert!(rom_override_modification(&[]).is_none());
    let names = vec!["romOverrideA".to_string(), "romOverrideB".to_string()];
    let m = rom_override_modification(&names).unwrap();
    assert_eq!(m.kind, ModificationKind::RomOverridePresent);
    assert_eq!(m.evidence, "2 value(s): romOverrideA, romOverrideB");
}

#[test]
fn errors_map_to_core_errors() {
    assert_eq!(GpuError::from(NvmlError::GpuLost), GpuError::DeviceNotFound);
    assert_eq!(GpuError::from(NvapiError::Other(-9)), GpuError::vendor_call("NVAPI", -9));
    // A temperature that cannot be encoded is the caller's mistake.
    let unencodable = GpuError::from(NvapiError::UnencodableTemperature(80_001));
    assert!(matches!(&unencodable, GpuError::InvalidArgument { what } if what.contains("80001")));
    let r: Result<u32, GpuError> = via(&Err::<u8, _>(GpuError::DeviceNotFound), |_| Ok::<u32, NvmlError>(1));
    assert_eq!(r, Err(GpuError::DeviceNotFound));
    assert!(plausible::<u32>(Ok(None), "x").is_err());
}

#[test]
fn health_is_degraded_when_either_library_is_missing() {
    assert_eq!(library_health(None, None), BackendHealth::Ready);
    let nvml = NvmlError::LibraryUnavailable;
    let nvapi = NvapiError::Other(-4);
    let reason = |health: BackendHealth| health.degraded_reason().map(str::to_owned).unwrap();
    let only_nvml = reason(library_health(Some(&nvml), None));
    assert!(only_nvml.contains("nvml.dll did not load or start"), "{only_nvml}");
    assert!(!only_nvml.contains("nvapi64.dll"), "{only_nvml}");
    let only_nvapi = reason(library_health(None, Some(&nvapi)));
    assert!(only_nvapi.contains("nvapi64.dll did not load or start (NVAPI status -4)"), "{only_nvapi}");
    let both = reason(library_health(Some(&nvml), Some(&nvapi)));
    assert!(both.contains("nvml.dll") && both.contains("nvapi64.dll"), "{both}");
}

#[test]
fn health_matches_what_loaded_on_this_machine() {
    // Machine independent: whatever loaded here, the two views agree.
    for b in NvidiaBackend::open_all() {
        let libs = b.lock();
        let both_up = libs.nvml.is_ok() && libs.nvapi.is_ok();
        drop(libs);
        assert_eq!(b.health().is_ready(), both_up);
        if !b.describe().is_available() {
            assert!(!b.health().is_ready());
        }
    }
}

#[test]
fn a_foreign_gpu_id_is_refused() {
    for b in NvidiaBackend::open_all() {
        let other = GpuId::new("someone-else");
        assert_eq!(b.read_limits(&other).error_for("limits"), Some(&GpuError::DeviceNotFound));
        assert!(b.read_curve(&other).value.is_none());
    }
}

#[test]
fn a_draw_far_above_the_limit_in_force_is_no_reading() {
    // What NVML answered of a GPU that slept between two questions.
    assert!(far_above_the_limit(593_506, Some(150_000)));
    assert!(far_above_the_limit(593_506, Some(262_000)));
    // A moment above the limit, the limit of the battery right after the
    // unplug, a large desktop card, and no limit to go by.
    for (power, limit) in [(260_000, 150_000), (125_000, 25_000), (593_506, 450_000)] {
        assert!(!far_above_the_limit(power, Some(limit)), "{power} {limit}");
    }
    assert!(!far_above_the_limit(593_506, None));
}
