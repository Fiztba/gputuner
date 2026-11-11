using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

public sealed record MachineInfo(
    string? Manufacturer, string? Model, string? Sku, string? BiosVersion, string? OsVersion);

public sealed record CpuInfo(CpuVendor Vendor, string? Name, long? PhysicalCores, long? LogicalProcessors);

/// <summary>Tagged by <c>kind</c>; the optional fields exist only for their own kind.</summary>
[JsonConverter(typeof(PowerSourceConverter))]
public sealed record PowerSource(PowerSourceKind Kind)
{
    public long? AdapterPowerMw { get; init; }

    public long? ChargePercent { get; init; }
}

public sealed record SystemGpu(GpuIdentity Identity, string? Backend, IReadOnlyList<Capability> Capabilities);

public sealed record SystemInfo(
    MachineInfo Machine, CpuInfo Cpu, PowerSource PowerSource, IReadOnlyList<SystemGpu> Gpus)
{
    /// <summary>
    /// What the machine as a whole can do (<c>battery_telemetry</c>, <c>adapter_budget</c>).
    /// Empty when the service does not report any.
    /// </summary>
    public IReadOnlyList<Capability> SystemCapabilities { get; init; } = [];
}
