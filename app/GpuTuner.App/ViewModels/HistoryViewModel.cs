using System.Collections.ObjectModel;
using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One of the ranges to choose from.</summary>
public sealed class HistoryRangeOption : ObservableObject
{
    private readonly Action _choose;
    private bool _isChecked;

    internal HistoryRangeOption(HistoryRange range, Action choose)
    {
        Range = range;
        _choose = choose;
    }

    internal HistoryRange Range { get; }

    public string Label => HistoryRanges.Label(Range);

    /// <summary>True while this is the one shown. Checking it shows it, at once.</summary>
    public bool IsChecked
    {
        get => _isChecked;
        set
        {
            if (value && !_isChecked) _choose();
            Raise();
        }
    }

    internal void Show(bool isChecked) => Set(ref _isChecked, isChecked, nameof(IsChecked));
}

/// <summary>One reading: its name, its value now or at the moment pointed at, its highest, and its graph.</summary>
public sealed class HistoryRowViewModel(string label) : ObservableObject
{
    private string _value = string.Empty;
    private string _highest = string.Empty;
    private HistoryGraphData? _graph;
    private HistoryValue? _mark;
    private bool _isShown;

    public string Label { get; } = label;

    public string Value { get => _value; internal set => Set(ref _value, value); }

    public string Highest { get => _highest; internal set => Set(ref _highest, value); }

    public HistoryGraphData? Graph { get => _graph; internal set => Set(ref _graph, value); }

    /// <summary>The point of the graph at the moment pointed at; null without one.</summary>
    public HistoryValue? Mark { get => _mark; internal set => Set(ref _mark, value); }

    /// <summary>False while the GPU has never given this reading.</summary>
    public bool IsShown { get => _isShown; internal set => Set(ref _isShown, value); }
}

/// <summary>One thing that held the GPU back: its word, its share of the time in use, and where it applied.</summary>
public sealed class HistoryLaneViewModel : ObservableObject
{
    private string _share = string.Empty;
    private HistoryLaneData? _lane;

    internal HistoryLaneViewModel(HeldBy by) => By = by;

    internal HeldBy By { get; }

    public string Word => HistoryDrawing.Word(By);

    public string Share { get => _share; internal set => Set(ref _share, value); }

    public HistoryLaneData? Lane { get => _lane; internal set => Set(ref _lane, value); }
}

/// <summary>
/// The History page ("The history page" in docs/ARCHITECTURE.md): what the selected GPU did over
/// the last minutes or hours, from the service's own record, and what held it back. It asks only
/// while the page is shown, and changes nothing.
/// </summary>
public sealed partial class HistoryViewModel : ObservableObject
{
    public const string Page = "History";

    public const string RangeLabel = "Time shown";

    public const string HeldBackBy = "Held back by";

    public const string HeldByNothing = "Nothing";

    public const string NoReadings = "No readings yet.";

    /// <summary>What stands for a value where there is none: the GPU rests, or a gap is pointed at.</summary>
    internal const string None = "–";

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    private readonly Dictionary<(string Gpu, TrendSpan Span), HistoryRecord> _records = [];
    private readonly HashSet<string> _known = new(StringComparer.Ordinal);
    private HistoryRange _range = HistoryRange.ThirtyMinutes;
    private string? _gpu;
    private TelemetrySample? _sample;
    private HistoryAxis? _axis;
    private IReadOnlyList<HistoryPoint> _points = [];
    private long _intervalMs = 1000;
    private long? _cursorMs;
    private string _cursorText = string.Empty;
    private string _message = string.Empty;
    private string _spoken = Page;
    private bool _wasUsed;
    private bool _isEmpty = true;

    public HistoryViewModel()
    {
        Ranges = HistoryRanges.All.Select(r => new HistoryRangeOption(r, () => Choose(r))).ToList();
        ShowRange();
    }

    /// <summary>Called when the user chooses another range, for the window to remember it.</summary>
    internal Action<HistoryRange>? RangeChosen { get; set; }

    /// <summary>The zone of the times shown; anything but the machine's own is for tests.</summary>
    internal TimeZoneInfo Zone { get; set; } = TimeZoneInfo.Local;

    public IReadOnlyList<HistoryRangeOption> Ranges { get; }

    public HistoryRowViewModel Temperature { get; } = new("Temperature");

    public HistoryRowViewModel Power { get; } = new("Power");

    public HistoryRowViewModel Clock { get; } = new("Core clock");

    public HistoryRowViewModel Use { get; } = new("GPU use");

    public HistoryRowViewModel Fan { get; } = new("Fan speed");

    public IReadOnlyList<HistoryRowViewModel> Rows => _rows ??= [Temperature, Power, Clock, Use, Fan];

    private IReadOnlyList<HistoryRowViewModel>? _rows;

    /// <summary>What held the GPU back in the time shown.</summary>
    public ObservableCollection<HistoryLaneViewModel> Lanes { get; } = [];

    /// <summary>The time all graphs share; null before the first answer.</summary>
    public HistoryAxis? Axis { get => _axis; private set => Set(ref _axis, value); }

    /// <summary>True while the GPU was in use in the time shown and gives its reasons.</summary>
    public bool WasUsed { get => _wasUsed; private set => Set(ref _wasUsed, value); }

    /// <summary>True while it was in use and nothing held it back.</summary>
    public bool HasNoLane => _wasUsed && Lanes.Count == 0;

    /// <summary>Why there are no graphs, or why they stand still; empty while all is well.</summary>
    public string Message
    {
        get => _message;
        private set
        {
            if (Set(ref _message, value)) Raise(nameof(HasMessage));
        }
    }

    public bool HasMessage => _message.Length > 0;

    /// <summary>True while there is something to draw.</summary>
    public bool HasGraphs => !_isEmpty;

    /// <summary>The moment pointed at; null while none is, and the values are those of now.</summary>
    public long? CursorMs { get => _cursorMs; private set => Set(ref _cursorMs, value); }

    /// <summary>That moment's time of day.</summary>
    public string CursorText { get => _cursorText; private set => Set(ref _cursorText, value); }

    /// <summary>What a screen reader says of the graphs: the moment and every value.</summary>
    public string Spoken { get => _spoken; private set => Set(ref _spoken, value); }

    /// <summary>The range shown.</summary>
    internal HistoryRange Range => _range;

    /// <summary>The range remembered from the last time: shown, and not told on.</summary>
    internal void Remember(HistoryRange range)
    {
        if (range == _range) return;
        _range = range;
        ShowRange();
        Restart();
    }

    private void Choose(HistoryRange range)
    {
        if (range == _range) return;
        CursorMs = null;
        Remember(range);
        RangeChosen?.Invoke(range);
    }

    private void ShowRange()
    {
        foreach (var option in Ranges) option.Show(option.Range == _range);
    }

    /// <summary>The GPU whose record is shown, and its newest reading.</summary>
    public void SetGpu(string? gpu, TelemetrySample? sample)
    {
        if (string.Equals(gpu, _gpu, StringComparison.Ordinal)) return;
        _gpu = gpu;
        _sample = sample;
        _known.Clear();
        _problem = string.Empty;
        CursorMs = null;
        Restart();
    }

    /// <summary>A new reading of the GPU shown.</summary>
    internal void Observe(TelemetrySample? sample)
    {
        _sample = sample;
        if (_shown) ShowValues();
    }

    /// <summary>How far apart the service takes its samples.</summary>
    internal void SetInterval(long intervalMs) => _intervalMs = Math.Max(0, intervalMs);

    /// <summary>Points at a moment, or at none. The values are then those of that moment.</summary>
    public void PointAt(long? ms)
    {
        if (Axis is not { } axis) return;
        CursorMs = ms is { } at ? Math.Clamp(at, axis.StartMs, axis.EndMs) : null;
        ShowValues();
    }

    /// <summary>Moves the moment pointed at by so many steps of the keyboard, from the end of the graphs when there is none.</summary>
    public void Step(int steps)
    {
        if (Axis is not { } axis) return;
        PointAt((CursorMs ?? axis.EndMs) + steps * HistoryRanges.KeyMs(_range));
    }

    private HistoryRecord? Record => _gpu is { } gpu ? _records.GetValueOrDefault((gpu, HistoryRanges.Span(_range))) : null;

    /// <summary>Works out everything that is shown from the points at hand. Does nothing while the page is not shown.</summary>
    private void Render()
    {
        if (!_shown) return;
        var record = Record;
        if (_older || record?.UntilMs is not { } until)
        {
            _isEmpty = true;
            _points = [];
            Axis = null;
            WasUsed = false;
            Lanes.Clear();
            // Before the first answer there is nothing to say yet.
            Message = _older ? OlderService : _problem.Length > 0 ? _problem : record is null ? string.Empty : NoReadings;
            Raise(nameof(HasNoLane));
            Raise(nameof(HasGraphs));
            return;
        }

        var axis = HistoryDrawing.Axis(_range, until, Zone);
        var points = HistoryDrawing.Within(record, axis);
        var step = record.StepMs;
        var cover = HistoryDrawing.CoverMs(step, _intervalMs);
        _points = points;
        Axis = axis;
        // One that is pointed at stays where it is, as long as it is on the graphs.
        if (CursorMs is { } cursor && cursor < axis.StartMs) CursorMs = axis.StartMs;

        foreach (var row in Rows)
        {
            var (reading, limit, divisor, scale) = Measure(row);
            row.Graph = HistoryDrawing.Graph(axis, points, step, cover, reading, limit, divisor, scale);
            if (record.Points.Any(p => reading(p) is not null)) _known.Add(row.Label);
        }

        var lanes = HistoryDrawing.Lanes(axis, points, cover);
        WasUsed = lanes is not null;
        ShowLanes(lanes ?? []);
        _isEmpty = false;
        Message = _problem;
        Raise(nameof(HasGraphs));
        ShowValues();
    }

    private void ShowLanes(IReadOnlyList<(HeldBy By, double Share, HistoryLaneData Lane)> lanes)
    {
        if (!lanes.Select(l => l.By).SequenceEqual(Lanes.Select(l => l.By)))
        {
            Lanes.Clear();
            foreach (var (by, _, _) in lanes) Lanes.Add(new HistoryLaneViewModel(by));
        }

        for (var i = 0; i < lanes.Count; i++)
        {
            Lanes[i].Share = HistoryDrawing.Share(lanes[i].Share);
            Lanes[i].Lane = lanes[i].Lane;
        }

        Raise(nameof(HasNoLane));
    }

    /// <summary>What each row is drawn from. The fans in turns a minute where the GPU says them, else in percent.</summary>
    private (Func<HistoryPoint, HistoryReading?> Reading, Func<HistoryPoint, long?>? Limit, double Divisor, HistoryScale Scale)
        Measure(HistoryRowViewModel row)
    {
        if (ReferenceEquals(row, Temperature)) return (p => p.Temperature, p => p.TemperatureLimit, 1000, HistoryScale.Temperature);
        if (ReferenceEquals(row, Power)) return (p => p.Power, p => p.PowerLimit, 1000, HistoryScale.Power);
        if (ReferenceEquals(row, Clock)) return (p => p.Clock, null, 1000, HistoryScale.Clock);
        if (ReferenceEquals(row, Use)) return (p => p.Use, null, 1, HistoryScale.Percent);
        return FansInTurns ? (p => p.FanRpm, null, 1, HistoryScale.Rpm) : (p => p.FanPercent, null, 1, HistoryScale.Percent);
    }

    private bool FansInTurns =>
        Now(s => s.Fans?.Max(f => f?.SpeedRpm)) is not null || Record?.Points.Any(p => p.FanRpm is not null) == true;

    private long? Now(Func<TelemetrySample, long?> reading) =>
        _sample is { State: GpuState.Awake } sample ? reading(sample) : null;

    /// <summary>The value the GPU has now, in the wire's unit.</summary>
    private long? NowOf(HistoryRowViewModel row) =>
        ReferenceEquals(row, Temperature) ? Now(s => s.CoreTempMc)
        : ReferenceEquals(row, Power) ? Now(s => s.PowerMw)
        : ReferenceEquals(row, Clock) ? Now(s => s.CoreClockKhz)
        : ReferenceEquals(row, Use) ? Now(s => s.GpuUtilPercent)
        : FansInTurns ? Now(s => s.Fans?.Max(f => f?.SpeedRpm))
        : Now(s => s.Fans?.Max(f => f?.DutyPercent));

    private string Text(HistoryRowViewModel row, long value) =>
        ReferenceEquals(row, Temperature) ? OverviewViewModel.WholeDegrees(value)
        : ReferenceEquals(row, Power) ? OverviewViewModel.WholeWatts(value)
        : ReferenceEquals(row, Clock) ? OverviewViewModel.Megahertz(value)
        : ReferenceEquals(row, Fan) && FansInTurns ? value.ToString(Inv) + " RPM"
        : value.ToString(Inv) + " %";

    /// <summary>The numbers beside the graphs: those of the moment pointed at, or of now.</summary>
    private void ShowValues()
    {
        if (Axis is null || Record is not { } record) return;
        var at = CursorMs is { } ms
            ? HistoryDrawing.PointAt(_points, ms, record.StepMs, HistoryDrawing.CoverMs(record.StepMs, _intervalMs))
            : null;
        CursorText = CursorMs is { } moment
            ? HistoryDrawing.Moment(moment, HistoryRanges.MomentFormat(_range), Zone)
            : string.Empty;
        var spoken = new List<string>();
        foreach (var row in Rows)
        {
            var (reading, _, divisor, _) = Measure(row);
            var now = NowOf(row);
            if (now is not null) _known.Add(row.Label);
            row.IsShown = _known.Contains(row.Label);
            var there = at is null ? null : reading(at);
            var value = CursorMs is null ? now : there?.Avg;
            row.Value = value is { } raw ? Text(row, raw) : None;
            row.Mark = there is { } mark && at is not null
                ? new HistoryValue(at.FromMs + record.StepMs / 2.0, mark.Avg / divisor)
                : null;
            // The reading of now is part of the time shown, though it is in no point yet.
            var highest = HistoryDrawing.Highest(_points, reading);
            if (now is not null && !(highest >= now)) highest = now;
            row.Highest = highest is { } most ? "Highest " + Text(row, most) : string.Empty;
            if (row.IsShown) spoken.Add($"{row.Label} {row.Value}");
        }

        Spoken = (CursorMs is null ? Page : CursorText) + ": " + string.Join(", ", spoken);
    }
}
