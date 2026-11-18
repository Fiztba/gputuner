//! Machine settings: the app's own stored values, written only by the service.
//!
//! Nothing here is a hardware value. The adapter rating is typed by the user
//! from the label on the adapter; it is never guessed and never defaulted, so
//! it is `None` until it is entered.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Smallest adapter rating accepted, in milliwatts (20 W). An input sanity
/// bound that catches typing mistakes; not a hardware value.
pub const ADAPTER_RATING_MIN_MW: u32 = 20_000;

/// Largest adapter rating accepted, in milliwatts (1000 W). An input sanity
/// bound that catches typing mistakes; not a hardware value.
pub const ADAPTER_RATING_MAX_MW: u32 = 1_000_000;

/// The machine-wide settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MachineSettings {
    /// Power adapter rating in milliwatts as entered by the user, or `None`
    /// when it has not been entered (the adapter budget is then off).
    #[serde(default)]
    pub adapter_rating_mw: Option<u32>,
    /// "Allow unvalidated overrides": while it is on, a power ceiling may be
    /// raised on this machine although no validation of it exists yet. Off
    /// by default; switching it needs the `override` level. The proof needs
    /// no switch: it raises nothing.
    #[serde(default)]
    pub allow_unvalidated_overrides: bool,
}

impl MachineSettings {
    /// Stores (`Some`) or clears (`None`) the adapter rating. A rating outside
    /// the accepted range is refused and the settings are left unchanged.
    pub fn set_adapter_rating_mw(&mut self, rating_mw: Option<u32>) -> Result<(), SettingsError> {
        self.adapter_rating_mw = rating_mw.map(validate_adapter_rating_mw).transpose()?;
        Ok(())
    }

    /// Checks settings read from disk, so a hand-edited file cannot carry a
    /// rating the service itself would have refused.
    pub fn validate(&self) -> Result<(), SettingsError> {
        self.adapter_rating_mw.map(validate_adapter_rating_mw).transpose().map(|_| ())
    }
}

/// Why a setting was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SettingsError {
    /// The adapter rating is outside the accepted input range.
    #[error("adapter rating {rating_mw} mW is outside the accepted range {min_mw} to {max_mw} mW")]
    AdapterRatingOutOfRange {
        /// The rating that was offered, in milliwatts.
        rating_mw: u32,
        /// Smallest accepted rating, in milliwatts.
        min_mw: u32,
        /// Largest accepted rating, in milliwatts.
        max_mw: u32,
    },
}

/// Accepts an adapter rating from [`ADAPTER_RATING_MIN_MW`] to
/// [`ADAPTER_RATING_MAX_MW`] inclusive and returns it unchanged.
pub fn validate_adapter_rating_mw(rating_mw: u32) -> Result<u32, SettingsError> {
    if (ADAPTER_RATING_MIN_MW..=ADAPTER_RATING_MAX_MW).contains(&rating_mw) {
        Ok(rating_mw)
    } else {
        Err(SettingsError::AdapterRatingOutOfRange {
            rating_mw,
            min_mw: ADAPTER_RATING_MIN_MW,
            max_mw: ADAPTER_RATING_MAX_MW,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out_of_range(rating_mw: u32) -> SettingsError {
        SettingsError::AdapterRatingOutOfRange { rating_mw, min_mw: 20_000, max_mw: 1_000_000 }
    }

    #[test]
    fn rating_bounds_are_inclusive() {
        assert_eq!(validate_adapter_rating_mw(20_000), Ok(20_000));
        assert_eq!(validate_adapter_rating_mw(330_000), Ok(330_000));
        assert_eq!(validate_adapter_rating_mw(1_000_000), Ok(1_000_000));
        assert_eq!(validate_adapter_rating_mw(19_999), Err(out_of_range(19_999)));
        assert_eq!(validate_adapter_rating_mw(1_000_001), Err(out_of_range(1_000_001)));
        assert_eq!(validate_adapter_rating_mw(0), Err(out_of_range(0)));
        assert_eq!(validate_adapter_rating_mw(u32::MAX), Err(out_of_range(u32::MAX)));
    }

    #[test]
    fn a_rating_typed_in_watts_is_refused_with_a_clear_message() {
        let error = validate_adapter_rating_mw(330).unwrap_err();
        assert_eq!(
            error.to_string(),
            "adapter rating 330 mW is outside the accepted range 20000 to 1000000 mW"
        );
    }

    #[test]
    fn rating_is_never_defaulted() {
        let settings = MachineSettings::default();
        assert_eq!(settings.adapter_rating_mw, None);
        let expected = r#"{"adapter_rating_mw":null,"allow_unvalidated_overrides":false}"#;
        assert_eq!(serde_json::to_string(&settings).unwrap(), expected);
        assert_eq!(serde_json::from_str::<MachineSettings>("{}").unwrap(), settings);
    }

    #[test]
    fn set_stores_clears_and_leaves_settings_alone_on_refusal() {
        let mut settings = MachineSettings::default();
        settings.set_adapter_rating_mw(Some(280_000)).unwrap();
        assert_eq!(settings.adapter_rating_mw, Some(280_000));
        assert_eq!(settings.set_adapter_rating_mw(Some(5)), Err(out_of_range(5)));
        assert_eq!(settings.adapter_rating_mw, Some(280_000));
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(json, r#"{"adapter_rating_mw":280000,"allow_unvalidated_overrides":false}"#);
        assert_eq!(serde_json::from_str::<MachineSettings>(&json).unwrap(), settings);
        settings.set_adapter_rating_mw(None).unwrap();
        assert_eq!(settings.adapter_rating_mw, None);
    }

    /// Settings as an older version stored them: without the switch.
    fn edited_default() -> MachineSettings {
        serde_json::from_str(r#"{"adapter_rating_mw":null}"#).unwrap()
    }

    #[test]
    fn settings_read_from_disk_are_checked() {
        assert_eq!(MachineSettings::default().validate(), Ok(()));
        let rated = MachineSettings { adapter_rating_mw: Some(90_000), ..Default::default() };
        assert_eq!(rated.validate(), Ok(()));
        // The switch is off unless it was stored as on.
        assert!(!MachineSettings::default().allow_unvalidated_overrides);
        assert!(!edited_default().allow_unvalidated_overrides);
        let edited: MachineSettings =
            serde_json::from_str(r#"{"adapter_rating_mw":4000000}"#).unwrap();
        assert_eq!(edited.validate(), Err(out_of_range(4_000_000)));
    }
}
