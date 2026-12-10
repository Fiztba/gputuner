using System.Windows.Input;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The V/F curve of the Clocks page as it is drawn and, in the points mode, edited: the GPU's
/// points as the service reads them, and the offset each changeable point would have with what
/// is set. In the points mode one point is selected; a change moves its offset in the curve's
/// steps (the control's <c>step</c>), keeps it inside the range the GPU reports and never makes the
/// curve fall (among the changeable points no point runs below the one before it; flat is allowed,
/// and the fixed first point is not part of the rule, as the service judges it). A change that
/// would break a rule stops where the rule allows. An offset in force off the step (another
/// program's) is shown as it is; the first change of it lands on a step. It changes nothing on the
/// machine; the page sends the offsets with Apply. Use it on the UI thread.
/// </summary>
public sealed class VfCurveModel : ObservableObject
{
    /// <summary>What Page Up and Page Down move the selected point's offset by, in steps of the curve; the arrow keys move one.</summary>
    public const long LargeSteps = 5;

    private long _step = VfShapes.StepFloorKhz;
    private IReadOnlyList<VfPointNow> _points = [];
    private IReadOnlyList<VfPointNow> _changeable = [];
    private long[] _offsets = [];
    private long _min;
    private long _max;
    private int _selected = -1;
    private bool _isPoints;
    private bool _mayAct;

    /// <summary>Told after every change the user made to a point.</summary>
    internal event Action? Edited;

    /// <summary>Told after every change of what the editor draws: the points, the offsets, the selection or the mode.</summary>
    internal event Action? Changed;

    /// <summary>Every point of the curve as the service read it, the fixed first point included.</summary>
    public IReadOnlyList<VfPointNow> Points => _points;

    /// <summary>The points that can be changed, in order.</summary>
    public IReadOnlyList<VfPointNow> Changeable => _changeable;

    /// <summary>The step the curve's offsets move in, in kHz: the control's <c>step</c>.</summary>
    public long StepKhz => _step;

    /// <summary>True while there is a curve to draw: two points or more with a voltage and a frequency.</summary>
    public bool HasCurve => Stock.Count >= 2;

    /// <summary>The GPU's own curve, in mV and MHz: every point with a voltage and a frequency, without offset.</summary>
    public IReadOnlyList<(double Mv, double Mhz)> Stock =>
        _points.Where(p => p.VoltageUv is not null && p.FrequencyKhz is not null)
            .Select(p => (p.VoltageUv!.Value / 1000.0, p.FrequencyKhz!.Value / 1000.0)).ToList();

    /// <summary>The curve as it would be with what is set, in mV and MHz: each changeable point with its offset, the others as they are.</summary>
    public IReadOnlyList<(double Mv, double Mhz)> Effective
    {
        get
        {
            var at = 0;
            var curve = new List<(double, double)>();
            foreach (var point in _points)
            {
                var offset = point.Editable && at < _offsets.Length ? _offsets[at++] : 0;
                if (point.VoltageUv is { } uv && point.FrequencyKhz is { } khz) curve.Add((uv / 1000.0, (khz + offset) / 1000.0));
            }

            return curve;
        }
    }

    /// <summary>The offsets as they would be sent: every changeable point, once each, in order.</summary>
    public VfOffsets Offsets => VfOffsets.Of(_changeable.Select((p, i) => new VfOffset(p.Index, _offsets[i])));

    /// <summary>True in the points mode: a point is selected and can be moved.</summary>
    public bool IsPoints
    {
        get => _isPoints;
        internal set
        {
            if (_isPoints == value) return;
            _isPoints = value;
            if (value && _selected < 0) _selected = FirstChangedOrMiddle();
            Raise();
            RaiseSelection();
        }
    }

    /// <summary>True while a point may be moved: the page may change the curve and is idle.</summary>
    public bool MayAct
    {
        get => _mayAct;
        internal set
        {
            if (_mayAct == value) return;
            _mayAct = value;
            Raise();
            Changed?.Invoke();
        }
    }

    /// <summary>The selected changeable point, counted from 0; -1 while none is.</summary>
    public int Selected
    {
        get => _selected;
        set
        {
            var index = value >= 0 && value < _changeable.Count ? value : -1;
            if (index == _selected) return;
            _selected = index;
            RaiseSelection();
        }
    }

    /// <summary>The selected point's voltage, frequency without offset and offset: "900 mV, 2250 MHz, +15 MHz"; empty while none is.</summary>
    public string SelectedText => _selected >= 0 && _isPoints ? Text(_selected) : string.Empty;

    /// <summary>A changeable point's values as text; also its name for a screen reader.</summary>
    public string Text(int index) => VfText.Point(_changeable[index].VoltageUv, _changeable[index].FrequencyKhz, _offsets[index]);

    /// <summary>The offset of the changeable point <paramref name="index"/>, in kHz.</summary>
    public long OffsetAt(int index) => _offsets[index];

    /// <summary>
    /// Puts <paramref name="points"/> in place with the range of an offset and the step
    /// <paramref name="stepKhz"/> it moves in, and the offsets <paramref name="offsets"/> (those of
    /// the points as read where they are null). Not a change of the user's: nothing is told.
    /// </summary>
    internal void Load(IReadOnlyList<VfPointNow>? points, long minKhz, long maxKhz, long stepKhz, VfOffsets? offsets)
    {
        var same = _points.Count == (points?.Count ?? 0)
                   && _points.Zip(points ?? []).All(pair => pair.First.Index == pair.Second.Index);
        _points = points ?? [];
        _changeable = VfShapes.Changeable(_points);
        _min = Math.Min(minKhz, maxKhz);
        _max = Math.Max(minKhz, maxKhz);
        _step = stepKhz > 0 ? stepKhz : VfShapes.StepFloorKhz;
        _offsets = _changeable.Select(p => p.OffsetKhz ?? 0).ToArray();
        Show(offsets);
        if (!same) _selected = -1;
        if (_isPoints && _selected < 0) _selected = FirstChangedOrMiddle();
        RaiseAll();
    }

    /// <summary>Shows <paramref name="offsets"/>, where they are for these points; others are left as they are. Not a change of the user's.</summary>
    internal void Show(VfOffsets? offsets)
    {
        if (offsets?.Points is not { } named) return;
        var at = _changeable.Select((p, i) => (p.Index, i)).ToDictionary(e => e.Index, e => e.i);
        foreach (var point in named)
        {
            if (at.TryGetValue(point.Index, out var i)) _offsets[i] = point.OffsetKhz;
        }

        RaiseAll();
    }

    /// <summary>
    /// Moves the offset of the changeable point <paramref name="index"/> towards
    /// <paramref name="offsetKhz"/>, rounded to the nearest step, as far as the rules allow: inside
    /// the range, and no lower than the point before it runs nor higher than the point after it,
    /// on a step. True when it moved.
    /// </summary>
    public bool MoveTo(int index, long offsetKhz)
    {
        if (!_mayAct || !_isPoints || index < 0 || index >= _changeable.Count) return false;
        return MoveWithin(index, (long)Math.Round(offsetKhz / (double)_step, MidpointRounding.AwayFromZero) * _step);
    }

    /// <summary>Moves the selected point's offset by <paramref name="steps"/> steps of the curve, as far as the rules allow. True when it moved.</summary>
    /// <remarks>
    /// An offset off the step (another program's) first comes to the step on the side it moves to:
    /// +10 MHz on a step of 15 MHz goes up to +15 MHz and down to 0, then on by whole steps.
    /// </remarks>
    public bool Move(long steps)
    {
        if (_selected < 0 || !_mayAct || !_isPoints) return false;
        var now = _offsets[_selected];
        var from = VfShapes.IsOnStep(now, _step) ? now
            : steps > 0 ? VfShapes.OffsetInSteps(now, _step)
            : VfShapes.OffsetInSteps(now, _step) + _step;
        return MoveWithin(_selected, from + steps * _step);
    }

    /// <summary>Moves the offset of the changeable point <paramref name="index"/> to <paramref name="wanted"/>, a step, kept where the rules allow.</summary>
    private bool MoveWithin(int index, long wanted)
    {
        if (!_mayAct || !_isPoints || index < 0 || index >= _changeable.Count) return false;
        var old = _offsets[index];
        var stock = _changeable[index].FrequencyKhz;
        var low = _min;
        var high = _max;
        if (stock is { } s)
        {
            if (index > 0 && _changeable[index - 1].FrequencyKhz is { } before) low = Math.Max(low, before + _offsets[index - 1] - s);
            if (index < _changeable.Count - 1 && _changeable[index + 1].FrequencyKhz is { } after) high = Math.Min(high, after + _offsets[index + 1] - s);
        }

        // Steps inside the bounds: the low end rounded up, the high end down.
        low = CeilStep(low);
        high = FloorStep(high);
        // Where the rules leave no room (a curve from the service that falls already), the point stays.
        var now = low <= high ? Math.Clamp(wanted, low, high) : old;
        _selected = index;
        if (now == old)
        {
            RaiseSelection();
            return false;
        }

        _offsets[index] = now;
        RaiseAll();
        Edited?.Invoke();
        return true;
    }

    /// <summary>
    /// What a key does in the points mode: Left and Right move the selection, Up and Down the
    /// selected point's offset by one step of the curve, Page Up and Page Down by five. True when
    /// the key was one of them, whether or not anything could move.
    /// </summary>
    public bool Press(Key key)
    {
        if (!_isPoints || _selected < 0) return false;
        switch (key)
        {
            case Key.Left: Selected = Math.Max(0, _selected - 1); return true;
            case Key.Right: Selected = Math.Min(_changeable.Count - 1, _selected + 1); return true;
            case Key.Up: Move(1); return true;
            case Key.Down: Move(-1); return true;
            case Key.PageUp: Move(LargeSteps); return true;
            case Key.PageDown: Move(-LargeSteps); return true;
            default: return false;
        }
    }

    /// <summary>The changeable point nearest to <paramref name="mv"/> millivolts; -1 when there is none.</summary>
    public int Nearest(double mv)
    {
        var best = -1;
        var distance = double.MaxValue;
        for (var i = 0; i < _changeable.Count; i++)
        {
            if (_changeable[i].VoltageUv is not { } uv) continue;
            var d = Math.Abs(uv / 1000.0 - mv);
            if (d < distance)
            {
                distance = d;
                best = i;
            }
        }

        return best;
    }

    /// <summary>The first point with an offset other than the one before it, or the middle point: where the selection starts.</summary>
    private int FirstChangedOrMiddle()
    {
        if (_changeable.Count == 0) return -1;
        for (var i = 1; i < _offsets.Length; i++)
        {
            if (_offsets[i] != _offsets[i - 1]) return i;
        }

        return _changeable.Count / 2;
    }

    private long CeilStep(long khz) => -VfShapes.OffsetInSteps(-khz, _step);

    private long FloorStep(long khz) => VfShapes.OffsetInSteps(khz, _step);

    private void RaiseSelection()
    {
        Raise(nameof(Selected));
        Raise(nameof(SelectedText));
        Changed?.Invoke();
    }

    private void RaiseAll()
    {
        Raise(nameof(Points));
        Raise(nameof(HasCurve));
        Raise(nameof(Offsets));
        RaiseSelection();
    }
}
