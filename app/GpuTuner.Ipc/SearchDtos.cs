using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// What a search is to make of the GPU: a higher core clock, as fast for less power, or a higher
/// memory clock. <see cref="Other"/>: a newer service's.
/// </summary>
public enum SearchGoal { Faster, Quieter, Memory, Other }

/// <summary>
/// What a search does now: it warms up at the GPU's own settings, climbs until something fails, fits
/// the limits that go with it (only <see cref="SearchGoal.Quieter"/>), proves what it will offer,
/// compares it with the GPU's own settings, or waits for the graphics driver after a reset.
/// <see cref="Other"/>: a newer service's.
/// </summary>
public enum SearchStage { Settling, Climbing, Fitting, Proving, Comparing, Recovering, Other }

/// <summary>
/// How a value failed: a wrong answer, a reset of the graphics driver, or the whole machine; or the
/// user stopped the search there and went on below it.
/// </summary>
public enum SearchFault { Wrong, Reset, WentDown, Stopped, Other }

/// <summary>
/// What a search came to. <see cref="Found"/>: it is applied as a profile on trial. <see cref="Nothing"/>:
/// nothing higher held, or it gains nothing. <see cref="OwnErrors"/>: the GPU makes errors at its own settings.
/// </summary>
public enum SearchOutcome { Found, Nothing, OwnErrors, Stopped, Ended, Other }

/// <summary>
/// A value that did not hold, what the search did then, and after how long. <see cref="LimitUv"/> and
/// <see cref="PowerLimitMw"/> are the limits the search had set with it.
/// </summary>
public sealed record SearchFailure(
    int OffsetKhz,
    SearchStage Stage,
    long AfterS,
    SearchFault Fault,
    string Detail,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? LimitUv = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? PowerLimitMw = null);

/// <summary>
/// A search under way. <see cref="OffsetKhz"/> is what the clock it looks for is raised by now (the
/// core clock, or with <see cref="SearchGoal.Memory"/> the memory clock), and <see cref="HeldKhz"/> the
/// highest value that held on the way up. <see cref="LeftS"/> is about how long it still takes when
/// nothing more fails. <see cref="LimitUv"/> and <see cref="PowerLimitMw"/> are the limits the search has
/// set with it. <see cref="MemoryGainHundredths"/> is, with a search for the memory clock, how much faster
/// the memory was at the last value that held than before the first, in hundredths of a percent.
/// </summary>
public sealed record SearchRun(
    long Id,
    string Gpu,
    SearchGoal Goal,
    SearchStage Stage,
    int OffsetKhz,
    int? HeldKhz,
    IReadOnlyList<SearchFailure> Failures,
    long StartedAtUnixS,
    long LeftS,
    bool Stopping,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? LimitUv = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? PowerLimitMw = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] int? MemoryGainHundredths = null);

/// <summary>
/// A value that failed an earlier test with the same graphics driver, though it asked no more of the
/// GPU than what a search found. <see cref="AfterS"/> is 0 when that is not known.
/// </summary>
public sealed record FailedBefore(int OffsetKhz, long AfterS, long AtUnixS);

/// <summary>
/// How a search ended. <see cref="OffsetKhz"/> and <see cref="Profile"/>, the id of the profile that
/// holds it, are there only when it found something, with the limits it found. <see cref="FailedBefore"/> is the lowest value at
/// or below it that had failed before: then one pass says little.
/// </summary>
public sealed record SearchResult(
    string Gpu,
    SearchGoal Goal,
    SearchOutcome Outcome,
    string Detail,
    long AtUnixS,
    int? OffsetKhz,
    string? Profile,
    IReadOnlyList<SearchFailure> Failures,
    FailedBefore? FailedBefore = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? LimitUv = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? PowerLimitMw = null);

/// <summary>
/// A search that was cut short, and the value it was at: the user stopped it (<see cref="Stopped"/>),
/// or the machine went down under it.
/// </summary>
public sealed record SearchLeft(string Gpu, SearchGoal Goal, int OffsetKhz, bool Stopped = false);

/// <summary>The search under way, one that was cut short, and how the last one ended.</summary>
public sealed record SearchState(SearchRun? Run, SearchLeft? Left, SearchResult? Last);

/// <summary>The answer of <c>get_search</c>, <c>cancel_search</c> and <c>discard_search</c>.</summary>
public sealed record SearchStateResult(SearchState State);

/// <summary>Payload of the pushed <c>search</c> event.</summary>
public sealed record SearchEvent(SearchState? State);

/// <summary>
/// The messages of the client that runs a search. That is the command line, <c>gputuner tune auto</c>,
/// for the window as well; they are here so that both languages agree on every message.
/// </summary>
public sealed record StartSearchParams(string Gpu, SearchGoal Goal, string LoadVersion, bool Resume);

/// <inheritdoc cref="StartSearchParams"/>
public sealed record StartSearchResult(long Id, PciIds? Pci, SearchState State);

/// <inheritdoc cref="StartSearchParams"/>
public sealed record NextSearchStepParams(long Id);

/// <summary>
/// What the client does next: <c>test</c>, with a test's number, kind, work and seconds, <c>wait</c>,
/// or <c>done</c>, with the result.
/// </summary>
public sealed record SearchStep(
    string Do,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? Id = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] TestKind? Kind = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] string? Work = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? Seconds = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] SearchResult? Result = null);

/// <inheritdoc cref="StartSearchParams"/>
public sealed record NextSearchStepResult(SearchStep Step, SearchState State);
