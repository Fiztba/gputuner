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

public sealed record GpuReport(
    GpuIdentity Identity,
    string? Backend,
    IReadOnlyList<Capability> Capabilities,
    GpuLimits Limits,
    bool? BaselineTrusted,
    IReadOnlyList<ExternalModification> Modifications,
    IReadOnlyList<ItemError> Errors);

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
}
