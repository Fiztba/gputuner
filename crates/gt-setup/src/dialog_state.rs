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

use crate::words::{PageKind, CANCEL, COPY_DETAILS, PROCEED};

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
}

/// The dialog's pages and which of them is on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogState {
    /// The kind of every page built, in order; a page's place here is its
    /// index.
    kinds: Vec<PageKind>,
    /// The page on screen, once Windows has said so.
    shown: Option<usize>,
    /// The page Windows was asked to move to and has not reported yet.
    pending: Option<usize>,
    /// Whether the question has been answered.
    answered: bool,
    /// The preview: every click closes, nothing is answered.
    preview: bool,
}

impl DialogState {
    /// The state before the dialog appears with its first page, of
    /// `first`'s kind.
    pub fn new(first: PageKind, preview: bool) -> Self {
        Self { kinds: vec![first], shown: None, pending: Some(0), answered: false, preview }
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
    pub fn take_next<T>(
        &mut self,
        queue: &mut VecDeque<T>,
        kind_of: impl Fn(&T) -> PageKind,
    ) -> Option<(usize, T)> {
        if !self.may_move() {
            return None;
        }
        let page = queue.pop_front()?;
        self.kinds.push(kind_of(&page));
        let index = self.kinds.len() - 1;
        self.pending = Some(index);
        Some((index, page))
    }

    /// What a click on the button `id` does, judged by the page on screen.
    pub fn on_click(&mut self, id: i32) -> Click {
        if self.preview {
            return Click::Close;
        }
        match self.shown_kind() {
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
            Some(PageKind::End) => {
                if id == COPY_DETAILS {
                    Click::CopyDetails
                } else {
                    Click::Close
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::CLOSE;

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

    #[test]
    fn in_the_preview_every_click_closes() {
        let mut state = DialogState::new(PageKind::Working, true);
        state.on_shown();
        assert_eq!(state.on_click(CLOSE), Click::Close);
    }
}
