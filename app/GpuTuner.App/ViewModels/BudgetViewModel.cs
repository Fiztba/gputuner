using System.Globalization;
using System.Windows;
using System.Windows.Media;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One row of the table of the curve's points.</summary>
public sealed record CurveRow(string Cap, string Draw, string ReadAs);

/// <summary>A point of the drawing, placed as the dot's top left corner.</summary>
public sealed record CurveDot(double Left, double Top);

/// <summary>
/// The "Adapter budget" page: the adapter power budget of the whole machine, from one
/// <c>get_budget</c> answer or <c>budget</c> event, replaced whole, and the requests that change
/// it. It reads when the connection comes up and after a call that could not be read; every
/// <c>budget</c> event's state is shown as it came. It sets no cap by hand, makes no load, and
/// switches the budget on only when the user has said "Switch on" in its question: never as a
/// consequence of anything else. It forgets the drain guard's learned limit only when the user
/// has said "Forget" in its question. Every member must be used on the UI thread.
/// </summary>
/// <remarks>
/// This file holds what is shown; the reads and the calls are in BudgetViewModel.Calls.cs, the
/// drain guard's part in BudgetViewModel.Guard.cs, the words in BudgetViewModel.Text.cs,
/// BudgetViewModel.ClampText.cs and BudgetViewModel.GuardText.cs, the drawing's geometry
/// in <see cref="BudgetCurve"/>.
/// </remarks>
public sealed partial class BudgetViewModel : ObservableObject
{
    /// <summary>The drawing's size, in the page's units.</summary>
    public const double PictureWidth = 600;

    public const double PictureHeight = 240;

    private const double DotSize = 6;

    private const double RingSize = 14;

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    private readonly List<(CurvePoint Point, long? Next)> _runPoints = [];
    private BudgetState? _state;
    private bool _fresh;
    private bool _older;
    private bool _noMeter;
    private string? _problem;
    private long? _runStartedAt;
    private CalibrationStep? _runStep;
    private bool _plugInDue;
    private string _limitText = string.Empty;
    private string _reserveText = string.Empty;
    private bool _limitEdited;
    private bool _reserveEdited;
    private (string Text, bool IsError) _switchMessage = (string.Empty, false);
    private (string Text, bool IsError) _limitMessage = (string.Empty, false);
    private (string Text, bool IsError) _reserveMessage = (string.Empty, false);
    private (string Text, bool IsError) _measureMessage = (string.Empty, false);

    /// <summary>
    /// Asks the user one question and returns true for its "go on" answer. The window shows a
    /// dialog with "Cancel" as the default; tests give their own. Without it nothing that asks
    /// first is ever sent, and the page says that it could not ask.
    /// </summary>
    public Func<BudgetQuestion, bool>? Ask { get; set; }

    /// <summary>The clock the time left of a measurement is read from. Tests give their own.</summary>
    internal Func<DateTimeOffset> Now { get; set; } = () => DateTimeOffset.UtcNow;

    /// <summary>
    /// The adapter rating, as the dashboard's Power card has always kept it (its box, Save and
    /// Clear); the page shows it among the other numbers.
    /// </summary>
    public PowerViewModel? Rating { get; set; }

    /// <summary>
    /// The block "CPU frequency cap" at the top of the page: read-only, with a view model of its
    /// own. The page tells it the budget's state, from which it says who holds the cap.
    /// </summary>
    public CpuCapViewModel? CpuCap { get; set; }

    private bool HasStateShown => !_older && _state is not null;

    private IReadOnlyList<string> Missing => _state is { } state ? MissingOf(state, _noMeter) : [];

    /// <summary>
    /// Why the service could not read the budget's numbers' file, while it cannot: the page then says
    /// so in place of "Off" and of every "not stored", and offers nothing to change. Null when it was
    /// read, and from an older service, which is shown as before.
    /// </summary>
    private string? Unread => HasStateShown ? _state!.FileUnread : null;

    private bool IsUnread => Unread is not null;

    // The top of the page.

    public string Heading => Title;

    public string PurposeText => Purpose;

    public string StatusLine => DescribeStatus().Line;

    public bool StatusIsCaution => DescribeStatus().IsCaution;

    public bool HasStatusLine => StatusLine.Length > 0;

    /// <summary>True when there is a state to show: everything below the top shows then.</summary>
    public bool HasState => HasStateShown;

    /// <summary>True when the state shown is not from the present connection.</summary>
    public bool IsOld => HasStateShown && !_fresh;

    public string StateText => Unread is { } unread
        ? UnreadSentence(unread)
        : HasStateShown ? StateSentence(_state!, Missing.Count > 0) : string.Empty;

    public bool StateIsCaution => IsUnread || (HasStateShown && _state!.Enabled && IsCautionStatus(_state.Clamp?.Status));

    public bool HasMissing => HasStateShown && !IsUnread && !_state!.Enabled && Missing.Count > 0;

    public string NeedsHeadingText => NeedsHeading;

    public IReadOnlyList<string> MissingLines => HasMissing ? Missing : [];

    public string SwitchText => _state?.Enabled == true ? SwitchOffLabel : SwitchOnLabel;

    public string SwitchName => _state?.Enabled == true ? "Switch the adapter budget off" : "Switch the adapter budget on";

    /// <summary>
    /// True while the one button at the top may be pressed: "Switch off" whenever the budget is
    /// on, "Switch on" only with nothing missing and no measurement under way.
    /// </summary>
    public bool CanSwitch => CanCall && !IsUnread && (_state!.Enabled || (Missing.Count == 0 && _state.Calibration is null));

    public string SwitchMessage => _switchMessage.Text;

    public bool SwitchMessageIsError => _switchMessage.IsError;

    public bool HasSwitchMessage => _switchMessage.Text.Length > 0;

    // The numbers.

    public string LimitLine => IsUnread ? UnreadLine("Total draw limit") : HasStateShown ? LimitLineOf(_state!) : string.Empty;

    public string LimitNoteText => LimitNote;

    /// <summary>The limit's box: the user's own limit as stored, until something is typed.</summary>
    public string LimitText
    {
        get => _limitText;
        set
        {
            _limitEdited = true;
            Set(ref _limitText, value);
        }
    }

    public bool CanEditLimit => CanCall && !IsUnread;

    public bool CanUseRating => CanCall && !IsUnread && _state!.TotalDrawLimitMw is not null;

    public string UseRatingText => UseRatingLabel;

    public string LimitMessage => _limitMessage.Text;

    public bool LimitMessageIsError => _limitMessage.IsError;

    public bool HasLimitMessage => _limitMessage.Text.Length > 0;

    public string ReserveLine => IsUnread ? UnreadLine("System reserve") : HasStateShown ? ReserveLineOf(_state!.Reserve) : string.Empty;

    public IReadOnlyList<string> ReserveDetailLines => HasStateShown ? ReserveDetailOf(_state!.Reserve) : [];

    /// <summary>The reserve's box: the stored figure, until something is typed.</summary>
    public string ReserveText
    {
        get => _reserveText;
        set
        {
            _reserveEdited = true;
            Set(ref _reserveText, value);
        }
    }

    public bool CanEditReserve => CanCall && !IsUnread && _state!.Calibration is null;

    public string ReserveMessage => _reserveMessage.Text;

    public bool ReserveMessageIsError => _reserveMessage.IsError;

    public bool HasReserveMessage => _reserveMessage.Text.Length > 0;

    public string CurveLine => IsUnread ? UnreadLine("CPU's curve") : HasStateShown ? CurveLineOf(_state!) : string.Empty;

    public string MeasureText => MeasureLabel;

    /// <summary>True while a measurement may be started: none is under way, from here or elsewhere.</summary>
    public bool CanMeasure => CanCall && !IsUnread && _state!.Calibration is null;

    // The curve, drawn.

    /// <summary>The drawing of the curve; null when there is none.</summary>
    public CurvePicture? Picture => HasStateShown ? BudgetCurve.Draw(_state, PictureWidth, PictureHeight) : null;

    public bool HasCurve => Picture is not null;

    public bool ShowNoCurve => HasStateShown && Picture is null;

    public string NoCurveText => NoCurve;

    public PointCollection MeasuredPoints => Points(Picture?.Measured);

    public PointCollection MarginPoints => Points(Picture?.WithMargin);

    public bool HasMarginLine => Picture?.WithMargin.Count > 1;

    public IReadOnlyList<CurveDot> Dots =>
        (Picture?.Measured ?? []).Select(p => new CurveDot(p.X - DotSize / 2, p.Y - DotSize / 2)).ToList();

    public double PlotLeft => Picture?.Plot.Left ?? 0;

    public double PlotRight => Picture?.Plot.Right ?? 0;

    public double PlotTop => Picture?.Plot.Top ?? 0;

    public double PlotBottom => Picture?.Plot.Bottom ?? 0;

    public bool HasShareLine => Picture?.ShareY is not null;

    public double ShareY => Picture?.ShareY ?? 0;

    public double ShareLabelTop => Math.Max(0, ShareY - 17);

    public string ShareLabel => _state?.Clamp?.CpuShareMw is { } share ? "share " + Format.Watts(share) : string.Empty;

    public bool HasCapLine => Picture?.CapX is not null;

    public double CapX => Picture?.CapX ?? 0;

    public string CapLabel => _state?.Clamp?.StandingCapMhz is { } cap ? $"cap {cap} MHz" : string.Empty;

    /// <summary>The cap's words beside its line: right of it, or left where the right edge is near.</summary>
    public double CapLabelLeft => CapX + 96 > PictureWidth ? CapX - 92 : CapX + 4;

    public bool HasRiseEnd => Picture?.RiseEnd is not null;

    public double RiseEndLeft => (Picture?.RiseEnd?.X ?? 0) - RingSize / 2;

    public double RiseEndTop => (Picture?.RiseEnd?.Y ?? 0) - RingSize / 2;

    public IReadOnlyList<CurveTick> XTicks => Picture?.XTicks ?? [];

    public IReadOnlyList<CurveTick> YTicks => Picture?.YTicks ?? [];

    public string MarginLegend => _state is { CurveMarginPercent: > 0 } state
        ? $"with every draw {state.CurveMarginPercent} % higher"
        : string.Empty;

    /// <summary>The same in words, beneath the drawing.</summary>
    public IReadOnlyList<string> CurveWords => HasCurve ? CurveWordsOf(_state!) : [];

    public string ReadAsHeading => _state is { CurveMarginPercent: > 0 } state ? $"Read as, {state.CurveMarginPercent} % higher" : string.Empty;

    /// <summary>The table of the points: the cap, the draw, and the draw as the budget reads it up to the last rise.</summary>
    public IReadOnlyList<CurveRow> CurveRows
    {
        get
        {
            if (!HasCurve) return [];
            var state = _state!;
            return BudgetCurve.Rising(state).Select(p => new CurveRow(
                    p.CapMhz.ToString(Inv) + " MHz",
                    Format.Watts(p.Mw),
                    state.CurveMarginPercent > 0 && state.CurveRiseEndMhz is { } rise && p.CapMhz <= rise
                        ? Format.Watts(BudgetCurve.WithMargin(p.Mw, state.CurveMarginPercent))
                        : string.Empty))
                .ToList();
        }
    }

    // The clamp, live.

    public string AllowanceLine => HasStateShown && !IsUnread ? AllowanceLineOf(_state!) : string.Empty;

    public IReadOnlyList<string> ShareLines => HasStateShown && !IsUnread ? ShareLinesOf(_state!) : [];

    public string StandingLine => HasStateShown && !IsUnread ? StandingLineOf(_state!) : string.Empty;

    public string ClampStatusLine => IsUnread ? UnreadLine("Clamp") : HasStateShown ? ClampStatusOf(_state!.Clamp) : string.Empty;

    public bool ClampStatusIsCaution => HasStateShown && IsCautionStatus(_state!.Clamp?.Status);

    public IReadOnlyList<string> LiveLines => HasStateShown ? LiveLinesOf(_state!) : [];

    public IReadOnlyList<string> AdviceLines => HasStateShown && !IsUnread ? AdviceLinesOf(_state!) : [];

    // Measuring.

    private CalibrationRun? Run => HasStateShown ? _state!.Calibration : null;

    public bool HasRun => Run is not null;

    public string RunLine => Run is { } run ? RunLineOf(run, Now().ToUnixTimeSeconds()) : string.Empty;

    public string RunNowLine => Run is { Step: CalibrationStep.CpuMinimum, CapMhz: { } cap }
        ? $"Now measuring the point at {cap} MHz."
        : string.Empty;

    public bool HasRunNowLine => RunNowLine.Length > 0;

    public string RunAskText => Run?.Step == CalibrationStep.Reserve ? LeaveUnplugged : HasRun ? LeavePluggedIn : string.Empty;

    /// <summary>Each point of the curve as it came during the run under way, with the cap that followed it.</summary>
    public IReadOnlyList<string> RunPointLines => HasRun ? _runPoints.Select(p => PointLineOf(p.Point, p.Next)).ToList() : [];

    public bool HasRunPoints => RunPointLines.Count > 0;

    public string CancelMeasureText => CancelMeasureLabel;

    public bool CanCancelMeasure => CanCall && HasRun;

    public bool ShowPlugIn => HasStateShown && _plugInDue && !HasRun;

    public string PlugInText => PlugInAgain;

    public string OutcomeLine => HasStateShown && _state!.LastCalibration is { } outcome ? OutcomeLineOf(outcome) : string.Empty;

    public string OutcomeText => HasStateShown && _state!.LastCalibration is { } outcome ? Format.Sentence(outcome.Text) : string.Empty;

    public bool OutcomeIsCaution => HasStateShown && _state!.LastCalibration is { Stored: false };

    public bool HasOutcome => OutcomeLine.Length > 0;

    public string MeasureMessage => _measureMessage.Text;

    public bool MeasureMessageIsError => _measureMessage.IsError;

    public bool HasMeasureMessage => _measureMessage.Text.Length > 0;

    public bool ShowMeasuring => HasRun || HasOutcome || HasMeasureMessage || ShowPlugIn;

    // The dashboard's line.

    /// <summary>The Power card's one line of the budget's state.</summary>
    public string CardLine => _older ? CardOlder : IsUnread ? CardUnread : _state is { } state ? WithLearned(CardSentence(state, Missing.Count > 0), state) : CardUnknown;

    public bool CardLineIsCaution => HasStateShown && _state!.Enabled && IsCautionStatus(_state.Clamp?.Status);

    public string CardPageText => CardPageLabel;

    /// <summary>The state shown, for tests and the dashboard; null when none is.</summary>
    internal BudgetState? State => HasStateShown ? _state : null;

    private static PointCollection Points(IReadOnlyList<Point>? points)
    {
        var collection = new PointCollection(points ?? []);
        collection.Freeze();
        return collection;
    }

    /// <summary>
    /// Takes in a new session's system capabilities: where the machine gives no reading of the
    /// CPU package's draw, the budget cannot be used, and the page says so. Makes no call.
    /// </summary>
    internal void ShowSession(IReadOnlyList<Capability>? capabilities)
    {
        var cpu = capabilities?.FirstOrDefault(c => c.Id == CapabilityId.CpuPower);
        _noMeter = cpu is { State: CapabilityState.Unavailable };
        Render();
    }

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
    /// The power source from the latest system sample: once the machine is on mains again, the
    /// line that asks for the adapter to be plugged in after the reserve's measurement goes.
    /// </summary>
    internal void ObservePowerSource(bool? onAc)
    {
        if (onAc != true || !_plugInDue) return;
        _plugInDue = false;
        Render();
    }

    /// <summary>Puts one state in place: the points of a run under way, the boxes, and whether to ask for the adapter.</summary>
    private void Show(BudgetState state)
    {
        var before = _state?.Calibration;
        var run = state.Calibration;
        if (run is null)
        {
            if (before is { Step: CalibrationStep.Reserve }) _plugInDue = true;
            _runPoints.Clear();
            _runStartedAt = null;
            _runStep = null;
        }
        else
        {
            if (_runStartedAt != run.StartedAtUnixS || _runStep != run.Step)
            {
                _runPoints.Clear();
                _runStartedAt = run.StartedAtUnixS;
                _runStep = run.Step;
            }

            if (run.Step == CalibrationStep.Reserve) _plugInDue = false;
            if (run.LastPoint is { } point)
            {
                var at = _runPoints.FindIndex(p => p.Point.CapMhz == point.CapMhz);
                if (at < 0) _runPoints.Add((point, run.CapMhz));
                else if (_runPoints[at].Point != point) _runPoints[at] = (point, run.CapMhz);
            }
        }

        _state = state;
        Rating?.ObserveRating(state.AdapterRatingMw);
        if (!_limitEdited) Set(ref _limitText, state.TotalDrawLimitMw is { } limit ? WattsText(limit) : string.Empty, nameof(LimitText));
        if (!_reserveEdited) Set(ref _reserveText, state.Reserve is { } reserve ? WattsText(reserve.Mw) : string.Empty, nameof(ReserveText));
        if (run is not null) StartTicking();
    }

    private static string WattsText(long milliwatts) => (milliwatts / 1000m).ToString("0.###", Inv);

    /// <summary>The line about the page as a whole, and whether it says something went wrong.</summary>
    private (string Line, bool IsCaution) DescribeStatus()
    {
        if (_older) return (OlderService, true);
        var suffix = _state is not null && !_fresh ? " " + OldState : string.Empty;
        if (_problem is { } problem) return (problem + suffix, true);
        if (_client is null) return (NotConnected + (_state is not null ? suffix : string.Empty), true);
        if (_reading && _state is null) return (ReadingNow, false);
        return (string.Empty, false);
    }

    /// <summary>Shows everything again: every property is computed from the state kept.</summary>
    private void Render()
    {
        Raise(string.Empty);
        CpuCap?.ObserveBudget(State);
    }
}
