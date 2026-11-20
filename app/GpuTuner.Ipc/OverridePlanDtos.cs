using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// A soft limit of the power-ceiling override: a warning a request has to acknowledge by name.
/// <see cref="Other"/> stands for a warning a newer service added.
/// </summary>
public enum OverrideWarningId { FarAboveFactory, CurrentBeyondProportion, AdapterRating, Other }

/// <summary>
/// Something that keeps a plan from being applied now. <see cref="Other"/> stands for a reason a
/// newer service added; its text still says what it is.
/// </summary>
public enum PlanBlockerId
{
    NoMap,
    ForeignValues,
    UnconfirmedField,
    ProofNeeded,
    ProofFailed,
    UnvalidatedNotAllowed,
    UnacknowledgedWarning,
    Other,
}

/// <summary>One soft limit a request passes, in the service's sentence, which states the numbers.</summary>
public sealed record OverrideWarning(OverrideWarningId Id, string Text, bool Acknowledged);

/// <summary>One thing that stands in the way of a plan, in the service's sentence.</summary>
public sealed record PlanBlocker(PlanBlockerId Id, string Text);

/// <summary>
/// One registry value a plan would write: its name, its bytes, the field of the firmware image
/// it replaces with the factory value there, and the value it puts in its place.
/// </summary>
public sealed record PlannedValue(string Name, string DataHex, TouchedField? Touches, long Value);

/// <summary>
/// What an override request would write on one GPU, and what stands in the way. Making a plan
/// writes nothing. It can be applied only when <see cref="Blockers"/> is empty.
/// </summary>
public sealed record OverridePlan(
    string Gpu,
    bool Proof,
    IReadOnlyList<PlannedValue>? Values,
    IReadOnlyList<OverrideWarning>? Warnings,
    IReadOnlyList<PlanBlocker>? Blockers);

/// <summary>
/// What an override is asked to do: the proof, which raises nothing, or ceilings. A ceiling that
/// is null is not asked for and is not written to the wire.
/// </summary>
public sealed record OverrideRequest
{
    /// <summary>True for the proof. It names no ceiling.</summary>
    public bool Proof { get; init; }

    /// <summary>The new maximum of the board power, in milliwatts.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? PowerCeilingMw { get; init; }

    /// <summary>The new maximum of the core rail's current, in milliamperes.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? CoreRailCeilingMa { get; init; }

    /// <summary>The new maximum of the board input current, in milliamperes.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? InputCurrentCeilingMa { get; init; }

    /// <summary>The soft limits the user has acknowledged.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<OverrideWarningId>? Acknowledged { get; init; }
}

/// <summary>Parameters of <c>plan_override</c>.</summary>
public sealed record PlanOverrideParams(string Gpu, OverrideRequest Request);

/// <summary>The answer to <c>plan_override</c>.</summary>
public sealed record PlanOverrideResult(OverridePlan? Plan);
