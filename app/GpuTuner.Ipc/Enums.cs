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
}
