namespace GpuTuner.Ipc;

public enum GpuVendor { Nvidia, Amd, Intel, Other }

public enum CpuVendor { Intel, Amd, Other }

public enum PowerSourceKind { Ac, Battery, Unknown }

public enum CapabilityId
{
    Identity, PowerDraw, PowerLimit, ThermalLimit, TempCore, TempHotspot, TempMemory, Clocks,
    Voltage, Utilisation, MemoryUse, Fans, LimiterReasons, PlatformPowerBudget, VfCurve,
    ExternalModifications,

    // System-scoped: these appear only in system_capabilities, never in a GPU's list.
    BatteryTelemetry, AdapterBudget,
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
    InvalidRequest, UnknownMethod, InvalidParams, UnsupportedProtocol, NotFound, NotSupported,
    AccessDenied, Unavailable, Timeout, TooLarge,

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
    /// Nothing was written.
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
}

/// <summary>
/// The hardware values the app can set. <see cref="Other"/> stands for a control a newer service
/// lists that this version does not know; the window leaves such a control alone.
/// </summary>
public enum ControlId { GpuTempLimit, VfCurve, MemClockOffset, PowerLimit, Fans, Other }

/// <summary>
/// Whether this app has values applied on a GPU. Values that went away by themselves leave
/// <see cref="None"/> behind, with the reason in the state's last incident.
/// </summary>
public enum TuningStatus { None, Applied, Other }

/// <summary>What asked for the values that are applied.</summary>
public enum TuningSource { Manual, Other }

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

    Other,
}
