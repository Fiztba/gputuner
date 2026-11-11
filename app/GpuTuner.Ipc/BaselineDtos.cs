namespace GpuTuner.Ipc;

public sealed record BaselineKey(PciIds? Pci, string? VbiosVersion, string? DriverVersion);

/// <summary>A recorded value and how far it can be trusted as a factory default.</summary>
public sealed record BaselineValue(long? Value, Provenance Provenance)
{
    /// <summary>Only a known hardware default may ever be offered as a reset target.</summary>
    [System.Text.Json.Serialization.JsonIgnore]
    public bool IsFactoryDefault => Value is not null && Provenance == Provenance.HardwareDefault;
}

/// <summary>Evidence that another tool or override has changed this adapter's state.</summary>
public sealed record ExternalModification(ModificationKind Kind, string Description, string Evidence);

/// <summary>
/// Baseline for one GPU. <see cref="Values"/> is keyed by wire id (for example
/// <c>power_limit_mw</c>). When <see cref="Trusted"/> is false the values are not factory defaults.
/// </summary>
public sealed record Baseline(
    BaselineKey Key,
    IReadOnlyDictionary<string, BaselineValue> Values,
    IReadOnlyList<ExternalModification> Modifications,
    bool Trusted,
    long RecordedAtUnixS);

public static class BaselineValueIds
{
    public const string PowerLimitMw = "power_limit_mw";
    public const string TempLimitMc = "temp_limit_mc";
    public const string CoreClockOffsetKhz = "core_clock_offset_khz";
}
