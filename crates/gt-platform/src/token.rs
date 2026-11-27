//! Facts about an access token, for the service's access levels: who the
//! user is, whether that is SYSTEM, whether the local Administrators group is
//! among the token's groups, and whether the token is elevated. Read-only.
//!
//! The service decides the level from these facts and never trusts what a
//! client says about itself. Any failure here is an error, never a default:
//! the caller must then grant the lowest level (fail closed).
//!
//! References (Microsoft Learn):
//! - `GetTokenInformation` with `TokenUser`, `TokenGroups`, `TokenElevation`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation>
//! - `TOKEN_GROUPS` and the `SE_GROUP_*` attributes. A group carrying
//!   `SE_GROUP_USE_FOR_DENY_ONLY` is still listed in the token.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-token_groups>
//! - `TokenType` and `TokenImpersonationLevel`; the level is only defined for
//!   an impersonation token. A server holding an identification-level token
//!   can learn who the client is but must not act with the client's rights.
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/impersonation-levels>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ne-winnt-security_impersonation_level>
//! - `ConvertSidToStringSidW`: the string is freed with `LocalFree`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/sddl/nf-sddl-convertsidtostringsidw>
//! - Well-known SIDs: Local System `S-1-5-18`, Administrators `S-1-5-32-544`.
//!   <https://learn.microsoft.com/en-us/windows/win32/secauthz/well-known-sids>

use std::mem::offset_of;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};

use windows::core::{HRESULT, PWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, IsValidSid, SecurityAnonymous, SecurityDelegation,
    SecurityIdentification, SecurityImpersonation, TokenElevation, TokenGroups,
    TokenImpersonation, TokenImpersonationLevel, TokenIntegrityLevel, TokenPrimary, TokenType,
    TokenUser, PSID, SECURITY_IMPERSONATION_LEVEL, SID_AND_ATTRIBUTES, TOKEN_ELEVATION,
    TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_TYPE,
    TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// String SID of the Local System account.
pub const LOCAL_SYSTEM_SID: &str = "S-1-5-18";
/// String SID of the local Administrators group.
pub const ADMINISTRATORS_GROUP_SID: &str = "S-1-5-32-544";

/// `SE_GROUP_ENABLED`: the group is switched on for access checks.
pub const SE_GROUP_ENABLED: u32 = 0x0000_0004;
/// `SE_GROUP_USE_FOR_DENY_ONLY`: the group only ever matches deny entries.
pub const SE_GROUP_USE_FOR_DENY_ONLY: u32 = 0x0000_0010;

/// How often a variable-size token query is retried when the size Windows
/// asks for changes between the sizing call and the read.
const QUERY_ATTEMPTS: usize = 4;

/// Failure to read a token. The caller must treat it as "no privileges".
#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    /// A Windows API call failed.
    #[error("{call} failed with code {code:#010x}")]
    Api {
        /// Name of the failing function.
        call: &'static str,
        /// HRESULT of the failure.
        code: u32,
    },
    /// Windows answered, but with data that cannot be a token description.
    #[error("{call} returned malformed token information")]
    Malformed {
        /// Name of the function whose answer was rejected.
        call: &'static str,
    },
}

fn api_err(call: &'static str, e: &windows::core::Error) -> TokenError {
    TokenError::Api { call, code: e.code().0 as u32 }
}

/// One group SID in a token with its `SE_GROUP_*` attribute bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenGroup {
    /// The group's string SID.
    pub sid: String,
    /// The raw `Attributes` of the entry.
    pub attributes: u32,
}

/// What the service needs to know about a token to pick an access level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenFacts {
    /// The token's user is the Local System account.
    pub is_system: bool,
    /// String SID of the token's user.
    pub user_sid: String,
    /// The local Administrators group is among the token's groups, with any
    /// attributes. An unelevated administrator carries it as deny-only and
    /// still counts.
    pub in_administrators_group: bool,
    /// The local Administrators group is among the token's groups, enabled
    /// and not deny-only: the token can actually use administrator rights.
    /// A restricted token that only lists the group does not have this.
    pub administrators_enabled: bool,
    /// The token is elevated **and its integrity level is high or above**
    /// ([`is_high_integrity`]), as an elevated administrator's process is.
    /// An elevated token whose integrity level has been lowered does not
    /// count: that is how a program running without elevation could try to
    /// present a copy of an elevated token (found by the security review of
    /// 2026-11-27, as a suspicion).
    pub is_elevated: bool,
}

/// The last number of the high integrity level's SID, `S-1-16-12288`.
pub const HIGH_INTEGRITY_RID: u32 = 0x3000;

/// Whether `label_sid`, the string SID of a token's mandatory label, is
/// the high integrity level or above it (system, protected process):
/// `S-1-16-` followed by a number of [`HIGH_INTEGRITY_RID`] or more.
/// Anything else, a medium level and a SID of another shape included, is
/// not. Pure.
pub fn is_high_integrity(label_sid: &str) -> bool {
    label_sid
        .strip_prefix("S-1-16-")
        .and_then(|rid| rid.parse::<u32>().ok())
        .is_some_and(|rid| rid >= HIGH_INTEGRITY_RID)
}

/// Whether the local Administrators group appears in `groups`. The attribute
/// bits are deliberately not looked at: enabled, disabled or deny-only, the
/// account is a member either way.
pub fn has_administrators_group(groups: &[TokenGroup]) -> bool {
    groups.iter().any(|group| group.sid == ADMINISTRATORS_GROUP_SID)
}

/// Whether the local Administrators group appears in `groups` in a usable
/// form: `SE_GROUP_ENABLED` set and `SE_GROUP_USE_FOR_DENY_ONLY` clear.
pub fn has_enabled_administrators_group(groups: &[TokenGroup]) -> bool {
    groups.iter().any(|group| {
        group.sid == ADMINISTRATORS_GROUP_SID
            && group.attributes & SE_GROUP_ENABLED != 0
            && group.attributes & SE_GROUP_USE_FOR_DENY_ONLY == 0
    })
}

/// Derives the facts from what was read out of a token. Pure.
pub fn token_facts_from_parts(
    user_sid: String,
    groups: &[TokenGroup],
    is_elevated: bool,
) -> TokenFacts {
    TokenFacts {
        is_system: user_sid == LOCAL_SYSTEM_SID,
        in_administrators_group: has_administrators_group(groups),
        administrators_enabled: has_enabled_administrators_group(groups),
        user_sid,
        is_elevated,
    }
}

/// Bytes Windows wrote for one token information class, in storage aligned
/// for the structures that are read out of it.
struct TokenInfo {
    words: Vec<u64>,
    len: usize,
}

/// Reads a variable-size token information class into an aligned buffer.
fn token_information(
    token: HANDLE,
    class: TOKEN_INFORMATION_CLASS,
    call: &'static str,
) -> Result<TokenInfo, TokenError> {
    let too_small = HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0);
    let mut words: Vec<u64> = Vec::new();
    for _ in 0..QUERY_ATTEMPTS {
        let capacity = u32::try_from(words.len() * size_of::<u64>())
            .map_err(|_| TokenError::Malformed { call })?;
        let mut returned = 0u32;
        // SAFETY: `words` is writable for exactly `capacity` bytes (zero on
        // the first pass, when Windows writes nothing and only reports the
        // size it needs) and `returned` is a writable u32.
        let result = unsafe {
            GetTokenInformation(
                token,
                class,
                Some(words.as_mut_ptr().cast()),
                capacity,
                &mut returned,
            )
        };
        match result {
            Ok(()) => {
                let len = (returned as usize).min(capacity as usize);
                return Ok(TokenInfo { words, len });
            }
            Err(e) if e.code() == too_small && returned > capacity => {
                words = vec![0u64; (returned as usize).div_ceil(size_of::<u64>())];
            }
            Err(e) => return Err(api_err(call, &e)),
        }
    }
    Err(TokenError::Malformed { call })
}

/// Converts a SID to its string form.
///
/// # Safety
///
/// `sid` must be null or point to memory that holds a SID and stays readable
/// for the duration of the call.
pub(crate) unsafe fn sid_to_string(sid: PSID, call: &'static str) -> Result<String, TokenError> {
    if sid.is_invalid() {
        return Err(TokenError::Malformed { call });
    }
    // SAFETY: `sid` is not null and, by this function's contract, readable.
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return Err(TokenError::Malformed { call });
    }
    let mut text = PWSTR::null();
    // SAFETY: `sid` was validated above and `text` receives the allocation.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }
        .map_err(|e| api_err("ConvertSidToStringSidW", &e))?;
    // SAFETY: on success `text` points to a NUL-terminated UTF-16 string
    // that stays allocated until the LocalFree below.
    let converted = unsafe { text.to_string() };
    // SAFETY: the string was allocated by ConvertSidToStringSidW, which
    // documents LocalFree as its release; it is freed once and not used again.
    let _ = unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    converted.map_err(|_| TokenError::Malformed { call })
}

fn user_sid(token: HANDLE) -> Result<String, TokenError> {
    const CALL: &str = "GetTokenInformation(TokenUser)";
    let info = token_information(token, TokenUser, CALL)?;
    if info.len < size_of::<TOKEN_USER>() {
        return Err(TokenError::Malformed { call: CALL });
    }
    // SAFETY: the buffer is 8-byte aligned and Windows filled at least
    // size_of::<TOKEN_USER>() bytes of it; the structure is plain data.
    let user = unsafe { info.words.as_ptr().cast::<TOKEN_USER>().read() };
    // SAFETY: Windows stores the SID in the same buffer, and `info` is alive
    // for the whole call.
    unsafe { sid_to_string(user.User.Sid, CALL) }
}

/// The string SID of the token's mandatory label, its integrity level.
fn integrity_sid(token: HANDLE) -> Result<String, TokenError> {
    const CALL: &str = "GetTokenInformation(TokenIntegrityLevel)";
    let info = token_information(token, TokenIntegrityLevel, CALL)?;
    if info.len < size_of::<TOKEN_MANDATORY_LABEL>() {
        return Err(TokenError::Malformed { call: CALL });
    }
    // SAFETY: the buffer is 8-byte aligned and Windows filled at least
    // size_of::<TOKEN_MANDATORY_LABEL>() bytes of it; the structure is
    // plain data.
    let label = unsafe { info.words.as_ptr().cast::<TOKEN_MANDATORY_LABEL>().read() };
    // SAFETY: Windows stores the SID in the same buffer, and `info` is alive
    // for the whole call.
    unsafe { sid_to_string(label.Label.Sid, CALL) }
}

fn groups(token: HANDLE) -> Result<Vec<TokenGroup>, TokenError> {
    const CALL: &str = "GetTokenInformation(TokenGroups)";
    let malformed = || TokenError::Malformed { call: CALL };
    let info = token_information(token, TokenGroups, CALL)?;
    let entries_offset = offset_of!(TOKEN_GROUPS, Groups);
    if info.len < entries_offset {
        return Err(malformed());
    }
    let base = info.words.as_ptr();
    // SAFETY: `GroupCount` is the leading u32 of TOKEN_GROUPS and at least
    // `entries_offset` (4 or more) bytes were filled.
    let count = unsafe { base.cast::<u32>().read() } as usize;
    let end = count
        .checked_mul(size_of::<SID_AND_ATTRIBUTES>())
        .and_then(|bytes| bytes.checked_add(entries_offset))
        .ok_or_else(malformed)?;
    if end > info.len {
        return Err(malformed());
    }
    // SAFETY: the `count` entries start `entries_offset` bytes into an
    // 8-byte-aligned buffer, which is their alignment in TOKEN_GROUPS, and
    // all of them lie inside the bytes Windows filled (checked above).
    let entries = unsafe {
        std::slice::from_raw_parts(
            base.cast::<u8>().add(entries_offset).cast::<SID_AND_ATTRIBUTES>(),
            count,
        )
    };
    entries
        .iter()
        .map(|entry| {
            // SAFETY: Windows stores each group SID in the same buffer, and
            // `info` is alive for the whole call.
            let sid = unsafe { sid_to_string(entry.Sid, CALL) }?;
            Ok(TokenGroup { sid, attributes: entry.Attributes })
        })
        .collect()
}

/// Reads a fixed-size token information class.
fn fixed_information<T: Default + Copy>(
    token: HANDLE,
    class: TOKEN_INFORMATION_CLASS,
    call: &'static str,
) -> Result<T, TokenError> {
    let mut value = T::default();
    let mut returned = 0u32;
    // SAFETY: `value` is a writable plain-data structure and its exact size
    // is passed, so Windows writes at most that many bytes into it.
    unsafe {
        GetTokenInformation(
            token,
            class,
            Some(std::ptr::from_mut(&mut value).cast()),
            size_of::<T>() as u32,
            &mut returned,
        )
    }
    .map_err(|e| api_err(call, &e))?;
    if returned as usize != size_of::<T>() {
        return Err(TokenError::Malformed { call });
    }
    Ok(value)
}

fn is_elevated(token: HANDLE) -> Result<bool, TokenError> {
    const CALL: &str = "GetTokenInformation(TokenElevation)";
    let elevation: TOKEN_ELEVATION = fixed_information(token, TokenElevation, CALL)?;
    Ok(elevation.TokenIsElevated != 0)
}

/// How far a server may go with a client's token, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ImpersonationLevel {
    /// The server learns nothing about the client.
    Anonymous,
    /// The server may learn who the client is, and nothing more.
    Identification,
    /// The server may act as the client on this machine.
    Impersonation,
    /// The server may act as the client on other machines too.
    Delegation,
}

/// Maps the raw `SECURITY_IMPERSONATION_LEVEL`. Pure; an unknown value is
/// `None`, which the caller must treat as the lowest level.
pub fn impersonation_level_from_raw(raw: i32) -> Option<ImpersonationLevel> {
    match SECURITY_IMPERSONATION_LEVEL(raw) {
        l if l == SecurityAnonymous => Some(ImpersonationLevel::Anonymous),
        l if l == SecurityIdentification => Some(ImpersonationLevel::Identification),
        l if l == SecurityImpersonation => Some(ImpersonationLevel::Impersonation),
        l if l == SecurityDelegation => Some(ImpersonationLevel::Delegation),
        _ => None,
    }
}

/// The impersonation level of `token`, or `None` for a primary token (a
/// process's own token, which has no level). Any failure, an unknown token
/// type or an unknown level is an error: nothing is assumed.
pub fn impersonation_level(
    token: BorrowedHandle<'_>,
) -> Result<Option<ImpersonationLevel>, TokenError> {
    const TYPE: &str = "GetTokenInformation(TokenType)";
    const LEVEL: &str = "GetTokenInformation(TokenImpersonationLevel)";
    let token = HANDLE(token.as_raw_handle());
    let kind: TOKEN_TYPE = fixed_information(token, TokenType, TYPE)?;
    if kind == TokenPrimary {
        return Ok(None);
    }
    if kind != TokenImpersonation {
        return Err(TokenError::Malformed { call: TYPE });
    }
    let raw: SECURITY_IMPERSONATION_LEVEL =
        fixed_information(token, TokenImpersonationLevel, LEVEL)?;
    impersonation_level_from_raw(raw.0).map(Some).ok_or(TokenError::Malformed { call: LEVEL })
}

/// Reads the facts of `token`, a primary or impersonation token opened with
/// `TOKEN_QUERY`. Any failure is an error: nothing is assumed.
pub fn token_facts(token: BorrowedHandle<'_>) -> Result<TokenFacts, TokenError> {
    let token = HANDLE(token.as_raw_handle());
    let user_sid = user_sid(token)?;
    let groups = groups(token)?;
    // Elevated is not enough: the integrity level must be high as well.
    let is_elevated = is_elevated(token)? && is_high_integrity(&integrity_sid(token)?);
    Ok(token_facts_from_parts(user_sid, &groups, is_elevated))
}

/// The facts of the token this process runs under.
pub fn current_process_token_facts() -> Result<TokenFacts, TokenError> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle from GetCurrentProcess is always valid and
    // `token` is a writable HANDLE that receives the opened token.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|e| api_err("OpenProcessToken", &e))?;
    // SAFETY: `token` was just opened, is owned by nothing else, and is
    // closed exactly once when `owned` drops.
    let owned = unsafe { OwnedHandle::from_raw_handle(token.0) };
    token_facts(owned.as_handle())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Attribute bits from the TOKEN_GROUPS page.
    const SE_GROUP_MANDATORY: u32 = 0x0000_0001;
    const SE_GROUP_ENABLED_BY_DEFAULT: u32 = 0x0000_0002;
    const SE_GROUP_OWNER: u32 = 0x0000_0008;

    const ENABLED: u32 = SE_GROUP_MANDATORY | SE_GROUP_ENABLED_BY_DEFAULT | SE_GROUP_ENABLED;
    const USER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";

    fn group(sid: &str, attributes: u32) -> TokenGroup {
        TokenGroup { sid: sid.to_owned(), attributes }
    }

    /// Groups every interactive user has.
    fn ordinary_groups() -> Vec<TokenGroup> {
        vec![
            group("S-1-1-0", ENABLED),
            group("S-1-5-32-545", ENABLED),
            group("S-1-5-4", ENABLED),
            group("S-1-5-11", ENABLED),
            group("S-1-16-8192", 0x60),
        ]
    }

    #[test]
    fn standard_user_is_not_an_administrator() {
        let facts = token_facts_from_parts(USER.to_owned(), &ordinary_groups(), false);
        assert_eq!(
            facts,
            TokenFacts {
                is_system: false,
                user_sid: USER.to_owned(),
                in_administrators_group: false,
                administrators_enabled: false,
                is_elevated: false,
            }
        );
    }

    #[test]
    fn unelevated_administrator_counts_through_the_deny_only_group() {
        let mut groups = ordinary_groups();
        groups.insert(1, group(ADMINISTRATORS_GROUP_SID, SE_GROUP_USE_FOR_DENY_ONLY));
        let facts = token_facts_from_parts(USER.to_owned(), &groups, false);
        assert!(facts.in_administrators_group);
        assert!(!facts.administrators_enabled);
        assert!(!facts.is_elevated);
        assert!(!facts.is_system);
    }

    #[test]
    fn administrators_is_usable_only_when_enabled_and_not_deny_only() {
        let usable = |attributes| {
            has_enabled_administrators_group(&[group(ADMINISTRATORS_GROUP_SID, attributes)])
        };
        assert!(usable(ENABLED));
        assert!(usable(ENABLED | SE_GROUP_OWNER));
        assert!(usable(SE_GROUP_ENABLED));
        assert!(!usable(0));
        assert!(!usable(SE_GROUP_MANDATORY | SE_GROUP_ENABLED_BY_DEFAULT), "listed but off");
        assert!(!usable(SE_GROUP_USE_FOR_DENY_ONLY));
        assert!(!usable(ENABLED | SE_GROUP_USE_FOR_DENY_ONLY), "deny-only wins");
        assert!(!has_enabled_administrators_group(&[group("S-1-5-32-545", ENABLED)]));
        // A restricted token: elevated by its privileges, the group deny-only.
        let groups = [group(ADMINISTRATORS_GROUP_SID, SE_GROUP_USE_FOR_DENY_ONLY)];
        let facts = token_facts_from_parts(USER.to_owned(), &groups, true);
        assert!(facts.in_administrators_group && facts.is_elevated);
        assert!(!facts.administrators_enabled);
    }

    #[test]
    fn impersonation_levels_are_ordered_and_unknown_values_are_refused() {
        use ImpersonationLevel::{Anonymous, Delegation, Identification, Impersonation};
        let known = [Anonymous, Identification, Impersonation, Delegation];
        for (raw, level) in known.into_iter().enumerate() {
            assert_eq!(impersonation_level_from_raw(raw as i32), Some(level));
        }
        assert!(Anonymous < Identification && Identification < Impersonation);
        assert!(Impersonation < Delegation);
        for raw in [-1, 4, i32::MAX] {
            assert_eq!(impersonation_level_from_raw(raw), None);
        }
        // A process's own token is a primary token and has no level.
        let mut token = HANDLE::default();
        // SAFETY: valid pseudo-handle and a writable HANDLE, as in
        // `current_process_token_facts`.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.unwrap();
        // SAFETY: just opened; closed once when `owned` drops.
        let owned = unsafe { OwnedHandle::from_raw_handle(token.0) };
        assert_eq!(impersonation_level(owned.as_handle()).unwrap(), None);
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert!(matches!(impersonation_level(file.as_handle()), Err(TokenError::Api { .. })));
    }

    #[test]
    fn administrators_group_counts_with_any_attributes() {
        let any = [0, SE_GROUP_USE_FOR_DENY_ONLY, ENABLED, ENABLED | SE_GROUP_OWNER, u32::MAX];
        for attributes in any {
            assert!(has_administrators_group(&[group(ADMINISTRATORS_GROUP_SID, attributes)]));
        }
    }

    #[test]
    fn elevated_administrator_is_both() {
        let mut groups = ordinary_groups();
        groups.push(group(ADMINISTRATORS_GROUP_SID, ENABLED | SE_GROUP_OWNER));
        let facts = token_facts_from_parts(USER.to_owned(), &groups, true);
        assert!(facts.in_administrators_group);
        assert!(facts.administrators_enabled);
        assert!(facts.is_elevated);
        assert!(!facts.is_system);
    }

    #[test]
    fn system_is_recognised_by_its_user_sid_only() {
        let groups = [group(ADMINISTRATORS_GROUP_SID, ENABLED | SE_GROUP_OWNER)];
        let facts = token_facts_from_parts(LOCAL_SYSTEM_SID.to_owned(), &groups, true);
        assert!(facts.is_system);
        assert_eq!(facts.user_sid, "S-1-5-18");
        // SYSTEM as a group, or a look-alike user, is not SYSTEM.
        let as_group = [group(LOCAL_SYSTEM_SID, ENABLED)];
        assert!(!token_facts_from_parts(USER.to_owned(), &as_group, true).is_system);
        for other in ["S-1-5-19", "S-1-5-20", "S-1-5-180", "S-1-5-18-1", "s-1-5-18", ""] {
            assert!(!token_facts_from_parts(other.to_owned(), &[], true).is_system, "{other}");
        }
    }

    #[test]
    fn look_alike_groups_are_not_the_administrators_group() {
        let near = [
            "S-1-5-32-545",
            "S-1-5-32-5440",
            "S-1-5-32-54",
            "S-1-5-32-544-1",
            "S-1-5-32",
            // Domain Admins and the built-in Administrator account.
            "S-1-5-21-1111111111-2222222222-3333333333-512",
            "S-1-5-21-1111111111-2222222222-3333333333-500",
            "",
        ];
        let groups: Vec<TokenGroup> = near.iter().map(|sid| group(sid, ENABLED)).collect();
        assert!(!has_administrators_group(&groups));
        assert!(!has_administrators_group(&[]));
        // The user's own SID is not a group membership.
        let facts = token_facts_from_parts(ADMINISTRATORS_GROUP_SID.to_owned(), &groups, false);
        assert!(!facts.in_administrators_group);
    }

    #[test]
    fn live_current_process_token_is_readable() {
        let facts = current_process_token_facts().unwrap();
        assert!(facts.user_sid.starts_with("S-1-"), "{}", facts.user_sid);
        assert_eq!(facts.is_system, facts.user_sid == LOCAL_SYSTEM_SID);
        assert_eq!(Some(facts.is_elevated), crate::elevation::is_elevated());
        // Reading the same token twice gives the same facts.
        assert_eq!(current_process_token_facts().unwrap(), facts);
    }

    #[test]
    fn live_token_groups_convert_to_string_sids() {
        let mut token = HANDLE::default();
        // SAFETY: valid pseudo-handle and a writable HANDLE, as in
        // `current_process_token_facts`.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.unwrap();
        // SAFETY: just opened; closed once when `owned` drops.
        let owned = unsafe { OwnedHandle::from_raw_handle(token.0) };
        let listed = groups(HANDLE(owned.as_raw_handle())).unwrap();
        assert!(!listed.is_empty());
        assert!(listed.iter().all(|g| g.sid.starts_with("S-1-")));
        // Every token carries the Everyone group.
        assert!(listed.iter().any(|g| g.sid == "S-1-1-0"));
    }

    #[test]
    fn a_handle_that_is_not_a_token_is_an_error() {
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert!(matches!(token_facts(file.as_handle()), Err(TokenError::Api { .. })));
    }

    #[test]
    fn only_the_high_integrity_level_and_above_count_as_high() {
        // High, system and protected process.
        for sid in ["S-1-16-12288", "S-1-16-16384", "S-1-16-20480"] {
            assert!(is_high_integrity(sid), "{sid}");
        }
        // Untrusted, low, medium and medium plus; and what is no label at all.
        for sid in ["S-1-16-0", "S-1-16-4096", "S-1-16-8192", "S-1-16-8448", "S-1-16-12287"] {
            assert!(!is_high_integrity(sid), "{sid}");
        }
        for sid in ["", "S-1-16-", "S-1-16-12288-1", "S-1-5-18", "S-1-5-32-544", "S-1-16-high", "s-1-16-12288"] {
            assert!(!is_high_integrity(sid), "{sid:?}");
        }
        assert_eq!(HIGH_INTEGRITY_RID, 12_288);
    }

    /// Read-only on this machine: this process's own token has an integrity
    /// level, and it counts as elevated only when that level is high.
    #[test]
    fn this_process_is_elevated_only_at_high_integrity() {
        let mut token = HANDLE::default();
        // SAFETY: the pseudo-handle is always valid and `token` receives the
        // opened token.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.unwrap();
        // SAFETY: just opened, owned by nothing else, closed once on drop.
        let owned = unsafe { OwnedHandle::from_raw_handle(token.0) };
        let label = integrity_sid(HANDLE(owned.as_raw_handle())).unwrap();
        assert!(label.starts_with("S-1-16-"), "{label}");
        let facts = token_facts(owned.as_handle()).unwrap();
        assert!(!facts.is_elevated || is_high_integrity(&label), "{label}");
        let raw = is_elevated(HANDLE(owned.as_raw_handle())).unwrap();
        assert_eq!(facts.is_elevated, raw && is_high_integrity(&label));
    }
}
