using System.Windows.Input;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>The part of the plane the V/F curve is drawn in: from and to which voltage in mV, and which frequency in MHz.</summary>
public readonly record struct VfAxes(double MinMv, double MaxMv, double MinMhz, double MaxMhz)
{
    public bool Holds(double mv, double mhz) => mv >= MinMv && mv <= MaxMv && mhz >= MinMhz && mhz <= MaxMhz;
}

/// <summary>
/// The V/F curve of the Clocks page as it is drawn and pulled: the GPU's own curve, the curve as it
/// is set, the voltage limit, the point that is selected, and where the GPU is now. It draws what
/// the page's <see cref="VfPlan"/> comes to and hands every change to the page
/// (<see cref="ClocksViewModel"/>), which makes the new plan. Use it on the UI thread.
/// </summary>
public sealed class VfCurveModel : ObservableObject
{
    /// <summary>What Page Up and Page Down move the selected point by, in steps of the curve; the arrow keys move one.</summary>
    public const long LargeSteps = 5;

    /// <summary>The voltages are shown from where the GPU's own curve is at this part of its top.</summary>
    private const double ShownFrom = 0.4;

    private readonly ClocksViewModel _page;
    private IReadOnlyList<VfPointNow> _all = [];
    private VfPlan _plan = VfPlan.Own([], VfShapes.StepFloorKhz, 0, 0);
    private IReadOnlyList<long> _offsets = [];
    private int _selected = -1;
    private (double Mv, double Mhz)? _now;
    private bool _holdsAxes;

    internal VfCurveModel(ClocksViewModel page) => _page = page;

    /// <summary>Told after every change of what the editor draws.</summary>
    internal event Action? Changed;

    /// <summary>Every point of the curve as the service read it, the fixed first point included.</summary>
    public IReadOnlyList<VfPointNow> Points => _all;

    /// <summary>The points that can be changed, in order.</summary>
    public IReadOnlyList<VfPointNow> Changeable => _plan.Points;

    /// <summary>True while there is a curve to draw: two points or more with a voltage and a frequency.</summary>
    public bool HasCurve => Stock.Count >= 2;

    /// <summary>The GPU's own curve, in mV and MHz: every point with a voltage and a frequency, without offset.</summary>
    public IReadOnlyList<(double Mv, double Mhz)> Stock { get; private set; } = [];

    /// <summary>The curve as it is set, in mV and MHz: each changeable point with its offset, the others as they are.</summary>
    public IReadOnlyList<(double Mv, double Mhz)> Effective { get; private set; } = [];

    /// <summary>The offsets drawn: every changeable point, once each, in order.</summary>
    public VfOffsets Offsets => VfOffsets.Of(_plan.Points.Select((point, i) => new VfOffset(point.Index, _offsets[i])));

    /// <summary>True when the curve as it is set is another than the GPU's own: the two are drawn apart.</summary>
    public bool IsChanged => _offsets.Any(khz => khz != 0);

    /// <summary>The part of the plane that is drawn: the voltages the GPU works at, and room above its own top.</summary>
    public VfAxes Axes { get; private set; } = new(0, 100, 0, 500);

    /// <summary>The voltage limit in mV; null without one.</summary>
    public double? LimitMv => _plan.LimitUv / 1000.0;

    /// <summary>The frequency the curve is flat at above the limit, in MHz.</summary>
    public double LimitMhz => _plan.HasLimit ? MhzAt(_plan.Limit) : 0;

    /// <summary>True while the curve may be pulled: the page may change it and is idle.</summary>
    public bool CanMove => _page.CanMove;

    /// <summary>Where the GPU is now, in mV and MHz; null while it is not known or lies outside what is drawn.</summary>
    public (double Mv, double Mhz)? Now => _now is { } now && Axes.Holds(now.Mv, now.Mhz) ? now : null;

    public bool HasNow => Now is not null;

    /// <summary>The selected point, counted from 0 among the changeable ones; -1 while none is.</summary>
    public int Selected
    {
        get => _selected;
        set
        {
            var index = value >= 0 && value <= _plan.Last ? Math.Min(value, _plan.Limit) : -1;
            if (index == _selected) return;
            _selected = index;
            _page.EndPull();
            Tell();
        }
    }

    /// <summary>The selected point as a screen reader hears it: "900 mV, 2340 MHz, +90 MHz"; empty while none is.</summary>
    public string SelectedText => _selected < 0 ? string.Empty : Text(_selected) + ", " + Format.SignedMegahertz(_offsets[_selected]);

    /// <summary>A point's voltage and the frequency it runs at: "900 mV, 2340 MHz".</summary>
    public string Text(int i) =>
        (_plan.Points[i].VoltageUv is { } uv ? VfShapes.MillivoltsText(uv) : Format.NotAvailable) + ", "
        + (_plan.Points[i].FrequencyKhz is { } khz ? VfShapes.FrequencyText(khz + _offsets[i]) : Format.NotAvailable);

    /// <summary>The offset drawn at the changeable point <paramref name="i"/>, in kHz.</summary>
    public long OffsetAt(int i) => _offsets[i];

    /// <summary>The frequency drawn at the changeable point <paramref name="i"/>, in MHz.</summary>
    public double MhzAt(int i) => ((_plan.Points[i].FrequencyKhz ?? 0) + _offsets[i]) / 1000.0;

    public double MvAt(int i) => (_plan.Points[i].VoltageUv ?? 0) / 1000.0;

    /// <summary>
    /// Shows <paramref name="plan"/> over the points <paramref name="all"/>, drawn with
    /// <paramref name="offsets"/>: what the service reports while nothing was changed, else what the
    /// plan makes.
    /// </summary>
    internal void Show(IReadOnlyList<VfPointNow> all, VfPlan plan, VfOffsets offsets)
    {
        var same = _plan.Points.Count == plan.Points.Count;
        _all = all;
        _plan = plan;
        var byIndex = offsets.Points.ToDictionary(point => point.Index, point => point.OffsetKhz);
        _offsets = plan.Points.Select((point, i) => byIndex.TryGetValue(point.Index, out var khz) ? khz : plan.OffsetAt(i)).ToList();
        if (!same) _selected = -1;
        if (_selected > plan.Limit) _selected = plan.Limit;
        Stock = _all.Where(IsRead).Select(point => (point.VoltageUv!.Value / 1000.0, point.FrequencyKhz!.Value / 1000.0)).ToList();
        var at = 0;
        var effective = new List<(double, double)>();
        foreach (var point in _all)
        {
            var khz = point.Editable ? _offsets[at++] : 0;
            if (IsRead(point)) effective.Add((point.VoltageUv!.Value / 1000.0, (point.FrequencyKhz!.Value + khz) / 1000.0));
        }

        Effective = effective;
        if (!_holdsAxes) Axes = AxesOf(Stock, Effective, LimitMv);
        Raise(nameof(HasCurve));
        Raise(nameof(IsChanged));
        Tell();
    }

    private static bool IsRead(VfPointNow point) => point.VoltageUv is not null && point.FrequencyKhz is not null;

    /// <summary>
    /// True while something is held with the pointer: the plane stays as it is, since one that
    /// grew under the pointer would carry what it holds along.
    /// </summary>
    internal bool HoldsAxes
    {
        get => _holdsAxes;
        set
        {
            if (_holdsAxes == value) return;
            _holdsAxes = value;
            if (value) return;
            Axes = AxesOf(Stock, Effective, LimitMv);
            Tell();
        }
    }

    /// <summary>
    /// The part of the plane for a curve. The voltages go from the hundred below where the GPU's own
    /// curve is at four tenths of its top, to the hundred above where it reaches that top: below, the
    /// GPU rests, and above, more voltage gives nothing. A limit or a change outside that is shown
    /// too. The frequencies leave room above the top, and grow only when the curve needs it, so that
    /// it does not jump about under a slider. Pure.
    /// </summary>
    internal static VfAxes AxesOf(IReadOnlyList<(double Mv, double Mhz)> stock, IReadOnlyList<(double Mv, double Mhz)> set, double? limitMv)
    {
        if (stock.Count < 2) return new VfAxes(0, 100, 0, 500);
        var top = stock.Max(point => point.Mhz);
        var from = stock.First(point => point.Mhz >= top * ShownFrom).Mv;
        var to = stock.First(point => point.Mhz >= top).Mv;
        if (limitMv is { } limit) (from, to) = (Math.Min(from, limit), Math.Max(to, limit));
        var minMv = Math.Floor(from / 100) * 100;
        var maxMv = Math.Max(Math.Ceiling(to / 100) * 100, minMv + 100);
        bool Shown((double Mv, double Mhz) point) => point.Mv >= minMv && point.Mv <= maxMv;
        var shown = stock.Where(Shown).Concat(set.Where(Shown)).Select(point => point.Mhz).DefaultIfEmpty(0).ToList();
        var minMhz = Math.Max(0, Math.Floor(shown.Min() / 500) * 500);
        var maxMhz = Math.Ceiling((top + 200) / 100) * 100;
        while (shown.Max() > maxMhz - 50) maxMhz += 250;
        return new VfAxes(minMv, maxMv, minMhz, Math.Max(maxMhz, minMhz + 500));
    }

    /// <summary>A GPU's newest reading: where it is on the plane.</summary>
    internal void Observe(TelemetrySample? sample)
    {
        var now = sample is { CoreVoltageUv: { } uv, CoreClockKhz: { } khz } ? (uv / 1000.0, khz / 1000.0) : ((double, double)?)null;
        if (now == _now) return;
        var had = HasNow;
        _now = now;
        if (had != HasNow) Raise(nameof(HasNow));
        Changed?.Invoke();
    }

    /// <summary>The changeable point nearest to <paramref name="mv"/>, at most the limit's own; -1 when there is none.</summary>
    public int Nearest(double mv)
    {
        var best = -1;
        for (var i = 0; i <= Math.Min(_plan.Limit, _plan.Last); i++)
        {
            if (_plan.Points[i].VoltageUv is null) continue;
            if (best < 0 || Math.Abs(MvAt(i) - mv) < Math.Abs(MvAt(best) - mv)) best = i;
        }

        return best;
    }

    /// <summary>The frequency the curve as it is set has at <paramref name="mv"/>, for the pointer to find it.</summary>
    public double MhzNear(double mv)
    {
        for (var i = 1; i < Effective.Count; i++)
        {
            var (before, after) = (Effective[i - 1], Effective[i]);
            if (mv > after.Mv) continue;
            var part = after.Mv > before.Mv ? Math.Clamp((mv - before.Mv) / (after.Mv - before.Mv), 0, 1) : 1;
            return before.Mhz + (after.Mhz - before.Mhz) * part;
        }

        return Effective.Count > 0 ? Effective[^1].Mhz : 0;
    }

    /// <summary>Pulls the selected point so that it runs at <paramref name="mhz"/>, as far as the plane goes.</summary>
    public void PullTo(double mhz)
    {
        if (_selected < 0 || _plan.Points[_selected].FrequencyKhz is not { } own) return;
        _page.Pull(_selected, (long)Math.Round(Math.Clamp(mhz, Axes.MinMhz, Axes.MaxMhz) * 1000) - own);
    }

    /// <summary>The voltage limit at the point nearest to <paramref name="mv"/>; at the right end of what is drawn there is none.</summary>
    public void MoveLimitTo(double mv)
    {
        mv = Math.Max(mv, Axes.MinMv);
        var best = -1;
        for (var i = 0; i <= _plan.Last; i++)
        {
            if (_plan.Points[i].VoltageUv is null) continue;
            if (best < 0 || Math.Abs(MvAt(i) - mv) < Math.Abs(MvAt(best) - mv)) best = i;
        }

        if (best >= 0) _page.LimitAt(mv >= Axes.MaxMv ? _plan.Last : best);
    }

    /// <summary>Moves the selected point by <paramref name="steps"/> steps of the curve; one off the step comes to the step on that side first.</summary>
    private void Step(long steps)
    {
        if (_selected < 0) return;
        var now = _offsets[_selected];
        var from = VfShapes.IsOnStep(now, _plan.Step) || steps > 0
            ? VfShapes.OffsetInSteps(now, _plan.Step)
            : VfShapes.OffsetInSteps(now, _plan.Step) + _plan.Step;
        _page.Pull(_selected, from + steps * _plan.Step);
    }

    /// <summary>
    /// What a key does on the curve: Left and Right choose the point, Up and Down move it by one step
    /// of the curve, Page Up and Page Down by five, Escape lets go of it. True when the key was one
    /// of them.
    /// </summary>
    public bool Press(Key key)
    {
        if (_selected < 0 || !CanMove) return false;
        switch (key)
        {
            case Key.Left: Selected = Math.Max(0, _selected - 1); return true;
            case Key.Right: Selected = _selected + 1 > _plan.Limit ? _selected : _selected + 1; return true;
            case Key.Up: Step(1); return true;
            case Key.Down: Step(-1); return true;
            case Key.PageUp: Step(LargeSteps); return true;
            case Key.PageDown: Step(-LargeSteps); return true;
            case Key.Escape: Selected = -1; return true;
            default: return false;
        }
    }

    /// <summary>The point the keyboard begins at: the limit's own, or the one in the middle of what is drawn.</summary>
    public void SelectForKeys()
    {
        if (_selected < 0) Selected = _plan.HasLimit ? _plan.Limit : Nearest((Axes.MinMv + Axes.MaxMv) / 2);
    }

    /// <summary>Tells the editor and whoever is bound to the selection or to whether the curve may be pulled.</summary>
    internal void Tell()
    {
        Raise(nameof(Selected));
        Raise(nameof(SelectedText));
        Raise(nameof(CanMove));
        Raise(nameof(HasNow));
        Changed?.Invoke();
    }
}
