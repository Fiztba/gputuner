using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// What a calibration measures: since the budget lost its rule (docs/ARCHITECTURE.md, "The adapter
/// budget without its rule"), only the system reserve. <see cref="Other"/>: any other step, such as
/// an older service's curve.
/// </summary>
public enum CalibrationStep { Reserve, Other }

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

/// <summary>A calibration that is under way.</summary>
public sealed record CalibrationRun(CalibrationStep Step, CalibrationPhase Phase, long StartedAtUnixS, long EndsAtUnixS);

/// <summary>How the newest calibration ended, in the service's sentence.</summary>
public sealed record CalibrationOutcome(CalibrationStep Step, long AtUnixS, bool Stored, string Text);

/// <summary>
/// The measured total against the limit, from the newest sample: the CPU package's draw, the
/// GPUs' draws and the reserve. <see cref="CpuMw"/>, <see cref="GpusMw"/> and
/// <see cref="TotalMw"/> are each null when not read. <see cref="GpusAtLimit"/> names the GPUs
/// counted at their limit in force because their draw cannot be read; <see cref="GpusUnknown"/>
/// the GPUs for which neither is known (the total is then null). Both are left out when empty.
/// </summary>
public sealed record MeasuredTotal(long? CpuMw, long? GpusMw, long? ReserveMw, long? TotalMw, long? LimitMw)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<string>? GpusAtLimit { get; init; }

    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<string>? GpusUnknown { get; init; }
}

/// <summary>The adapter power budget's numbers, as the service holds them.</summary>
/// <remarks>
/// An older service (before 2026-12-03) sends its budget with <c>clamp</c> and never with
/// <c>measured</c> or <c>missing</c>; its guard's status is one of <c>off</c>, <c>not_watching</c>,
/// <c>watching</c>, <c>trimming</c>. <see cref="IsFromOlderService"/> tells it from the answer.
/// </remarks>
public sealed record BudgetState(
    bool Enabled,
    long? AdapterRatingMw,
    long? TotalDrawLimitMw,
    long? LimitInUseMw,
    Reserve? Reserve,
    CalibrationRun? Calibration,
    CalibrationOutcome? LastCalibration,
    GuardState? Guard)
{
    /// <summary>The measured total; absent until the rating and a reserve are stored.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public MeasuredTotal? Measured { get; init; }

    /// <summary>
    /// The service's short sentences of what switching on still needs ("No adapter rating.",
    /// "No system reserve.", "No battery found."); absent when nothing is.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<string>? Missing { get; init; }

    /// <summary>
    /// The clamp an older service sends, kept only as it came: its presence says that the service
    /// is the older one. The window reads nothing in it.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public JsonElement? Clamp { get; init; }

    /// <summary>
    /// Why the service could not read the budget's numbers' file (budget.json), as its sentence,
    /// while it cannot: the figures that file holds are then not known, and every field above that
    /// comes from it reads as if nothing were stored. The service reads the file again by itself
    /// and writes nothing over it meanwhile. Null when the file was read, from an older service,
    /// and then not written to the wire.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? FileUnread { get; init; }

    /// <summary>
    /// True for the state of a service from before the budget lost its rule: it sends a clamp,
    /// has no guard at all, or names a guard status only the older guard had.
    /// </summary>
    [JsonIgnore]
    public bool IsFromOlderService =>
        Clamp is not null || Guard is null || Guard.Status is GuardStatus.NotWatching or GuardStatus.Trimming;
}

/// <summary>
/// What the battery guard is doing. <see cref="NotWatching"/> and <see cref="Trimming"/> are an
/// older service's only. <see cref="Other"/>: a newer service's.
/// </summary>
public enum GuardStatus { Off, Settling, Watching, SteppingDown, Holding, Rising, CannotWatch, NotWatching, Trimming, Other }

/// <summary>What showed that the battery drained on mains. <see cref="Other"/>: a newer service's.</summary>
public enum DrainSign { Sag, Discharging, Other }

/// <summary>
/// One group of cores, by its efficiency class, at a frequency in megahertz, with what the group
/// is called; null from a service before 2026-12-04 and in a drain it stored before then.
/// </summary>
public sealed record ClassMhz(int Class, long Mhz, CoreGroupKind? Kind = null);

/// <summary>
/// The guard's hold: the groups it holds now (a group that has risen back to its limit is no
/// longer listed), the wait after the sign ends, and while it holds, when it begins to rise.
/// </summary>
public sealed record GuardHold(IReadOnlyList<ClassMhz>? Classes, long StayS, long? RisesAtUnixS);

/// <summary>The newest drain the guard saw: when, by which sign, the measured total before it, and how low the hold went.</summary>
public sealed record LastDrain(long AtUnixS, DrainSign Sign, long? TotalMw, IReadOnlyList<ClassMhz>? Lowest);

/// <summary>One sag of the battery's voltage under load on mains (the running service's memory only).</summary>
public sealed record Sag(long AtUnixS, long RestingMv, long FallMv, long DrawMw, long? EndedAtUnixS = null);

/// <summary>
/// A setting aside the safeguard made for a proof of the guard's that came with every group
/// already at its floor: when, the GPUs whose limit above the factory maximum was set aside, and
/// whether it is put back (false while the put-back fails and is tried again).
/// </summary>
public sealed record BatteryAside(long AtUnixS, IReadOnlyList<string> Gpus, bool PutBack);

/// <summary>
/// The battery guard as the service sees it now. <see cref="Reason"/> says why it cannot watch;
/// <see cref="SettlingUntilUnixS"/> until when it settles.
/// </summary>
public sealed record GuardState(
    GuardStatus Status,
    string? Reason = null,
    GuardHold? Hold = null,
    LastDrain? LastDrain = null,
    Sag? LastSag = null,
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
