using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>How an attempt to read the tuning of one GPU ended.</summary>
internal enum TuningLoadKind
{
    /// <summary>The service answered: the control (if the GPU has it) and the state are known.</summary>
    Loaded,

    /// <summary>The installed service is older than this window and does not know the methods.</summary>
    OlderService,

    /// <summary>The service answered with a refusal, or with something this window cannot read.</summary>
    Unreadable,
}

/// <summary>
/// One complete answer about tuning on one GPU. The Tuning card shows nothing else: an answer
/// is read in full and then replaces the one before it, so the card never holds half of one
/// and half of another. <see cref="TempLimit"/> is null when the GPU has no such control;
/// <see cref="Limits"/> holds the other limits the card has a row for, in the order of the
/// service's answer. <see cref="Problem"/> is a sentence, set only when <see cref="Kind"/> is
/// <see cref="TuningLoadKind.Unreadable"/>.
/// </summary>
internal sealed record TuningLoad(TuningLoadKind Kind, ControlInfo? TempLimit, TuningState? State, string? Problem)
{
    public static TuningLoad OlderService { get; } = new(TuningLoadKind.OlderService, null, null, null);

    /// <summary>
    /// The power limit, the current limits and the platform power budget, as the service listed
    /// them, each once; empty when the GPU has none or the answer was not read.
    /// </summary>
    public IReadOnlyList<ControlInfo> Limits { get; init; } = [];

    /// <summary>The control <c>fans</c> as the service listed it, with the fans' part; null when it did not (an older service).</summary>
    public ControlInfo? Fans { get; init; }

    /// <summary>The control <c>vf_curve</c> as the service listed it, with the curve's part; null when it did not (an older service).</summary>
    public ControlInfo? VfCurve { get; init; }

    public static TuningLoad Loaded(
        ControlInfo? tempLimit, TuningState state, IReadOnlyList<ControlInfo>? limits = null, ControlInfo? fans = null,
        ControlInfo? vfCurve = null) =>
        new(TuningLoadKind.Loaded, tempLimit, state, null) { Limits = limits ?? [], Fans = fans, VfCurve = vfCurve };

    /// <summary>The limit <paramref name="id"/> as the service listed it (the V/F curve too); null when it did not.</summary>
    public ControlInfo? Limit(ControlId id) =>
        id == ControlId.GpuTempLimit ? TempLimit
        : id == ControlId.VfCurve ? VfCurve
        : Limits.FirstOrDefault(control => control.Id == id);

    /// <summary>
    /// Equal when everything is: the limits are compared one by one and the states as they go
    /// out on the wire (values of the limits the service added included), so that an answer
    /// read again that says the same counts as no change. The fans' and the V/F curve's controls
    /// are compared on the wire too: their parts hold lists, which a record compares by reference.
    /// </summary>
    public bool Equals(TuningLoad? other) =>
        other is not null && Kind == other.Kind && Equals(TempLimit, other.TempLimit)
        && string.Equals(Wire(State), Wire(other.State), StringComparison.Ordinal)
        && string.Equals(Problem, other.Problem, StringComparison.Ordinal)
        && Limits.SequenceEqual(other.Limits)
        && string.Equals(Wire(Fans), Wire(other.Fans), StringComparison.Ordinal)
        && string.Equals(Wire(VfCurve), Wire(other.VfCurve), StringComparison.Ordinal);

    public override int GetHashCode() => HashCode.Combine(Kind, TempLimit, Problem, Limits.Count);

    private static string Wire<T>(T? value) where T : class =>
        value is null ? string.Empty : System.Text.Json.JsonSerializer.Serialize(value, JsonOptions.Wire);

    /// <summary>
    /// <paramref name="state"/> is what the service last said is applied, when an apply or a
    /// put back was answered but the controls could not be read afterwards.
    /// </summary>
    public static TuningLoad Unreadable(string problem, TuningState? state = null) =>
        new(TuningLoadKind.Unreadable, null, state, problem);

    /// <summary>
    /// True when the service says values of this app are in force on the GPU, which is when
    /// Put back has something to do. A status this window does not know (one a newer service
    /// added) counts when it comes with applied values: better to offer Put back once too
    /// often, and be told that nothing was applied, than to withhold it.
    /// </summary>
    public bool IsApplied => State is { } state
        && (state.Status == TuningStatus.Applied
            || (state.Status == TuningStatus.Other && state.Applied is not null));

    /// <summary>
    /// True when the service says it does not know what is applied on the GPU: it cannot read
    /// its journal, or could not look at the GPU when it started. That is not "nothing
    /// applied": nothing more is applied on top of it, and Put back stays possible.
    /// </summary>
    public bool IsUnknown => State is { Status: TuningStatus.Unknown };

    /// <summary>True when Put back has something to do, or may have: applied, or not known.</summary>
    public bool MayPutBack => IsApplied || IsUnknown;

    /// <summary>
    /// True when the state names the profile <paramref name="id"/> as the one whose values are,
    /// or may still be, on the GPU. The service refuses to delete such a profile.
    /// </summary>
    public bool Holds(string id) =>
        MayPutBack && string.Equals(State?.Profile, id, StringComparison.Ordinal);
}
