//! Profiles: named sets of values for one GPU model.
//!
//! A profile belongs to one GPU model, matched by PCI ids, so that it is
//! never applied to a different card. It lives in the service's data folder
//! and is changed only through the service. Plain data plus the pure rules:
//! what a name may be ([`validate_profile_name`]), what an id looks like
//! ([`profile_id_from`]), and how a profile's state moves
//! ([`ProfileState::after`]).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::control::TuningValues;
use crate::identity::{GpuId, PciIds};
use crate::validation::ProfileTests;

/// The most characters a profile's name may have, after trimming.
pub const PROFILE_NAME_MAX_CHARS: usize = 64;

/// The most profiles that are kept, over all GPU models.
pub const MAX_PROFILES: usize = 64;

/// What every profile id starts with.
const PROFILE_ID_PREFIX: &str = "p-";
/// How many hexadecimal digits follow the prefix.
const PROFILE_ID_DIGITS: usize = 16;

/// How far a profile has been proven. Serialised as a plain `snake_case`
/// string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileState {
    /// Never applied, or changed since it was.
    Untested,
    /// Applied and not yet kept.
    OnTrial,
    /// The user confirmed it after using it.
    Kept,
    /// The machine or the driver went down, or the values were lost, while
    /// it was on trial; or a test of it failed.
    Failed,
    /// It was left applied with nobody watching it, or a start-up apply of
    /// it did not end in an orderly way. It has to be applied and kept again
    /// by hand.
    Suspect,
}

/// What feeds the machine: the two a profile can be marked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Supply {
    /// The mains, through the power adapter or a desktop's power supply.
    Mains,
    /// The battery.
    Battery,
}

impl Supply {
    /// What Windows says feeds the machine; `None` when it cannot tell.
    pub fn of(on_ac: Option<bool>) -> Option<Self> {
        on_ac.map(|on_ac| if on_ac { Supply::Mains } else { Supply::Battery })
    }

    /// The other one.
    pub const fn other(self) -> Self {
        match self {
            Supply::Mains => Supply::Battery,
            Supply::Battery => Supply::Mains,
        }
    }
}

/// When the service applies a profile by itself: at its start and when the
/// supply changes, one mark for each supply. A file or a draft from before
/// 2026-12-22 has one mark for both, `apply_at_start`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "AutomaticAsWritten")]
pub struct Automatic {
    /// Applied while the machine runs on mains.
    pub mains: bool,
    /// Applied while it runs on its battery.
    pub battery: bool,
}

/// The two forms it is read in.
#[derive(Deserialize)]
#[serde(untagged)]
enum AutomaticAsWritten {
    AtStart(bool),
    Each { mains: bool, battery: bool },
}

impl From<AutomaticAsWritten> for Automatic {
    fn from(written: AutomaticAsWritten) -> Self {
        match written {
            AutomaticAsWritten::AtStart(both) => both.into(),
            AutomaticAsWritten::Each { mains, battery } => Self { mains, battery },
        }
    }
}

impl From<bool> for Automatic {
    /// Both marks, or neither.
    fn from(both: bool) -> Self {
        Self { mains: both, battery: both }
    }
}

impl Automatic {
    /// Not applied by itself.
    pub const NONE: Self = Self { mains: false, battery: false };
    /// Applied whatever feeds the machine.
    pub const BOTH: Self = Self { mains: true, battery: true };

    /// Whether there is a mark at all.
    pub const fn any(self) -> bool {
        self.mains || self.battery
    }

    /// Whether the mark for `supply` is there.
    pub const fn on(self, supply: Supply) -> bool {
        match supply {
            Supply::Mains => self.mains,
            Supply::Battery => self.battery,
        }
    }

    /// These marks without those of `other`.
    pub const fn without(self, other: Self) -> Self {
        Self { mains: self.mains && !other.mains, battery: self.battery && !other.battery }
    }

    /// Whether `other` has every one of these marks.
    pub const fn within(self, other: Self) -> bool {
        !self.without(other).any()
    }
}

/// Something that happens to a profile and can move its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileEvent {
    /// It was applied and read back.
    Applied,
    /// The user confirmed it while it was applied.
    Kept,
    /// Its values were changed.
    ValuesChanged,
    /// What was applied from it was taken away on purpose: put back,
    /// replaced by values applied by hand or by another profile, or undone
    /// by an apply on top of it that failed.
    PutBack,
    /// Its values were found gone while the service was watching them.
    Dropped,
    /// At the service's start its values were gone: Windows or the driver
    /// had restarted.
    LostAtStart,
    /// At the service's start something else stood where its values had
    /// been applied.
    ReplacedAtStart,
    /// At the service's start its values were still applied, with nobody
    /// having watched them.
    StillThereAtStart,
    /// The boot guard found that the last start-up apply of it did not end
    /// in an orderly way.
    BootGuardTripped,
    /// A test of it failed.
    TestFailed,
}

impl ProfileEvent {
    /// Every event, for tests of the whole table.
    pub const ALL: [ProfileEvent; 10] = [
        ProfileEvent::Applied,
        ProfileEvent::Kept,
        ProfileEvent::ValuesChanged,
        ProfileEvent::PutBack,
        ProfileEvent::Dropped,
        ProfileEvent::LostAtStart,
        ProfileEvent::ReplacedAtStart,
        ProfileEvent::StillThereAtStart,
        ProfileEvent::BootGuardTripped,
        ProfileEvent::TestFailed,
    ];
}

impl ProfileState {
    /// Every state, in the order the contract lists them.
    pub const ALL: [ProfileState; 5] = [
        ProfileState::Untested,
        ProfileState::OnTrial,
        ProfileState::Kept,
        ProfileState::Failed,
        ProfileState::Suspect,
    ];

    /// The wire name, identical to the JSON string.
    pub const fn as_str(self) -> &'static str {
        match self {
            ProfileState::Untested => "untested",
            ProfileState::OnTrial => "on_trial",
            ProfileState::Kept => "kept",
            ProfileState::Failed => "failed",
            ProfileState::Suspect => "suspect",
        }
    }

    /// The state after `event`. Pure; the whole of the contract's rules:
    ///
    /// - applying a profile that is not kept puts it on trial, and a kept
    ///   one stays kept;
    /// - keeping makes it kept;
    /// - changing its values makes it untested again;
    /// - taking a profile on trial away on purpose makes it untested again;
    /// - values lost while it was on trial (dropped while watched, gone or
    ///   replaced when the service started) make it failed; a kept profile
    ///   stays kept;
    /// - values left applied with nobody watching, and a tripped boot
    ///   guard, make it suspect whatever it was;
    /// - a test that failed makes it failed whatever it was, kept as well.
    pub const fn after(self, event: ProfileEvent) -> ProfileState {
        use ProfileState::{Failed, Kept, OnTrial, Suspect, Untested};
        match (event, self) {
            (ProfileEvent::Applied, Kept) => Kept,
            (ProfileEvent::Applied, _) => OnTrial,
            (ProfileEvent::Kept, _) => Kept,
            (ProfileEvent::ValuesChanged, _) => Untested,
            (ProfileEvent::TestFailed, _) => Failed,
            (ProfileEvent::PutBack, OnTrial) => Untested,
            (
                ProfileEvent::Dropped | ProfileEvent::LostAtStart | ProfileEvent::ReplacedAtStart,
                OnTrial,
            ) => Failed,
            (ProfileEvent::StillThereAtStart | ProfileEvent::BootGuardTripped, _) => Suspect,
            (
                ProfileEvent::PutBack
                | ProfileEvent::Dropped
                | ProfileEvent::LostAtStart
                | ProfileEvent::ReplacedAtStart,
                state,
            ) => state,
        }
    }
}

impl std::fmt::Display for ProfileState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A named set of values for one GPU model, as clients see it and as it is
/// stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Its id: `p-` and 16 hexadecimal digits, assigned by the engine.
    pub id: String,
    /// Its name: 1 to 64 characters, unique among the profiles of one GPU
    /// model.
    pub name: String,
    /// The GPU model it is for. It is never applied to another.
    pub gpu_model: PciIds,
    /// The values it sets. A control it does not name is as it was before the
    /// app's first change while the profile is applied: applying it takes the
    /// place of whatever was applied.
    pub values: TuningValues,
    /// When it is applied by itself. At most one profile per GPU model has
    /// the mark for a supply.
    #[serde(alias = "apply_at_start")]
    pub automatic: Automatic,
    /// Whether its values allow it to be marked `automatic` at all: every
    /// value in it is of a kind that may be applied at start
    /// ([`TuningValues::safe_for_start_up`]), or its newest stability test
    /// was passed. Worked out from the values and the results, never taken
    /// from a client or from the file. A profile that needs its test also has
    /// to be `kept` to be marked. It says nothing of the
    /// factory maximum, which this crate does not know: for a profile that
    /// holds a limit above it, the service allows the mark only when the
    /// profile is `kept` and the client holds the `override` level, and
    /// refuses it otherwise (`access_denied` for the level, `invalid_params`
    /// for a profile not kept), whatever this says.
    #[serde(alias = "can_apply_at_start")]
    pub can_apply_automatically: bool,
    /// How far it has been proven: the user's word and what happened to it.
    /// What its tests came to is `tests`; a pass does not change the state.
    pub state: ProfileState,
    /// Why it is `failed` or `suspect`, as a plain sentence; or, while it
    /// is `untested`, why the start mark a change asked for was not given
    /// (its raised values changed in the same change).
    pub state_detail: Option<String>,
    /// When it was created, in seconds since the Unix epoch.
    pub created_at_unix_s: u64,
    /// When it was last changed (its name, values, mark or state).
    pub updated_at_unix_s: u64,
    /// When it was last applied; `None` when it never was.
    pub last_applied_at_unix_s: Option<u64>,
    /// The newest result of each test, for the values it holds now: changed
    /// values remove them. Left out on the wire and in the file when there
    /// is none.
    #[serde(default, skip_serializing_if = "ProfileTests::is_empty")]
    pub tests: ProfileTests,
}

impl Profile {
    /// Whether it may be applied at start only because it passed its
    /// stability test: it holds a value that can make the GPU unstable.
    pub fn needs_its_test(&self) -> bool {
        !self.values.safe_for_start_up()
    }

    /// Works out `can_apply_automatically` from the values and the results, and
    /// clears marks they do not allow.
    pub fn refresh_computed(&mut self) {
        self.can_apply_automatically =
            !self.values.is_empty() && (!self.needs_its_test() || self.tests.stability_passed());
        if !self.can_apply_automatically {
            self.automatic = Automatic::NONE;
        }
    }

    /// Moves the state by `event` at `now_unix_s`, with `detail` as the
    /// reason of the new state. Returns whether the state changed; when it
    /// did not, nothing is touched.
    pub fn record(&mut self, event: ProfileEvent, detail: Option<String>, now_unix_s: u64) -> bool {
        let next = self.state.after(event);
        if next == self.state {
            return false;
        }
        self.state = next;
        self.state_detail = detail;
        self.updated_at_unix_s = now_unix_s;
        true
    }
}

/// What a client sends to create a profile or change one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDraft {
    /// The profile to change; `None` creates one.
    #[serde(default)]
    pub id: Option<String>,
    /// Its name.
    pub name: String,
    /// The GPU whose model it is for. Needed for a new profile. For a
    /// change it may be left out; when given, it must be of the profile's
    /// model.
    #[serde(default)]
    pub gpu: Option<GpuId>,
    /// The values it sets.
    pub values: TuningValues,
    /// When it is applied by itself.
    #[serde(alias = "apply_at_start")]
    pub automatic: Automatic,
}

/// Why a name is refused. The texts are what the client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProfileNameError {
    /// Nothing is left after trimming.
    #[error("a profile needs a name")]
    Empty,
    /// More than [`PROFILE_NAME_MAX_CHARS`] characters after trimming.
    #[error(
        "the name is {chars} characters long; a profile's name may have at most {max}",
        max = PROFILE_NAME_MAX_CHARS
    )]
    TooLong {
        /// How many characters the trimmed name has.
        chars: usize,
    },
    /// A control character (a tab, a line break) inside the name.
    #[error("a profile's name may not hold control characters such as tabs or line breaks")]
    ControlCharacter,
    /// A character that cannot be seen or that changes the order in which
    /// text is shown ([`crate::text::is_invisible`]): with it, two names
    /// could look the same and be different, or read as something else.
    #[error(
        "a profile's name may not hold characters that cannot be seen or that change the \
         direction of text"
    )]
    InvisibleCharacter,
}

/// Checks a profile's name and returns it trimmed: 1 to
/// [`PROFILE_NAME_MAX_CHARS`] characters once the white space around it is
/// taken off, and neither a control character nor one that hides or
/// reorders text inside.
pub fn validate_profile_name(name: &str) -> Result<&str, ProfileNameError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ProfileNameError::Empty);
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ProfileNameError::ControlCharacter);
    }
    if trimmed.chars().any(crate::text::is_invisible) {
        return Err(ProfileNameError::InvisibleCharacter);
    }
    let chars = trimmed.chars().count();
    if chars > PROFILE_NAME_MAX_CHARS {
        return Err(ProfileNameError::TooLong { chars });
    }
    Ok(trimmed)
}

/// Whether two names count as the same name: compared trimmed, without
/// regard to case and without the characters that cannot be seen, so that
/// two profiles of one GPU model cannot differ in capitals only, nor in
/// something nobody can see (a name stored before such characters were
/// refused may still hold one).
pub fn same_profile_name(a: &str, b: &str) -> bool {
    let seen = |name: &str| -> String {
        let kept: String = name.chars().filter(|c| !crate::text::is_invisible(*c)).collect();
        kept.trim().to_lowercase()
    };
    seen(a) == seen(b)
}

/// The profile id made from `number`: `p-` and 16 hexadecimal digits.
pub fn profile_id_from(number: u64) -> String {
    format!("{PROFILE_ID_PREFIX}{number:016x}")
}

/// Whether `text` has the form of a profile id: `p-` and exactly 16
/// lower-case hexadecimal digits.
pub fn is_profile_id(text: &str) -> bool {
    text.strip_prefix(PROFILE_ID_PREFIX).is_some_and(|digits| {
        digits.len() == PROFILE_ID_DIGITS
            && digits.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[cfg(test)]
mod tests;
