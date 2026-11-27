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
/// The cap on the processor's frequency as the service sees it: the mains value of Windows'
/// power setting "Maximum processor frequency" in the active power plan, one number per
/// efficiency class in megahertz (0 means no cap), and what the service applied. A request may
/// name <see cref="FloorMhz"/> upwards in steps of <see cref="StepMhz"/>, and nothing above
/// <see cref="HighestMhz"/> when the plan already holds a cap: the service only lowers.
/// <see cref="AbsentClasses"/> lists the efficiency classes this Windows has no such setting for
/// (Windows 10 is listed with classes 0 and 1 only); their places in <see cref="MainsMhz"/> and
/// <see cref="BeforeMhz"/> hold 0, which then means "not on this Windows", never "no cap". An
/// older service does not send it (null), and every class was there for it.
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
    IReadOnlyList<long>? AbsentClasses = null);

/// <summary>The answer to <c>get_cpu_cap</c>, <c>set_cpu_cap</c> and <c>clear_cpu_cap</c>.</summary>
public sealed record CpuCapResult(CpuCapState? State);

/// <summary>Parameters of <c>set_cpu_cap</c>: the cap on mains, in megahertz. Needs <c>tune</c>.</summary>
public sealed record SetCpuCapParams(long Mhz);

/// <summary>The <c>cpu_cap</c> event: the cap's new state.</summary>
public sealed record CpuCapEvent(CpuCapState? State);
