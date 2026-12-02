using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>One of the two things a calibration measures. <see cref="Other"/>: a newer service's.</summary>
public enum CalibrationStep { CpuMinimum, Reserve, Other }

/// <summary>What a calibration is doing at the moment. <see cref="Other"/>: a newer service's.</summary>
public enum CalibrationPhase { Idle, Loaded, Other }

/// <summary>Where the stored reserve came from. <see cref="Other"/>: a newer service's.</summary>
public enum ReserveOrigin { Measured, Entered, Other }

/// <summary>
/// The system reserve as stored: what everything draws that is neither the CPU package nor a
/// GPU, in milliwatts. A measured one keeps both of the calibration's figures; the higher is
/// the one in use. <see cref="GpuUncounted"/> says that a GPU's draw could not be read, so
/// that it is counted in and the reserve is too high.
/// </summary>
public sealed record Reserve(
    long Mw, ReserveOrigin Origin, long AtUnixS, long? IdleMw, long? LoadedMw, bool GpuUncounted);

/// <summary>
/// The CPU minimum as stored: the package's draw with every core busy and the cap on its
/// frequency at its floor, with the cap it was measured at and the draw without it.
/// </summary>
public sealed record CpuMinimum(long Mw, long AtUnixS, long CapMhz, long UncappedMw);

/// <summary>A calibration that is under way.</summary>
public sealed record CalibrationRun(
    CalibrationStep Step, CalibrationPhase Phase, long StartedAtUnixS, long EndsAtUnixS,
    long? CapMhz = null, CurvePoint? LastPoint = null);

/// <summary>How the newest calibration ended, in the service's sentence.</summary>
public sealed record CalibrationOutcome(CalibrationStep Step, long AtUnixS, bool Stored, string Text);

/// <summary>What the clamp is doing. <see cref="Other"/>: a newer service's.</summary>
public enum ClampStatus { Off, Unavailable, OnBattery, Idle, Holding, AtFloor, LetGo, Other }

/// <summary>
/// Why the clamp gives no sustained CPU limit (<see cref="ClampState.FittingNone"/>).
/// <see cref="Other"/>: a newer service's.
/// </summary>
public enum FittingNone { NothingLeft, LimitNotKnown, AllowanceNotKnown, Other }

/// <summary>
/// The clamp as the service sees it: the allowance (the total draw limit less the system
/// reserve), the draws it steers by, the cap it holds, by how much the draw is over with the
/// cap at its floor, and the sustained CPU limit that would fit beside the GPUs' limits.
/// <see cref="FittingNone"/> says why that limit is null: nothing is left, or a figure is not
/// known; null while it holds a figure, and from an older service, which did not say.
/// </summary>
public sealed record ClampState(
    ClampStatus Status,
    string? Reason,
    long? AllowanceMw,
    long? CpuMw,
    long? GpusMw,
    long? CapMhz,
    long? OverByMw,
    long? FittingSustainedMw,
    long? GpuLimitsMw = null,
    long? CpuShareMw = null,
    long? StandingCapMhz = null,
    FittingNone? FittingNone = null);

/// <summary>
/// One point of the CPU's curve: what the package draws with every core busy at one cap on the
/// processor's frequency.
/// </summary>
public sealed record CurvePoint(long CapMhz, long Mw);

/// <summary>The adapter power budget's numbers, as the service holds them.</summary>
public sealed record BudgetState(
    bool Enabled,
    long? AdapterRatingMw,
    long? TotalDrawLimitMw,
    long? FloorDrawSeenMw,
    ClampState? Clamp,
    Reserve? Reserve,
    CpuMinimum? CpuMinimum,
    IReadOnlyList<CurvePoint>? CpuCurve,
    CalibrationRun? Calibration,
    CalibrationOutcome? LastCalibration,
    long CurveMarginPercent = 0,
    long? CurveRiseEndMhz = null,
    long? LimitInUseMw = null,
    GuardState? Guard = null)
{
    /// <summary>
    /// Why the service could not read the budget's numbers' file (budget.json), as its sentence,
    /// while it cannot: the figures that file holds are then not known, and every field above that
    /// comes from it reads as if nothing were stored. The service reads the file again by itself
    /// and writes nothing over it meanwhile. Null when the file was read, from an older service,
    /// and then not written to the wire.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? FileUnread { get; init; }
}

/// <summary>What the drain guard is doing. <see cref="Other"/>: a newer service's.</summary>
public enum GuardStatus { Off, NotWatching, Watching, Trimming, Other }

/// <summary>What proved that the battery helps on mains. <see cref="Other"/>: a newer service's.</summary>
public enum GuardProof { Discharging, ChargeFell, SecondSag, Other }

/// <summary>The limit the drain guard learned and keeps.</summary>
public sealed record LearnedLimit(long Mw, long AtUnixS, long DrawMw, GuardProof Proof);

/// <summary>One sag of the battery's voltage under load on mains.</summary>
public sealed record Sag(
    long AtUnixS,
    long RestingMv,
    long FallMv,
    long DrawMw,
    long? TrimmedToMhz = null,
    long? EndedAtUnixS = null);

/// <summary>A proof the guard did not learn from: the machine drew too little.</summary>
public sealed record NotLearned(long AtUnixS, long DrawMw, GuardProof Proof);

/// <summary>
/// A setting aside the safeguard made for a proof of the drain guard's that came with the CPU's
/// cap at its floor already: when, the GPUs whose limit above the factory maximum was set aside,
/// and whether it is put back (false while the put-back fails and is tried again at every pass
/// of the sampler: the limit may still be in place).
/// </summary>
public sealed record BatteryAside(long AtUnixS, IReadOnlyList<string> Gpus, bool PutBack);

/// <summary>
/// The drain guard as the service sees it now. <see cref="SettlingUntilUnixS"/> is set while
/// the guard settles (it gathers the battery's resting voltage and judges nothing), with the
/// status <c>watching</c>; <see cref="BatteryAside"/> is the newest setting aside for the
/// battery since the service started. Both are null from an older service.
/// </summary>
public sealed record GuardState(
    GuardStatus Status,
    string? Reason = null,
    LearnedLimit? Learned = null,
    Sag? LastSag = null,
    NotLearned? NotLearned = null,
    long? SettlingUntilUnixS = null,
    BatteryAside? BatteryAside = null);

/// <summary>
/// The answer to <c>get_budget</c>, <c>start_calibration</c>, <c>cancel_calibration</c> and
/// <c>set_system_reserve</c>.
/// </summary>
public sealed record BudgetResult(BudgetState? State);

/// <summary>Parameters of <c>start_calibration</c>. Needs <c>configure</c>.</summary>
public sealed record StartCalibrationParams(CalibrationStep Step);

/// <summary>
/// Parameters of <c>set_system_reserve</c>: the reserve in milliwatts, or null to forget the
/// stored one. Needs <c>configure</c>.
/// </summary>
public sealed record SetSystemReserveParams(long? Mw);

/// <summary>Parameters of <c>set_budget_enabled</c>. Needs <c>configure</c>.</summary>
public sealed record SetBudgetEnabledParams(bool Enabled);

/// <summary>
/// Parameters of <c>set_total_draw_limit</c>: the limit in milliwatts, or null to go by the
/// adapter's rating. Needs <c>configure</c>.
/// </summary>
public sealed record SetTotalDrawLimitParams(long? Mw);

/// <summary>The <c>budget</c> event: the budget's new state.</summary>
public sealed record BudgetEvent(BudgetState? State);
