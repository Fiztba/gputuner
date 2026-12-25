//! Whether this process runs elevated (administrator token), and whether the
//! user has ordinary rights beside those. Read-only.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenElevationType, TokenElevationTypeFull, TOKEN_ELEVATION,
    TOKEN_ELEVATION_TYPE, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// True when the process token is elevated, false when it is not, `None`
/// when Windows would not say.
pub fn is_elevated() -> Option<bool> {
    asked::<TOKEN_ELEVATION>(TokenElevation).map(|elevation| elevation.TokenIsElevated != 0)
}

/// True when this process has an administrator's rights beside which the
/// user has ordinary ones, `None` when Windows would not say. With User
/// Account Control off every program of an administrator is elevated and
/// none is raised: there is nothing below it that it could be misled by
/// (Microsoft Learn, `TOKEN_ELEVATION_TYPE`).
pub fn is_raised() -> Option<bool> {
    asked::<TOKEN_ELEVATION_TYPE>(TokenElevationType).map(|kind| kind == TokenElevationTypeFull)
}

/// What Windows says of this process's token; `T` is the plain structure
/// that belongs to `what`.
fn asked<T: Copy + Default>(what: TOKEN_INFORMATION_CLASS) -> Option<T> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // `token` is a writable HANDLE that receives the opened token.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;

    let mut answer = T::default();
    let mut returned = 0u32;
    // SAFETY: `answer` is writable and its exact size is passed; `token`
    // was opened above with TOKEN_QUERY.
    let result = unsafe {
        GetTokenInformation(
            token,
            what,
            Some(std::ptr::from_mut(&mut answer).cast()),
            size_of::<T>() as u32,
            &mut returned,
        )
    };
    // SAFETY: `token` is a handle this function opened and closes exactly once.
    let _ = unsafe { CloseHandle(token) };
    result.ok()?;
    Some(answer)
}

#[cfg(test)]
mod tests {
    #[test]
    fn elevation_is_readable() {
        assert!(super::is_elevated().is_some());
    }

    #[test]
    fn only_an_elevated_process_is_raised() {
        let raised = super::is_raised().unwrap();
        assert!(!raised || super::is_elevated() == Some(true));
    }
}
