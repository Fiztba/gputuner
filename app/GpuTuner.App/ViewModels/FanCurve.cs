using System.Globalization;
using System.Windows.Input;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The curve of the Fans page while it is edited: 2 to 8 points in whole degrees and whole
/// percent, temperatures rising from point to point and the speed never falling, every point
/// within the editor's axis (<see cref="AxisMinC"/> to <see cref="AxisMaxC"/>) and the card's
/// range of speeds. A move that would break a rule stops where the rule allows: a point does not
/// pass its neighbours. It changes nothing on the machine; the page sends it with Apply.
/// Use it on the UI thread.
/// </summary>
public sealed class FanCurve : ObservableObject
{
    public const int FewestPoints = 2;
    public const int MostPoints = 8;

    /// <summary>The temperature along the bottom of the editor, in whole degrees C.</summary>
    public const long AxisMinC = 20;

    public const long AxisMaxC = 100;

    /// <summary>What Page Up and Page Down move a point's speed by, in percent.</summary>
    public const long LargeStep = 5;

    /// <summary>The temperatures of the four points a curve starts with, before the speeds are spread over the card's range.</summary>
    private static readonly long[] StartC = [40, 55, 70, 85];

    private readonly List<(long C, long P)> _points = [];
    private long _minP;
    private long _maxP = 100;
    private int _selected = -1;
    private bool _mayAct;
    private long? _gpuC;

    /// <summary>Told after every change the user made: a point moved, added or taken away.</summary>
    internal event Action? Edited;

    /// <summary>Told after every change of what the editor draws: the points, the selection, the range or the mark.</summary>
    internal event Action? Changed;

    /// <summary>The points as they would be sent, temperatures in thousandths of a degree.</summary>
    public IReadOnlyList<FanPoint> Points => _points.Select(p => new FanPoint(p.C * 1000, p.P)).ToList();

    /// <summary>The points in whole degrees and percent, for the editor to draw.</summary>
    public IReadOnlyList<(long C, long P)> Values => _points.ToList();

    public int Count => _points.Count;

    /// <summary>The lowest speed of the card, the foot of the editor.</summary>
    public long MinPercent => _minP;

    /// <summary>The highest speed of the card, the top of the editor.</summary>
    public long MaxPercent => _maxP;

    /// <summary>The GPU's temperature now in whole degrees, for the mark on the editor; null when not known.</summary>
    public long? GpuC
    {
        get => _gpuC;
        internal set
        {
            if (_gpuC == value) return;
            _gpuC = value;
            Raise();
            Changed?.Invoke();
        }
    }

    /// <summary>The selected point, counted from 0; -1 while none is.</summary>
    public int Selected
    {
        get => _selected;
        set
        {
            var index = value >= 0 && value < _points.Count ? value : -1;
            if (index == _selected) return;
            _selected = index;
            RaiseSelection();
        }
    }

    /// <summary>The selected point's values: "62 °C, 55 %"; empty while none is selected.</summary>
    public string SelectedText => _selected >= 0 ? Text(_points[_selected]) : string.Empty;

    public bool HasSelection => _selected >= 0;

    /// <summary>True while the points may be moved: the page may change the fans and is idle.</summary>
    public bool MayAct
    {
        get => _mayAct;
        internal set
        {
            if (_mayAct == value) return;
            _mayAct = value;
            Raise();
            Raise(nameof(CanAdd));
            Raise(nameof(CanRemove));
            Changed?.Invoke();
        }
    }

    /// <summary>True while a point may be added: fewer than eight, with room for one between two of them.</summary>
    public bool CanAdd => _mayAct && _points.Count < MostPoints && Gap() >= 0;

    /// <summary>True while the selected point may be taken away: more than two.</summary>
    public bool CanRemove => _mayAct && _points.Count > FewestPoints && _selected >= 0;

    /// <summary>A point's values as text: "62 °C, 55 %". Also its name for a screen reader.</summary>
    public static string Text((long C, long P) point) =>
        point.C.ToString(CultureInfo.InvariantCulture) + " °C, " + point.P.ToString(CultureInfo.InvariantCulture) + " %";

    /// <summary>
    /// Puts <paramref name="points"/> in place (temperatures in thousandths of a degree, rounded to
    /// whole degrees), or the four starting points spread over the card's range when there are
    /// none, with that range. Not a change of the user's: nothing is told.
    /// </summary>
    internal void Load(IReadOnlyList<FanPoint>? points, long minPercent, long maxPercent)
    {
        SetRange(minPercent, maxPercent);
        _points.Clear();
        if (points is { Count: > 0 })
        {
            foreach (var point in points.Take(MostPoints)) _points.Add((Round(point.TempMc), point.Percent));
        }
        else
        {
            for (var i = 0; i < StartC.Length; i++)
            {
                var percent = _minP + (long)Math.Round((_maxP - _minP) * i / (double)(StartC.Length - 1), MidpointRounding.AwayFromZero);
                _points.Add((StartC[i], percent));
            }
        }

        _selected = -1;
        RaisePoints();
    }

    /// <summary>The card's range of speeds; the points are kept inside it.</summary>
    internal void SetRange(long minPercent, long maxPercent)
    {
        _minP = Math.Min(minPercent, maxPercent);
        _maxP = Math.Max(minPercent, maxPercent);
    }

    /// <summary>Moves the point <paramref name="index"/> by whole degrees and percent, as far as the rules allow. True when it moved.</summary>
    public bool Move(int index, long degrees, long percent)
    {
        if (index < 0 || index >= _points.Count) return false;
        var (c, p) = _points[index];
        return MoveTo(index, c + degrees, p + percent);
    }

    /// <summary>
    /// Moves the point <paramref name="index"/> towards <paramref name="c"/> degrees and
    /// <paramref name="p"/> percent, as far as the rules allow: between its neighbours'
    /// temperatures (a degree apart), between their speeds, inside the axis and the card's range.
    /// True when it moved.
    /// </summary>
    public bool MoveTo(int index, long c, long p)
    {
        if (!_mayAct || index < 0 || index >= _points.Count) return false;
        var (oldC, oldP) = _points[index];
        var lowC = Math.Max(AxisMinC, index > 0 ? _points[index - 1].C + 1 : long.MinValue);
        var highC = Math.Min(AxisMaxC, index < _points.Count - 1 ? _points[index + 1].C - 1 : long.MaxValue);
        var lowP = Math.Max(_minP, index > 0 ? _points[index - 1].P : long.MinValue);
        var highP = Math.Min(_maxP, index < _points.Count - 1 ? _points[index + 1].P : long.MaxValue);
        // Where the rules leave no room (points that came from the service at their edge), the point stays.
        var newC = lowC <= highC ? Math.Clamp(c, lowC, highC) : oldC;
        var newP = lowP <= highP ? Math.Clamp(p, lowP, highP) : oldP;
        if (newC == oldC && newP == oldP) return false;
        _points[index] = (newC, newP);
        _selected = index;
        RaisePoints();
        Edited?.Invoke();
        return true;
    }

    /// <summary>
    /// What a key does to the selected point: the arrows move it by a degree (left, right) or a
    /// percent (up, down), Page Up and Page Down by five percent. True when the key was one of
    /// them, whether or not the point could move.
    /// </summary>
    public bool Press(Key key)
    {
        if (_selected < 0) return false;
        switch (key)
        {
            case Key.Left: Move(_selected, -1, 0); return true;
            case Key.Right: Move(_selected, 1, 0); return true;
            case Key.Up: Move(_selected, 0, 1); return true;
            case Key.Down: Move(_selected, 0, -1); return true;
            case Key.PageUp: Move(_selected, 0, LargeStep); return true;
            case Key.PageDown: Move(_selected, 0, -LargeStep); return true;
            default: return false;
        }
    }

    /// <summary>
    /// Adds a point halfway between two neighbours, in the gap after the selected point when it
    /// has room, else in the widest gap, and selects it. Nothing at eight points.
    /// </summary>
    public void Add()
    {
        if (!CanAdd) return;
        var after = _selected >= 0 && _selected < _points.Count - 1 && _points[_selected + 1].C - _points[_selected].C >= 2
            ? _selected
            : Gap();
        var (c0, p0) = _points[after];
        var (c1, p1) = _points[after + 1];
        _points.Insert(after + 1, ((c0 + c1) / 2, (p0 + p1) / 2));
        _selected = after + 1;
        RaisePoints();
        Edited?.Invoke();
    }

    /// <summary>Takes the selected point away and selects the one that took its place. Nothing at two points.</summary>
    public void Remove()
    {
        if (!CanRemove) return;
        _points.RemoveAt(_selected);
        _selected = Math.Min(_selected, _points.Count - 1);
        RaisePoints();
        Edited?.Invoke();
    }

    /// <summary>The first point of the widest gap of two degrees or more to the next; -1 when there is none.</summary>
    private int Gap()
    {
        var best = -1;
        long widest = 1;
        for (var i = 0; i < _points.Count - 1; i++)
        {
            var gap = _points[i + 1].C - _points[i].C;
            if (gap > widest)
            {
                widest = gap;
                best = i;
            }
        }

        return best;
    }

    private static long Round(long millidegrees) => (long)Math.Round(millidegrees / 1000.0, MidpointRounding.AwayFromZero);

    private void RaiseSelection()
    {
        Raise(nameof(Selected));
        Raise(nameof(SelectedText));
        Raise(nameof(HasSelection));
        Raise(nameof(CanRemove));
        Changed?.Invoke();
    }

    private void RaisePoints()
    {
        Raise(nameof(Points));
        Raise(nameof(Values));
        Raise(nameof(Count));
        Raise(nameof(CanAdd));
        RaiseSelection();
    }
}
