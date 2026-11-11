using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>One capability entry. <see cref="Reason"/> is present only when unavailable.</summary>
public sealed record Capability(CapabilityId Id, CapabilityState State)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? Reason { get; init; }

    /// <summary>True when the value can be read (available or read-only).</summary>
    [JsonIgnore]
    public bool IsReadable => State is CapabilityState.Available or CapabilityState.ReadOnly;
}
