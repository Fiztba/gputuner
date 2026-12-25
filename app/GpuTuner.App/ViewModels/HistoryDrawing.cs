using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>The stretch of time all graphs share, and the labels under them.</summary>
public sealed record HistoryAxis(long StartMs, long EndMs, IReadOnlyList<HistoryTick> Ticks)
{
    /// <summary>Where a moment lies, 0 at the left and 1 at the right.</summary>
    public double At(double ms) => EndMs > StartMs ? (ms - StartMs) / (EndMs - StartMs) : 0;

    /// <summary>The moment at that place.</summary>
    public long MsAt(double place) => StartMs + (long)Math.Round(Math.Clamp(place, 0, 1) * (EndMs - StartMs));
}

public sealed record HistoryTick(long Ms, string Text);

/// <summary>A value at a moment, in the unit of its graph.</summary>
public readonly record struct HistoryValue(double Ms, double Value);

/// <summary>
/// One graph, ready to draw: its lines (a new one after each gap), the limit's course as
/// steps, the two ends of its scale and their labels.
/// </summary>
public sealed record HistoryGraphData(
    HistoryAxis Axis,
    double Bottom,
    double Top,
    string BottomText,
    string TopText,
    IReadOnlyList<IReadOnlyList<HistoryValue>> Lines,
    IReadOnlyList<HistoryValue> Limit,
    string LimitText);

/// <summary>A stretch in which something held the GPU back; <c>Level</c> 1 to 4 is how much of it.</summary>
public readonly record struct HistoryStretch(long FromMs, long ToMs, int Level);

/// <summary>One "Held back by" bar.</summary>
public sealed record HistoryLaneData(HistoryAxis Axis, IReadOnlyList<HistoryStretch> Stretches);

/// <summary>How a graph's scale is chosen.</summary>
internal enum HistoryScale { Temperature, Power, Clock, Percent, Rpm }

/// <summary>The arithmetic of the History page: from the service's points to what is drawn. Pure.</summary>
internal static class HistoryDrawing
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// <summary>A step wider than this many points is a gap: the line ends and begins anew.</summary>
    private const double GapSteps = 2.5;

    /// <summary>How far a reading may lie above its limit before the scale goes beyond the limit.</summary>
    private const double AboveLimit = 1.05;

    /// <summary>The coldest a temperature scale begins, unless it was colder.</summary>
    private const double CoolestC = 30;

    /// <summary>
    /// The axis that ends at the newest sample. The labels stand at whole minutes or hours of
    /// local time; one too near an end to be written whole is left out.
    /// </summary>
    public static HistoryAxis Axis(HistoryRange range, long untilMs, TimeZoneInfo zone)
    {
        var start = untilMs - HistoryRanges.LengthMs(range);
        var tick = HistoryRanges.TickMs(range);
        var ticks = new List<HistoryTick>();
        var offset = (long)zone.GetUtcOffset(DateTimeOffset.FromUnixTimeMilliseconds(untilMs)).TotalMilliseconds;
        for (var at = (start + offset + tick - 1) / tick * tick - offset; at <= untilMs; at += tick)
        {
            ticks.Add(new HistoryTick(at, Moment(at, "HH:mm", zone)));
        }

        return new HistoryAxis(start, untilMs, ticks);
    }

    public static string Moment(long ms, string format, TimeZoneInfo zone) =>
        TimeZoneInfo.ConvertTime(DateTimeOffset.FromUnixTimeMilliseconds(ms), zone).ToString(format, Inv);

    /// <summary>The points of the range, and the one that reaches into it from the left.</summary>
    public static IReadOnlyList<HistoryPoint> Within(HistoryRecord record, HistoryAxis axis) =>
        record.Points.Where(p => p.FromMs + record.StepMs > axis.StartMs && p.FromMs <= axis.EndMs).ToList();

    /// <summary>The point nearest to a moment; null in a gap.</summary>
    public static HistoryPoint? PointAt(IReadOnlyList<HistoryPoint> points, long ms, long stepMs, long coverMs)
    {
        HistoryPoint? best = null;
        var nearest = long.MaxValue;
        foreach (var point in points)
        {
            var away = Math.Abs(point.FromMs + stepMs / 2 - ms);
            if (away > nearest) break;
            (best, nearest) = (point, away);
        }

        return nearest * 2 <= Gap(coverMs) ? best : null;
    }

    /// <summary>
    /// How long a point stands for: its own length, or the time between two samples where the
    /// service takes them further apart than that.
    /// </summary>
    public static long CoverMs(long stepMs, long intervalMs) => Math.Max(stepMs, intervalMs);

    private static double Gap(long coverMs) => GapSteps * coverMs;

    public static HistoryGraphData Graph(
        HistoryAxis axis,
        IReadOnlyList<HistoryPoint> points,
        long stepMs,
        long coverMs,
        Func<HistoryPoint, HistoryReading?> reading,
        Func<HistoryPoint, long?>? limit,
        double divisor,
        HistoryScale scale)
    {
        var lines = new List<IReadOnlyList<HistoryValue>>();
        List<HistoryValue>? line = null;
        long last = 0;
        double lowest = double.MaxValue, highest = double.MinValue;
        foreach (var point in points)
        {
            if (reading(point) is not { } value) continue;
            if (line is null || point.FromMs - last > Gap(coverMs)) lines.Add(line = []);
            var drawn = value.Avg / divisor;
            line.Add(new HistoryValue(point.FromMs + stepMs / 2.0, drawn));
            last = point.FromMs;
            lowest = Math.Min(lowest, drawn);
            highest = Math.Max(highest, drawn);
        }

        var steps = Limit(axis, points, limit, divisor);
        var limitNow = steps.Count == 0 ? (double?)null : steps[^1].Value;
        var limitTop = steps.Count == 0 ? (double?)null : steps.Max(s => s.Value);
        var any = highest >= lowest;
        var (bottom, top) = Scale(scale, any ? lowest : 0, any ? highest : 0, limitTop);
        return new HistoryGraphData(
            axis, bottom, top, Number(bottom), Number(top), lines, steps, limitNow is { } now ? "Limit " + Number(now) : string.Empty);
    }

    /// <summary>
    /// The limit's course over the whole width, as steps. It was in force between two points as
    /// well, so it has no gaps; a point without one leaves it as it was.
    /// </summary>
    private static IReadOnlyList<HistoryValue> Limit(
        HistoryAxis axis, IReadOnlyList<HistoryPoint> points, Func<HistoryPoint, long?>? limit, double divisor)
    {
        if (limit is null) return [];
        var steps = new List<HistoryValue>();
        foreach (var point in points)
        {
            if (limit(point) is not { } raw) continue;
            var value = raw / divisor;
            if (steps.Count == 0)
            {
                steps.Add(new HistoryValue(axis.StartMs, value));
            }
            else if (Math.Abs(steps[^1].Value - value) > 0.0001)
            {
                var at = Math.Max(point.FromMs, axis.StartMs);
                steps.Add(new HistoryValue(at, steps[^1].Value));
                steps.Add(new HistoryValue(at, value));
            }
        }

        if (steps.Count > 0) steps.Add(new HistoryValue(axis.EndMs, steps[^1].Value));
        return steps;
    }

    /// <summary>The ends of a scale: whole numbers people read, the limit at the top where there is one.</summary>
    internal static (double Bottom, double Top) Scale(HistoryScale scale, double lowest, double highest, double? limit)
    {
        var bottom = scale == HistoryScale.Temperature ? Math.Min(CoolestC, Math.Floor(lowest / 10) * 10) : 0;
        if (scale == HistoryScale.Percent) return (0, 100);
        if (limit is { } at && at > bottom && highest <= at * AboveLimit) return (bottom, at);
        var unit = scale switch
        {
            HistoryScale.Temperature => 10.0,
            HistoryScale.Power => highest > 300 ? 100 : 50,
            HistoryScale.Clock => 500,
            _ => 1000,
        };
        var least = scale == HistoryScale.Temperature ? bottom + 30 : unit;
        return (bottom, Math.Max(least, Math.Ceiling(highest / unit) * unit));
    }

    private static string Number(double value) => Math.Round(value, MidpointRounding.AwayFromZero).ToString("0", Inv);

    /// <summary>The highest value of the reading in these points; null without one.</summary>
    public static long? Highest(IReadOnlyList<HistoryPoint> points, Func<HistoryPoint, HistoryReading?> reading) =>
        points.Max(p => reading(p)?.Max);

    /// <summary>
    /// What held the GPU back in these points, in the order they are shown, each with its share
    /// of the samples in which the GPU was in use. Null while it was not in use, or gave no reasons.
    /// </summary>
    public static IReadOnlyList<(HeldBy By, double Share, HistoryLaneData Lane)>? Lanes(
        HistoryAxis axis, IReadOnlyList<HistoryPoint> points, long coverMs)
    {
        var used = points.Sum(p => p.Used);
        if (used <= 0) return null;
        var lanes = new List<(HeldBy, double, HistoryLaneData)>();
        foreach (var by in Enum.GetValues<HeldBy>())
        {
            var held = points.Sum(p => HeldIn(p, by));
            if (held > 0) lanes.Add((by, (double)held / used, Lane(axis, points, coverMs, by)));
        }

        return lanes;
    }

    private static long HeldIn(HistoryPoint point, HeldBy by) => Math.Min(point.Held.GetValueOrDefault(by), point.Used);

    /// <summary>Neighbouring points of the same level are one stretch.</summary>
    private static HistoryLaneData Lane(HistoryAxis axis, IReadOnlyList<HistoryPoint> points, long coverMs, HeldBy by)
    {
        var stretches = new List<HistoryStretch>();
        foreach (var point in points)
        {
            var held = HeldIn(point, by);
            if (held <= 0) continue;
            var level = (int)Math.Clamp(Math.Ceiling(4.0 * held / point.Used), 1, 4);
            var from = Math.Max(point.FromMs, axis.StartMs);
            var to = Math.Min(point.FromMs + coverMs, axis.EndMs);
            if (stretches.Count > 0 && stretches[^1] is var before && point.FromMs - before.ToMs < Gap(coverMs) - coverMs)
            {
                // One without a sample between them is the clock's beat against the sampler's.
                if (before.Level == level)
                {
                    stretches[^1] = before with { ToMs = Math.Max(before.ToMs, to) };
                    continue;
                }

                from = Math.Max(from, before.ToMs);
            }

            if (to > from) stretches.Add(new HistoryStretch(from, to, level));
        }

        return new HistoryLaneData(axis, stretches);
    }

    public static string Word(HeldBy by) => by switch
    {
        HeldBy.Temperature => "Temperature",
        HeldBy.PowerSupply => "Power supply",
        HeldBy.Power => "Power",
        HeldBy.BoardLimit => "Board limit",
        HeldBy.Voltage => "Voltage",
        HeldBy.LockedClocks => "Locked clocks",
        _ => "Other",
    };

    /// <summary>A share in whole percent; one that is there but rounds to nothing is "&lt; 1 %".</summary>
    public static string Share(double share)
    {
        var percent = Math.Round(share * 100, MidpointRounding.AwayFromZero);
        return percent < 1 ? "< 1 %" : percent.ToString("0", Inv) + " %";
    }
}
