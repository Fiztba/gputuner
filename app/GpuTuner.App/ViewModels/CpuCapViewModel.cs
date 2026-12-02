using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The budget page's block "CPU frequency cap": the cap on the processor's frequency as the
/// service sees it, from one <c>get_cpu_cap</c> answer or <c>cpu_cap</c> event, replaced whole.
/// It only reads: it sets no cap and clears none (the contract: the page sets no cap by hand;
/// the command line does). It reads when the connection comes up and on the page's "Read
/// again"; every <c>cpu_cap</c> event's state is shown as it came. Every member must be used on
/// the UI thread.
/// </summary>
/// <remarks>
/// With no cap anywhere and no incident the block is one line, so that the page does not grow
/// for the many who never use a cap; so is a state that cannot be had. This file holds what is
/// shown; the read is in CpuCapViewModel.Calls.cs and the words in CpuCapViewModel.Text.cs.
/// </remarks>
public sealed partial class CpuCapViewModel : ObservableObject
{
    private CpuCapState? _state;
    private BudgetState? _budget;
    private bool _fresh;
    private bool _older;
    private string? _problem;

    private bool HasStateShown => !_older && _state is not null;

    /// <summary>True when the block says more than one line: there is a cap, an incident, or a state this window does not know.</summary>
    public bool ShowBlock => HasStateShown && !IsQuiet(_state!);

    /// <summary>True when the block is its one line.</summary>
    public bool ShowQuiet => !ShowBlock;

    /// <summary>
    /// The one line: that no cap is set, that the cap cannot be set here, or why the state cannot
    /// be had (an older service, no connection, a read that failed or is under way).
    /// </summary>
    public string QuietLine
    {
        get
        {
            if (ShowBlock) return string.Empty;
            if (_older) return OlderService;
            if (_state is { } state)
            {
                var line = SummaryOf(state, _budget);
                if (_fresh) return line;
                return (_problem is { } failed ? failed + " " : string.Empty) + line + " " + OldQuiet;
            }

            if (_problem is { } problem) return problem;
            if (_client is null) return NotConnected;
            return ReadingNow;
        }
    }

    public string HeadingText => Heading;

    /// <summary>Above the rest while the state shown is not from the present connection, or a later read failed.</summary>
    public string NoteLine => ShowBlock && !_fresh ? (_problem is { } problem ? problem + " " : string.Empty) + OldState : string.Empty;

    public bool HasNote => NoteLine.Length > 0;

    /// <summary>The cap could not be put back: the CPU is still capped. Said first, and in the caution's colour.</summary>
    public IReadOnlyList<string> WarningLines => ShowBlock && IsPutBackFailed ? IncidentLinesOf(_state!) : [];

    public bool HasWarning => WarningLines.Count > 0;

    /// <summary>The warning's first sentence, for the page's caution line; the rest follows it.</summary>
    public string WarningLine => HasWarning ? WarningLines[0] : string.Empty;

    /// <summary>The warning's lines after the first: the service's sentence and how to put the cap back.</summary>
    public IReadOnlyList<string> WarningDetailLines => HasWarning ? WarningLines.Skip(1).ToList() : [];

    public string SummaryLine => ShowBlock ? SummaryOf(_state!, _budget) : string.Empty;

    public IReadOnlyList<string> DetailLines => ShowBlock ? DetailsOf(_state!) : [];

    public bool HasDetails => DetailLines.Count > 0;

    /// <summary>The newest incident of any other kind, in one line.</summary>
    public IReadOnlyList<string> IncidentLines => ShowBlock && !IsPutBackFailed ? IncidentLinesOf(_state!) : [];

    public bool HasIncident => IncidentLines.Count > 0;

    /// <summary>The state shown, for tests; null when none is.</summary>
    internal CpuCapState? State => HasStateShown ? _state : null;

    private bool IsPutBackFailed => _state?.LastIncident?.Kind == CpuCapIncidentKind.PutBackFailed;

    /// <summary>A <c>cpu_cap</c> event: its state replaces what is shown, whole.</summary>
    internal void OnCpuCapEvent(CpuCapState? state)
    {
        if (state is null) return;
        _state = state;
        _events++;
        if (_client is not null)
        {
            _fresh = true;
            _problem = null;
        }

        Render();
    }

    /// <summary>
    /// The budget's state shown on the same page, or null: it tells whether the budget's clamp or
    /// a measurement holds the cap GPUTuner applied. Makes no call.
    /// </summary>
    internal void ObserveBudget(BudgetState? budget)
    {
        if (ReferenceEquals(_budget, budget)) return;
        _budget = budget;
        if (HasStateShown) Render();
    }

    /// <summary>Shows everything again: every property is computed from the state kept.</summary>
    private void Render() => Raise(string.Empty);
}
