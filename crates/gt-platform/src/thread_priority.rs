//! The priority of the calling thread, for the load the service makes while
//! it calibrates the adapter power budget (`docs/ARCHITECTURE.md`, "The
//! calibration", choice 1: threads of the lowest priority in the service's
//! own process).
//!
//! It changes the scheduling of the thread that calls it and nothing else:
//! its priority, and whether Windows may run it the power-efficient way
//! (Microsoft Learn, "Quality of Service" and `SetThreadInformation` with
//! `ThreadPowerThrottling`). No other thread, no process, no setting that
//! outlasts the thread.

use windows::Win32::System::Threading::{
    GetCurrentThread, GetThreadInformation, GetThreadPriority, SetThreadInformation,
    SetThreadPriority, ThreadPowerThrottling, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
    THREAD_PRIORITY_IDLE,
};

/// The lowest priority Windows gives a thread of a process of an ordinary
/// priority class (`THREAD_PRIORITY_IDLE`), as Windows numbers it.
pub const LOWEST_THREAD_PRIORITY: i32 = THREAD_PRIORITY_IDLE.0;

/// Gives the calling thread the lowest priority Windows has
/// ([`LOWEST_THREAD_PRIORITY`]), so that whatever else the machine does
/// comes first. Only this thread is changed, for as long as it lives. `Err`
/// is a sentence that says why Windows refused.
pub fn set_current_thread_lowest() -> Result<(), String> {
    // SAFETY: `GetCurrentThread` returns a pseudo handle that needs no
    // closing and is valid for as long as the calling thread runs, which
    // covers this call; `SetThreadPriority` reads only its two arguments.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE) }
        .map_err(|error| format!("Windows refused to lower the thread's priority: {error}"))
}

/// The calling thread's priority as Windows numbers it. Only reads.
pub fn current_thread_priority() -> i32 {
    // SAFETY: as in `set_current_thread_lowest`, the pseudo handle is valid
    // for the calling thread; `GetThreadPriority` only reads.
    unsafe { GetThreadPriority(GetCurrentThread()) }
}

/// The size of the throttling state, as the calls take it.
const STATE_SIZE: u32 = std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32;

/// Says for the calling thread that Windows is **not** to throttle its
/// execution speed: `ThreadPowerThrottling` with the execution-speed bit in
/// the control mask and none in the state mask, which Microsoft Learn
/// documents as "always high QoS". Without it, Windows may treat a
/// service's busy thread as background work and keep it on the efficient
/// cores at a low speed. Its priority is not changed. Only this thread is
/// changed, for as long as it lives. `Err` is a sentence that says why
/// Windows refused.
pub fn set_current_thread_not_throttled() -> Result<(), String> {
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the pseudo handle of the calling thread is valid for this
    // call; `state` is a live, properly sized THREAD_POWER_THROTTLING_STATE
    // that Windows only reads.
    unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            std::ptr::from_ref(&state).cast(),
            STATE_SIZE,
        )
    }
    .map_err(|error| {
        format!("Windows refused to exempt the thread from power throttling: {error}")
    })
}

/// The calling thread's power-throttling state as Windows gives it back:
/// `(control mask, state mask)`. After [`set_current_thread_not_throttled`]
/// the control mask holds [`THREAD_POWER_THROTTLING_EXECUTION_SPEED`] and
/// the state mask does not. `Err` when Windows does not give it. Only reads.
pub fn current_thread_throttling() -> Result<(u32, u32), String> {
    let mut state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    };
    // SAFETY: the pseudo handle of the calling thread is valid for this
    // call; `state` is a live, properly sized out buffer.
    unsafe {
        GetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            std::ptr::from_mut(&mut state).cast(),
            STATE_SIZE,
        )
    }
    .map_err(|error| format!("Windows did not give the thread's power throttling: {error}"))?;
    Ok((state.ControlMask, state.StateMask))
}

/// Whether a `(control mask, state mask)` pair says "never throttle the
/// execution speed". Pure.
pub fn is_not_throttled((control, state): (u32, u32)) -> bool {
    control & THREAD_POWER_THROTTLING_EXECUTION_SPEED != 0
        && state & THREAD_POWER_THROTTLING_EXECUTION_SPEED == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calling_thread_and_only_it_gets_the_lowest_priority() {
        // On a thread of its own, which ends with the test: nothing else in
        // the test process is touched, and the thread does no work.
        let before = current_thread_priority();
        let lowered = std::thread::spawn(|| {
            let was = current_thread_priority();
            let outcome = set_current_thread_lowest();
            (was, outcome, current_thread_priority())
        })
        .join()
        .unwrap();
        let (was, outcome, now) = lowered;
        assert_eq!(outcome, Ok(()));
        assert_eq!(now, LOWEST_THREAD_PRIORITY);
        assert_ne!(was, LOWEST_THREAD_PRIORITY);
        assert_eq!(current_thread_priority(), before, "the test's own thread is as it was");
    }

    #[test]
    fn the_calling_thread_is_exempted_from_throttling_and_reads_back_so() {
        // On an idle thread of its own: nothing is made busy, and only that
        // thread is changed.
        let (set, read) = std::thread::spawn(|| {
            (set_current_thread_not_throttled(), current_thread_throttling())
        })
        .join()
        .unwrap();
        assert_eq!(set, Ok(()));
        let read = read.expect("Windows gives the state back");
        assert!(is_not_throttled(read), "{read:?}");
        assert!(!is_not_throttled((0, 0)));
        assert!(!is_not_throttled((1, 1)));
    }
}
