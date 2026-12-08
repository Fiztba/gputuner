//! Tests of the checks before a write of the platform controller's GPU
//! target, and of the trait method's refusals. Everything is built in
//! memory or on a backend without vendor libraries: no test here opens a
//! platform controller client, and none can reach its set call.

use gt_core::backend::GpuBackend;
use gt_core::identity::GpuId;
use gt_core::power_policy::PowerPolicyRole;

use super::*;
use crate::backend::controls::NO_SET_CALL;
use crate::backend::policies::POLICY_INFO_ITEM;
use crate::backend::Libs;
use crate::nvapi::NvapiError;
use crate::nvml::NvmlError;

/// A stand-in for the client: it only says whether it offers the set call.
#[derive(Debug, PartialEq, Eq)]
struct Fake {
    offers_set: bool,
}

fn policy(role: PowerPolicyRole, max_raw: Option<u32>) -> PowerPolicyEntry {
    PowerPolicyEntry {
        index: 2,
        policy_type: 0,
        unit: PowerPolicyUnit::Milliwatt,
        min_raw: Some(5_000),
        default_raw: Some(150_000),
        max_raw,
        current_raw: Some(175_000),
        channel: Some(0),
        monitor_kind: None,
        monitor_id: None,
        role,
        placeholder: false,
    }
}

/// A table whose `total_board_power` policy reports `max_raw`, beside a
/// policy of another role that reports more.
fn board(max_raw: Option<u32>) -> Partial<Vec<PowerPolicyEntry>> {
    let other = PowerPolicyEntry { index: 0, ..policy(PowerPolicyRole::Other, Some(400_000)) };
    Partial::complete(vec![other, policy(PowerPolicyRole::TotalBoardPower, max_raw)])
}

fn check(
    platform: Result<Fake, &PlatformUnavailable>,
    policies: Partial<Vec<PowerPolicyEntry>>,
    target_mw: u32,
) -> Result<Fake, GpuError> {
    check_target_write(platform, |fake| fake.offers_set, || policies, target_mw)
}

const WRITES: Fake = Fake { offers_set: true };

#[test]
fn a_target_within_the_policy_s_maximum_is_taken() {
    for target_mw in [1, 150_000, 175_000, 184_999, 185_000] {
        assert_eq!(check(Ok(WRITES), board(Some(185_000)), target_mw), Ok(WRITES), "{target_mw}");
    }
}

#[test]
fn a_target_above_the_policy_s_maximum_is_refused_with_both_values() {
    let refused = check(Ok(WRITES), board(Some(185_000)), 185_001);
    let what = "a GPU target of 185.001 W for the platform power controller is above the 185.0 \
                W maximum that the graphics driver's power policy for the total power of the \
                board reports now";
    // One milliwatt above is above: the comparison is in milliwatts.
    assert_eq!(refused, Err(GpuError::InvalidArgument { what: what.into() }));
    let refused = check(Ok(WRITES), board(Some(175_000)), 180_000);
    let Err(GpuError::InvalidArgument { what }) = refused else { panic!("{refused:?}") };
    assert!(what.contains("180.0 W") && what.contains("175.0 W"), "{what}");
    // The maximum that counts is the board policy's, not another's.
    assert!(check(Ok(WRITES), board(Some(185_000)), 400_000).is_err());
}

#[test]
fn without_a_board_policy_nothing_is_written_and_it_says_why() {
    let others = Partial::complete(vec![policy(PowerPolicyRole::Other, Some(400_000))]);
    let refused = check(Ok(WRITES), others, 175_000);
    assert_eq!(refused, Err(GpuError::not_supported(NO_BOARD_POLICY_FOR_TARGET)));
    assert_eq!(check(Ok(WRITES), Partial::complete(Vec::new()), 175_000), refused);
    // A table that could not be read says what failed.
    let failed = Partial::failed(POLICY_INFO_ITEM, GpuError::DeviceNotFound);
    assert_eq!(check(Ok(WRITES), failed, 175_000), Err(GpuError::DeviceNotFound));
}

#[test]
fn without_a_reported_maximum_nothing_is_written_and_it_says_why() {
    let none = Err(GpuError::not_supported(NO_BOARD_MAXIMUM));
    assert_eq!(check(Ok(WRITES), board(None), 175_000), none);
    // A maximum that is no maximum in milliwatts is none either.
    let mut amperes = board(Some(185_000));
    amperes.value[1].unit = PowerPolicyUnit::Milliampere;
    assert_eq!(check(Ok(WRITES), amperes, 175_000), none);
    let mut placeholder = board(Some(185_000));
    placeholder.value[1].placeholder = true;
    assert_eq!(check(Ok(WRITES), placeholder, 175_000), none);
}

#[test]
fn without_the_client_nothing_is_read_or_written() {
    use PlatformUnavailable::{NoController, NvapiNotLoaded, OpenFailed, SeveralGpus};
    let cases = [
        NoController,
        SeveralGpus(2),
        NvapiNotLoaded(NvapiError::LibraryUnavailable),
        OpenFailed(NvapiError::Other(-9)),
    ];
    for why in cases {
        let refused = check_target_write::<Fake>(
            Err(&why),
            |_| panic!("there is no client to ask"),
            || panic!("the policies are not read without a client"),
            175_000,
        );
        assert_eq!(refused, Err(GpuError::not_supported(why.to_string())), "{why}");
    }
}

#[test]
fn without_the_set_call_nothing_is_read_or_written() {
    let refused = check_target_write(
        Ok(Fake { offers_set: false }),
        |fake| fake.offers_set,
        || panic!("the policies are not read without the set call"),
        175_000,
    );
    // The sentence the envelope's write gives for the same case.
    assert_eq!(refused, Err(GpuError::not_supported(NO_SET_CALL)));
}

#[test]
fn a_failed_write_names_the_target() {
    let denied = failed_write(TARGET, NvapiError::NoPermission);
    let what = "the graphics driver answered \"invalid user privilege\" to setting the platform \
                controller's GPU target, as it does to a process that is not elevated";
    assert_eq!(denied, GpuError::AccessDenied { what: what.into() });
    assert_eq!(failed_write(TARGET, NvapiError::Other(-9)), GpuError::vendor_call("NVAPI", -9));
}

/// A backend whose two libraries did not load. `platform` is why it has no
/// platform controller client. It touches no hardware.
fn without_libraries(platform: PlatformUnavailable) -> NvidiaBackend {
    let libs = Libs {
        platform: Err(platform),
        nvml: Err(NvmlError::LibraryUnavailable),
        nvapi: Err(NvapiError::LibraryUnavailable),
    };
    NvidiaBackend::new(std::sync::Arc::new(crate::backend::Shared::new(libs)), 0, None)
}

#[test]
fn the_trait_method_refuses_another_gpu_s_id() {
    let b = without_libraries(PlatformUnavailable::NoController);
    let other = GpuId::new("someone-else");
    assert_eq!(b.write_platform_target(&other, 175_000), Err(GpuError::DeviceNotFound));
}

#[test]
fn the_trait_method_works_out_its_refusals_without_vendor_libraries() {
    use PlatformUnavailable::{NoController, NotOffered, NvapiNotLoaded};
    for why in [NoController, NotOffered, NvapiNotLoaded(NvapiError::LibraryUnavailable)] {
        let b = without_libraries(why.clone());
        let id = b.id().clone();
        for target_mw in [0, 175_000, u32::MAX] {
            let refused = b.write_platform_target(&id, target_mw);
            assert_eq!(refused, Err(GpuError::not_supported(why.to_string())), "{why}");
        }
    }
}

#[test]
fn the_wait_ends_as_soon_as_the_policys_limit_is_seen_to_be_gone() {
    // Still there twice, then gone: two pauses, and no more looks.
    let mut answers = [Some(true), None, Some(false), Some(true)].into_iter();
    let mut pauses = Vec::new();
    let waited = wait_for_the_clear(true, || Look::Limit(answers.next().flatten()), |d| pauses.push(d));
    // `None` (a look that could not read) counted as still there.
    assert_eq!(pauses, [CLEAR_POLL, CLEAR_POLL]);
    assert_eq!(waited, Ok(()));
}

#[test]
fn the_wait_gives_up_after_its_time_when_nothing_is_cleared() {
    let mut looks = 0;
    let mut waited = Duration::ZERO;
    let answer = wait_for_the_clear(true, || { looks += 1; Look::Limit(Some(true)) }, |d| waited += d);
    assert_eq!(answer, Ok(()));
    assert_eq!(waited, CLEAR_WAIT);
    assert_eq!(looks, (CLEAR_WAIT.as_millis() / CLEAR_POLL.as_millis()) as usize);
}

#[test]
fn a_policy_without_a_limit_of_its_own_is_waited_for_a_fixed_time() {
    // Nothing is read; each look only learns whether the libraries closed.
    let mut pauses = Vec::new();
    let mut looks = 0;
    let answer = wait_for_the_clear(false, || { looks += 1; Look::Limit(Some(false)) }, |d| pauses.push(d));
    assert_eq!(answer, Ok(()));
    assert_eq!(pauses.iter().sum::<Duration>(), UNSEEN_CLEAR_WAIT);
    assert!(pauses.iter().all(|pause| *pause == CLEAR_POLL));
    assert_eq!(looks, pauses.len());
}

#[test]
fn the_wait_ends_at_once_when_the_libraries_were_closed_meanwhile() {
    for held in [true, false] {
        let mut answers = [Look::Limit(Some(true)), Look::Limit(None), Look::Closed].into_iter();
        let mut pauses = Vec::new();
        let answer = wait_for_the_clear(held, || answers.next().unwrap(), |d| pauses.push(d));
        assert_eq!(answer, Err(Closed));
        assert_eq!(pauses, [CLEAR_POLL, CLEAR_POLL]);
    }
}

/// The write's wait on a backend whose libraries did not load, as the
/// write reaches it: with the lock as the write left it. A close asked for
/// in the middle of the wait comes back within its limit, at once, and the
/// write answers as a closed backend answers. Both waits: a policy that
/// held a limit (up to two seconds) and one that did not (one second).
#[test]
fn a_close_asked_for_in_the_middle_of_the_wait_comes_back_at_once() {
    use std::sync::mpsc;
    use std::time::Instant;
    for held in [Some(0), None] {
        let b = std::sync::Arc::new(without_libraries(PlatformUnavailable::NoController));
        let (in_wait, waiting) = mpsc::channel();
        let writer = {
            let b = std::sync::Arc::clone(&b);
            std::thread::spawn(move || {
                let libs = b.lock();
                in_wait.send(()).unwrap();
                let begun = Instant::now();
                let answer = b.after_the_set(libs, None, held, sleep);
                (answer, begun.elapsed())
            })
        };
        waiting.recv().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let asked = Instant::now();
        let closed = b.close_within(Duration::from_secs(3));
        let took = asked.elapsed();
        let (answer, waited) = writer.join().unwrap();
        assert!(closed, "{held:?}: the close did not get the lock");
        assert!(took < Duration::from_millis(400), "{held:?}: the close took {took:?}");
        assert!(waited < Duration::from_millis(700), "{held:?}: the write waited {waited:?}");
        assert_eq!(answer, Err(crate::backend::restarting()), "{held:?}");
    }
}

/// How long a close waits for the lock of a backend whose lock eight
/// ordinary callers keep busy, each call lasting 3 ms (sleeping, so no
/// load is made) and the next one asked for at once (a client that loops
/// fresh reads). Whether it closed, and how long it took.
fn close_among_busy_callers() -> (bool, Duration) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    let b = std::sync::Arc::new(without_libraries(PlatformUnavailable::NoController));
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let callers: Vec<_> = (0..8)
        .map(|_| {
            let (b, stop) = (std::sync::Arc::clone(&b), std::sync::Arc::clone(&stop));
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let libs = b.lock();
                    std::thread::sleep(Duration::from_millis(3));
                    drop(libs);
                }
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(50));
    let asked = Instant::now();
    let closed = b.close_within(Duration::from_secs(1));
    let took = asked.elapsed();
    stop.store(true, Ordering::SeqCst);
    for caller in callers {
        caller.join().unwrap();
    }
    assert_eq!(closed, b.is_closed());
    (closed, took)
}

/// Ordinary callers that keep the lock busy do not hold off a close that
/// waits for the lock: it steps in after the calls already queued, every
/// time, and not only when its tries happen to find the lock free.
#[test]
fn a_waiting_close_is_not_starved_by_callers_that_keep_the_lock_busy() {
    let rounds: Vec<(bool, Duration)> = (0..6).map(|_| close_among_busy_callers()).collect();
    eprintln!("the closes waited {rounds:?}");
    for (closed, took) in rounds {
        assert!(closed, "the close never found the lock free in {took:?}");
        assert!(took < Duration::from_millis(80), "the close took {took:?}");
    }
}
