//! Something that is closed for good while others may be using it: the
//! vendor's library of a backend, when Windows is about to stop the display
//! adapter ("The adapter goes away and comes back" in
//! `docs/ARCHITECTURE.md`).
//!
//! [`Closing`] is a lock with a rule for the close. A close waits for the
//! call in flight, but not longer than its limit; every call asked for after
//! it finds the thing closed, whether or not the close got the lock in time.
//! While a close waits, calls that have not queued yet step back, so that
//! callers who ask again and again do not keep the lock from it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// How long an ordinary call steps back before it looks again.
const STEP_BACK: Duration = Duration::from_millis(1);
/// How long a waiting close sleeps between two tries of the lock.
const RETRY: Duration = Duration::from_millis(2);

/// What [`Closing`] guards.
pub trait Close {
    /// True once [`Close::close`] was called.
    fn is_closed(&self) -> bool;
    /// Closes it for good. Closing again does nothing.
    fn close(&mut self);
}

/// A lock over something that can be closed for good.
#[derive(Debug)]
pub struct Closing<T: Close> {
    inner: Mutex<T>,
    /// How many closes are waiting for the lock now.
    waiting: AtomicUsize,
    /// A close was asked for. Never cleared.
    owed: AtomicBool,
}

impl<T: Close> Closing<T> {
    /// Guards `inner`.
    pub fn new(inner: T) -> Self {
        Self { inner: Mutex::new(inner), waiting: AtomicUsize::new(0), owed: AtomicBool::new(false) }
    }

    /// The lock every call takes. Once a close was asked for, what it hands
    /// out is closed. A lock poisoned by a panic is taken all the same.
    pub fn lock(&self) -> MutexGuard<'_, T> {
        while self.waiting.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(STEP_BACK);
        }
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if self.owed.load(Ordering::SeqCst) && !inner.is_closed() {
            inner.close();
        }
        inner
    }

    /// Closes it, waiting at most `limit` for a call in flight. False when
    /// that call did not end in time: the next call that has the lock then
    /// closes it before it does anything else.
    pub fn close_within(&self, limit: Duration) -> bool {
        /// Counts one waiting close for as long as it lives.
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.owed.store(true, Ordering::SeqCst);
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _waiting = Waiting(&self.waiting);
        // A limit too large for the clock is no limit.
        let deadline = Instant::now().checked_add(limit);
        loop {
            match self.inner.try_lock() {
                Ok(mut inner) => {
                    inner.close();
                    return true;
                }
                Err(TryLockError::Poisoned(poisoned)) => {
                    poisoned.into_inner().close();
                    return true;
                }
                Err(TryLockError::WouldBlock) => {}
            }
            let pause = match deadline.map(|at| at.saturating_duration_since(Instant::now())) {
                Some(left) if left.is_zero() => return false,
                Some(left) => left.min(RETRY),
                None => RETRY,
            };
            std::thread::sleep(pause);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::sync::Arc;

    /// Counts how often it was closed.
    #[derive(Default)]
    struct Thing(u32);
    impl Close for Thing {
        fn is_closed(&self) -> bool {
            self.0 > 0
        }
        fn close(&mut self) {
            if self.0 == 0 {
                self.0 = 1;
            }
        }
    }

    #[test]
    fn a_free_lock_is_closed_at_once_and_only_once() {
        let thing = Closing::new(Thing::default());
        assert!(!thing.lock().is_closed());
        assert!(thing.close_within(Duration::ZERO) && thing.close_within(Duration::ZERO));
        assert_eq!(thing.lock().0, 1);
    }

    #[test]
    fn a_close_waits_for_the_call_in_flight_and_gives_up_at_its_limit() {
        let thing = Arc::new(Closing::new(Thing::default()));
        let (held, is_held) = mpsc::channel();
        let (let_go, wait) = mpsc::channel::<()>();
        let user = Arc::clone(&thing);
        let call = std::thread::spawn(move || {
            let inner = user.lock();
            held.send(()).unwrap();
            wait.recv().unwrap();
            // Nothing was closed under the call in flight.
            inner.is_closed()
        });
        is_held.recv().unwrap();
        assert!(!thing.close_within(Duration::from_millis(20)));
        let_go.send(()).unwrap();
        assert!(!call.join().unwrap());
        // The close that gave up is made by the next call.
        assert!(thing.lock().is_closed());
        assert!(thing.close_within(Duration::ZERO));
    }

    #[test]
    fn a_close_goes_before_callers_that_ask_again_and_again() {
        let thing = Arc::new(Closing::new(Thing::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let users: Vec<_> = (0..4)
            .map(|_| {
                let (thing, stop) = (Arc::clone(&thing), Arc::clone(&stop));
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        let _inner = thing.lock();
                        std::thread::sleep(Duration::from_millis(1));
                    }
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(20));
        assert!(thing.close_within(Duration::from_secs(10)));
        stop.store(true, Ordering::SeqCst);
        users.into_iter().for_each(|user| user.join().unwrap());
        assert!(thing.lock().is_closed());
    }

    #[test]
    fn a_panic_in_a_call_does_not_keep_it_open() {
        let thing = Arc::new(Closing::new(Thing::default()));
        let user = Arc::clone(&thing);
        let call = std::thread::spawn(move || {
            let _inner = user.lock();
            panic!("a call failed");
        });
        assert!(call.join().is_err());
        assert!(!thing.lock().is_closed());
        assert!(thing.close_within(Duration::ZERO));
        assert!(thing.lock().is_closed());
    }
}
