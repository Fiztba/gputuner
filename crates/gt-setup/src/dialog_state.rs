//! The decisions of the setup's dialog, apart from Windows, so that they
//! can be tested without showing anything: which page is on screen, what a
//! click on which button does on which page, and when the next page may be
//! taken.
//!
//! The task dialog moves to a new page asynchronously: after
//! `TDM_NAVIGATE_PAGE` the page on screen is still the old one until
//! Windows reports `TDN_NAVIGATED` (`TDN_CREATED` for the first page). So
//! every click is judged against the page that is *shown*, which changes
//! only on those two notifications, never against the page last asked
//! for; and no further page is taken while a move is under way.
//! [`crate::dialog`] drives this state from its callback.

use std::collections::VecDeque;

use crate::steps::Ending;
use crate::words::{Page, PageKind, CANCEL, COPY_DETAILS, OPEN, PROCEED};

/// What the dialog does with a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// Nothing; the dialog stays open (`S_FALSE`).
    Refuse,
    /// The person chose to go ahead: answer yes, disable the question's
    /// buttons, keep the dialog open.
    Proceed,
    /// The person cancelled (Cancel, Escape, the close button): answer no
    /// and close.
    Cancel,
    /// Put the details on the clipboard and keep the dialog open.
    CopyDetails,
    /// Let the click close the dialog (`S_OK`).
    Close,
    /// Open GPUTuner: note the choice for the steps and let the click close
    /// the dialog (`S_OK`). The steps, not the dialog, then ask the shell.
    Open,
}

/// What the steps and the dialog's thread exchange ([`crate::dialog`] keeps
/// it behind a mutex): the pages asked for, the answer, how the end page
/// was left, whether the dialog has ended, why it could not be shown. One
/// exchange serves dialog after dialog: a page shown after an end page has
/// closed the dialog (the page that says the window could not be opened)
/// starts a new one, which begins with [`Exchange::start_dialog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exchange<T> {
    /// The pages the steps want shown next, in order.
    pub requests: VecDeque<T>,
    /// The answer to the question, once given.
    pub answer: Option<bool>,
    /// Open GPUTuner was what closed the end page.
    pub open: bool,
    /// The steps want the dialog to end without an end page.
    pub finish: bool,
    /// The dialog has ended (or never started).
    pub closed: bool,
    /// Why the dialog could not be shown, when it could not. Kept across
    /// dialogs: once it is set, no task dialog is tried again.
    pub error: Option<String>,
}

impl<T> Default for Exchange<T> {
    fn default() -> Self {
        Self {
            requests: VecDeque::new(),
            answer: None,
            open: false,
            finish: false,
            closed: false,
            error: None,
        }
    }
}

impl<T> Exchange<T> {
    /// A new dialog starts: nothing of the last one counts for it, no page
    /// is waiting, nothing is answered or chosen, and it has not ended.
    /// Only why a dialog could not be shown stays.
    pub fn start_dialog(&mut self) {
        let error = self.error.take();
        *self = Self { error, ..Self::default() };
    }

    /// How the end page was left, once the dialog has ended.
    pub fn ending(&self) -> Ending {
        if self.open {
            Ending::Open
        } else {
            Ending::Closed
        }
    }
}

/// What the state needs to know of a page: its kind, and whether it has the
/// Open GPUTuner button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// The page's kind.
    pub kind: PageKind,
    /// Whether the page has the Open GPUTuner button ([`OPEN`]).
    pub offers_open: bool,
}

impl Shape {
    /// The shape of `page`.
    pub fn of(page: &Page) -> Self {
        Self { kind: page.kind, offers_open: page.buttons.iter().any(|button| button.id == OPEN) }
    }
}

impl From<PageKind> for Shape {
    /// A page of `kind` without the Open GPUTuner button.
    fn from(kind: PageKind) -> Self {
        Self { kind, offers_open: false }
    }
}

/// The dialog's pages and which of them is on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogState {
    /// The kind of every page built, in order; a page's place here is its
    /// index.
    kinds: Vec<PageKind>,
    /// For every page built, by the same index, whether it has the Open
    /// GPUTuner button.
    offers_open: Vec<bool>,
    /// The page on screen, once Windows has said so.
    shown: Option<usize>,
    /// The page Windows was asked to move to and has not reported yet.
    pending: Option<usize>,
    /// Whether the question has been answered.
    answered: bool,
    /// The preview: every click closes, nothing is answered.
    preview: bool,
    /// The dialog is ending from the page that shows while the setup works.
    finishing: bool,
}

impl DialogState {
    /// The state before the dialog appears with its first page, of
    /// `first`'s shape (a [`PageKind`] for a page without Open GPUTuner).
    pub fn new(first: impl Into<Shape>, preview: bool) -> Self {
        let first = first.into();
        Self {
            kinds: vec![first.kind],
            offers_open: vec![first.offers_open],
            shown: None,
            pending: Some(0),
            answered: false,
            preview,
            finishing: false,
        }
    }

    /// Windows reports that the page asked for last is on screen
    /// (`TDN_CREATED`, `TDN_NAVIGATED`). Returns its index and kind.
    pub fn on_shown(&mut self) -> Option<(usize, PageKind)> {
        let index = self.pending.take()?;
        self.shown = Some(index);
        Some((index, self.kinds[index]))
    }

    /// The index of the page on screen.
    pub fn shown(&self) -> Option<usize> {
        self.shown
    }

    /// The kind of the page on screen.
    pub fn shown_kind(&self) -> Option<PageKind> {
        self.shown.map(|index| self.kinds[index])
    }

    /// Whether a new page may be taken now: a page is on screen and no
    /// move is under way.
    pub fn may_move(&self) -> bool {
        self.shown.is_some() && self.pending.is_none()
    }

    /// Takes the next page from `queue` when a move may start, notes it as
    /// the page asked for, and returns it with its index; `None` otherwise
    /// (the queue is left as it is).
    pub fn take_next<T, S: Into<Shape>>(
        &mut self,
        queue: &mut VecDeque<T>,
        shape_of: impl Fn(&T) -> S,
    ) -> Option<(usize, T)> {
        if !self.may_move() {
            return None;
        }
        let page = queue.pop_front()?;
        let shape = shape_of(&page).into();
        self.kinds.push(shape.kind);
        self.offers_open.push(shape.offers_open);
        let index = self.kinds.len() - 1;
        self.pending = Some(index);
        Some((index, page))
    }

    /// The steps are done and want the dialog to end without an end page.
    /// `true` when it may end now: the page that shows while the setup works
    /// is on screen and no move is under way; the click that closes it then
    /// counts. `false` otherwise, and nothing changes.
    pub fn finish(&mut self) -> bool {
        if !self.may_move() || self.shown_kind() != Some(PageKind::Working) {
            return false;
        }
        self.finishing = true;
        true
    }

    /// What a click on the button `id` does, judged by the page on screen.
    pub fn on_click(&mut self, id: i32) -> Click {
        if self.preview {
            return Click::Close;
        }
        match self.shown_kind() {
            // The steps are done: the dialog's own click ends it.
            Some(PageKind::Working) if self.finishing => Click::Close,
            // Nothing on screen yet, or the page that shows while the setup
            // works: nothing closes the dialog.
            None | Some(PageKind::Working) => Click::Refuse,
            Some(PageKind::Question) => {
                if self.answered {
                    return Click::Refuse;
                }
                match id {
                    PROCEED => {
                        self.answered = true;
                        Click::Proceed
                    }
                    CANCEL => {
                        self.answered = true;
                        Click::Cancel
                    }
                    _ => Click::Refuse,
                }
            }
            Some(PageKind::End) => match id {
                COPY_DETAILS => Click::CopyDetails,
                // Only an end page that has the button offers it: a click
                // on a button that is not on the page on screen is refused.
                OPEN if self.shown.is_some_and(|index| self.offers_open[index]) => Click::Open,
                OPEN => Click::Refuse,
                _ => Click::Close,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::{Installed, CLOSE};

    /// A state whose first page, of `kind`, is on screen.
    fn showing(kind: PageKind) -> DialogState {
        let mut state = DialogState::new(kind, false);
        assert_eq!(state.on_shown(), Some((0, kind)));
        state
    }

    fn kinds(list: &[PageKind]) -> VecDeque<PageKind> {
        list.iter().copied().collect()
    }

    #[test]
    fn a_click_on_the_working_page_never_closes() {
        let mut state = showing(PageKind::Working);
        for id in [CLOSE, CANCEL, PROCEED, COPY_DETAILS, 0, 9999] {
            assert_eq!(state.on_click(id), Click::Refuse, "{id}");
        }
    }

    #[test]
    fn the_dialog_ends_from_the_working_page_only_once_the_steps_are_done() {
        let mut state = showing(PageKind::Question);
        // Not from the question, and not while the working page is on its way.
        assert!(!state.finish());
        assert_eq!(state.on_click(PROCEED), Click::Proceed);
        state.take_next(&mut kinds(&[PageKind::Working]), |kind| *kind);
        assert!(!state.finish());
        state.on_shown();
        assert_eq!(state.on_click(CLOSE), Click::Refuse);
        assert!(state.finish());
        assert_eq!(state.on_click(CLOSE), Click::Close);
        // An end page is left by the person.
        assert!(!showing(PageKind::End).finish());
    }

    #[test]
    fn close_on_the_working_page_stays_refused_while_the_end_page_is_on_its_way() {
        let mut state = showing(PageKind::Question);
        assert_eq!(state.on_click(PROCEED), Click::Proceed);
        let mut queue = kinds(&[PageKind::Working, PageKind::End]);
        assert_eq!(state.take_next(&mut queue, |kind| *kind), Some((1, PageKind::Working)));
        state.on_shown();
        assert_eq!(state.take_next(&mut queue, |kind| *kind), Some((2, PageKind::End)));
        // Asked for, not yet on screen: the working page is what shows.
        assert_eq!(state.shown_kind(), Some(PageKind::Working));
        assert_eq!(state.on_click(CLOSE), Click::Refuse);
        assert_eq!(state.on_shown(), Some((2, PageKind::End)));
        assert_eq!(state.on_click(CLOSE), Click::Close);
    }

    #[test]
    fn nothing_closes_before_the_first_page_is_on_screen() {
        let mut state = DialogState::new(PageKind::End, false);
        assert_eq!(state.on_click(CLOSE), Click::Refuse);
        assert!(!state.may_move());
    }

    #[test]
    fn cancel_or_escape_on_the_question_answers_no() {
        let mut state = showing(PageKind::Question);
        // Escape and the close button arrive as IDCANCEL, the Cancel id.
        assert_eq!(state.on_click(CANCEL), Click::Cancel);
    }

    #[test]
    fn after_install_is_clicked_further_clicks_are_refused() {
        let mut state = showing(PageKind::Question);
        assert_eq!(state.on_click(PROCEED), Click::Proceed);
        assert_eq!(state.on_click(PROCEED), Click::Refuse);
        assert_eq!(state.on_click(CANCEL), Click::Refuse);
    }

    #[test]
    fn copy_details_keeps_the_dialog_open() {
        let mut state = showing(PageKind::End);
        assert_eq!(state.on_click(COPY_DETAILS), Click::CopyDetails);
        assert_eq!(state.on_click(COPY_DETAILS), Click::CopyDetails);
        assert_eq!(state.on_click(CLOSE), Click::Close);
    }

    #[test]
    fn two_requests_in_a_row_are_both_shown_in_order() {
        let mut state = showing(PageKind::Question);
        let mut queue = kinds(&[PageKind::Working, PageKind::End]);
        assert_eq!(state.take_next(&mut queue, |kind| *kind), Some((1, PageKind::Working)));
        // A move is under way: the next request waits.
        assert_eq!(state.take_next(&mut queue, |kind| *kind), None);
        assert_eq!(queue.len(), 1);
        assert_eq!(state.on_shown(), Some((1, PageKind::Working)));
        assert_eq!(state.take_next(&mut queue, |kind| *kind), Some((2, PageKind::End)));
        assert_eq!(state.on_shown(), Some((2, PageKind::End)));
        assert!(queue.is_empty());
        // A notification without a move asked for changes nothing.
        assert_eq!(state.on_shown(), None);
        assert_eq!(state.shown(), Some(2));
    }

    /// The shape of the setup's last page when the build has the window.
    fn done_with_open() -> Shape {
        Shape::of(&crate::words::done(String::new(), &[], Installed::WithShortcut, false, false))
    }

    #[test]
    fn open_on_the_done_page_with_the_window_is_the_choice_and_closes() {
        let mut state = DialogState::new(done_with_open(), false);
        assert_eq!(state.on_shown(), Some((0, PageKind::End)));
        assert_eq!(state.on_click(OPEN), Click::Open);
        // Escape and the close button arrive as IDCANCEL: closed, not open.
        let mut state = DialogState::new(done_with_open(), false);
        state.on_shown();
        assert_eq!(state.on_click(CANCEL), Click::Close);
        assert_eq!(state.on_click(CLOSE), Click::Close);
    }

    #[test]
    fn open_is_refused_on_a_page_that_does_not_offer_it() {
        let without = crate::words::done(String::new(), &[], Installed::WithoutWindow, true, false);
        assert!(!Shape::of(&without).offers_open);
        // A missing shortcut, or warnings, add Copy details; Open stays.
        let missing = Installed::WithoutShortcut { missing: "not there".into() };
        assert!(Shape::of(&crate::words::done(String::new(), &[], missing, false, false)).offers_open);
        let warned = ["a warning".to_owned()];
        let warned = crate::words::done(String::new(), &warned, Installed::WithShortcut, false, false);
        assert!(Shape::of(&warned).offers_open);
        assert!(!Shape::of(&crate::words::failed(String::new())).offers_open);
        let mut state = showing(PageKind::End);
        assert_eq!(state.on_click(OPEN), Click::Refuse);
        let mut state = showing(PageKind::Question);
        assert_eq!(state.on_click(OPEN), Click::Refuse);
    }

    #[test]
    fn open_is_judged_by_the_page_on_screen_not_the_one_on_its_way() {
        // The working page is on screen and the done page with Open has
        // been asked for: Open is refused until Windows reports it shown.
        let mut state = showing(PageKind::Question);
        assert_eq!(state.on_click(PROCEED), Click::Proceed);
        let mut queue: VecDeque<Shape> = [Shape::from(PageKind::Working), done_with_open()].into();
        state.take_next(&mut queue, |shape| *shape);
        state.on_shown();
        assert_eq!(state.take_next(&mut queue, |shape| *shape).map(|(index, _)| index), Some(2));
        assert_eq!(state.on_click(OPEN), Click::Refuse);
        assert_eq!(state.on_shown(), Some((2, PageKind::End)));
        assert_eq!(state.on_click(OPEN), Click::Open);
        // And the other way round: a page with Open on screen, one without
        // on its way (the preview's order), still offers it until replaced.
        let mut state = DialogState::new(done_with_open(), false);
        state.on_shown();
        let mut queue: VecDeque<PageKind> = [PageKind::End].into();
        state.take_next(&mut queue, |kind| *kind);
        assert_eq!(state.on_click(OPEN), Click::Open);
        state.on_shown();
        assert_eq!(state.on_click(OPEN), Click::Refuse);
    }

    #[test]
    fn the_dialog_after_a_failed_open_begins_clean() {
        // The first dialog: the question answered, the done page left with
        // Open GPUTuner, the dialog ended, and a page left over in the queue.
        let mut exchange: Exchange<PageKind> = Exchange::default();
        exchange.answer = Some(true);
        exchange.open = true;
        exchange.finish = true;
        exchange.closed = true;
        exchange.requests.push_back(PageKind::End);
        assert_eq!(exchange.ending(), Ending::Open);
        // The page that says the window could not be opened starts a new
        // dialog: nothing of the first one carries over.
        exchange.start_dialog();
        assert_eq!(exchange, Exchange::default());
        assert_eq!(exchange.ending(), Ending::Closed);
        assert!(!exchange.closed);
        // Its state: nothing on screen yet, no navigation under way beyond
        // the first page itself (index 0, until TDN_CREATED), no move may
        // start, and no click counts before that page is shown.
        let not_opened = Shape::of(&crate::words::not_opened(String::new(), &[], None));
        assert!(!not_opened.offers_open);
        let mut state = DialogState::new(not_opened, false);
        assert_eq!(state.shown(), None);
        assert!(!state.may_move());
        assert_eq!(state.take_next(&mut exchange.requests, |kind| *kind), None);
        assert_eq!(state.on_click(OPEN), Click::Refuse);
        assert_eq!(state.on_click(CLOSE), Click::Refuse);
        assert_eq!(state.on_shown(), Some((0, PageKind::End)));
        assert!(state.may_move());
        // Open is not on this page: refused; Close closes.
        assert_eq!(state.on_click(OPEN), Click::Refuse);
        assert_eq!(state.on_click(CLOSE), Click::Close);
    }

    #[test]
    fn why_a_dialog_could_not_be_shown_stays_across_dialogs() {
        let mut exchange: Exchange<PageKind> = Exchange::default();
        exchange.error = Some("TaskDialogIndirect failed".into());
        exchange.closed = true;
        exchange.start_dialog();
        assert_eq!(exchange.error.as_deref(), Some("TaskDialogIndirect failed"));
        assert!(!exchange.closed);
    }

    #[test]
    fn in_the_preview_every_click_closes() {
        let mut state = DialogState::new(PageKind::Working, true);
        state.on_shown();
        assert_eq!(state.on_click(CLOSE), Click::Close);
    }
}
