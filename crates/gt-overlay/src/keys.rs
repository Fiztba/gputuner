//! The keys of a profile's shortcut, as the user's file holds them:
//! "Ctrl+Shift+1".
//!
//! A shortcut is taken for the whole of Windows, so only what no other
//! program is likely to need is accepted. The window's page has the same
//! rules (`ShortcutKeys.cs`):
//!
//! - Ctrl+Shift or Alt+Shift with a letter, a digit or a function key;
//! - Ctrl+Alt, with or without Shift, with a function key alone: with a
//!   letter or a digit it types characters on many keyboards;
//! - F13 to F24 by themselves, which only programmable keyboards have.
//!
//! F12 is the debugger's and the Windows key is Windows' (Microsoft Learn,
//! `RegisterHotKey`).

use std::fmt;

/// The virtual key of F1; F24 is 23 further.
const F1: u32 = 0x70;

/// One shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keys {
    /// With Ctrl.
    pub ctrl: bool,
    /// With Alt.
    pub alt: bool,
    /// With Shift.
    pub shift: bool,
    /// The virtual key pressed with them.
    pub key: u32,
}

impl Keys {
    /// The shortcut `text` names; `None` for anything that is not accepted.
    pub fn of(text: &str) -> Option<Self> {
        let mut keys = Self { ctrl: false, alt: false, shift: false, key: 0 };
        let (with, key) = text.rsplit_once('+').unwrap_or(("", text));
        for part in with.split('+').filter(|_| !with.is_empty()) {
            let held = match part {
                "Ctrl" => &mut keys.ctrl,
                "Alt" => &mut keys.alt,
                "Shift" => &mut keys.shift,
                _ => return None,
            };
            if std::mem::replace(held, true) {
                return None;
            }
        }
        keys.key = match key.as_bytes() {
            [one @ (b'A'..=b'Z' | b'0'..=b'9')] => u32::from(*one),
            [b'F', number @ ..] if number.first() != Some(&b'0') => {
                let number: u32 = std::str::from_utf8(number).ok()?.parse().ok()?;
                (1..=24).contains(&number).then_some(F1 + number - 1)?
            }
            _ => return None,
        };
        keys.accepted().then_some(keys)
    }

    /// The number of the function key, when it is one.
    fn function(&self) -> Option<u32> {
        (F1..F1 + 24).contains(&self.key).then(|| self.key - F1 + 1)
    }

    fn accepted(&self) -> bool {
        let function = self.function();
        if function == Some(12) {
            return false;
        }
        match (self.ctrl, self.alt, self.shift) {
            (true, false, true) | (false, true, true) => true,
            (true, true, _) => function.is_some(),
            (false, false, false) => function.is_some_and(|number| number >= 13),
            _ => false,
        }
    }
}

impl fmt::Display for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            f.write_str(if held { name } else { "" })?;
        }
        match self.function() {
            Some(number) => write!(f, "F{number}"),
            None => write!(f, "{}", char::from_u32(self.key).unwrap_or('?')),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_accepted_reads_back_as_it_was_written() {
        for text in [
            "Ctrl+Shift+1", "Alt+Shift+Q", "Ctrl+Shift+F11", "Ctrl+Alt+F5", "Ctrl+Alt+Shift+F1",
            "F13", "F24",
        ] {
            assert_eq!(Keys::of(text).map(|keys| keys.to_string()).as_deref(), Some(text));
        }
        let keys = Keys::of("Ctrl+Shift+F10").unwrap();
        assert_eq!((keys.ctrl, keys.alt, keys.shift, keys.key), (true, false, true, 0x79));
    }

    #[test]
    fn what_another_program_needs_is_not_accepted() {
        for text in [
            "", "+", "1", "A", "F5", "F12", "Ctrl+1", "Shift+A", "Alt+F4", "Ctrl+Shift+F12",
            "Ctrl+Alt+Q", "Ctrl+Alt+Shift+Q", "Win+Shift+1", "Ctrl+Ctrl+Shift+1", "Ctrl+Shift+",
            "Ctrl+Shift+F0", "Ctrl+Shift+F01", "Ctrl+Shift+F25", "Ctrl+Shift+a",
            "ctrl+shift+1", "Ctrl+Shift+Tab",
        ] {
            assert_eq!(Keys::of(text), None, "{text}");
        }
    }
}
