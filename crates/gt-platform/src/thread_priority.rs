//! The priority of the calling thread, for the load the service makes while
//! it calibrates the adapter power budget (`docs/ARCHITECTURE.md`, "The
//! calibration", choice 1: threads of the lowest priority in the service's
//! own process).
//!
//! It changes the scheduling priority of the thread that calls it and
//! nothing else: no other thread, no process, no setting that outlasts the
//! thread.

use windows::Win32::System::Threading::{
    GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_IDLE,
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
}
