using System.Windows;
using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>The row of the numbers being edited; one at a time.</summary>
public enum BudgetRow { None, Rating, Limit, Reserve }

/// <summary>
/// The "Power budget" page (docs/ARCHITECTURE.md, rule 23): the measured total against the limit,
/// the battery guard, and the three numbers, from one <c>get_budget</c> answer or <c>budget</c>
/// event, replaced whole, and the requests that change them. It reads when the connection comes
/// up and when the page is opened, and follows every event. It makes no load, and starts a
/// measurement only after "Measure" in its question. Every member must be used on the UI thread.
/// </summary>
/// <remarks>
/// This file holds what the main level shows; the reads and the calls are in
/// BudgetViewModel.Calls.cs, the words and Details in BudgetViewModel.Text.cs.
/// </remarks>
public sealed partial class BudgetViewModel : ObservableObject
{
    private BudgetState? _state;
    private DateTimeOffset? _readAt;
    private bool _fresh;
    private bool _older;
    private bool? _batteryPresent;
    private string? _problem;
    private bool _plugInDue;
    private BudgetRow _editing;
    private string _editText = string.Empty;
    private (string Text, bool IsError) _switchMessage = (string.Empty, false);
    private (string Text, bool IsError) _ratingMessage = (string.Empty, false);
    private (string Text, bool IsError) _limitMessage = (string.Empty, false);
    private (string Text, bool IsError) _reserveMessage = (string.Empty, false);

    /// <summary>
    /// Asks the user one question and returns the answer. The window shows its question dialog
    /// with "Cancel" as the default; tests give their own. Without it nothing that asks first is
    /// ever sent.
    /// </summary>
    public Func<Question, Answer>? Ask { get; set; }

    /// <summary>The clock. Tests give their own.</summary>
    internal Func<DateTimeOffset> Now { get; set; } = () => DateTimeOffset.UtcNow;

    /// <summary>The adapter rating's call, as the dashboard's Power card keeps it; the page's row stores through it.</summary>
    public PowerViewModel? Rating { get; set; }

    /// <summary>The CPU limits' state, which names the groups the guard holds.</summary>
    public CpuCapViewModel? CpuCap { get; set; }

    /// <summary>A state of the new service is shown.</summary>
    private bool HasStateShown => !_older && _state is { IsFromOlderService: false };

    /// <summary>The service answers get_budget, but in the shape of a service older than this window.</summary>
    private bool OlderState => !_older && _state is { IsFromOlderService: true };

    private string? Unread => HasStateShown ? _state!.FileUnread : null;

    private bool IsUnread => Unread is not null;

    private IReadOnlyList<string> Missing => _state?.Missing?.Where(m => !string.IsNullOrWhiteSpace(m)).ToList() ?? [];

    /// <summary>True where the machine has no battery, as the latest sample or the service says.</summary>
    private bool NoBattery =>
        _batteryPresent == false
        || Missing.Any(IsNoBatterySentence)
        || IsNoBatterySentence(_state?.Guard?.Reason);

    // The top of the page.

    public string Heading => Title;

    public bool HasPill => HasStateShown;

    public string PillWord => HasStateShown ? WordOf(_state!).Word : string.Empty;

    public StateKind PillKind => HasStateShown ? WordOf(_state!).Kind : StateKind.Information;

    /// <summary>An older service, no connection, a read that failed or is under way; one line.</summary>
    public string StatusLine => DescribeStatus();

    public bool HasStatusLine => StatusLine.Length > 0;

    /// <summary>True while the state shown was not read on the present connection.</summary>
    internal bool IsOld => _state is not null && !_fresh;

    /// <summary>True when the three cards show.</summary>
    public bool HasState => HasStateShown;

    /// <summary>True while the service could not read the budget's numbers' file.</summary>
    public bool HasFileProblem => IsUnread;

    public string FileProblemText => Unread is { } why ? Format.Sentence(why) : string.Empty;

    /// <summary>An older service's budget is on: the one thing offered is to switch it off.</summary>
    public bool ShowsOlderSwitchOff => OlderState && _state!.Enabled;

    public bool CanSwitchOffOlder => _client is not null && !_calling && !_reading && ShowsOlderSwitchOff;

    // The total.

    private MeasuredTotal? Measured => HasStateShown && !IsUnread ? _state!.Measured : null;

    /// <summary>True while there is a total to show.</summary>
    public bool HasTotal => Measured?.TotalMw is not null;

    /// <summary>"243 W".</summary>
    public string TotalFigure => Measured?.TotalMw is { } total ? Whole(total) : string.Empty;

    /// <summary>" of 300 W"; empty without a limit.</summary>
    public string TotalOf => HasTotal && LimitMw is { } limit ? " of " + Whole(limit) : string.Empty;

    private long? LimitMw => Measured?.LimitMw ?? _state?.LimitInUseMw;

    public bool HasBar => HasTotal && LimitMw is > 0;

    /// <summary>True while the total is above the limit: the bar takes the attention look.</summary>
    public bool IsOver => HasBar && Measured!.TotalMw!.Value > LimitMw!.Value;

    private double Share => HasBar ? Math.Clamp((double)Measured!.TotalMw!.Value / LimitMw!.Value, 0, 1) : 0;

    public GridLength BarFill => new(Share, GridUnitType.Star);

    public GridLength BarRest => new(1 - Share, GridUnitType.Star);

    /// <summary>"CPU 62 W · GPU 153 W · rest of the machine 28 W"; the parts add up to the figure.</summary>
    public string PartsLine => Measured is { } m && HasTotal ? PartsOf(m) : string.Empty;

    public bool HasPartsLine => PartsLine.Length > 0;

    /// <summary>With no total yet: what it needs, in one muted line.</summary>
    public string NeededLine => HasStateShown && !IsUnread && !HasTotal ? NeededOf(_state!) : string.Empty;

    public bool HasNeededLine => NeededLine.Length > 0;

    // The guard.

    public bool GuardOn => _state?.Enabled == true;

    /// <summary>The switch shows unless the machine has no battery and the guard is off.</summary>
    public bool ShowsSwitch => HasStateShown && (!NoBattery || GuardOn);

    /// <summary>The switch may be used: on whenever it is on; off only with nothing missing.</summary>
    public bool CanSwitch => CanCall && !IsUnread && (GuardOn || (Missing.Count == 0 && !NoBattery));

    public bool ShowsGuardSentence => HasStateShown && !NoBattery;

    public string GuardSentenceText => GuardSentence;

    public string NoBatteryText => NoBatteryLine;

    public bool ShowsNoBattery => HasStateShown && NoBattery;

    /// <summary>What the guard holds, that it is letting the CPU back up, or why it cannot watch.</summary>
    public string ActLine => HasStateShown && GuardOn && !NoBattery && _state!.Guard is { } guard ? ActOf(guard) : string.Empty;

    public bool HasActLine => ActLine.Length > 0;

    public string DrainLine => HasStateShown && !NoBattery && _state!.Guard?.LastDrain is { } drain
        ? DrainOf(drain, Now().ToUnixTimeSeconds())
        : string.Empty;

    public string DrainTip => HasStateShown && _state!.Guard?.LastDrain is { } drain ? DrainTipOf(drain) : string.Empty;

    public bool HasDrainLine => DrainLine.Length > 0;

    public bool HasMissingBar => HasStateShown && !IsUnread && !GuardOn && !NoBattery && Missing.Count > 0;

    public string MissingTitleText => MissingTitle;

    public string MissingMessage => HasMissingBar ? string.Join(" ", Missing.Select(Format.Sentence)) : string.Empty;

    public string SwitchMessage => _switchMessage.Text;

    public bool SwitchMessageIsError => _switchMessage.IsError;

    public bool HasSwitchMessage => _switchMessage.Text.Length > 0;

    // The numbers.

    public string RatingValue => _state?.AdapterRatingMw is { } rating ? Format.LimitWatts(rating) : NotSet;

    public string LimitValue => _state?.TotalDrawLimitMw is { } limit ? Format.LimitWatts(limit)
        : _state?.AdapterRatingMw is not null ? TheRating
        : NotSet;

    public string ReserveValue => _state?.Reserve is { } reserve ? Format.LimitWatts(reserve.Mw) : NotSet;

    public BudgetRow Editing => _editing;

    public bool EditingRating => _editing == BudgetRow.Rating;

    public bool EditingLimit => _editing == BudgetRow.Limit;

    public bool EditingReserve => _editing == BudgetRow.Reserve;

    public bool NotEditingRating => !EditingRating;

    public bool NotEditingLimit => !EditingLimit;

    public bool NotEditingReserve => !EditingReserve && !HasRun;

    /// <summary>The box of the row being edited.</summary>
    public string EditText { get => _editText; set => Set(ref _editText, value ?? string.Empty); }

    /// <summary>Edit may be pressed: nothing else is being edited or sent, and the numbers can be read.</summary>
    public bool CanEdit => CanCall && !IsUnread && _editing == BudgetRow.None;

    public bool CanEditRating => CanEdit && Rating is not null;

    public bool CanEditReserve => CanEdit && !HasRun;

    public bool CanSave => CanCall && _editing != BudgetRow.None;

    /// <summary>"Use the rating" in the limit's editor: while a limit of the user's own is stored.</summary>
    public bool CanUseRating => CanSave && _state?.TotalDrawLimitMw is not null && _state.AdapterRatingMw is not null;

    public string RatingMessage => _ratingMessage.Text;

    public bool RatingMessageIsError => _ratingMessage.IsError;

    public bool HasRatingMessage => _ratingMessage.Text.Length > 0;

    public string LimitMessage => _limitMessage.Text;

    public bool LimitMessageIsError => _limitMessage.IsError;

    public bool HasLimitMessage => _limitMessage.Text.Length > 0;

    public string ReserveMessage => _reserveMessage.Text;

    public bool ReserveMessageIsError => _reserveMessage.IsError;

    public bool HasReserveMessage => _reserveMessage.Text.Length > 0;

    // Measuring.

    private CalibrationRun? Run => HasStateShown ? _state!.Calibration : null;

    public bool HasRun => Run is not null;

    public bool CanMeasure => CanEdit && !HasRun;

    public bool CanCancelMeasure => CanCall && HasRun;

    private double Progress
    {
        get
        {
            if (Run is not { } run || run.EndsAtUnixS <= run.StartedAtUnixS) return 0;
            var now = Now().ToUnixTimeSeconds();
            return Math.Clamp((double)(now - run.StartedAtUnixS) / (run.EndsAtUnixS - run.StartedAtUnixS), 0, 1);
        }
    }

    public GridLength RunDone => new(Progress, GridUnitType.Star);

    public GridLength RunLeft => new(1 - Progress, GridUnitType.Star);

    public string RunText => HasRun ? Measuring : string.Empty;

    // Details.

    public IReadOnlyList<string> CountedLines => HasStateShown ? CountedLinesOf(_state!, _readAt) : [];

    public IReadOnlyList<string> GuardLines => HasStateShown ? GuardLinesOf() : [];

    public IReadOnlyList<string> ReserveLines => HasStateShown ? ReserveLinesOf(_state!) : [];

    // The dashboard.

    /// <summary>The dashboard's one line of the budget.</summary>
    public string CardLine =>
        _older || OlderState ? CardOlder
        : IsUnread ? CardUnread
        : HasStateShown ? "Power budget: " + char.ToLowerInvariant(PillWord[0]) + PillWord[1..] + "."
        : CardUnknown;

    /// <summary>The dashboard's tile: the state word; null when none is known.</summary>
    internal string? TileWord => HasStateShown && !IsUnread ? PillWord : null;

    /// <summary>For the dashboard's bar: the numbers' file could not be read.</summary>
    public bool CardLineIsCaution => IsUnread;

    /// <summary>The state shown, for tests and the dashboard; null when none is.</summary>
    internal BudgetState? State => HasStateShown ? _state : null;

    /// <summary>Takes in a new session's capabilities. Makes no call. (Kept for the session's order of things.)</summary>
    internal void ShowSession(IReadOnlyList<Capability>? capabilities) => Render();

    /// <summary>A <c>budget</c> event: its state replaces what is shown, whole.</summary>
    internal void OnBudgetEvent(BudgetState? state)
    {
        if (state is null) return;
        Show(state);
        _events++;
        if (_client is not null)
        {
            _fresh = true;
            _problem = null;
        }

        Render();
    }

    /// <summary>
    /// The latest system sample: whether the machine has a battery, and once it is on mains again,
    /// the line that asks for the adapter after the reserve's measurement goes.
    /// </summary>
    internal void ObserveSystem(SystemSample? sample)
    {
        if (sample is null) return;
        var changed = _batteryPresent != sample.BatteryPresent;
        _batteryPresent = sample.BatteryPresent;
        if (sample.OnAc == true && _plugInDue)
        {
            _plugInDue = false;
            if (_reserveMessage.Text == PlugInAgain) _reserveMessage = (string.Empty, false);
            changed = true;
        }

        if (changed) Render();
    }

    /// <summary>Puts one state in place; a measurement that just ended says how it ended.</summary>
    private void Show(BudgetState state)
    {
        var before = _state?.Calibration;
        if (before is not null && state.Calibration is null)
        {
            if (state.LastCalibration is { Stored: true })
            {
                _plugInDue = true;
                _reserveMessage = (PlugInAgain, false);
            }
            else if (state.LastCalibration is { } outcome)
            {
                _reserveMessage = (Format.Sentence(outcome.Text), true);
            }
        }

        _state = state;
        _readAt = Now();
        Rating?.ObserveRating(state.AdapterRatingMw);
        if (state.Calibration is not null) StartTicking();
    }

    /// <summary>Shows everything again: every property is worked out from the state kept.</summary>
    private void Render() => Raise(string.Empty);
}
