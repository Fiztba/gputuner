use super::*;
use gt_ipc::Method;

const READ: Access = Access::Read;
const CONFIGURE: Access = Access::Configure;
const TUNE: Access = Access::Tune;
const OVERRIDE: Access = Access::Override;

/// Every combination of the five facts with the highest level it must give,
/// written out by hand: (SYSTEM, service's own account, Administrators
/// member, Administrators enabled and not deny-only, elevated) -> level held.
type Facts = (bool, bool, bool, bool, bool);

const TABLE: [(Facts, Access); 32] = [
    ((false, false, false, false, false), READ),
    // Elevated without the Administrators group is not an administrator.
    ((false, false, false, false, true), READ),
    // Enabled without the group being listed cannot come from a token; it
    // still grants nothing.
    ((false, false, false, true, false), READ),
    ((false, false, false, true, true), READ),
    // An administrator who has not elevated: tune, without a prompt.
    ((false, false, true, false, false), TUNE),
    // A restricted token: the group listed but deny-only or disabled, with an
    // elevating privilege kept. Tune, never override.
    ((false, false, true, false, true), TUNE),
    // The group enabled but the token not elevated: not override either.
    ((false, false, true, true, false), TUNE),
    ((false, false, true, true, true), OVERRIDE),
    ((false, true, false, false, false), TUNE),
    ((false, true, false, false, true), TUNE),
    ((false, true, false, true, false), TUNE),
    ((false, true, false, true, true), TUNE),
    ((false, true, true, false, false), TUNE),
    ((false, true, true, false, true), TUNE),
    ((false, true, true, true, false), TUNE),
    ((false, true, true, true, true), OVERRIDE),
    ((true, false, false, false, false), TUNE),
    ((true, false, false, false, true), TUNE),
    ((true, false, false, true, false), TUNE),
    ((true, false, false, true, true), TUNE),
    ((true, false, true, false, false), TUNE),
    ((true, false, true, false, true), TUNE),
    ((true, false, true, true, false), TUNE),
    ((true, false, true, true, true), OVERRIDE),
    ((true, true, false, false, false), TUNE),
    ((true, true, false, false, true), TUNE),
    ((true, true, false, true, false), TUNE),
    ((true, true, false, true, true), TUNE),
    ((true, true, true, false, false), TUNE),
    ((true, true, true, false, true), TUNE),
    ((true, true, true, true, false), TUNE),
    ((true, true, true, true, true), OVERRIDE),
];

fn caller(facts: Facts) -> Caller {
    let (is_system, is_service_user, in_administrators_group, administrators_enabled, is_elevated) =
        facts;
    Caller {
        is_system,
        is_service_user,
        in_administrators_group,
        administrators_enabled,
        is_elevated,
    }
}

#[test]
fn the_table_covers_every_combination_once() {
    let mut seen = std::collections::HashSet::new();
    for (facts, _) in TABLE {
        assert!(seen.insert(facts), "{facts:?} listed twice");
    }
    assert_eq!(seen.len(), 32);
}

#[test]
fn override_needs_the_group_enabled_and_the_token_elevated() {
    for (facts, level) in TABLE {
        let (_, _, member, enabled, elevated) = facts;
        assert_eq!(level == OVERRIDE, member && enabled && elevated, "{facts:?}");
    }
    // The restricted token of the review: deny-only Administrators, elevated.
    assert_eq!(level_of(Some(caller((false, false, true, false, true)))), TUNE);
}

#[test]
fn tune_is_held_by_exactly_the_accounts_that_hold_configure() {
    for (facts, level) in TABLE {
        let (system, service, member, _, _) = facts;
        // The contract's three reasons, elevated or not.
        assert_eq!(level >= TUNE, system || service || member, "{facts:?}");
        assert_eq!(level.allows(TUNE), level.allows(CONFIGURE), "{facts:?}");
        // So the highest level a client holds is never `configure` itself.
        assert_ne!(level, CONFIGURE, "{facts:?}");
    }
}

#[test]
fn level_for_every_combination_of_facts() {
    for (facts, expected) in TABLE {
        assert_eq!(level_of(Some(caller(facts))), expected, "{facts:?}");
    }
    assert_eq!(level_of(None), READ, "an unreadable token holds the lowest level");
}

/// The callers the service really meets, each as the facts Windows gives
/// for its token.
#[test]
fn level_for_every_kind_of_caller() {
    // (SYSTEM, the service's own account, member, enabled, elevated)
    let kinds: [(&str, Option<Facts>, Access); 11] = [
        ("a standard user", Some((false, false, false, false, false)), READ),
        // A member of another privileged group, elevated: not an administrator.
        ("an elevated non-administrator", Some((false, false, false, false, true)), READ),
        // The owner's decision of 2026-11-12: no elevation prompt for tuning.
        ("an administrator who has not elevated", Some((false, false, true, false, false)), TUNE),
        ("an elevated administrator", Some((false, false, true, true, true)), OVERRIDE),
        // Deny-only Administrators with an elevating privilege kept.
        ("a restricted administrator token", Some((false, false, true, false, true)), TUNE),
        // A console run of the service by a standard user, and its own client.
        ("the account the service runs as", Some((false, true, false, false, false)), TUNE),
        // LocalSystem carries Administrators enabled and counts as elevated.
        ("SYSTEM", Some((true, false, true, true, true)), OVERRIDE),
        ("SYSTEM, when it is also the service", Some((true, true, true, true, true)), OVERRIDE),
        // SYSTEM is SYSTEM whatever its groups say, but override is decided
        // by the group and the elevation alone.
        ("a SYSTEM token without the group", Some((true, false, false, false, false)), TUNE),
        // Offered for identification only, or anonymously: not classified.
        ("a token below the impersonation level", None, READ),
        ("a token that could not be read", None, READ),
    ];
    for (kind, facts, expected) in kinds {
        let who = facts.map(caller);
        assert_eq!(level_of(who), expected, "{kind}");
        // What that means for the methods of this build.
        let may = |required| decide(who, required).is_ok();
        assert!(may(READ), "{kind}");
        assert_eq!(may(CONFIGURE), expected >= TUNE, "{kind}");
        assert_eq!(may(TUNE), expected >= TUNE, "{kind}");
        assert_eq!(decide(who, Method::Apply.access()).is_ok(), expected >= TUNE, "{kind}");
        assert_eq!(decide(who, Method::GetControls.access()), Ok(()), "{kind}");
        assert_eq!(decide(who, Method::GetOverride.access()), Ok(()), "{kind}");
        // Override: an elevated administrator and SYSTEM, nobody else.
        assert_eq!(may(OVERRIDE), expected == OVERRIDE, "{kind}");
        let image = decide(who, Method::PutFirmwareImage.access()).is_ok();
        assert_eq!(image, expected == OVERRIDE, "{kind}");
    }
}

#[test]
fn decision_for_every_combination_of_facts_and_required_level() {
    let callers = TABLE.iter().map(|&(facts, held)| (Some(caller(facts)), held));
    for (who, held) in callers.chain([(None, READ)]) {
        // Reading is open to every client that got through the pipe's DACL.
        assert_eq!(decide(who, READ), Ok(()), "{who:?}");
        // Configure and tune: exactly the clients holding tune or more.
        for required in [CONFIGURE, TUNE] {
            let decision = decide(who, required);
            if held == READ {
                let refusal = Refusal::NeedsLevel { required, held: READ };
                assert_eq!(decision, Err(refusal), "{who:?}");
            } else {
                assert_eq!(decision, Ok(()), "{who:?}");
            }
        }
        // Override: exactly the clients that hold it, decided like the
        // other levels.
        let decision = decide(who, OVERRIDE);
        if held == OVERRIDE {
            assert_eq!(decision, Ok(()), "{who:?}");
        } else {
            assert_eq!(decision, Err(Refusal::NeedsLevel { required: OVERRIDE, held }), "{who:?}");
        }
    }
}

#[test]
fn configure_and_tune_are_granted_for_exactly_the_three_reasons_in_the_contract() {
    for required in [CONFIGURE, TUNE] {
        let allowed = |facts| decide(Some(caller(facts)), required).is_ok();
        assert!(allowed((true, false, false, false, false)), "SYSTEM");
        assert!(allowed((false, true, false, false, false)), "the account the service runs as");
        assert!(
            allowed((false, false, true, false, false)),
            "an administrator who has not elevated"
        );
        assert!(!allowed((false, false, false, false, false)), "a standard user");
        assert!(!allowed((false, false, false, false, true)), "elevation alone");
        assert!(decide(None, required).is_err(), "a token that was withheld");
    }
}

#[test]
fn every_method_is_decided_by_its_own_level() {
    let user = Some(caller((false, false, false, false, false)));
    let admin = Some(caller((false, false, true, false, false)));
    let elevated = Some(caller((false, false, true, true, true)));
    let system = Some(caller((true, false, true, true, true)));
    for method in Method::ALL {
        let needs_more = method.access() != READ;
        assert_eq!(decide(user, method.access()).is_err(), needs_more, "{method:?}");
        assert_eq!(decide(None, method.access()).is_err(), needs_more, "{method:?}");
        let beyond = method.access() == OVERRIDE;
        assert_eq!(decide(admin, method.access()).is_err(), beyond, "{method:?}");
        assert!(decide(elevated, method.access()).is_ok(), "{method:?}");
        assert!(decide(system, method.access()).is_ok(), "{method:?}");
        // The eight methods of this build that need override.
        let override_methods = [
            Method::PutFirmwareImage,
            Method::ReadFirmwareImage,
            Method::ApplyOverride,
            Method::RemoveOverride,
            Method::KeepOverride,
            Method::SetAllowUnvalidatedOverrides,
            Method::RemoveForeignOverride,
            Method::ReloadDriver,
        ];
        assert_eq!(beyond, override_methods.contains(&method), "{method:?}");
    }
    assert_eq!(Method::GetOverride.access(), READ);
    assert_eq!(Method::PutFirmwareImage.access(), OVERRIDE);
    assert_eq!(Method::ReadFirmwareImage.access(), OVERRIDE);
    assert_eq!(Method::SetAdapterRating.access(), CONFIGURE);
    // Reading the controls and the state is open to every client; changing
    // hardware needs tune.
    assert_eq!(Method::GetControls.access(), READ);
    assert_eq!(Method::GetTuningState.access(), READ);
    assert_eq!(Method::Apply.access(), TUNE);
    assert_eq!(Method::Revert.access(), TUNE);
}

#[test]
fn refusals_say_not_permitted_name_the_levels_and_say_who_may_call() {
    let needs = Refusal::NeedsLevel { required: CONFIGURE, held: READ }.to_string();
    assert!(needs.starts_with("not permitted: "), "{needs}");
    assert!(needs.contains("`configure`") && needs.contains("`read`"), "{needs}");
    let tune = Refusal::NeedsLevel { required: TUNE, held: READ }.to_string();
    assert_eq!(
        tune,
        "not permitted: this method needs the `tune` access level and this client holds `read`; \
         it is open to members of this computer's Administrators group (elevated or not), to \
         SYSTEM and to the account the service runs as, when they connect at the impersonation \
         level"
    );
    // The same accounts hold both levels, and the text says the same.
    assert_eq!(needs, tune.replace("`tune`", "`configure`"));
    let beyond = Refusal::NeedsLevel { required: OVERRIDE, held: TUNE }.to_string();
    assert!(beyond.contains("`override`") && beyond.contains("holds `tune`"), "{beyond}");
    assert_eq!(
        beyond,
        "not permitted: this method needs the `override` access level and this client holds \
         `tune`; it is open to an elevated administrator, such as a terminal opened with \"Run as \
         administrator\", and to SYSTEM"
    );
    // Every level has a name, the one the contract uses.
    let names: Vec<&str> = Access::ALL.into_iter().map(level_name).collect();
    assert_eq!(names, ["read", "configure", "tune", "override"]);
}

fn facts(user_sid: &str, admin: bool, elevated: bool) -> TokenFacts {
    TokenFacts {
        is_system: user_sid == token::LOCAL_SYSTEM_SID,
        user_sid: user_sid.to_owned(),
        in_administrators_group: admin,
        administrators_enabled: admin && elevated,
        is_elevated: elevated,
    }
}

#[test]
fn the_service_account_is_matched_by_exact_sid_only() {
    const USER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
    let same = Caller::from_facts(&facts(USER, false, false), Some(USER));
    assert_eq!(same, caller((false, true, false, false, false)));
    for other in ["S-1-5-21-1111111111-2222222222-3333333333-1002", "S-1-5-18", "", "s-1-5-21"] {
        let c = Caller::from_facts(&facts(USER, false, false), Some(other));
        assert!(!c.is_service_user, "{other:?}");
        assert_eq!(level_of(Some(c)), READ);
    }
    // The service's own account could not be read: nobody matches it.
    assert!(!Caller::from_facts(&facts(USER, false, false), None).is_service_user);
    let system = Caller::from_facts(&facts("S-1-5-18", true, true), None);
    assert_eq!(system, caller((true, false, true, true, true)));
    let admin = Caller::from_facts(&facts(USER, true, false), None);
    assert_eq!(level_of(Some(admin)), TUNE);
    let elevated = Caller::from_facts(&facts(USER, true, true), None);
    assert_eq!(level_of(Some(elevated)), OVERRIDE);
}

#[test]
fn a_handle_that_is_not_a_connected_pipe_identifies_nobody() {
    let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
    let handle = HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&file));
    for handle in [HANDLE::default(), handle] {
        match identify_pipe_client(handle, None) {
            Identification::Unknown(why) => assert!(why.contains("ImpersonateNamedPipeClient")),
            other => panic!("expected no identification, got {other:?}"),
        }
    }
    assert!(service_user_sid().is_some_and(|sid| sid.starts_with("S-1-")));
}

#[test]
fn a_save_blocked_by_the_services_own_rights_is_told_apart() {
    use gt_engine::settings_store::SettingsStoreError as E;
    use gt_platform::secure_dir::SecureDirError;
    use std::io::{Error, ErrorKind};
    const USER: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";
    let path = || std::path::PathBuf::from(r"C:\ProgramData\GPUTuner2");
    // What an unelevated service gets from Windows: ERROR_INVALID_OWNER.
    let not_created = || E::NotCreated {
        path: path(),
        source: SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_051b },
    };
    let untrusted =
        || E::Untrusted { path: path(), source: SecureDirError::Owner { sid: USER.into() } };
    let open_denied = || SecureDirError::Open(Error::from(ErrorKind::PermissionDenied));
    let denied = || E::Io { path: path(), source: open_denied() };
    // What an unelevated service gets when the folder is there and trusted:
    // the new file may not be created in it.
    let file_denied = || E::Io {
        path: path(),
        source: SecureDirError::Api { call: "CreateFileW", code: 0x8007_0005 },
    };
    let plain_user = facts(USER, false, false);
    let unelevated_admin = facts(USER, true, false);
    // Elevated through some other privileged group: not an administrator.
    let elevated_other = facts(USER, false, true);
    let elevated = facts(USER, true, true);
    let system = facts(token::LOCAL_SYSTEM_SID, true, true);
    // The contract's definition: SYSTEM, or elevated with the Administrators
    // group enabled.
    for without in [&plain_user, &unelevated_admin, &elevated_other] {
        assert!(!has_administrator_rights(without), "{without:?}");
    }
    assert!(has_administrator_rights(&elevated) && has_administrator_rights(&system));
    // SYSTEM counts whatever its elevation flag and its groups say.
    let bare_system = TokenFacts {
        is_elevated: false,
        in_administrators_group: false,
        administrators_enabled: false,
        ..system.clone()
    };
    assert!(has_administrator_rights(&bare_system));

    // An existing folder that is not trusted is not cured by elevation, and neither is a
    // creation that failed for a reason other than rights (here: path not found).
    let not_created_other_cause = E::NotCreated {
        path: path(),
        source: SecureDirError::Api { call: "CreateDirectoryW", code: 0x8007_0003 },
    };
    for error in [untrusted(), not_created_other_cause] {
        for service in [&plain_user, &unelevated_admin, &elevated_other, &elevated, &system] {
            assert_eq!(save_blocked_by_rights(&error, Some(service)), None, "{error}");
        }
    }
    assert!(untrusted().to_string().contains("An administrator has to remove it"));
    assert!(!untrusted().to_string().contains("repair"), "an untrusted folder is never repaired");

    for error in [not_created(), denied(), file_denied()] {
        for service in [&plain_user, &unelevated_admin, &elevated_other] {
            assert_eq!(
                save_blocked_by_rights(&error, Some(service)),
                Some(ServiceNotElevated),
                "{error}"
            );
        }
        // With administrator rights the cause is something else.
        for service in [&elevated, &system] {
            assert_eq!(save_blocked_by_rights(&error, Some(service)), None, "{error}");
        }
        // The service's own token could not be read: nothing is assumed.
        assert_eq!(save_blocked_by_rights(&error, None), None, "{error}");
    }
    // Failures that administrator rights would not cure stay what they are.
    for error in [
        E::Io { path: path(), source: SecureDirError::Open(Error::from(ErrorKind::NotFound)) },
        E::Corrupt { path: path(), reason: "not JSON".into() },
        E::LegacyDirectory { path: path() },
        // A file that is there and not trusted, and a data folder that
        // cannot be located: neither is cured by elevation.
        E::UntrustedFile { path: path(), source: SecureDirError::HardLinks { count: 2 } },
        E::NoDirectory { reason: "the data folder cannot be located".into() },
    ] {
        assert_eq!(save_blocked_by_rights(&error, Some(&plain_user)), None, "{error}");
    }
    assert_eq!(
        ServiceNotElevated.to_string(),
        "the service is not running with administrator rights, so machine settings cannot be stored"
    );
    assert!(service_token_facts().is_some());

    // The same rule for every store in the data folder: a failure counts as
    // the service's own lack of rights only when rights would cure it and
    // the service is known to have none.
    for (cured_by_rights, service, lacking) in [
        (true, Some(&plain_user), true),
        (true, Some(&unelevated_admin), true),
        (true, Some(&elevated), false),
        (true, Some(&system), false),
        (true, None, false),
        (false, Some(&plain_user), false),
        (false, Some(&system), false),
        (false, None, false),
    ] {
        assert_eq!(lacks_rights_for(cured_by_rights, service), lacking, "{service:?}");
    }
}
