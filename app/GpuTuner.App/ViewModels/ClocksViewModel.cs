using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The Clocks page of the selected GPU: the V/F curve, which is pulled where it is drawn
/// (<see cref="VfCurveModel"/>), and three values, each a row: the core clock and the voltage limit,
/// which are the whole curve in two numbers, and the memory clock, which is the Tuning card's own
/// row. There is one page and no modes: the rows and the curve say the same thing, and a point
/// pulled by hand stays beside the two numbers (<see cref="VfPlan"/>). It holds what is set until
/// Apply. Apply, Put back, the trial and the profiles are the Tuning card's
/// (<see cref="TuningViewModel"/>), which owns this and sends what is set with every other pending
/// value of the GPU. The curve is drawn before the apply as the service would make it from the
/// curve last read (<see cref="VfShapes"/>); at rest the page draws what the service reports. Makes
/// no call itself. Use it on the UI thread.
/// </summary>
public sealed class ClocksViewModel : ObservableObject
{
    private readonly Action _moved;
    private IReadOnlyList<VfPointNow> _points = [];
    private VfCurveInfo? _info;
    private VfSetting? _rest;
    private VfPlan? _pulledFrom;
    private int _pulled = -1;
    private LimitRowViewModel? _memClock;
    private bool _isShown;
    private bool _hasCurve;
    private bool _canChange;
    private bool _mayAct;
    private bool _held;
    private bool _touched;
    private string _note = string.Empty;
    private string _firstChange = string.Empty;
    private (string Word, StateKind Kind) _standing = (string.Empty, StateKind.Fine);

    internal ClocksViewModel(Action moved)
    {
        _moved = moved;
        Plan = VfPlan.Own([], VfShapes.StepFloorKhz, 0, 0);
        Curve = new VfCurveModel(this);
        CoreClock = new CoreClockRow(this);
        VoltageLimit = new VoltageLimitRow(this);
        MemoryClock = new MemoryClockRow(this);
    }

    /// <summary>The curve as it is drawn and pulled.</summary>
    public VfCurveModel Curve { get; }

    /// <summary>The three rows.</summary>
    public StepRowViewModel CoreClock { get; }

    public StepRowViewModel VoltageLimit { get; }

    public StepRowViewModel MemoryClock { get; }

    /// <summary>What is set for the curve.</summary>
    internal VfPlan Plan { get; private set; }

    /// <summary>What this app applied to the curve, for the rows to name while something else is set; null when nothing is.</summary>
    internal VfPlan? AppliedPlan { get; private set; }

    /// <summary>True while the page exists: the GPU lists the V/F curve or the memory clock, and it is not unavailable.</summary>
    public bool IsShown
    {
        get => _isShown;
        private set => Set(ref _isShown, value);
    }

    /// <summary>True while the curve's card is shown: the GPU lists the control <c>vf_curve</c> and it is not unavailable.</summary>
    public bool HasCurve
    {
        get => _hasCurve;
        private set => Set(ref _hasCurve, value);
    }

    /// <summary>The memory clock's row, the Tuning card's own; null while the GPU does not list it.</summary>
    public LimitRowViewModel? MemClock
    {
        get => _memClock;
        private set => Set(ref _memClock, value);
    }

    /// <summary>True while the memory clock's card is shown: the row is listed and not unavailable.</summary>
    public bool HasMemClock => _memClock?.IsListed == true;

    /// <summary>True while the memory clock's card shows its slider.</summary>
    public bool MemClockIsMain => _memClock is { IsListed: true, IsMain: true };

    /// <summary>True while the memory clock's card shows the line of a row that cannot be changed.</summary>
    public bool MemClockIsLine => _memClock is { IsListed: true, IsMain: false };

    /// <summary>True while the curve may be changed: it can be here, and the page is idle.</summary>
    public bool CanMove => _canChange && _mayAct && !_held;

    /// <summary>Why the curve cannot be changed here, in the words of a limit's row: "Read-only: " and the service's reason.</summary>
    public string Note
    {
        get => _note;
        private set
        {
            if (Set(ref _note, value)) Raise(nameof(HasNote));
        }
    }

    public bool HasNote => _note.Length > 0;

    /// <summary>The short note that a first change is a test, once for the page, while the curve or the memory clock is not yet confirmed.</summary>
    public string FirstChange
    {
        get => _firstChange;
        private set
        {
            if (Set(ref _firstChange, value)) Raise(nameof(HasFirstChange));
        }
    }

    public bool HasFirstChange => _firstChange.Length > 0;

    /// <summary>True while something on this page is set and not yet applied.</summary>
    private bool IsPending => Moved || _memClock is { IsListed: true, Moved: true };

    /// <summary>The page's state word: that something is not applied yet, else as the Limits page's; empty while there is none to say.</summary>
    public string Word => IsPending && _standing.Kind != StateKind.Problem ? VfText.NotAppliedYet : _standing.Word;

    public StateKind Kind => Word == VfText.NotAppliedYet ? StateKind.Information : _standing.Kind;

    public bool HasWord => Word.Length > 0;

    /// <summary>True while the curve can be changed here at all, whether or not a call is running.</summary>
    internal bool CanChange => _canChange;

    /// <summary>What Apply would send of the curve (<see cref="VfPlan.Setting"/>).</summary>
    internal VfSetting? Pending => Plan.Setting;

    /// <summary>
    /// True while the user changed the curve from what it rests on (what this app applied, else
    /// what is in force), and it may be sent. A core clock with its limit is the same as what this
    /// app applied when the two numbers are; otherwise what is set is the same when its offsets are.
    /// </summary>
    internal bool Moved => _touched && _canChange && Pending is { } pending && (_rest is null || !IsSame(pending, _rest));

    private bool IsSame(VfSetting pending, VfSetting rest) =>
        pending.Shape is { } shape && rest.Shape is { } restShape
            ? shape == restShape
            : rest.Offsets is { } offsets && Plan.Offsets.Equals(offsets);

    /// <summary>
    /// Shows the V/F curve's control <paramref name="control"/>, the memory clock's row
    /// <paramref name="memClock"/> and the state of the GPU's tuning. A change the user made and
    /// has not applied stays, on the curve and inside the range as they are now.
    /// </summary>
    internal void Show(ControlInfo? control, TuningLoad? load, LimitRowViewModel? memClock, bool onTrial)
    {
        HasCurve = control is not null && control.State != CapabilityState.Unavailable;
        MemClock = memClock;
        IsShown = HasCurve || HasMemClock;
        _info = HasCurve ? control!.VfCurve : null;
        _points = _info?.Points ?? [];
        var points = VfShapes.Changeable(_points);
        var step = VfText.StepOf(HasCurve ? control : null);
        var (min, max) = (Math.Min(control?.Min ?? 0, control?.Max ?? 0), Math.Max(control?.Min ?? 0, control?.Max ?? 0));
        _canChange = HasCurve && control!.State is CapabilityState.Available or CapabilityState.Unverified
                     && control.Min is not null && control.Max is not null && points.Count > 0;
        _rest = _info?.Applied ?? (_info?.Offsets is { } inForce ? VfSetting.OfPoints(inForce) : null);
        AppliedPlan = _info?.Applied is { } applied ? VfPlan.From(_points, step, min, max, applied.Offsets, applied.Shape) : null;
        // What is set stays on the points it was set for; a curve of others begins again.
        var kept = _touched && _canChange && points.Select(point => point.Index).SequenceEqual(Plan.Points.Select(point => point.Index));
        _touched = kept;
        _pulledFrom = null;
        if (kept) Plan = (Plan with { Points = points, Step = step, Min = min, Max = max }).WithBase(Plan.Base);
        else Plan = AtRest(step, min, max);
        Draw();

        // The words of a limit's row: the service's reason after "Read-only: ", and the short
        // note that a first change is a test (TuningViewModel.DescribeState, FirstChangeShort).
        var why = !HasCurve ? null
            : !string.IsNullOrWhiteSpace(control!.Reason) ? control.Reason
            : !string.IsNullOrWhiteSpace(control.Note) ? control.Note
            : null;
        Note = HasCurve && control!.State == CapabilityState.ReadOnly
            ? "Read-only: " + (why is null ? "the service has not confirmed that this limit can be changed here." : Format.WithStop(why))
            : string.Empty;
        var unverified = (_canChange && control!.State == CapabilityState.Unverified)
                         || _memClock is { IsListed: true, IsMain: true, TestNote: not null };
        FirstChange = unverified ? TuningViewModel.FirstChangeShort : string.Empty;
        var isApplied = _info?.Applied is not null || _memClock is { IsListed: true, Applied: not null };
        _standing = load is null || !IsShown
            ? (string.Empty, StateKind.Fine)
            : TuningViewModel.PageStateOf(load.Kind != TuningLoadKind.Loaded, load.IsUnknown, onTrial && isApplied, above: false, isApplied);
        RaiseAll();
    }

    /// <summary>
    /// What the curve rests on as a plan: the core clock and the limit this app applied while the
    /// offsets in force are the ones it wrote, whatever they make of the curve now; else what the
    /// offsets are found to be.
    /// </summary>
    private VfPlan AtRest(long step, long min, long max)
    {
        var shape = _info?.Applied is { Shape: { } applied, Offsets: { } written } && _info.Offsets is { } inForce && written.Equals(inForce)
            ? applied
            : null;
        return VfPlan.From(_points, step, min, max, _rest?.Offsets, shape);
    }

    /// <summary>The curve drawn: what the service reports while nothing was changed, else what the plan makes.</summary>
    private void Draw() => Curve.Show(_points, Plan, !_touched && _rest?.Offsets is { } offsets ? offsets : Plan.Offsets);

    /// <summary>Lets the curve be changed while the card is idle and connected.</summary>
    internal void Allow(bool mayAct)
    {
        if (_mayAct == mayAct)
        {
            // The memory clock's row is allowed by the card, and not always together with the curve.
            MemoryClock.Refresh();
            return;
        }

        _mayAct = mayAct;
        RaiseAll();
    }

    /// <summary>
    /// Holds the curve while the page is the auto-tuner's: it shows what is in force, and nothing
    /// that was set and not applied.
    /// </summary>
    internal void Hold(bool held)
    {
        if (_held == held) return;
        _held = held;
        if (held) Rest();
        else RaiseAll();
    }

    /// <summary>A GPU's newest reading, for the mark of where it is on the curve.</summary>
    internal void Observe(TelemetrySample? sample) => Curve.Observe(sample);

    /// <summary>Puts the page back on what the curve rests on: what this app applied, else what is in force.</summary>
    internal void Rest()
    {
        _touched = false;
        _pulledFrom = null;
        Plan = AtRest(Plan.Step, Plan.Min, Plan.Max);
        Curve.Selected = -1;
        Draw();
        RaiseAll();
    }

    // ---- What the user changes ----------------------------------------------------------------

    /// <summary>The core clock at <paramref name="khz"/>, kept in the range.</summary>
    internal void CoreClockAt(long khz) => Change(Plan.WithBase(khz));

    /// <summary>The GPU's own curve again, as far as the limit lets it: no core clock and nothing pulled by hand.</summary>
    internal void CoreClockReset() => Change(Plan.WithoutHand().WithBase(0));

    /// <summary>The voltage limit at the changeable point <paramref name="i"/>; at the last there is none.</summary>
    internal void LimitAt(int i) => Change(Plan.WithLimit(i));

    /// <summary>
    /// The changeable point <paramref name="i"/> pulled towards the offset <paramref name="khz"/>.
    /// While it is the same point that is pulled, every move starts from the curve as it was before
    /// the first: points it took along go back with it.
    /// </summary>
    internal void Pull(int i, long khz)
    {
        if (!CanMove) return;
        if (_pulledFrom is null || _pulled != i) (_pulledFrom, _pulled) = (Plan, i);
        var from = _pulledFrom;
        Change(from.WithPoint(i, khz));
        _pulledFrom = from;
    }

    /// <summary>The next pull starts from the curve as it is then.</summary>
    internal void EndPull() => _pulledFrom = null;

    private void Change(VfPlan plan)
    {
        if (!CanMove) return;
        _pulledFrom = null;
        if (plan.Equals(Plan))
        {
            // A slider or a box may stand somewhere else: it settles on the value again.
            RaiseRows();
            return;
        }

        Plan = plan;
        _touched = true;
        Draw();
        RaiseRows();
        _moved();
    }

    /// <summary>The memory clock was changed on this page: its own row told the card.</summary>
    internal void MemoryClockMoved() => RaiseRows();

    private void RaiseRows()
    {
        CoreClock.Refresh();
        VoltageLimit.Refresh();
        MemoryClock.Refresh();
        Raise(nameof(Word));
        Raise(nameof(Kind));
        Raise(nameof(HasWord));
    }

    private void RaiseAll()
    {
        Raise(nameof(CanMove));
        Raise(nameof(HasMemClock));
        Raise(nameof(MemClockIsMain));
        Raise(nameof(MemClockIsLine));
        RaiseRows();
        Curve.Tell();
    }
}
