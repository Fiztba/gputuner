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
/// <see cref="Problem"/> is a sentence, set only when <see cref="Kind"/> is
/// <see cref="TuningLoadKind.Unreadable"/>.
/// </summary>
internal sealed record TuningLoad(TuningLoadKind Kind, ControlInfo? TempLimit, TuningState? State, string? Problem)
{
    public static TuningLoad OlderService { get; } = new(TuningLoadKind.OlderService, null, null, null);

    public static TuningLoad Loaded(ControlInfo? tempLimit, TuningState state) =>
        new(TuningLoadKind.Loaded, tempLimit, state, null);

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
}
