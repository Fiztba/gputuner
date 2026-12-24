//! A vendor's library that a backend can do without: held while it answers,
//! given back when it stops, and started again after a while ("AMD GPUs" in
//! `docs/ARCHITECTURE.md`).
//!
//! That it is missing is no reason to repeat the discovery, which opens
//! every vendor's libraries again. So [`Library`] starts it again by itself,
//! at a sampling pass, and [`LibraryError::again`] says when. Kept inside
//! [`crate::closing::Closing`], it is closed for good with the adapter.

use std::time::{Duration, Instant};

use crate::closing::Close;

/// How long after a failure a library is started again: three times, then
/// not before the next discovery.
pub const RETRY_AFTER: [Duration; 3] =
    [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(60)];
/// After how many failed readings in a row, by any GPU, it is started anew.
const FAILURES: u32 = 10;

/// When a library that is not there is started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// Not by this backend.
    Never,
    /// After a while, a few times.
    Later,
    /// At the next pass, as often as it takes: it waits for something that
    /// is cheap to ask about. One that is running and answers with this has
    /// to be given back at once.
    NextPass,
}

/// Why a library gives no answer.
pub trait LibraryError: Clone {
    /// It was closed because the adapter is about to stop.
    fn closed() -> Self;
    /// When to start it again.
    fn again(&self) -> Again;
}

/// The library, or why there is none.
enum State<L, E> {
    Started(L),
    /// Not started, and when to try again.
    Not(E, Option<Instant>),
}

/// Starts the library.
pub type Start<L, E> = Box<dyn Fn() -> Result<L, E> + Send>;

/// One vendor's library, which every backend of a discovery shares.
pub struct Library<L, E> {
    state: State<L, E>,
    start: Start<L, E>,
    retry_after: [Duration; 3],
    /// Starts tried again since the library last gave a reading.
    retries: usize,
    /// Readings that failed since then.
    failures: u32,
    /// Closed for good.
    closed: bool,
}

impl<L, E: LibraryError> Library<L, E> {
    /// Starts the library with `start`, now and whenever it is due again.
    pub fn new(start: Start<L, E>, retry_after: [Duration; 3]) -> Self {
        let state = State::Not(E::closed(), None);
        let mut library =
            Self { state, start, retry_after, retries: 0, failures: 0, closed: false };
        library.start_now();
        library
    }

    fn start_now(&mut self) {
        self.failures = 0;
        match (self.start)() {
            Ok(started) => self.state = State::Started(started),
            Err(why) => self.let_go(why),
        }
    }

    /// Gives the library back because of `why`.
    fn let_go(&mut self, why: E) {
        let again = match why.again() {
            Again::Never => None,
            Again::Later => self.retry_after.get(self.retries).map(|wait| Instant::now() + *wait),
            Again::NextPass => {
                self.retries = 0;
                Some(Instant::now())
            }
        };
        self.state = State::Not(why, again);
    }

    /// The library, when it is running.
    pub fn get(&self) -> Result<&L, E> {
        match &self.state {
            State::Started(started) => Ok(started),
            State::Not(why, _) => Err(why.clone()),
        }
    }

    /// One reading at a sampling pass. Starts the library again when that is
    /// due, and gives back one that has stopped answering.
    pub fn pass<T>(&mut self, read: impl FnOnce(&L) -> Result<T, E>) -> Result<T, E> {
        if let State::Not(why, Some(at)) = &self.state {
            if Instant::now() >= *at {
                if why.again() == Again::Later {
                    self.retries += 1;
                }
                self.start_now();
            }
        }
        let read = match &self.state {
            State::Started(started) => read(started),
            State::Not(why, _) => return Err(why.clone()),
        };
        match &read {
            Ok(_) => (self.failures, self.retries) = (0, 0),
            Err(why) => {
                self.failures += 1;
                if self.failures >= FAILURES || why.again() == Again::NextPass {
                    self.let_go(why.clone());
                }
            }
        }
        read
    }
}

impl<L, E: LibraryError> Close for Library<L, E> {
    fn is_closed(&self) -> bool {
        self.closed
    }

    fn close(&mut self) {
        self.closed = true;
        self.state = State::Not(E::closed(), None);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Why {
        Missing,
        Broken,
        Waiting,
        Closed,
    }

    impl LibraryError for Why {
        fn closed() -> Self {
            Self::Closed
        }
        fn again(&self) -> Again {
            match self {
                Self::Missing | Self::Closed => Again::Never,
                Self::Broken => Again::Later,
                Self::Waiting => Again::NextPass,
            }
        }
    }

    /// What a start gives, how often one was asked for, and how many of the
    /// started ones were given back.
    #[derive(Default)]
    struct Hand {
        refuse: Option<Why>,
        started: u32,
        dropped: u32,
    }

    struct Fake(Arc<Mutex<Hand>>);
    impl Drop for Fake {
        fn drop(&mut self) {
            self.0.lock().unwrap().dropped += 1;
        }
    }

    fn library(refuse: Option<Why>, wait: Duration) -> (Library<Fake, Why>, Arc<Mutex<Hand>>) {
        let hand = Arc::new(Mutex::new(Hand { refuse, ..Hand::default() }));
        let kept = Arc::clone(&hand);
        let start = move || {
            let mut hand = kept.lock().unwrap();
            hand.started += 1;
            hand.refuse.map_or_else(|| Ok(Fake(Arc::clone(&kept))), Err)
        };
        (Library::new(Box::new(start), [wait; 3]), hand)
    }

    fn counts(hand: &Mutex<Hand>) -> (u32, u32) {
        let hand = hand.lock().unwrap();
        (hand.started, hand.dropped)
    }

    #[test]
    fn one_that_is_not_there_is_not_looked_for_again() {
        let (mut library, hand) = library(Some(Why::Missing), Duration::ZERO);
        for _ in 0..20 {
            assert_eq!(library.pass(|_| Ok(1)), Err(Why::Missing));
        }
        assert_eq!(counts(&hand), (1, 0));
        assert!(!library.is_closed());
    }

    #[test]
    fn one_that_fails_is_tried_three_times_more_and_not_before_its_time() {
        let (mut library, hand) = library(Some(Why::Broken), Duration::ZERO);
        for _ in 0..20 {
            assert_eq!(library.pass(|_| Ok(1)), Err(Why::Broken));
        }
        assert_eq!(counts(&hand), (4, 0));
        let (mut library, hand) = super::tests::library(Some(Why::Broken), Duration::from_secs(3600));
        (0..20).for_each(|_| assert!(library.pass(|_| Ok(1)).is_err()));
        assert_eq!(counts(&hand), (1, 0));
    }

    #[test]
    fn one_that_waits_is_asked_for_at_every_pass_and_uses_up_no_try() {
        // The waiting time is for failures: it does not hold this up.
        let (mut library, hand) = library(Some(Why::Waiting), Duration::from_secs(3600));
        for _ in 0..50 {
            assert_eq!(library.pass(|_| Ok(1)), Err(Why::Waiting));
        }
        assert_eq!(counts(&hand), (51, 0));
        hand.lock().unwrap().refuse = None;
        assert_eq!(library.pass(|_| Ok(7)), Ok(7));
        assert_eq!(counts(&hand), (52, 0));
    }

    #[test]
    fn one_that_has_to_be_given_back_goes_in_the_same_pass() {
        let (mut library, hand) = library(None, Duration::from_secs(3600));
        assert_eq!(library.pass(|_| Ok(1)), Ok(1));
        assert_eq!(library.pass(|_| Err::<u8, _>(Why::Waiting)), Err(Why::Waiting));
        assert_eq!(counts(&hand), (1, 1));
        assert!(library.get().is_err());
        assert_eq!(library.pass(|_| Ok(2)), Ok(2));
        assert_eq!(counts(&hand), (2, 1));
    }

    #[test]
    fn one_that_stops_answering_is_started_anew() {
        let (mut library, hand) = library(None, Duration::ZERO);
        let broken = Cell::new(true);
        let seen = RefCell::new(Vec::new());
        let mut pass = |times: u32| {
            for _ in 0..times {
                let read = library.pass(|_| if broken.get() { Err(Why::Broken) } else { Ok(()) });
                seen.borrow_mut().push(read.is_ok());
            }
        };
        pass(9);
        assert_eq!(counts(&hand), (1, 0));
        // A reading in between begins the count anew.
        broken.set(false);
        pass(1);
        broken.set(true);
        pass(9);
        assert_eq!(counts(&hand), (1, 0));
        pass(1);
        assert_eq!(counts(&hand), (1, 1));
        broken.set(false);
        pass(1);
        assert_eq!(counts(&hand), (2, 1));
        assert_eq!(seen.borrow().iter().filter(|ok| **ok).count(), 2);
        // One that never answers again is given up after three more starts.
        broken.set(true);
        pass(100);
        assert_eq!(counts(&hand), (5, 5));
    }

    #[test]
    fn one_that_is_closed_stays_closed() {
        for refuse in [None, Some(Why::Broken), Some(Why::Waiting)] {
            let (mut library, hand) = library(refuse, Duration::ZERO);
            let before = counts(&hand).0;
            library.close();
            library.close();
            assert!(library.is_closed());
            for _ in 0..20 {
                assert_eq!(library.pass(|_| Ok(1)), Err(Why::Closed));
            }
            assert_eq!(counts(&hand), (before, u32::from(refuse.is_none())));
        }
    }
}
