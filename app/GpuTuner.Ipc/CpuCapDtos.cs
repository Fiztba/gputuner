using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// Whether the service has a cap on the processor's frequency applied. <see cref="Other"/>
/// stands for a status a newer service adds.
/// </summary>
public enum CpuCapStatus { Unavailable, None, Applied, Other }

/// <summary>
/// Why a cap went away, or could not be set, by itself. <see cref="Other"/> stands for a kind
/// a newer service adds; the incident's sentence still says what happened.
/// </summary>
public enum CpuCapIncidentKind { Dropped, PlanChanged, PutBackAtStart, ApplyFailed, PutBackFailed, Other }

/// <summary>The newest thing that happened to a cap without the user asking for it.</summary>
public sealed record CpuCapIncident(long AtUnixS, CpuCapIncidentKind Kind, string Detail);

/// <summary>
/// What the service calls a group of cores (docs/ARCHITECTURE.md, "CPU limits, one for each group
/// of cores", rule 1): <see cref="All"/> where there is one; otherwise the highest class
/// <see cref="Performance"/>, the lowest <see cref="Efficiency"/>, one between <see cref="Middle"/>.
/// <see cref="Other"/>: a newer service's.
/// </summary>
public enum CoreGroupKind { All, Performance, Efficiency, Middle, Other }

/// <summary>A logical processor as Windows numbers it: its processor group and its number in that group.</summary>
public sealed record LogicalProcessor(int Group, int Number);

/// <summary>
/// One group of cores: its efficiency class, what the service calls it, how many cores and which
/// logical processors it has, the user's own limit (null: no limit), the battery guard's hold on it
/// (null: none), what the plan holds from this app (the lower of the two), what the plan held
/// before this app's first change (0: no limit) and the highest frequency its cores reach, for a
/// slider's top. Every figure in megahertz.
/// </summary>
public sealed record CoreGroup(
    int Class,
    CoreGroupKind Kind,
    long Cores,
    IReadOnlyList<LogicalProcessor>? LogicalProcessors,
    long? LimitMhz,
    long? GuardMhz,
    long? WrittenMhz,
    long? BeforeMhz,
    long TopMhz);

/// <summary>
/// The cap on the processor's frequency as the service sees it: the mains value of Windows'
/// power setting "Maximum processor frequency" in the active power plan, one number per
/// efficiency class in megahertz (0 means no cap), and what the service applied. A request may
/// name <see cref="FloorMhz"/> upwards in steps of <see cref="StepMhz"/>, and nothing above
/// what the plan held before for a class: the service only lowers.
/// <see cref="AbsentClasses"/> lists the efficiency classes this Windows has no such setting for.
/// <see cref="Groups"/> are the groups of cores, each with the user's limit; an older service
/// (before 2026-12-03) does not send them (null), and has no limit for each group.
/// </summary>
public sealed record CpuCapState(
    CpuCapStatus Status,
    string? Reason,
    string? Plan,
    IReadOnlyList<long>? MainsMhz,
    long? AppliedMhz,
    IReadOnlyList<long>? BeforeMhz,
    long? AppliedAtUnixS,
    long FloorMhz,
    long StepMhz,
    long? HighestMhz,
    CpuCapIncident? LastIncident,
    IReadOnlyList<long>? AbsentClasses = null)
{
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<CoreGroup>? Groups { get; init; }

    /// <summary>True for the state of a service from before the limits for each group: it names no groups.</summary>
    [JsonIgnore]
    public bool IsFromOlderService => Groups is null;
}

/// <summary>The answer to <c>get_cpu_cap</c>, <c>set_cpu_cap</c> and <c>clear_cpu_cap</c>.</summary>
public sealed record CpuCapResult(CpuCapState? State);

/// <summary>
/// Parameters of <c>set_cpu_cap</c> in its older form: one cap on mains for every group, in
/// megahertz. Needs <c>tune</c>. The window does not send it; the command line does.
/// </summary>
public sealed record SetCpuCapParams(long Mhz);

/// <summary>
/// One group's limit in the <c>limits</c> form of <c>set_cpu_cap</c>: the efficiency class and the
/// limit in megahertz, or null for no limit.
/// </summary>
public sealed record CpuLimit(int Class, long? Mhz);

/// <summary>
/// Parameters of <c>set_cpu_cap</c> in its <c>limits</c> form: a limit for each class named; a
/// class not named is left as it is. Needs <c>tune</c>.
/// </summary>
public sealed record SetCpuLimitsParams(IReadOnlyList<CpuLimit> Limits);

/// <summary>The <c>cpu_cap</c> event: the cap's new state.</summary>
public sealed record CpuCapEvent(CpuCapState? State);
