using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One of the Clocks page's two modes, in its row of choices: the shape, or the points.</summary>
public sealed class VfModeOption : ObservableObject
{
    private readonly ClocksViewModel _owner;
    private bool _isChecked;

    internal VfModeOption(ClocksViewModel owner, bool isPoints, string label)
    {
        _owner = owner;
        IsPoints = isPoints;
        Label = label;
    }

    /// <summary>True for the mode that edits the points themselves.</summary>
    public bool IsPoints { get; }

    public string Label { get; }

    /// <summary>True while this mode is the one chosen. Checking it chooses it.</summary>
    public bool IsChecked
    {
        get => _isChecked;
        set
        {
            if (value && !_isChecked) _owner.ChooseMode(IsPoints);
            // A choice that was not taken (the page may not change the curve) springs back.
            else Raise();
        }
    }

    internal void Show(bool isChecked)
    {
        if (_isChecked == isChecked) return;
        _isChecked = isChecked;
        Raise(nameof(IsChecked));
    }
}

/// <summary>
/// The Clocks page of the selected GPU: the V/F curve, drawn, and made in one of two modes (two
/// sliders that make a shape, or the points themselves), and the memory clock offset's row, which
/// is the Tuning card's own. It holds the pending curve until Apply: in the shape mode the shape
/// (offset and voltage limit), which the service makes into offsets at the apply; in the points
/// mode the points. Apply, Put back, the trial and the profiles are the Tuning card's
/// (<see cref="TuningViewModel"/>), which owns this and sends the pending curve with every other
/// pending value of the GPU, as it does the Fans page's setting. Every offset moves in the curve's
/// steps (the control's <c>step</c>). The shape is drawn before the apply as the service would make
/// it from the curve last read (<see cref="VfShapes"/>); at rest the page draws what the service
/// reports. The page judges nothing in advance beyond keeping its sliders in range. Makes no call
/// itself. Use it on the UI thread.
/// </summary>
public sealed class ClocksViewModel : ObservableObject
{
    /// <summary>What Page Up and Page Down move the offset by, in steps of the curve; the arrow keys move one.</summary>
    public const double OffsetLargeStep = 5;

    /// <summary>What Page Up and Page Down move the voltage limit by, in points of the curve; the arrow keys move one.</summary>
    public const double LimitLargeStep = 5;

    private readonly Action _moved;
    private ControlInfo? _control;
    private VfCurveInfo? _info;
    private VfSetting? _rest;
    private long _step = VfShapes.StepFloorKhz;
    private LimitRowViewModel? _memClock;
    private bool _isShown;
    private bool _hasCurve;
    private bool _canChange;
    private bool _mayAct;
    private bool _touched;
    private bool _isPoints;
    private long _min;
    private long _max;
    private long _offset;
    private int _limit;
    private VfSetting? _appliedShown;
    private VfSetting? _beforeShown;
    private string _caption = string.Empty;
    private string _note = string.Empty;
    private string _firstChange = string.Empty;
    private string _word = string.Empty;
    private StateKind _kind = StateKind.Fine;

    internal ClocksViewModel(Action moved)
    {
        _moved = moved;
        Options = [new VfModeOption(this, false, VfText.ShapeMode), new VfModeOption(this, true, VfText.PointsMode)];
        Curve.Edited += OnCurveEdited;
    }

    /// <summary>The two modes, the shape first.</summary>
    public IReadOnlyList<VfModeOption> Options { get; }

    /// <summary>The curve as it is drawn, and edited in the points mode.</summary>
    public VfCurveModel Curve { get; } = new();

    /// <summary>True while the page exists: the GPU lists the V/F curve or the memory clock offset, and it is not unavailable.</summary>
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

    /// <summary>The memory clock offset's row, the Tuning card's own; null while the GPU does not list it.</summary>
    public LimitRowViewModel? MemClock
    {
        get => _memClock;
        private set => Set(ref _memClock, value);
    }

    /// <summary>True while the memory clock offset's card is shown: the row is listed and not unavailable.</summary>
    public bool HasMemClock => _memClock?.IsListed == true;

    /// <summary>True while the memory clock offset's card shows its slider.</summary>
    public bool MemClockIsMain => _memClock is { IsListed: true, IsMain: true };

    /// <summary>True while the memory clock offset's card shows the line of a row that cannot be changed.</summary>
    public bool MemClockIsLine => _memClock is { IsListed: true, IsMain: false };

    /// <summary>True while the mode may be chosen and the sliders or the points moved.</summary>
    public bool CanChoose => _canChange && _mayAct;

    /// <summary>True in the points mode.</summary>
    public bool IsPoints => _isPoints;

    /// <summary>True in the shape mode: the two sliders.</summary>
    public bool IsShape => !_isPoints;

    /// <summary>The step every offset moves in, in kHz: the control's <c>step</c> (15 MHz on the development laptop).</summary>
    public long StepKhz => _step;

    /// <summary>The offset's slider ends, in steps of the curve within the control's range.</summary>
    public double OffsetMin => -VfShapes.OffsetInSteps(-_min, _step) / _step;

    public double OffsetMax => VfShapes.OffsetInSteps(_max, _step) / _step;

    /// <summary>
    /// The offset's slider, in steps of the curve: one step with the arrow keys, five with Page Up
    /// and Page Down, and a drag lands on a step. An offset in force off the step (another
    /// program's) sits between two; the first change of it lands on a step on the side it moves to.
    /// </summary>
    public double OffsetSteps
    {
        get => _offset / (double)_step;
        set
        {
            if (!CanChoose || double.IsNaN(value) || OffsetMin > OffsetMax) return;
            var now = _offset / (double)_step;
            var steps = VfShapes.IsOnStep(_offset, _step) ? Math.Round(value, MidpointRounding.AwayFromZero)
                : value > now ? Math.Max(Math.Floor(value), Math.Ceiling(now))
                : Math.Min(Math.Ceiling(value), Math.Floor(now));
            var khz = (long)Math.Clamp(steps, OffsetMin, OffsetMax) * _step;
            if (khz == _offset) return;
            _offset = khz;
            RaiseSliders();
            OnShapeEdited();
        }
    }

    /// <summary>The offset with its sign: "+45 MHz".</summary>
    public string OffsetText => VfShapes.OffsetText(_offset);

    /// <summary>The voltage limit's slider ends: the changeable points, counted from 0; the last is no limit.</summary>
    public double LimitMax => Math.Max(0, Curve.Changeable.Count - 1);

    /// <summary>The voltage limit's slider: the changeable point the curve is flat from.</summary>
    public double LimitPosition
    {
        get => _limit;
        set
        {
            if (!CanChoose) return;
            var position = (int)Math.Clamp(Math.Round(value, MidpointRounding.AwayFromZero), 0, LimitMax);
            if (position == _limit) return;
            _limit = position;
            RaiseSliders();
            OnShapeEdited();
        }
    }

    /// <summary>True while the voltage limit is at its right end: no limit.</summary>
    public bool NoLimit => _limit >= LimitMax;

    /// <summary>The voltage limit: "None" at its right end, else the point's voltage: "900 mV".</summary>
    public string LimitText =>
        NoLimit ? VfText.NoLimit
        : Curve.Changeable[_limit].VoltageUv is { } uv ? VfShapes.MillivoltsText(uv)
        : Format.NotAvailable;

    /// <summary>The quiet line under the modes, as a limit's row has it: "Applied · before the GPU's own".</summary>
    public string Caption
    {
        get => _caption;
        private set
        {
            if (Set(ref _caption, value)) Raise(nameof(HasCaption));
        }
    }

    public bool HasCaption => _caption.Length > 0;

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

    /// <summary>The short note that a first change is a test, once for the page, while the curve or the memory clock offset is not yet confirmed.</summary>
    public string FirstChange
    {
        get => _firstChange;
        private set
        {
            if (Set(ref _firstChange, value)) Raise(nameof(HasFirstChange));
        }
    }

    public bool HasFirstChange => _firstChange.Length > 0;

    /// <summary>The page's state word, as the Limits page's; empty while there is none to say.</summary>
    public string Word
    {
        get => _word;
        private set
        {
            if (Set(ref _word, value)) Raise(nameof(HasWord));
        }
    }

    public StateKind Kind { get => _kind; private set => Set(ref _kind, value); }

    public bool HasWord => _word.Length > 0;

    /// <summary>True while the curve can be changed here at all, whether or not a call is running.</summary>
    internal bool CanChange => _canChange;

    /// <summary>
    /// What Apply would send: in the shape mode the shape of the sliders (the offset, and the
    /// voltage of the limit's point, no limit at the slider's right end), which the service makes
    /// into offsets from the curve it reads then; in the points mode the points as they stand.
    /// Null when the limit's point has no voltage.
    /// </summary>
    internal VfSetting? Pending => _isPoints ? VfSetting.OfPoints(Curve.Offsets) : ShapeAsked() is { } shape ? VfSetting.OfShape(shape) : null;

    /// <summary>
    /// True while the user changed the curve from what it rests on (what this app applied, else
    /// what is in force), and it may be sent. A shape is the same as what this app applied from a
    /// shape when the two shapes are; otherwise a pending curve is the same as what it rests on
    /// when its offsets are (those the shape makes from the curve last read).
    /// </summary>
    internal bool Moved => _touched && _canChange && Pending is { } pending && (_rest is null || !Same(pending, _rest));

    /// <summary>
    /// Shows the V/F curve's control <paramref name="control"/>, the memory clock offset's row
    /// <paramref name="memClock"/> and the state of the GPU's tuning. A change the user made and
    /// has not applied stays, inside the ranges as they are now.
    /// </summary>
    internal void Show(ControlInfo? control, TuningLoad? load, LimitRowViewModel? memClock, bool onTrial)
    {
        HasCurve = control is not null && control.State != CapabilityState.Unavailable;
        MemClock = memClock;
        IsShown = HasCurve || HasMemClock;
        _control = HasCurve ? control : null;
        _info = HasCurve ? control!.VfCurve : null;
        _step = VfText.StepOf(_control);
        var points = _info?.Points;
        _canChange = HasCurve && control!.State is CapabilityState.Available or CapabilityState.Unverified
                     && control.Min is not null && control.Max is not null
                     && VfShapes.Changeable(points).Count > 0;
        _min = Math.Min(control?.Min ?? 0, control?.Max ?? 0);
        _max = Math.Max(control?.Min ?? 0, control?.Max ?? 0);
        _rest = _info?.Applied ?? (_info?.Offsets is { } inForce ? VfSetting.OfPoints(inForce) : null);
        if (!_canChange) _touched = false;
        // A change of points the user made stays on the points as read now; a shape is drawn again from them.
        var kept = _touched && _isPoints ? Curve.Offsets : null;
        Curve.Load(points, _min, _max, _step, kept ?? _rest?.Offsets);
        if (!_touched) LoadRest();
        else
        {
            Clamp();
            SyncCurve();
        }

        _appliedShown = (load?.IsApplied == true ? LimitValues.VfCurve(load.State?.Applied) : null) ?? _info?.Applied;
        _beforeShown = load?.IsApplied == true ? LimitValues.VfCurve(load.State?.Before) : null;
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
        var applied = _info?.Applied is not null || _memClock is { IsListed: true, Applied: not null };
        (Word, Kind) = load is null || !IsShown
            ? (string.Empty, StateKind.Fine)
            : TuningViewModel.PageStateOf(load.Kind != TuningLoadKind.Loaded, load.IsUnknown, onTrial && applied, above: false, applied);
        RaiseAll();
    }

    /// <summary>Lets the mode be chosen and the curve changed while the card is idle and connected.</summary>
    internal void Allow(bool mayAct)
    {
        _mayAct = mayAct;
        Curve.MayAct = CanChoose;
        Raise(nameof(CanChoose));
    }

    /// <summary>Puts the page back on what the curve rests on: what this app applied, else what is in force.</summary>
    internal void Rest()
    {
        _touched = false;
        LoadRest();
        RaiseAll();
    }

    /// <summary>A mode chosen in the row. Going to the shape, the sliders take the shape of the points where it has one.</summary>
    internal void ChooseMode(bool points)
    {
        if (!CanChoose || points == _isPoints)
        {
            ShowChoice();
            return;
        }

        if (!points)
        {
            TakeShape(VfShapes.ShapeOf(Curve.Points, Curve.Offsets, _step));
            RaiseSliders();
        }

        _isPoints = points;
        Curve.IsPoints = points;
        _touched = true;
        SyncCurve();
        ShowChoice();
        _moved();
    }

    /// <summary>
    /// The caption under the modes, in the words of a limit's row: "Applied" when what is set is
    /// what this app applied, "Applied offset +45 MHz" when another is set, then "· before the
    /// GPU's own"; with nothing applied and a change set, what is in force: "Now the GPU's own".
    /// What was applied from a shape is said as that shape; points as the shape they make on the
    /// curve of <paramref name="control"/>.
    /// </summary>
    internal static string CaptionOf(
        VfSetting? applied, VfSetting? before, VfOffsets? held, VfSetting? pending, ControlInfo? control)
    {
        if (applied is not null)
        {
            var text = pending is not null ? "Applied " + VfText.Short(applied, control) : "Applied";
            return before is not null ? text + " · before " + VfText.Short(before, control) : text;
        }

        return pending is not null && held is not null ? "Now " + VfText.Short(held, control) : string.Empty;
    }

    /// <summary>The shape the sliders ask for: the offset, and the voltage of the limit's point; no limit at the slider's right end. Null when that point has no voltage.</summary>
    private VfShapeSetting? ShapeAsked() =>
        NoLimit ? new VfShapeSetting(_offset, null)
        : _limit < Curve.Changeable.Count && Curve.Changeable[_limit].VoltageUv is { } uv ? new VfShapeSetting(_offset, uv)
        : null;

    /// <summary>
    /// The offsets the sliders' shape makes on the curve last read, as the service would make them
    /// at the apply, for the curve drawn before it; null when they cannot be made from it.
    /// </summary>
    private VfOffsets? ShapeMade()
    {
        if (ShapeAsked() is not { } shape) return null;
        try
        {
            return VfShapes.MakeShape(Curve.Points, shape, _step).Offsets;
        }
        catch (VfShapeException)
        {
            return null;
        }
    }

    /// <summary>
    /// Whether a pending curve is what the curve rests on: a shape the same as the shape this app
    /// applied it from; otherwise the same offsets (a shape's as it makes them on the curve last read).
    /// </summary>
    private bool Same(VfSetting pending, VfSetting rest)
    {
        if (pending.Shape is { } shape && rest.Shape is { } restShape) return shape == restShape;
        var offsets = pending.Shape is not null ? ShapeMade() : pending.Offsets;
        return offsets is not null && rest.Offsets is { } restOffsets && offsets.Equals(restOffsets);
    }

    /// <summary>
    /// What the curve rests on, drawn as the service reports it, in the mode its name needs: the
    /// shape this app applied while the offsets in force are the ones it wrote, whatever the port
    /// finds on the curve now; otherwise the shape the offsets make (<see cref="VfShapes.ShapeOf"/>),
    /// and a curve of neither shape opens on its points.
    /// </summary>
    private void LoadRest()
    {
        Curve.Load(Curve.Points, _min, _max, _step, _rest?.Offsets);
        var shape = _info?.Applied is { Shape: { } applied, Offsets: { } written } && _info.Offsets is { } inForce && written.Equals(inForce)
            ? applied.Shape()
            : VfShapes.ShapeOf(Curve.Points, Curve.Offsets, _step);
        _offset = 0;
        _limit = (int)LimitMax;
        TakeShape(shape);
        _isPoints = shape.Kind == VfShapeKind.Other;
        Curve.IsPoints = _isPoints;
    }

    /// <summary>The sliders on <paramref name="shape"/>; another curve leaves them as they are.</summary>
    private void TakeShape(VfShape shape)
    {
        switch (shape.Kind)
        {
            case VfShapeKind.Own:
                _offset = 0;
                _limit = (int)LimitMax;
                break;
            case VfShapeKind.Offset:
                _offset = shape.OffsetKhz;
                _limit = (int)LimitMax;
                break;
            case VfShapeKind.Limit:
                _offset = shape.OffsetKhz;
                // The last changeable point at or under the limit, as the service takes it.
                var at = Curve.Changeable.ToList().FindLastIndex(p => p.VoltageUv <= shape.LimitUv);
                _limit = at >= 0 ? at : (int)LimitMax;
                break;
        }

        Clamp();
    }

    /// <summary>In the shape mode, once the user changed something, the curve drawn is the shape the port makes from the curve last read.</summary>
    private void SyncCurve()
    {
        if (!_isPoints && ShapeMade() is { } shape) Curve.Show(shape);
    }

    private void Clamp()
    {
        if (OffsetMin <= OffsetMax) _offset = Math.Clamp(_offset, (long)OffsetMin * _step, (long)OffsetMax * _step);
        _limit = Math.Clamp(_limit, 0, (int)LimitMax);
    }

    private void OnShapeEdited()
    {
        _touched = true;
        SyncCurve();
        RaiseCaption();
        _moved();
    }

    private void OnCurveEdited()
    {
        _touched = true;
        RaiseCaption();
        _moved();
    }

    /// <summary>The caption follows a change: "Applied" alone while nothing else is set.</summary>
    private void RaiseCaption() =>
        Caption = CaptionOf(_appliedShown, _beforeShown, _info?.Offsets, Moved ? Pending : null, _control);

    private void ShowChoice()
    {
        foreach (var option in Options) option.Show(option.IsPoints == _isPoints);
        Raise(nameof(IsPoints));
        Raise(nameof(IsShape));
        RaiseCaption();
    }

    private void RaiseSliders()
    {
        Raise(nameof(OffsetSteps));
        Raise(nameof(OffsetText));
        Raise(nameof(LimitPosition));
        Raise(nameof(NoLimit));
        Raise(nameof(LimitText));
    }

    private void RaiseAll()
    {
        ShowChoice();
        Curve.MayAct = CanChoose;
        // Ends before the positions: a slider keeps a position inside the ends it has.
        Raise(nameof(OffsetMin));
        Raise(nameof(OffsetMax));
        Raise(nameof(LimitMax));
        RaiseSliders();
        Raise(nameof(CanChoose));
        Raise(nameof(HasMemClock));
        Raise(nameof(MemClockIsMain));
        Raise(nameof(MemClockIsLine));
    }
}
