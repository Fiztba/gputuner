//! Everything that can go wrong in the client, as sentences a user can act on.

/// Everything that can go wrong in the client.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Usage(String),
    #[error(
        "the GPUTuner service is not running. To install it, run 'gputuner service install' \
         from an administrator terminal (use --direct to read the hardware without the service)"
    )]
    ServiceNotRunning,
    #[error("could not talk to the service: {0}")]
    Pipe(String),
    /// The connection failed before the request was written: it did not
    /// reach the service, so it changed nothing. (A [`CliError::Pipe`] from
    /// a call is a connection lost after the request was written.)
    #[error(
        "could not talk to the service: {0}. The request did not reach it, so nothing was changed \
         by it"
    )]
    Unsent(String),
    /// A step of a command that reloads whose request did not reach the
    /// service on any of the connections tried (`reason` is the last
    /// failure; `last` says what the state was at the last read).
    #[error(
        "'{method}' did not reach the service ({reason}), so nothing was changed by it; \
         'gputuner {command}' tried again on new connections for 10 s. {last}"
    )]
    Undelivered { command: &'static str, method: String, reason: String, last: String },
    #[error(
        "the pipe {pipe} is owned by {owner} and served by {server}, which is not the GPUTuner \
         service: its pipe is owned by SYSTEM, Administrators or your own account. Nothing was \
         sent to it. 'gputuner service status' shows more (use --direct to read the hardware \
         without the service)",
        pipe = gt_ipc::PIPE_NAME
    )]
    UntrustedPipe {
        /// String SID of the pipe's owner.
        owner: String,
        /// The server process, as "process 1234" or "an unknown process".
        server: String,
    },
    #[error(
        "the GPUTuner service is still finding the hardware and did not finish within 30 s. \
         Try again shortly; 'gputuner service status' shows what the service is doing"
    )]
    ServiceStarting,
    /// The service answered `busy`, with its own sentence for why: every
    /// slot taken, too many connections of this account, or readings asked
    /// for too fast. Nothing was done.
    #[error("the GPUTuner service is busy: {0}")]
    ServiceBusy(String),
    #[error("the service refused '{method}': {message} ({code})")]
    Service { method: String, code: String, message: String },
    #[error(
        "'{0}' needs the running GPUTuner service: the settings file is written only by the \
         service, and --direct (or running without the service) only reads. To install the \
         service, run 'gputuner service install' from an administrator terminal"
    )]
    NeedsService(String),
    #[error("'frames' needs the running GPUTuner service, which measures them")]
    FramesNeedService,
    #[error("'history' needs the running GPUTuner service, which records it")]
    HistoryNeedsService,
    /// There was nothing to measure, in a sentence.
    #[error("{0}")]
    NoFrames(String),
    #[error(
        "changing the adapter rating was not permitted for this Windows account.\n\
         It may be changed by a member of this computer's Administrators group (no elevated \
         prompt is needed), by SYSTEM, or by the account the service runs as.\n\
         Any local user may read it: gputuner adapter\n\
         (the service said: {0})"
    )]
    NotPermitted(String),
    #[error(
        "The adapter rating is stored for the whole machine, and the GPUTuner service that \
         answered runs without administrator rights, so it cannot store it. Install the \
         service: run 'gputuner service install' from an administrator terminal. Reading works \
         without the service: gputuner --direct adapter"
    )]
    ServiceNotElevated,
    /// `tune set` or `tune revert` (the field says which) without the
    /// service: nothing but the service changes hardware.
    #[error(
        "'{0}' needs the installed GPUTuner service: a GPU's settings are changed only by the \
         service, which writes its journal first and watches what is applied, and --direct (or \
         running without the service) only reads. To install the service, run 'gputuner service \
         install' from an administrator terminal. The controls can be seen without it: gputuner \
         --direct tune"
    )]
    TuningNeedsService(&'static str),
    /// The service refused a change with a sentence that says it all:
    /// `out_of_range`, `not_available`, `readback_mismatch`, `gpu_mismatch`.
    #[error("{0}")]
    Refused(String),
    /// The service answered `access_denied` to `apply` or `revert`: this
    /// account does not hold `tune`. The field is the service's sentence.
    #[error(
        "changing a GPU's settings was not permitted for this Windows account.\n\
         Tuning is open to a member of this computer's Administrators group (no elevated prompt \
         is needed), to SYSTEM, and to the account the service runs as.\n\
         Any local user may look at the controls: gputuner tune\n\
         (the service said: {0})"
    )]
    TuneNotPermitted(String),
    /// The service answered `access_denied` to an `apply` from `tune set` or
    /// `profile apply` (`command` says which) that names a value above its
    /// control's factory maximum: such a value needs the `override` level,
    /// which only an elevated administrator holds. `said` is the service's
    /// sentence, printed as it is. Exit code 3.
    #[error("{}", limit_needs_elevation(command, said))]
    LimitNeedsElevation { command: &'static str, said: String },
    /// The service answered `unknown_method` to a method this program knows.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot tune. To replace it with this version, run 'gputuner service \
         install' again from an administrator terminal. Until then the controls can be seen \
         without the service: gputuner --direct tune"
    )]
    ServiceTooOld { method: String },
    /// The service answered `service_not_elevated` to `apply` or `revert`:
    /// it cannot use its data folder, so it has no journal to write first.
    #[error(
        "The GPUTuner service that answered runs without administrator rights, so it cannot use \
         the journal that every change is written to first, and nothing was changed. Install the \
         service: run 'gputuner service install' from an administrator terminal. The controls \
         can be seen without it: gputuner --direct tune"
    )]
    TuningServiceNotElevated,
    /// Any other failure of `apply` or `revert`. What the hardware holds
    /// afterwards is for the tuning state and its newest incident to say.
    #[error(
        "the service could not complete the change: {message} ({code}). 'gputuner tune' shows \
         what is applied now and the newest incident"
    )]
    ChangeFailed { code: String, message: String },
    /// `cpu-cap set` or `cpu-cap clear` (the field says which) without the
    /// service: only the service sets the cap on the processor's frequency.
    #[error(
        "'gputuner {0}' needs the installed GPUTuner service: the cap on the processor's frequency \
         is set and put back only by the service, which writes its journal first and watches the \
         cap, and --direct (or running without the service) sets no cap. To install the service, \
         run 'gputuner service install' from an administrator terminal. The cap can be seen \
         without it: gputuner --direct cpu-cap"
    )]
    CpuCapNeedsService(&'static str),
    /// The service answered `access_denied` to `set_cpu_cap` or
    /// `clear_cpu_cap`: this account does not hold `tune`. The field is the
    /// service's sentence.
    #[error(
        "changing the cap on the processor's frequency was not permitted for this Windows \
         account.\n\
         It is open to a member of this computer's Administrators group (no elevated prompt is \
         needed), to SYSTEM, and to the account the service runs as.\n\
         Any local user may look at the cap: gputuner cpu-cap\n\
         (the service said: {0})"
    )]
    CpuCapNotPermitted(String),
    /// The service answered `unknown_method` to a method of the cap.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and has no cap on the processor's frequency. Nothing was changed. To \
         replace it with this version, run 'gputuner service install' again from an administrator \
         terminal"
    )]
    CpuCapServiceTooOld { method: String },
    /// The service answered `service_not_elevated` to a change of the cap:
    /// it cannot use its data folder, so it has no journal to write first.
    #[error(
        "The GPUTuner service that answered runs without administrator rights, so it cannot use \
         the journal that every change is written to first, and nothing was changed. Install the \
         service: run 'gputuner service install' from an administrator terminal"
    )]
    CpuCapServiceNotElevated,
    /// Any other failure of `set_cpu_cap` or `clear_cpu_cap`. What the plan
    /// holds afterwards is for the cap's state and its newest incident to say.
    #[error(
        "the service could not complete the change: {message} ({code}). 'gputuner cpu-cap' shows \
         the cap now and the newest incident"
    )]
    CpuCapChangeFailed { code: String, message: String },
    /// A `budget` form that changes something (the field says which)
    /// without the service: only the service stores the budget's numbers,
    /// switches the budget on and runs a calibration.
    #[error(
        "'gputuner {0}' needs the installed GPUTuner service: the budget's numbers are stored, the \
         budget is switched on and off, and calibrations are run only by the service, and \
         --direct (or running without the service) switches nothing, stores nothing and runs no \
         calibration. To install the service, run 'gputuner service install' from an \
         administrator terminal. The numbers can be seen without it: gputuner --direct budget"
    )]
    BudgetNeedsService(&'static str),
    /// The service answered `access_denied` to `start_calibration`,
    /// `cancel_calibration`, `set_system_reserve`, `set_budget_enabled` or
    /// `set_total_draw_limit`: this account does not hold `configure`. `what` names the change; `said` is the service's
    /// sentence.
    #[error(
        "{what} was not permitted for this Windows account.\n\
         It may be done by a member of this computer's Administrators group (no elevated prompt \
         is needed), by SYSTEM, or by the account the service runs as.\n\
         Any local user may read the budget's numbers: gputuner budget\n\
         (the service said: {said})"
    )]
    BudgetNotPermitted { what: &'static str, said: String },
    /// The service answered `unknown_method` to a method of the budget.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and has no adapter power budget's numbers. Nothing was changed. To \
         replace it with this version, run 'gputuner service install' again from an administrator \
         terminal. Until then the numbers can be read without the service: gputuner --direct \
         budget"
    )]
    BudgetServiceTooOld { method: String },
    /// The service answered `service_not_elevated` to a change of the
    /// budget's numbers: it cannot store them in its data folder.
    #[error(
        "The GPUTuner service that answered runs without administrator rights, so it cannot \
         store the budget's numbers or run a calibration, and nothing was changed. Install the \
         service: run 'gputuner service install' from an administrator terminal"
    )]
    BudgetServiceNotElevated,
    /// A calibration that was watched and stored no number: it ended with
    /// a refusal, was cancelled, was still under way at the bound of the
    /// wait, or the watch lost the service. `report` is printed on standard
    /// output first, the state included. Exit code 1.
    #[error("{why}")]
    CalibrationUnfinished {
        /// The command's report, printed first.
        report: String,
        /// One sentence on how it ended.
        why: String,
    },
    /// A `test` form that runs or stops a test (the field says which)
    /// without the service, which keeps the record of tests and puts a tune
    /// back that fails.
    #[error(
        "'gputuner {0}' needs the installed GPUTuner service: it watches the GPU during a test and \
         puts back a tune that fails. To install the service, run 'gputuner service install' from \
         an administrator terminal"
    )]
    TestNeedsService(&'static str),
    /// The service answered `access_denied` to a method of a test: this
    /// account does not hold `tune`. The field is the service's sentence.
    #[error(
        "testing a tune was not permitted for this Windows account.\n\
         It is open to a member of this computer's Administrators group (no elevated prompt is \
         needed), to SYSTEM, and to the account the service runs as.\n\
         (the service said: {0})"
    )]
    TestNotPermitted(String),
    /// The service answered `unknown_method` to a method of a test.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and has no tests. To replace it with this version, run 'gputuner service \
         install' again from an administrator terminal"
    )]
    TestServiceTooOld { method: String },
    /// The service answered `unknown_method` to a method of the auto-tuner.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and has no auto-tuner. To replace it with this version, run 'gputuner \
         service install' again from an administrator terminal"
    )]
    AutoTuneServiceTooOld { method: String },
    /// A `tune auto` form that runs, stops or forgets a search (the field
    /// says which) without the service, which does the searching.
    #[error(
        "'gputuner {0}' needs the installed GPUTuner service: it applies every value and puts back \
         one that fails. To install the service, run 'gputuner service install' from an \
         administrator terminal"
    )]
    AutoTuneNeedsService(&'static str),
    /// A test that was not passed: it failed, or it ended before it could
    /// say anything. `report` is printed on standard output first. Exit
    /// code 1.
    #[error("{why}")]
    TestUnfinished {
        /// The command's report, printed first.
        report: String,
        /// One sentence on how it ended.
        why: String,
    },
    /// A command was not told which GPU it is about, or was told one that is
    /// not there. Wrong usage; the message lists the ids.
    #[error("{0}")]
    WhichGpu(String),
    /// `tune set` or `tune revert` on a machine where no GPU was found.
    #[error(
        "no GPU was found on this machine, so there is nothing to tune ('gputuner status' shows \
         what was found)"
    )]
    NoGpu,
    /// What is applied could not be read (direct mode only: the service
    /// always knows). Never reported as "nothing applied".
    #[error("what is applied is not known: {0}")]
    StateUnknown(String),
    /// A `profile` command that changes something (the field says which)
    /// without the service: profiles are changed only by the service.
    #[error(
        "'{0}' needs the installed GPUTuner service: profiles are stored and changed only by the \
         service, and --direct (or running without the service) only reads. To install the \
         service, run 'gputuner service install' from an administrator terminal. The stored \
         profiles can be listed with: gputuner profile"
    )]
    ProfilesNeedService(&'static str),
    /// The service answered `access_denied` to `put_profile` or
    /// `delete_profile`. The field is the service's sentence.
    #[error(
        "changing the stored profiles was not permitted for this Windows account.\n\
         Profiles may be changed by a member of this computer's Administrators group (no \
         elevated prompt is needed), by SYSTEM, and by the account the service runs as.\n\
         Any local user may list them: gputuner profile\n\
         (the service said: {0})"
    )]
    ProfilesNotPermitted(String),
    /// The service answered `unknown_method` to a profile method: it was
    /// built before profiles existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and has no profiles. To replace it with this version, run 'gputuner \
         service install' again from an administrator terminal"
    )]
    ProfilesServiceTooOld { method: String },
    /// The service answered `unknown_method` to `get_power_policies`: it
    /// was built before `gputuner policies` existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot show the power policies. To replace it with this version, \
         run 'gputuner service install' again from an administrator terminal. Until then they \
         can be read without the service: gputuner --direct policies"
    )]
    PoliciesServiceTooOld { method: String },
    /// The service answered `service_not_elevated` to a profile change: it
    /// cannot write its data folder, where the profiles are kept.
    #[error(
        "The GPUTuner service that answered runs without administrator rights, so it cannot \
         store profiles, and nothing was changed. Install the service: run 'gputuner service \
         install' from an administrator terminal"
    )]
    ProfilesServiceNotElevated,
    /// Any other failure of `put_profile` or `delete_profile`.
    #[error(
        "the service could not complete the change: {message} ({code}). 'gputuner profile' shows \
         the stored profiles"
    )]
    ProfileChangeFailed { code: String, message: String },
    /// No stored profile has the name that was typed. The field says what
    /// was looked through and what is there.
    #[error("{0}")]
    NoSuchProfile(String),
    /// The stored profiles could not be read (direct mode only: the
    /// service always knows). Never reported as "no profiles".
    #[error("the stored profiles are not known: {0}")]
    ProfilesUnknown(String),
    #[error("could not start the in-process engine: {0}")]
    Engine(String),
    #[error(
        "the data folder cannot be located: {0}. The command stops here, because machine state \
         is never read from another place"
    )]
    DataFolder(String),
    #[error("unexpected data: {0}")]
    Data(String),
    /// The service answered `unknown_method` to `get_override`: it was built
    /// before `gputuner override` existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot show the power-ceiling override. To replace it with this \
         version, run 'gputuner service install' again from an administrator terminal. Until then \
         it can be read without the service: gputuner --direct override"
    )]
    OverrideServiceTooOld { method: String },
    /// The service answered `unknown_method` to `put_firmware_image`.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot take a firmware image. To replace it with this version, run \
         'gputuner service install' again from an administrator terminal. Until then 'gputuner \
         --direct override image <file>' shows what the image gives without storing it"
    )]
    ImageServiceTooOld { method: String },
    /// The service answered `unknown_method` to `read_firmware_image`: it
    /// was built before the service read the image itself.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot read the firmware image from the driver. To replace it with \
         this version, run 'gputuner service install' again from an administrator terminal. Until \
         then the image can be given as a file: gputuner override image <file>"
    )]
    ImageReadServiceTooOld { method: String },
    /// The service answered `unknown_method` to `plan_override`: it was
    /// built before `gputuner override plan` existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot plan a power-ceiling override. To replace it with this \
         version, run 'gputuner service install' again from an administrator terminal. Until then \
         a plan can be made without the service: gputuner --direct override plan"
    )]
    PlanServiceTooOld { method: String },
    /// A command that needs the `override` level (`command` says which:
    /// `override image`, `override apply`, `override remove`) from a
    /// terminal that is not elevated, or refused by the service with
    /// `access_denied` (`said` is then its sentence). Exit code 3.
    #[error("{}", needs_elevation(command, said.as_deref()))]
    OverrideNeedsElevation { command: &'static str, said: Option<String> },
    /// A command that needs the `override` level (`command` says which)
    /// with no service running: only the service keeps a firmware image and
    /// writes or removes an override, and the command never falls back by
    /// itself.
    #[error("{}", needs_service(command))]
    OverrideNeedsService { command: &'static str },
    /// The service answered `unknown_method` to `apply_override`,
    /// `remove_override` or `keep_override`:
    /// it was built before that method existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot {}. Nothing was changed. To replace it with this version, \
         run 'gputuner service install' again from an administrator terminal",
        too_old_work(method)
    )]
    OverrideWriteServiceTooOld { method: String },
    /// Any other failure of `apply_override`, `remove_override` or
    /// `keep_override` (`command` says which). What holds afterwards is for `gputuner override` to say.
    #[error(
        "the service could not complete 'gputuner {command}': {message} ({code}). 'gputuner \
         override' shows {}",
        shows_now(command)
    )]
    OverrideChangeFailed { command: &'static str, code: String, message: String },
    /// A firmware image file that was refused before anything was sent, or
    /// an image the in-process engine did not take. The field says why.
    #[error("{0}")]
    Image(String),
    /// `override remove --offline` from a terminal that is not elevated, or
    /// one Windows would not say is elevated. It deletes registry values
    /// itself, which only an elevated administrator may. Exit code 3.
    #[error(
        "'gputuner override remove --offline' needs an elevated administrator terminal: it reads \
         and deletes the override values in the display adapters' registry keys itself, without \
         the service, which only an elevated administrator may. Nothing was read or changed. Open \
         a terminal as administrator and run the same command there"
    )]
    OfflineNeedsElevation,
    /// `override remove --offline --yes` ran and did not finish everything
    /// it set out to do: its report, already printed, says what is left.
    #[error(
        "the offline removal did not finish: what is left is said above. 'gputuner override \
         remove --offline' shows what is in the keys now"
    )]
    OfflineIncomplete,
    /// A reload of the graphics driver (`override reload --yes`, `--now`,
    /// the proof's chain) that did not end where the command meant it to:
    /// closed as `ineffective`, `unexpected` or `reload_failed`, still
    /// waiting, a restart of Windows asked for, ninety seconds without an
    /// end, or a step that stopped. `report` is what the command has to say,
    /// the state included, printed on standard output before the message.
    /// Exit code 1, as for every refusal of the service.
    #[error("{why}")]
    ReloadUnfinished {
        /// The command's report, printed first.
        report: String,
        /// One sentence on where it stopped.
        why: String,
    },
}

impl CliError {
    /// Whether this is the service's `access_denied`: the client lacks the
    /// access level the request needs.
    pub(crate) fn is_access_denied(&self) -> bool {
        matches!(self, Self::Service { code, .. } if code == "access_denied")
    }
}

/// The command that takes a firmware image, as typed after `gputuner`.
const IMAGE: &str = "override image";

/// The command that keeps an override, as typed after `gputuner`.
const KEEP: &str = "override keep";

/// The command that removes another tool's override values, as typed after
/// `gputuner`.
const FOREIGN: &str = "override remove-foreign";

/// The command that reloads the graphics driver, as typed after `gputuner`.
const RELOAD: &str = "override reload";

/// What the service does for `command` only at the `override` level, in a
/// sentence's words.
fn override_work(command: &str) -> &'static str {
    match command {
        IMAGE => "takes a firmware image",
        RELOAD => "reloads the graphics driver",
        "override apply" => "writes a power-ceiling override",
        "override remove" => "removes a power-ceiling override",
        FOREIGN => "shows and removes override values another tool wrote",
        KEEP => "keeps a power-ceiling override",
        _ => "does this",
    }
}

/// What a service that does not know `method` cannot do, in a sentence's
/// words.
fn too_old_work(method: &str) -> &'static str {
    match method {
        "keep_override" => "keep a power-ceiling override",
        "remove_foreign_override" => "remove override values another tool wrote",
        "reload_driver" => "reload the graphics driver",
        _ => "write or remove a power-ceiling override",
    }
}

/// What `gputuner override` shows after a change `command` could not
/// complete, in a sentence's words.
fn shows_now(command: &str) -> &'static str {
    match command {
        KEEP | RELOAD => "the override's state now",
        _ => "what is in the GPU's driver key now",
    }
}

/// The message of [`CliError::OverrideNeedsElevation`]. Only `override
/// image` has a form that needs no rights: `--direct`, which stores nothing.
fn needs_elevation(command: &str, said: Option<&str>) -> String {
    let direct = if command == IMAGE {
        ". 'gputuner --direct override image <file>' shows what the image gives without storing \
         it, and needs no rights"
    } else {
        ". Nothing was sent to the service and nothing was changed"
    };
    let said = said.map_or_else(String::new, |said| format!(" (the service said: {said})"));
    format!(
        "'gputuner {command}' needs an elevated administrator terminal: the service {} only for an \
         administrator whose terminal runs elevated. Run it from an administrator terminal{direct}\
         {said}",
        override_work(command)
    )
}

/// The message of [`CliError::LimitNeedsElevation`]: the service's sentence,
/// then that nothing was changed and where the same command would be taken.
fn limit_needs_elevation(command: &str, said: &str) -> String {
    let said = said.trim_end().trim_end_matches('.');
    format!(
        "{said}. Nothing was changed: run 'gputuner {command}' again from an elevated \
         administrator terminal"
    )
}

/// The message of [`CliError::OverrideNeedsService`].
fn needs_service(command: &str) -> String {
    let what = match command {
        IMAGE => "only the service keeps a firmware image",
        KEEP => "only the service keeps a power-ceiling override, and it has no --direct form",
        RELOAD => {
            "only the service reloads the graphics driver, and the command has no --direct form"
        }
        FOREIGN => {
            "only the service saves and removes override values another tool wrote, and the \
             command has no --direct form"
        }
        _ => {
            "only the service writes and removes a power-ceiling override, and it has no --direct \
             form"
        }
    };
    let direct = if command == IMAGE {
        ". Without the service, 'gputuner --direct override image <file>' shows what the image \
         gives without storing it"
    } else {
        ""
    };
    format!(
        "'gputuner {command}' needs the installed GPUTuner service: {what}. To install the \
         service, run 'gputuner service install' from an administrator terminal{direct}"
    )
}
