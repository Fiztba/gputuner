using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>Units a control's numbers are in, as the service names them.</summary>
public static class ControlUnits
{
    /// <summary>Thousandths of a degree C.</summary>
    public const string MillidegreesC = "millidegrees_c";

    public const string Milliwatts = "milliwatts";

    public const string Milliamperes = "milliamperes";

    public const string Kilohertz = "kilohertz";

    public const string Percent = "percent";
}

/// <summary>
/// One control of a GPU as the service reports it: its state, the range read from the machine
/// when it was asked, the value the hardware holds now and the value this app applied, if any.
/// Every number can be missing; a missing one is null, never zero. <see cref="Reason"/> says why
/// a control is unavailable and is absent otherwise; <see cref="Note"/> is the service's
/// sentence about any other state: that an unverified control's first change is a test, or why
/// a read-only control cannot be changed. A control that comes without its state is not read
/// at all: there is no state that could stand for "not said", and the first one in the list
/// is "available".
/// </summary>
public sealed record ControlInfo(
    ControlId Id,
    [property: JsonRequired] CapabilityState State,
    string Unit,
    long? Min,
    long? Max,
    long? Step,
    long? Current,
    long? Applied,
    bool ReduceOnly,
    string? Note,
    long? Ceiling = null)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? Reason { get; init; }

    /// <summary>
    /// The fans' part of the control <c>fans</c> (whose <see cref="Current"/> and
    /// <see cref="Applied"/> are null: a fan setting is no number). Absent for every other control.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public FansInfo? Fans { get; init; }

    /// <summary>
    /// The V/F curve's part of the control <c>vf_curve</c> (whose <see cref="Current"/> and
    /// <see cref="Applied"/> are null: a curve is no number). Absent for every other control.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public VfCurveInfo? VfCurve { get; init; }
}

/// <summary>
/// A set of values to apply, or the values that were there. A control that is null is not
/// touched and is not written to the wire. <see cref="Other"/> keeps the fields of a newer
/// service that this version does not know, so that it can at least say they exist.
/// </summary>
public sealed record TuningValues
{
    /// <summary>GPU temperature limit in thousandths of a degree C.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? GpuTempLimitMc { get; init; }

    /// <summary>
    /// The V/F curve: its points or a shape, and in what is applied the points written with the
    /// shape they were made from; null when the values do not touch the curve.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public VfSetting? VfCurve { get; init; }

    /// <summary>The one setting for all of the GPU's fans; null when the values do not touch them.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public FanSetting? Fans { get; init; }

    [JsonExtensionData]
    public Dictionary<string, JsonElement>? Other { get; init; }

    /// <summary>True when the service named values this version does not know.</summary>
    [JsonIgnore]
    public bool HasOther => Other is { Count: > 0 };

    /// <summary>True when no control is named at all.</summary>
    [JsonIgnore]
    public bool IsEmpty => GpuTempLimitMc is null && VfCurve is null && Fans is null && !HasOther;
}

/// <summary>
/// The last time values this app applied went away without the user putting them back.
/// <see cref="Detail"/> is the service's sentence about what it found.
/// </summary>
public sealed record TuningIncident(long AtUnixS, TuningIncidentKind Kind, string Detail);

/// <summary>
/// What this app has applied on one GPU. While <see cref="Status"/> is
/// <see cref="TuningStatus.Applied"/>, <see cref="Applied"/> holds the values in force and
/// <see cref="Before"/> what was there before this app's first change, which is what a revert
/// puts back. With nothing applied both are null. While it is
/// <see cref="TuningStatus.Unknown"/> the service does not know what is applied, and its
/// reason is the detail of <see cref="LastIncident"/>. A state that comes without its status
/// is not read at all: a missing status must never read as "nothing applied".
/// </summary>
public sealed record TuningState(
    string Gpu,
    [property: JsonRequired] TuningStatus Status,
    TuningValues? Applied,
    TuningValues? Before,
    long? AppliedAtUnixS,
    TuningSource? Source,
    TuningIncident? LastIncident)
{
    /// <summary>
    /// The id of the profile the applied values came from. Null, and not on the wire, when
    /// they were named by hand or nothing is applied.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? Profile { get; init; }
}

public sealed record GetControlsParams(string Gpu);

public sealed record GetControlsResult(string Gpu, IReadOnlyList<ControlInfo> Controls);

public sealed record GetTuningStateParams(string Gpu);

public sealed record GetTuningStateResult(TuningState State);

/// <summary>
/// What to apply on a GPU: either <see cref="Values"/> or the id of a stored
/// <see cref="Profile"/>, never both. The one that is not used is left off the wire.
/// </summary>
public sealed record ApplyParams(
    string Gpu,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] TuningValues? Values = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Profile = null);

/// <summary>
/// <see cref="FirstConfirmed"/> lists the controls whose write was confirmed for the first time
/// on this GPU model and driver by this apply; it is empty on every later one.
/// </summary>
public sealed record ApplyResult(TuningState State, IReadOnlyList<ControlId> FirstConfirmed);

public sealed record RevertParams(string Gpu);

/// <summary><see cref="Restored"/> is what was put back; null or empty when nothing was applied.</summary>
public sealed record RevertResult(TuningState State, TuningValues? Restored);

/// <summary>Payload of the pushed <c>tuning</c> event: the new state of one GPU.</summary>
public sealed record TuningEvent(TuningState State);
