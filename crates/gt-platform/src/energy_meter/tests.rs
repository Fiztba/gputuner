use std::time::Duration;

use super::*;

#[test]
fn one_package_is_chosen_beside_the_cores_and_the_rest() {
    let names = [
        "rapl_package0_dram",
        "rapl_package0_pkg",
        "rapl_package0_pp0",
        "rapl_package0_pp1",
        "_Total",
    ];
    assert_eq!(package_instances(names), ["rapl_package0_pkg"]);
}

#[test]
fn every_package_of_a_two_processor_machine_counts() {
    let names = [
        "_Total",
        "rapl_package0_pkg",
        "rapl_package0_pp0",
        "rapl_package1_pkg",
        "rapl_package1_pp0",
        "rapl_package1_dram",
    ];
    assert_eq!(package_instances(names), ["rapl_package0_pkg", "rapl_package1_pkg"]);
}

#[test]
fn a_machine_that_lists_every_core_beside_its_package_counts_the_package_alone() {
    // The names an AMD processor's meter is reported to list under
    // Windows 11 (not seen on hardware of this project's): the package in
    // capitals, and one instance for each core. The cores are part of the
    // package's draw, so counting them would count that draw twice.
    let names = [
        "RAPL_Package0_PKG",
        "RAPL_Package0_Core0_CORE",
        "RAPL_Package0_Core1_CORE",
        "RAPL_Package0_Core15_CORE",
        "_Total",
    ];
    assert_eq!(package_instances(names), ["RAPL_Package0_PKG"]);
    for core in ["RAPL_Package0_Core0_CORE", "rapl_package0_core3_core"] {
        assert!(!is_package_instance(core), "{core}");
    }
}

#[test]
fn a_machine_without_the_counter_set_is_told_which_windows_has_it() {
    // PDH's "the specified object was not found" and "the specified counter
    // could not be found": what a Windows without the energy meter answers.
    for status in [0xC000_0BB8u32, 0xC000_0BB9] {
        assert_eq!(
            super::query::open_failure(status),
            "this machine has no \"Energy Meter\" performance counters with a \"Power\" counter, so \
             the CPU package's draw cannot be read (Windows 11 provides them on most machines; \
             Windows 10 usually does not)"
        );
    }
    // Any other failure is said with its status and no guess about Windows.
    let other = super::query::open_failure(0xC000_0BC6);
    assert!(other.contains("could not be opened (PDH status 0xC0000BC6)"), "{other}");
    assert!(!other.contains("Windows 10"), "{other}");
}

#[test]
fn no_package_among_the_instances_is_none() {
    assert!(package_instances(["rapl_package0_pp0", "rapl_package0_dram", "_Total"]).is_empty());
    assert!(package_instances([]).is_empty());
    // The reason says which, in a sentence.
    let listed = no_package_reason(&["_Total".to_owned(), "rapl_package0_pp0".to_owned()]);
    assert!(listed.contains("none of the instances"), "{listed}");
    assert!(listed.contains("_Total, rapl_package0_pp0"), "{listed}");
    let empty = no_package_reason(&[]);
    assert!(empty.contains("no instance at all"), "{empty}");
}

#[test]
fn other_spellings_in_other_letter_case_are_found() {
    let names = ["RAPL_Package0_PKG", "RAPL_Package0_PP0", "_TOTAL", "Rapl_PACKAGE1_Pkg"];
    assert_eq!(package_instances(names), ["RAPL_Package0_PKG", "Rapl_PACKAGE1_Pkg"]);
    // Another vendor's prefix with the same parts.
    assert!(is_package_instance("amd_package0_pkg"));
    assert!(is_package_instance("package3_pkg"));
    // The same instance twice, in two cases, counts once.
    assert_eq!(package_instances(["rapl_package0_pkg", "RAPL_PACKAGE0_PKG"]).len(), 1);
}

#[test]
fn total_and_lookalikes_are_never_counted() {
    for name in [
        "_Total",
        "_total",
        "_TOTAL",
        "",
        "pkg",
        "rapl_pkg",
        "rapl_package_pkg",
        "rapl_packagex_pkg",
        "rapl_package0_pkg_extra",
        "rapl_package0_pkgs",
        "rapl_package0_psys",
        "rapl package0 pkg",
        "rapl_package0(1)_pkg",
        r"rapl\package0_pkg",
    ] {
        assert!(!is_package_instance(name), "{name}");
    }
}

#[test]
fn the_sum_is_over_every_package() {
    assert_eq!(sum_packages([Some(43_069.4)]), Some(43_069));
    assert_eq!(sum_packages([Some(43_069.5)]), Some(43_070));
    assert_eq!(sum_packages([Some(40_000.0), Some(35_500.0)]), Some(75_500));
    // Exactly at the bound is still a reading.
    let limit = f64::from(PACKAGE_SANITY_LIMIT_MW);
    assert_eq!(sum_packages([Some(limit)]), Some(PACKAGE_SANITY_LIMIT_MW));
    assert_eq!(sum_packages([Some(limit), Some(limit)]), Some(2 * PACKAGE_SANITY_LIMIT_MW));
}

#[test]
fn every_way_a_reading_is_none() {
    // No package at all: nothing was measured, which is not zero.
    assert_eq!(sum_packages([]), None);
    // A counter that reported an error, alone or beside one that did not.
    assert_eq!(sum_packages([None]), None);
    assert_eq!(sum_packages([Some(40_000.0), None]), None);
    assert_eq!(sum_packages([None, Some(40_000.0)]), None);
    // Negative, zero, not a number, infinite.
    for bad in [-1.0, -0.4, 0.0, -0.0, 0.4, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(package_reading_mw(bad), None, "{bad}");
        assert_eq!(sum_packages([Some(bad)]), None, "{bad}");
        assert_eq!(sum_packages([Some(40_000.0), Some(bad)]), None, "{bad}");
    }
    // Absurd: above the bound for one package.
    let over = f64::from(PACKAGE_SANITY_LIMIT_MW) + 1.0;
    assert_eq!(package_reading_mw(over), None);
    assert_eq!(sum_packages([Some(over)]), None);
    assert_eq!(sum_packages([Some(1e300)]), None);
    // The smallest reading kept is one milliwatt.
    assert_eq!(package_reading_mw(0.5), Some(1));
}

#[test]
fn a_sum_too_large_for_the_field_is_none() {
    let limit = f64::from(PACKAGE_SANITY_LIMIT_MW);
    let many = vec![Some(limit); 5_000];
    assert_eq!(sum_packages(many), None);
}

/// Read-only on this machine: the meter opens, its first reading is none,
/// and a reading a second later is a plausible draw. Skipped, with a
/// message, where the machine has no such counters.
#[test]
fn the_meter_of_this_machine_opens_and_reads_a_plausible_draw() {
    let mut meter = match EnergyMeter::open() {
        Ok(meter) => meter,
        Err(reason) => {
            println!("skipped: this machine gives no CPU package's draw: {reason}");
            return;
        }
    };
    assert!(!meter.packages().is_empty());
    assert!(meter.packages().iter().all(|name| is_package_instance(name)));
    assert_eq!(meter.package_power_mw(), None, "the first reading after opening");
    std::thread::sleep(Duration::from_secs(1));
    let mw = meter.package_power_mw().expect("a reading a second after the first");
    println!("the CPU packages ({}) draw {mw} mW", meter.packages().join(", "));
    assert!((1_000..500_000).contains(&mw), "{mw} mW");
}
