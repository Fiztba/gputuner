using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>A hardware-layer error, tagged by <c>kind</c>; other fields vary by kind.</summary>
public sealed record GpuErrorInfo(string Kind)
{
    [JsonExtensionData]
    public Dictionary<string, JsonElement>? Details { get; init; }
}

public sealed record ItemError(string Item, GpuErrorInfo Error);

public sealed record BackendDescription(
    string Name, GpuVendor Vendor, string? LibraryVersion, GpuErrorInfo? Unavailable);

/// <summary>
/// One GPU in the compatibility report. <see cref="Power"/> is what decides its power limit,
/// the same reading <c>get_power_policies</c> gives; <see cref="Controls"/> what it can be set
/// to, as <c>get_controls</c> gives it; <see cref="Samples"/> its readings of the last half
/// hour, thinned, oldest first. Each is null from a service older than this client.
/// </summary>
public sealed record GpuReport(
    GpuIdentity Identity,
    string? Backend,
    IReadOnlyList<Capability> Capabilities,
    GpuLimits Limits,
    PowerReading? Power,
    bool? BaselineTrusted,
    IReadOnlyList<ExternalModification> Modifications,
    IReadOnlyList<ItemError> Errors,
    IReadOnlyList<ControlInfo>? Controls,
    TuningIncident? LastIncident,
    IReadOnlyList<TelemetrySample>? Samples);

public sealed record CompatibilityReport(
    long FormatVersion,
    string AppVersion,
    long GeneratedAtUnixS,
    MachineInfo Machine,
    CpuInfo Cpu,
    IReadOnlyList<BackendDescription> Backends,
    IReadOnlyList<GpuReport> Gpus)
{
    /// <summary>System-scoped capabilities; empty when the report carries none.</summary>
    public IReadOnlyList<Capability> SystemCapabilities { get; init; } = [];

    /// <summary>The newest reading of the machine as a whole; null when none has been taken.</summary>
    public SystemSample? SystemSample { get; init; }
}
