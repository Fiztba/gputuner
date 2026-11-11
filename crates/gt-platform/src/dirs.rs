//! Data directory paths. Nothing here creates a directory; these only
//! compute where the directories are.

use std::path::PathBuf;

use crate::DATA_DIR_NAME;

/// Machine-state directory used when `%ProgramData%` is not set.
pub const MACHINE_DATA_DIR_FALLBACK: &str = r"C:\ProgramData\GPUTuner2";

/// Folders owned by the old app. This app never writes under them.
pub const LEGACY_DIR_NAMES: [&str; 2] = ["GPUTuner", "NvVoltApp"];

/// Environment variable naming the machine-wide data root.
const MACHINE_ROOT_VAR: &str = "ProgramData";
/// Environment variable naming the per-user local data root.
const USER_ROOT_VAR: &str = "LOCALAPPDATA";

fn env_dir(var: &str) -> Option<PathBuf> {
    let value = std::env::var_os(var)?;
    (!value.is_empty()).then(|| PathBuf::from(value))
}

/// `%ProgramData%\GPUTuner2`: baseline, logs and later profiles.
pub fn machine_data_dir() -> PathBuf {
    env_dir(MACHINE_ROOT_VAR)
        .map_or_else(|| PathBuf::from(MACHINE_DATA_DIR_FALLBACK), |root| root.join(DATA_DIR_NAME))
}

/// `%LocalAppData%\GPUTuner2`: per-user settings. `None` when the process
/// has no user profile (for example some service accounts).
pub fn user_data_dir() -> Option<PathBuf> {
    env_dir(USER_ROOT_VAR).map(|root| root.join(DATA_DIR_NAME))
}

/// The old app's directories, for read-only lookups of its journal.
pub fn legacy_data_dirs() -> Vec<PathBuf> {
    let root = env_dir(MACHINE_ROOT_VAR).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    LEGACY_DIR_NAMES.iter().map(|name| root.join(name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirs_end_with_the_app_folder_and_avoid_legacy_ones() {
        let machine = machine_data_dir();
        assert!(machine.ends_with(DATA_DIR_NAME));
        assert!(MACHINE_DATA_DIR_FALLBACK.ends_with(DATA_DIR_NAME));
        if let Some(user) = user_data_dir() {
            assert!(user.ends_with(DATA_DIR_NAME));
            assert_ne!(user, machine);
        }
        assert!(!legacy_data_dirs().contains(&machine));
    }
}
