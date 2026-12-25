using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>How far back the History page looks.</summary>
public enum HistoryRange { FiveMinutes, ThirtyMinutes, FourHours }

/// <summary>What each range is: its label, its length, and which of the service's two series it is drawn from.</summary>
internal static class HistoryRanges
{
    public static readonly IReadOnlyList<HistoryRange> All =
        [HistoryRange.FiveMinutes, HistoryRange.ThirtyMinutes, HistoryRange.FourHours];

    public static string Label(HistoryRange range) => range switch
    {
        HistoryRange.FiveMinutes => "5 min",
        HistoryRange.ThirtyMinutes => "30 min",
        _ => "4 hours",
    };

    public static int Minutes(HistoryRange range) => range switch
    {
        HistoryRange.FiveMinutes => 5,
        HistoryRange.ThirtyMinutes => 30,
        _ => 240,
    };

    /// <summary>The range of that many minutes; thirty for any other number.</summary>
    public static HistoryRange Of(int minutes) =>
        All.Cast<HistoryRange?>().FirstOrDefault(r => Minutes(r!.Value) == minutes) ?? HistoryRange.ThirtyMinutes;

    public static long LengthMs(HistoryRange range) => Minutes(range) * 60_000L;

    public static TrendSpan Span(HistoryRange range) =>
        range == HistoryRange.FourHours ? TrendSpan.Long : TrendSpan.Recent;

    /// <summary>A label under the graphs at each of these, in local time.</summary>
    public static long TickMs(HistoryRange range) => range switch
    {
        HistoryRange.FiveMinutes => 60_000,
        HistoryRange.ThirtyMinutes => 5 * 60_000,
        _ => 60 * 60_000,
    };

    /// <summary>How far one press of an arrow key goes.</summary>
    public static long KeyMs(HistoryRange range) => LengthMs(range) / 120;

    public static string MomentFormat(HistoryRange range) => range == HistoryRange.FourHours ? "HH:mm" : "HH:mm:ss";

    /// <summary>As often as there can be a new point.</summary>
    public static TimeSpan AskEvery(TrendSpan span) => TimeSpan.FromSeconds(span == TrendSpan.Long ? 10 : 1);
}

/// <summary>One reading over a point: its average and its highest.</summary>
internal readonly record struct HistoryReading(long Avg, long Max);

/// <summary>One point of the service's record, in the wire's units.</summary>
internal sealed record HistoryPoint(
    long FromMs,
    HistoryReading? Temperature,
    HistoryReading? Power,
    HistoryReading? Clock,
    HistoryReading? Use,
    HistoryReading? FanRpm,
    HistoryReading? FanPercent,
    long? TemperatureLimit,
    long? PowerLimit,
    long Used,
    IReadOnlyDictionary<HeldBy, long> Held);

/// <summary>
/// The points of one GPU in one of the service's two series, as this window has them. Asking
/// again brings only what is new, which is added at the end; what is older than the series is
/// dropped as it is in the service.
/// </summary>
internal sealed class HistoryRecord(TrendSpan span)
{
    private static readonly IReadOnlyDictionary<HeldBy, long> Nothing = new Dictionary<HeldBy, long>();

    private readonly List<HistoryPoint> _points = [];

    /// <summary>The points, oldest first.</summary>
    public IReadOnlyList<HistoryPoint> Points => _points;

    /// <summary>The stamp of the newest sample; null while there was none.</summary>
    public long? UntilMs { get; private set; }

    /// <summary>The length of a point.</summary>
    public long StepMs { get; private set; } = span == TrendSpan.Long ? 10_000 : 1_000;

    /// <summary>What to ask for next: the points after this one; null for all.</summary>
    public long? SinceMs => _points.Count == 0 ? null : _points[^1].FromMs;

    /// <summary>
    /// Takes an answer in. One whose newest sample is older than the last point comes from a
    /// clock that was put back: the record begins anew, and the next answer brings all of it.
    /// </summary>
    public void Add(GetTrendResult answer)
    {
        if (answer.UntilMs is { } until && SinceMs is { } last && until < last)
        {
            _points.Clear();
            UntilMs = null;
            return;
        }

        UntilMs = answer.UntilMs ?? UntilMs;
        if (answer.StepMs > 0) StepMs = answer.StepMs;
        for (var i = 0; i < answer.FromMs.Count; i++)
        {
            var from = answer.FromMs[i];
            if (SinceMs is { } newest && from <= newest) continue;
            _points.Add(new HistoryPoint(
                from,
                At(answer.CoreTempMc, i), At(answer.PowerMw, i), At(answer.CoreClockKhz, i),
                At(answer.GpuUtilPercent, i), At(answer.FanRpm, i), At(answer.FanPercent, i),
                At(answer.TempLimitMc, i), At(answer.PowerLimitMw, i),
                i < answer.Used.Count ? answer.Used[i] : 0,
                HeldAt(answer.HeldBy, i)));
        }

        if (UntilMs is not { } now) return;
        var oldest = now - (span == TrendSpan.Long ? 4 * 3_600_000L : 30 * 60_000L) - StepMs;
        _points.RemoveAll(p => p.FromMs < oldest);
    }

    private static HistoryReading? At(TrendColumn column, int i) =>
        At(column.Avg, i) is { } avg ? new HistoryReading(avg, Math.Max(avg, At(column.Max, i) ?? avg)) : null;

    private static long? At(IReadOnlyList<long?> list, int i) => i < list.Count ? list[i] : null;

    private static IReadOnlyDictionary<HeldBy, long> HeldAt(IReadOnlyList<TrendHeld> held, int i)
    {
        Dictionary<HeldBy, long>? all = null;
        foreach (var one in held)
        {
            if (i >= one.Samples.Count || one.Samples[i] <= 0) continue;
            all ??= [];
            all[one.By] = all.GetValueOrDefault(one.By) + one.Samples[i];
        }

        return all ?? Nothing;
    }
}
