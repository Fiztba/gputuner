//! What the baseline store and the settings store share.
//!
//! Both keep one file in the data folder, and both reach it only through
//! [`gt_platform::secure_dir`]: the folder is checked before every read and
//! every write, a file is opened through the file check, and nothing is
//! created except new and protected. This module only sorts the failures
//! those functions report into the three kinds the stores tell apart.

use std::path::{Path, PathBuf};

use gt_platform::secure_dir::{self, SecureDirError, Trust};

/// What a failed read or write under the data folder comes down to.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The folder is there and fails the trust check. Nothing in it was
    /// opened. Administrator rights do not cure this.
    UntrustedDir(SecureDirError),
    /// The folder passes, and the file in it fails the file check.
    UntrustedFile(SecureDirError),
    /// Anything else: the folder or file could not be opened, read, created
    /// or written (for example for want of administrator rights).
    Other(SecureDirError),
}

/// Whether `error` says that something is there and fails a trust check, as
/// opposed to an operation that did not work. Pure.
pub(crate) fn is_distrust(error: &SecureDirError) -> bool {
    use SecureDirError as E;
    matches!(
        error,
        E::WrongKind { .. }
            | E::ReparsePoint { .. }
            | E::Owner { .. }
            | E::ParentOwner { .. }
            | E::NoDacl
            | E::Writable { .. }
            | E::Removable { .. }
            | E::UnknownAce { .. }
            | E::HardLinks { .. }
            | E::Malformed
    )
}

/// Whether `error` is the kind of failure administrator rights cure: Windows
/// denied access, refused to make Administrators the owner of something new,
/// or reported a missing privilege. Something that is there and fails a
/// trust check is never this kind: rights do not cure it. Pure.
pub(crate) fn needs_rights(error: &SecureDirError) -> bool {
    // HRESULTs of ERROR_ACCESS_DENIED, ERROR_INVALID_OWNER and
    // ERROR_PRIVILEGE_NOT_HELD.
    const ACCESS_DENIED: u32 = 0x8007_0005;
    const INVALID_OWNER: u32 = 0x8007_051b;
    const PRIVILEGE_NOT_HELD: u32 = 0x8007_0522;
    match error {
        SecureDirError::Api { code, .. } => {
            matches!(*code, ACCESS_DENIED | INVALID_OWNER | PRIVILEGE_NOT_HELD)
        }
        SecureDirError::Open(source) | SecureDirError::Io { source, .. } => {
            source.kind() == std::io::ErrorKind::PermissionDenied
        }
        _ => false,
    }
}

/// Sorts the `error` of a read or write of a file in `dir`. The functions
/// in `secure_dir` judge the folder first and the file second and report
/// both with the same error type, so a distrust error is attributed by
/// judging the folder once more: when it fails now, the folder is the
/// problem; otherwise the file is. Read-only.
pub(crate) fn classify(dir: &Path, trust: &Trust, error: SecureDirError) -> Failure {
    if !is_distrust(&error) {
        return Failure::Other(error);
    }
    match secure_dir::check_dir(dir, trust) {
        Err(now) if is_distrust(&now) => Failure::UntrustedDir(now),
        Err(_) => Failure::UntrustedDir(error),
        Ok(()) => Failure::UntrustedFile(error),
    }
}

/// What went wrong while making sure the data folder is there.
#[derive(Debug)]
pub(crate) enum EnsureFailure {
    /// The folder is there and fails the trust check.
    Untrusted(SecureDirError),
    /// The folder is missing and could not be created protected (typically
    /// because this process lacks administrator rights).
    NotCreated(SecureDirError),
}

/// Creates the data folder `dir` protected when it is missing, and checks
/// it either way ([`secure_dir::ensure_dir`]). The only place the engine
/// creates a folder.
pub(crate) fn ensure_data_dir(dir: &Path, trust: &Trust) -> Result<(), EnsureFailure> {
    match secure_dir::ensure_dir(dir, trust, secure_dir::Kind::Data) {
        Ok(_) => Ok(()),
        Err(error) if is_distrust(&error) => Err(EnsureFailure::Untrusted(error)),
        Err(error) => Err(EnsureFailure::NotCreated(error)),
    }
}

/// True for a folder owned by the old app. Compared the way Windows compares
/// file names, without regard to case. Pure.
pub(crate) fn is_legacy_dir(dir: &Path) -> bool {
    dir.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        gt_platform::dirs::LEGACY_DIR_NAMES.iter().any(|legacy| legacy.eq_ignore_ascii_case(name))
    })
}

/// `dir\name`, for messages and results.
pub(crate) fn file_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distrust_is_told_apart_from_an_operation_that_failed() {
        use SecureDirError as E;
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        for untrusted in [
            E::WrongKind { expected: "directory" },
            E::ReparsePoint { expected: "file" },
            E::Owner { sid: "S-1-5-21-1".into() },
            E::NoDacl,
            E::Writable { sid: "S-1-5-32-545".into(), mask: 2 },
            E::UnknownAce { ace_type: 9 },
            E::HardLinks { count: 2 },
            E::Malformed,
        ] {
            assert!(is_distrust(&untrusted), "{untrusted}");
        }
        for failed in [
            E::Api { call: "CreateDirectoryW", code: 0x8007_051b },
            E::Open(denied()),
            E::TooLarge { size: 2, max: 1 },
            E::AlreadyExists,
            E::BadName("a:b".into()),
            E::Io { action: "read", source: denied() },
        ] {
            assert!(!is_distrust(&failed), "{failed}");
        }
    }

    #[test]
    fn only_a_refusal_by_windows_is_cured_by_administrator_rights() {
        use SecureDirError as E;
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
        for wants_rights in [
            E::Api { call: "CreateDirectoryW", code: 0x8007_051b },
            E::Api { call: "CreateFileW", code: 0x8007_0005 },
            E::Api { call: "CreateFileW", code: 0x8007_0522 },
            E::Open(denied()),
            E::Io { action: "written", source: denied() },
        ] {
            assert!(needs_rights(&wants_rights), "{wants_rights}");
        }
        for other in [
            // A full disk, a missing parent: elevation changes nothing.
            E::Api { call: "CreateDirectoryW", code: 0x8007_0003 },
            E::Open(missing()),
            E::Io { action: "read", source: missing() },
            E::TooLarge { size: 2, max: 1 },
            // Untrusted is a different failure altogether.
            E::Owner { sid: "S-1-5-21-1".into() },
            E::Writable { sid: "S-1-5-32-545".into(), mask: 2 },
            E::ReparsePoint { expected: "directory" },
        ] {
            assert!(!needs_rights(&other), "{other}");
        }
    }

    #[test]
    fn the_old_apps_folder_names_are_recognised_whatever_their_case() {
        let root = Path::new(r"C:\ProgramData");
        assert!(is_legacy_dir(&root.join("GPUTuner")));
        assert!(is_legacy_dir(&root.join("nvvoltapp")));
        assert!(!is_legacy_dir(&root.join(gt_platform::DATA_DIR_NAME)));
        assert!(!is_legacy_dir(root));
    }
}
