using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>The arithmetic of the History page: the record as this window keeps it, and what is drawn from it.</summary>
public sealed class HistoryDrawingTests
{
    private static readonly IReadOnlyDictionary<HeldBy, long> None = new Dictionary<HeldBy, long>();

    private static HistoryPoint Point(long second, long? power = null, long? limit = null, long used = 0, params (HeldBy By, long Samples)[] held) =>
        new(second * 1000, null, power is { } mw ? new HistoryReading(mw, mw + 500) : null, null, null, null, null, null, limit, used,
            held.Length == 0 ? None : held.ToDictionary(h => h.By, h => h.Samples));

    private static HistoryAxis Axis(long fromSecond, long toSecond) => new(fromSecond * 1000, toSecond * 1000, []);

    private static HistoryGraphData Power(HistoryAxis axis, params HistoryPoint[] points) =>
        HistoryDrawing.Graph(axis, points, 1000, 1000, p => p.Power, p => p.PowerLimit, 1000, HistoryScale.Power);

    private static TrendColumn Column(params long?[] values) => new(values, values);

    private static GetTrendResult Answer(long? until, params long[] from)
    {
        var none = Column(new long?[from.Length]);
        return new GetTrendResult(
            "gpu", 1000, until, from, none, Column(from.Select(f => (long?)f).ToArray()), none, none, none, none,
            new long?[from.Length], new long?[from.Length], new long[from.Length], []);
    }

    [Fact]
    public void NewPointsAreAddedAtTheEndAndOnesAlreadyThereAreNot()
    {
        var record = new HistoryRecord(TrendSpan.Recent);
        Assert.Null(record.SinceMs);
        record.Add(Answer(3500, 1000, 2000));
        Assert.Equal(2000, record.SinceMs);
        record.Add(Answer(5500, 2000, 3000, 4000));
        Assert.Equal([1000L, 2000, 3000, 4000], record.Points.Select(p => p.FromMs));
        Assert.Equal(5500, record.UntilMs);
        record.Add(Answer(6500));
        Assert.Equal(4, record.Points.Count);
        Assert.Equal(6500, record.UntilMs);
    }

    [Fact]
    public void WhatIsOlderThanTheSeriesGoes()
    {
        var record = new HistoryRecord(TrendSpan.Recent);
        record.Add(Answer(10_500, 9_000, 10_000));
        record.Add(Answer(1_810_500, 1_810_000));
        Assert.Equal([10_000L, 1_810_000], record.Points.Select(p => p.FromMs));
    }

    /// <summary>The machine's clock was put back: the old points would lie in the future.</summary>
    [Fact]
    public void AClockPutBackBeginsTheRecordAnew()
    {
        var record = new HistoryRecord(TrendSpan.Recent);
        record.Add(Answer(9_500, 8_000, 9_000));
        record.Add(Answer(5_500));
        Assert.Empty(record.Points);
        Assert.Null(record.SinceMs);
        record.Add(Answer(6_500, 5_000));
        Assert.Equal(5_000, Assert.Single(record.Points).FromMs);
    }

    /// <summary>Lists of unequal length and two entries of the same kind are no reason to fail.</summary>
    [Fact]
    public void AnAnswerThatIsNotWholeIsReadAsFarAsItGoes()
    {
        var record = new HistoryRecord(TrendSpan.Recent);
        record.Add(Answer(3500, 1000, 2000) with
        {
            PowerMw = Column(5000),
            Used = [4],
            HeldBy = [new TrendHeld(HeldBy.Other, [1, 1]), new TrendHeld(HeldBy.Other, [2])],
        });
        Assert.Equal(new HistoryReading(5000, 5000), record.Points[0].Power);
        Assert.Null(record.Points[1].Power);
        Assert.Equal(3, record.Points[0].Held[HeldBy.Other]);
        Assert.Equal(0, record.Points[1].Used);
    }

    [Fact]
    public void ALineEndsWherePointsAreMissing()
    {
        var graph = Power(Axis(0, 20), Point(1, 10_000), Point(2, 11_000), Point(4, 12_000), Point(7, 13_000), Point(8), Point(12, 9_000));
        // One second left out is no gap; three are.
        Assert.Equal([3, 1, 1], graph.Lines.Select(l => l.Count));
        Assert.Equal(new HistoryValue(1500, 10), graph.Lines[0][0]);
    }

    /// <summary>A service that samples every five seconds has a point a second only at every fifth.</summary>
    [Fact]
    public void SamplesFurtherApartThanAPointAreNoGaps()
    {
        var points = new[] { Point(0, 10_000, null, 1, (HeldBy.Power, 1)), Point(5, 11_000, null, 1, (HeldBy.Power, 1)), Point(10, 12_000, null, 1, (HeldBy.Power, 1)) };
        var cover = HistoryDrawing.CoverMs(1000, 5000);
        var graph = HistoryDrawing.Graph(Axis(0, 20), points, 1000, cover, p => p.Power, null, 1000, HistoryScale.Power);
        Assert.Single(graph.Lines);
        var lane = Assert.Single(HistoryDrawing.Lanes(Axis(0, 20), points, cover)!);
        Assert.Equal(new HistoryStretch(0, 15_000, 4), Assert.Single(lane.Lane.Stretches));
        Assert.Same(points[1], HistoryDrawing.PointAt(points, 7_000, 1000, cover));
    }

    [Fact]
    public void TheLimitRunsOverTheWholeWidthAsSteps()
    {
        var graph = Power(Axis(0, 20), Point(1, 10_000, 100_000), Point(2, 10_000), Point(5, 10_000, 115_000), Point(6, 10_000, 115_000));
        Assert.Equal(
            [new HistoryValue(0, 100), new HistoryValue(5000, 100), new HistoryValue(5000, 115), new HistoryValue(20_000, 115)], graph.Limit);
        Assert.Equal("Limit 115", graph.LimitText);
        Assert.Equal((0, 115), (graph.Bottom, graph.Top));
        Assert.Empty(Power(Axis(0, 20), Point(1, 10_000)).LimitText);
    }

    [Theory]
    [InlineData(HistoryScale.Temperature, 42, 79, 87.0, 30, 87)]
    [InlineData(HistoryScale.Temperature, 42, 79, null, 30, 80)]
    [InlineData(HistoryScale.Temperature, 24, 38, null, 20, 50)]
    [InlineData(HistoryScale.Temperature, 42, 93, 83.0, 30, 100)]
    [InlineData(HistoryScale.Power, 3, 114, 115.0, 0, 115)]
    [InlineData(HistoryScale.Power, 3, 118, 115.0, 0, 115)]
    [InlineData(HistoryScale.Power, 3, 160, 115.0, 0, 200)]
    [InlineData(HistoryScale.Power, 3, 420, null, 0, 500)]
    [InlineData(HistoryScale.Power, 0, 0, null, 0, 50)]
    [InlineData(HistoryScale.Clock, 210, 2323, null, 0, 2500)]
    [InlineData(HistoryScale.Percent, 0, 3, null, 0, 100)]
    [InlineData(HistoryScale.Rpm, 0, 4230, null, 0, 5000)]
    public void TheEndsOfAScaleAreNumbersPeopleRead(object scale, double lowest, double highest, double? limit, double bottom, double top) =>
        Assert.Equal((bottom, top), HistoryDrawing.Scale((HistoryScale)scale, lowest, highest, limit));

    [Fact]
    public void WhatHeldItBackHasItsShareOfTheTimeInUse()
    {
        var points = new[]
        {
            Point(0, used: 10, held: [(HeldBy.Power, 10)]),
            Point(1, used: 10, held: [(HeldBy.Power, 10), (HeldBy.Temperature, 3)]),
            Point(2, used: 0),
            Point(3, used: 20, held: [(HeldBy.Temperature, 5)]),
        };
        var lanes = HistoryDrawing.Lanes(Axis(0, 10), points, 1000)!;
        // In the fixed order, whatever is larger: a bar does not jump while one watches.
        Assert.Equal([HeldBy.Temperature, HeldBy.Power], lanes.Select(l => l.By));
        Assert.Equal([0.2, 0.5], lanes.Select(l => l.Share));
        Assert.Equal([new HistoryStretch(1000, 2000, 2), new HistoryStretch(3000, 4000, 1)], lanes[0].Lane.Stretches);
        Assert.Equal([new HistoryStretch(0, 2000, 4)], lanes[1].Lane.Stretches);
    }

    [Fact]
    public void NothingIsSaidOfAGpuThatWasNotInUse()
    {
        Assert.Null(HistoryDrawing.Lanes(Axis(0, 10), [Point(0), Point(1)], 1000));
        Assert.Empty(HistoryDrawing.Lanes(Axis(0, 10), [Point(0, used: 4)], 1000)!);
    }

    [Theory]
    [InlineData(0.001, "< 1 %")]
    [InlineData(0.006, "1 %")]
    [InlineData(0.514, "51 %")]
    [InlineData(1, "100 %")]
    public void ASmallShareIsNotNone(double share, string text) => Assert.Equal(text, HistoryDrawing.Share(share));

    [Fact]
    public void TheMomentPointedAtHasThePointNearestToItAndAGapHasNone()
    {
        var points = new[] { Point(0, 1), Point(1, 2), Point(9, 3) };
        Assert.Same(points[0], HistoryDrawing.PointAt(points, 700, 1000, 1000));
        Assert.Same(points[1], HistoryDrawing.PointAt(points, 2600, 1000, 1000));
        Assert.Null(HistoryDrawing.PointAt(points, 5000, 1000, 1000));
        Assert.Same(points[2], HistoryDrawing.PointAt(points, 9100, 1000, 1000));
        Assert.Null(HistoryDrawing.PointAt([], 0, 1000, 1000));
    }

    [Fact]
    public void TheLabelsStandAtWholeMinutesAndHoursOfLocalTime()
    {
        // 16:00:01 UTC, five and a half hours ahead: 21:30:01.
        var zone = TimeZoneInfo.CreateCustomTimeZone("half", new TimeSpan(5, 30, 0), "half", "half");
        string[] Labels(HistoryRange range, TimeZoneInfo at) =>
            HistoryDrawing.Axis(range, TrendStory.UntilMs, at).Ticks.Select(t => t.Text).ToArray();
        Assert.Equal(["18:00", "19:00", "20:00", "21:00"], Labels(HistoryRange.FourHours, zone));
        Assert.Equal(["13:00", "14:00", "15:00", "16:00"], Labels(HistoryRange.FourHours, TimeZoneInfo.Utc));
        Assert.Equal(["15:35", "15:40", "15:45", "15:50", "15:55", "16:00"], Labels(HistoryRange.ThirtyMinutes, TimeZoneInfo.Utc));
        Assert.Equal(["15:56", "15:57", "15:58", "15:59", "16:00"], Labels(HistoryRange.FiveMinutes, TimeZoneInfo.Utc));
    }

    [Fact]
    public void ARangeIsRememberedByItsMinutesAndAnyOtherNumberIsThirty()
    {
        foreach (var range in HistoryRanges.All) Assert.Equal(range, HistoryRanges.Of(HistoryRanges.Minutes(range)));
        Assert.Equal(HistoryRange.ThirtyMinutes, HistoryRanges.Of(0));
        Assert.Equal(HistoryRange.ThirtyMinutes, HistoryRanges.Of(-7));
    }
}
