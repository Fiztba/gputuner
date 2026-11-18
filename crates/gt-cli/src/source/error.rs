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
    #[error("the GPUTuner service is busy: every client slot is taken. Try again shortly")]
    ServiceBusy,
    #[error("the service refused '{method}': {message} ({code})")]
    Service { method: String, code: String, message: String },
    #[error(
        "'{0}' needs the running GPUTuner service: the settings file is written only by the \
         service, and --direct (or running without the service) only reads. To install the \
         service, run 'gputuner service install' from an administrator terminal"
    )]
    NeedsService(String),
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
    /// The service answered `unknown_method` to `plan_override`: it was
    /// built before `gputuner override plan` existed.
    #[error(
        "the GPUTuner service that answered is an older version than this program: it does not \
         know '{method}' and cannot plan a power-ceiling override. To replace it with this \
         version, run 'gputuner service install' again from an administrator terminal. Until then \
         a plan can be made without the service: gputuner --direct override plan"
    )]
    PlanServiceTooOld { method: String },
    /// `override image` from a terminal that is not elevated, or refused by
    /// the service with `access_denied` (`said` is then its sentence).
    /// Exit code 3.
    #[error(
        "'gputuner override image' needs an elevated administrator terminal: the service takes a \
         firmware image only from an administrator whose terminal runs elevated. Run it from an \
         administrator terminal. 'gputuner --direct override image <file>' shows what the image \
         gives without storing it, and needs no rights{}",
        said.as_ref().map_or_else(String::new, |said| format!(" (the service said: {said})"))
    )]
    OverrideNeedsElevation { said: Option<String> },
    /// `override image` with no service running: only the service keeps a
    /// firmware image, and the command never falls back by itself.
    #[error(
        "'gputuner override image' needs the installed GPUTuner service: only the service keeps a \
         firmware image. To install the service, run 'gputuner service install' from an \
         administrator terminal. Without the service, 'gputuner --direct override image <file>' \
         shows what the image gives without storing it"
    )]
    OverrideNeedsService,
    /// A firmware image file that was refused before anything was sent, or
    /// an image the in-process engine did not take. The field says why.
    #[error("{0}")]
    Image(String),
}
