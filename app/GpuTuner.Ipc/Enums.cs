namespace GpuTuner.Ipc;

public enum GpuVendor { Nvidia, Amd, Intel, Other }

public enum CpuVendor { Intel, Amd, Other }

public enum PowerSourceKind { Ac, Battery, Unknown }

public enum CapabilityId
{
    Identity, PowerDraw, PowerLimit, ThermalLimit, TempCore, TempHotspot, TempMemory, Clocks,
    Voltage, Utilisation, MemoryUse, Fans, LimiterReasons, PlatformPowerBudget, VfCurve,
    ExternalModifications,

    /// <summary>The driver's power policy table can be read (wire <c>power_policies</c>).</summary>
    PowerPolicies,

    /// <summary>Raising power and current ceilings beyond the factory values (wire <c>power_ceiling_override</c>).</summary>
    PowerCeilingOverride,

    // System-scoped: these appear only in system_capabilities, never in a GPU's list.
    BatteryTelemetry, AdapterBudget,

    /// <summary>The CPU package's draw in every system sample (wire <c>cpu_power</c>).</summary>
    CpuPower,

    /// <summary>
    /// A capability a newer service lists that this version does not know. The entry keeps
    /// the wire name it came with (<see cref="Capability.WireId"/>), and is shown by it.
    /// </summary>
    Other,
}

public enum CapabilityState { Available, ReadOnly, Unavailable, Unverified }

public enum LimiterReason
{
    None, Power, Thermal, ThermalHardware, PowerBrake, VoltageReliability, BoardLimit,
    LockedClocks, Sync, DisplayClock, Idle, Other,
}

public enum ClockDomain { Core, Memory, Processor, Other }

/// <summary>Where a baseline value came from. Only HardwareDefault is a true factory value.</summary>
public enum Provenance { HardwareDefault, ObservedCurrent, Unknown }

public enum ModificationKind { RomOverridePresent, OtherToolState, ValueDiffersFromDefault, Other }

public enum ErrorCode
{
    InvalidRequest, UnknownMethod,

    /// <summary>
    /// The request breaks a rule (wire code <c>invalid_params</c>). For a profile: its name is
    /// empty, too long or already used by another profile of the same GPU model, or it is
    /// marked "apply at start" with values that do not allow that. Nothing was stored.
    /// </summary>
    InvalidParams,
    UnsupportedProtocol,

    /// <summary>
    /// What the request names is not there (wire code <c>not_found</c>): no profile has that id.
    /// </summary>
    NotFound,
    NotSupported, AccessDenied, Unavailable, Timeout, TooLarge,

    /// <summary>
    /// The service itself runs without administrator rights, so it cannot store machine
    /// settings (wire code <c>service_not_elevated</c>).
    /// </summary>
    ServiceNotElevated,
    Internal,

    /// <summary>
    /// The service has not finished finding the hardware (wire code <c>starting</c>). Any method
    /// but <c>hello</c> can answer it; the same call succeeds shortly afterwards.
    /// </summary>
    Starting,

    /// <summary>
    /// Every client slot of the service is taken (wire code <c>busy</c>). The service answers the
    /// first request of the connection with it and then closes the connection.
    /// </summary>
    Busy,

    /// <summary>
    /// A value asked for lies outside the range the hardware reports now, or above what the
    /// reduce-only rule allows (wire code <c>out_of_range</c>). Nothing was written.
    /// </summary>
    OutOfRange,

    /// <summary>
    /// The control cannot be written here: it is unavailable or read-only on this machine, or
    /// the service has no data folder to keep its journal in (wire code <c>not_available</c>).
    /// Nothing was written. The profile methods answer it too: the service has nowhere to
    /// store profiles, the profile to delete is applied, or no profile is applied that could
    /// be kept.
    /// </summary>
    NotAvailable,

    /// <summary>
    /// A value was written but did not read back as written (wire code
    /// <c>readback_mismatch</c>). The service put back what it had changed; nothing stays applied.
    /// </summary>
    ReadbackMismatch,

    /// <summary>
    /// The values were made for a different GPU model (wire code <c>gpu_mismatch</c>). Nothing
    /// was written.
    /// </summary>
    GpuMismatch,

    /// <summary>An override cannot be written without a map of a firmware image (<c>no_map</c>).</summary>
    NoMap,

    /// <summary>
    /// The GPU's driver key holds override values this app did not write
    /// (<c>foreign_values</c>). Nothing was written.
    /// </summary>
    ForeignValues,

    /// <summary>No proof has passed on this GPU, so no ceiling is written (<c>proof_needed</c>).</summary>
    ProofNeeded,

    /// <summary>Windows has to be restarted first (<c>restart_needed</c>).</summary>
    RestartNeeded,

    /// <summary>
    /// The request passes a soft limit it does not acknowledge
    /// (<c>unacknowledged_warning</c>). The message is the warning. Nothing was written.
    /// </summary>
    UnacknowledgedWarning,
}

/// <summary>
/// The hardware values the app can set. <see cref="Other"/> stands for a control a newer service
/// lists that this version does not know; the window leaves such a control alone.
/// </summary>
public enum ControlId
{
    GpuTempLimit,
    VfCurve,
    MemClockOffset,
    PowerLimit,
    CoreRailCurrentLimit,
    InputCurrentLimit,
    MemoryRailCurrentLimit,
    PlatformEnvelope,
    Fans,
    Other,
}

/// <summary>
/// Whether this app has values applied on a GPU. Values that went away by themselves leave
/// <see cref="None"/> behind, with the reason in the state's last incident.
/// <see cref="Unknown"/> is the service's own word (wire <c>unknown</c>): it cannot read its
/// journal, so it does not know what is applied, which is not the same as nothing.
/// <see cref="Other"/> stands for a status a newer service added.
/// </summary>
public enum TuningStatus { None, Applied, Unknown, Other }

/// <summary>
/// What asked for the values that are applied: a client that named the values
/// (<see cref="Manual"/>), a client that named a profile (<see cref="Profile"/>), or the
/// service itself: when it started (<see cref="StartUp"/>, wire <c>start_up</c>), or when the PC
/// was plugged in or went on battery, or after an update, a profile that was applied before it
/// (<see cref="AfterUpdate"/>, wire <c>after_update</c>).
/// </summary>
public enum TuningSource { Manual, Profile, StartUp, PluggedIn, OnBattery, AfterUpdate, Other }

/// <summary>
/// How far a profile has been tried. <see cref="Other"/> stands for a state a newer service
/// added; the window shows such a profile and leaves the judgement to the service.
/// </summary>
public enum ProfileState
{
    /// <summary>Never applied since its values were last changed.</summary>
    Untested,

    /// <summary>Applied and not yet kept (wire <c>on_trial</c>).</summary>
    OnTrial,

    /// <summary>The user confirmed it after using it.</summary>
    Kept,

    /// <summary>The machine or the driver went down, or its values were dropped, while it was on trial.</summary>
    Failed,

    /// <summary>
    /// Its values were found applied with nobody watching, or the last start-up apply of it
    /// may have brought the machine down. It has to be applied and kept again by hand.
    /// </summary>
    Suspect,

    Other,
}

/// <summary>
/// What happened to values this app had applied, or to an attempt to apply them, other than
/// the user putting them back. The incident's detail says it in a sentence; the kind is for
/// programs.
/// </summary>
public enum TuningIncidentKind
{
    /// <summary>The applied values were found gone: the driver was reset or another program changed them.</summary>
    Dropped,

    /// <summary>At the service's start the applied values were gone: Windows or the driver had restarted.</summary>
    Lost,

    /// <summary>At the service's start the values were still applied with nobody watching, and were put back.</summary>
    RevertedAtStart,

    /// <summary>At the service's start the hardware held something else, or could not be read; nothing was written.</summary>
    UnresolvedAtStart,

    /// <summary>An apply failed: a write was refused or did not read back, and was put back.</summary>
    ApplyFailed,

    /// <summary>Values could not be put back; the detail says what the hardware holds.</summary>
    PutBackFailed,

    /// <summary>
    /// The safeguard set a limit above the factory maximum aside because it may have been
    /// causing trouble: it was put back, and its profile is not applied at start again.
    /// </summary>
    SetAside,

    /// <summary>
    /// A test of what was applied failed: it was put back, and its profile is failed and is not
    /// applied at start again.
    /// </summary>
    TestFailed,

    /// <summary>At the service's start the profile marked for it was not applied.</summary>
    StartApplyRefused,

    /// <summary>
    /// The PC may have gone down under the profile it last applied by itself: nothing was applied,
    /// and the profile lost its marks.
    /// </summary>
    SuspectAtStart,

    /// <summary>The PC was plugged in or unplugged, and the profile marked for that was not applied.</summary>
    SwitchRefused,

    Other,
}
