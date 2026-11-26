using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Where the budget page puts the curve's points in its drawing, worked out without a window:
/// the wire example's curve, a curve of one point, a margin line cut at the last rise, an older
/// service's state, and no curve.
/// </summary>
public sealed class BudgetCurveTests
{
    private const double W = BudgetViewModel.PictureWidth;
    private const double H = BudgetViewModel.PictureHeight;

    private static BudgetState Read(JsonObject state) =>
        JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

    private static BudgetState Example() => Read(FakeBudget.Holding());

    private static JsonObject Changed(Action<JsonObject> change)
    {
        var state = FakeBudget.Holding();
        change(state);
        return state;
    }

    /// <summary>The picture's own scale, from its first and last measured points, for checking a height.</summary>
    private static double YOf(CurvePicture picture, double mw, double topMw) =>
        picture.Plot.Bottom - picture.Plot.Height * mw / topMw;

    [Fact]
    public void TheWireExamplesCurveFillsThePlotAndItsMarginLineEndsAtTheLastRise()
    {
        var picture = BudgetCurve.Draw(Example(), W, H)!;
        var plot = picture.Plot;

        Assert.Equal(new Rect(46, 12, W - 46 - 30, H - 12 - 26), plot);
        Assert.Equal(8, picture.Measured.Count);
        // From the first cap at the left edge to the last at the right, in even steps of 500 MHz.
        Assert.Equal(plot.Left, picture.Measured[0].X, 6);
        Assert.Equal(plot.Right, picture.Measured[^1].X, 6);
        var step = plot.Width / 7;
        for (var i = 0; i < 8; i++) Assert.Equal(plot.Left + i * step, picture.Measured[i].X, 6);

        // The figures up the side: every 50 W from nothing to 200 W, the top above the highest
        // line (152.0 W measured, 174.8 W with the margin).
        Assert.Equal(["0", "50", "100", "150", "200"], picture.YTicks.Select(t => t.Label));
        Assert.Equal(plot.Bottom, picture.YTicks[0].At, 6);
        Assert.Equal(plot.Top, picture.YTicks[^1].At, 6);
        Assert.Equal(["1000", "2000", "3000", "4000"], picture.XTicks.Select(t => t.Label));
        Assert.All(picture.XTicks, t => Assert.Equal(t.At - BudgetCurve.LabelWidth / 2, t.LabelLeft, 6));

        // Each measured point at its draw.
        long[] draws = [26000, 34000, 47000, 66000, 87000, 120000, 152000, 153000];
        for (var i = 0; i < 8; i++) Assert.Equal(YOf(picture, draws[i], 200000), picture.Measured[i].Y, 6);

        // The margin line: the first seven points, each read 15 % higher, and none past 4000 MHz.
        Assert.Equal(7, picture.WithMargin.Count);
        long[] withMargin = [29900, 39100, 54050, 75900, 100050, 138000, 174800];
        for (var i = 0; i < 7; i++)
        {
            Assert.Equal(picture.Measured[i].X, picture.WithMargin[i].X, 6);
            Assert.Equal(YOf(picture, withMargin[i], 200000), picture.WithMargin[i].Y, 6);
        }

        // The share at 124.0 W, the standing cap at 3200 MHz, the last rise on the measured point at 4000 MHz.
        Assert.Equal(YOf(picture, 124000, 200000), picture.ShareY!.Value, 6);
        Assert.Equal(plot.Left + plot.Width * 2200 / 3500, picture.CapX!.Value, 6);
        Assert.Equal(picture.Measured[6], picture.RiseEnd!.Value);

        // Everything lies inside the picture.
        Assert.All(picture.Measured.Concat(picture.WithMargin), p => Assert.True(plot.Contains(p), $"{p} is outside the plot."));
        Assert.All(picture.YTicks, t => Assert.InRange(t.LabelTop, 0, H - 16));
        Assert.All(picture.XTicks, t => Assert.InRange(t.LabelLeft, 0, W - BudgetCurve.LabelWidth));
    }

    [Fact]
    public void ACurveOfOnePointStandsInTheMiddleWithRoomOnBothSides()
    {
        var state = Read(Changed(s =>
        {
            s["cpu_curve"] = new JsonArray(new JsonObject { ["cap_mhz"] = 1000, ["mw"] = 24600 });
            s["curve_rise_end_mhz"] = 1000;
            s["clamp"]!["standing_cap_mhz"] = 1000;
            s["clamp"]!["cap_mhz"] = 1000;
        }));

        var picture = BudgetCurve.Draw(state, W, H)!;

        var point = Assert.Single(picture.Measured);
        Assert.Equal(picture.Plot.Left + picture.Plot.Width / 2, point.X, 6);
        // One point with the margin is no line to draw; the page draws none.
        Assert.Single(picture.WithMargin);
        Assert.Equal(point, picture.RiseEnd!.Value);
        Assert.Equal(point.X, picture.CapX!.Value, 6);
        Assert.Equal(["500", "1000", "1500"], picture.XTicks.Select(t => t.Label));
        // The share of 124.0 W is the top of the drawing here.
        Assert.True(picture.ShareY!.Value < point.Y);
        Assert.Equal(["0", "25", "50", "75", "100", "125", "150"], picture.YTicks.Select(t => t.Label));
    }

    [Fact]
    public void AMarginLineIsCutAtALastRiseThatFallsBetweenTwoPoints()
    {
        var rising = BudgetCurve.Rising(Read(Changed(s => s["curve_rise_end_mhz"] = 3700)));

        var line = BudgetCurve.MarginLine(rising, 15, 3700);

        Assert.Equal([1000L, 1500, 2000, 2500, 3000, 3500, 3700], line.Select(p => p.CapMhz));
        // At 3700 MHz the measured line has 120.0 + 32.0 * 200 / 500 = 132.8 W; 15 % higher, 152.72 W.
        Assert.Equal(new CurvePoint(3700, 152720), line[^1]);
        Assert.Equal(132800, BudgetCurve.DrawAt(rising, 3700));

        var picture = BudgetCurve.Draw(Read(Changed(s => s["curve_rise_end_mhz"] = 3700)), W, H)!;
        Assert.Equal(7, picture.WithMargin.Count);
        Assert.True(picture.WithMargin[^1].X < picture.Measured[6].X);
        Assert.True(picture.WithMargin[^1].X > picture.Measured[5].X);
        Assert.Equal(picture.WithMargin[^1].X, picture.RiseEnd!.Value.X, 6);
    }

    [Fact]
    public void AStateWithoutTheNewFieldsDrawsTheMeasuredCurveOnly()
    {
        var state = Read(Changed(s =>
        {
            s.Remove("curve_margin_percent");
            s.Remove("curve_rise_end_mhz");
        }));

        var picture = BudgetCurve.Draw(state, W, H)!;

        Assert.Equal(8, picture.Measured.Count);
        Assert.Empty(picture.WithMargin);
        Assert.Null(picture.RiseEnd);
        // The top is set by the measured line and the share alone: 153.0 W, so 200 W still.
        Assert.Equal("200", picture.YTicks[^1].Label);
    }

    [Fact]
    public void NoCurveIsNoPicture()
    {
        Assert.Null(BudgetCurve.Draw(Read(FakeBudget.Example(Methods.GetBudget)), W, H));
        Assert.Null(BudgetCurve.Draw(null, W, H));
        Assert.Null(BudgetCurve.DrawAt([], 3000));
        Assert.Empty(BudgetCurve.MarginLine([], 15, 3000));
    }

    [Fact]
    public void PointsInAnotherOrderAreDrawnInRisingOrderOfCap()
    {
        var state = Read(Changed(s =>
        {
            var points = s["cpu_curve"]!.AsArray().Select(p => p!.DeepClone()).Reverse().ToList();
            s["cpu_curve"] = new JsonArray([.. points]);
        }));

        var picture = BudgetCurve.Draw(state, W, H)!;

        Assert.Equal(picture.Measured.OrderBy(p => p.X), picture.Measured);
        Assert.Equal(BudgetCurve.Draw(Example(), W, H)!.Measured, picture.Measured);
    }

    [Fact]
    public void TheMarginIsReadAsTheServiceReadsItInWholeMilliwatts()
    {
        Assert.Equal(29900, BudgetCurve.WithMargin(26000, 15));
        Assert.Equal(118565, BudgetCurve.WithMargin(103100, 15)); // 118.565 W, shown as 118.6 W
        Assert.Equal(26000, BudgetCurve.WithMargin(26000, 0));
        Assert.Equal(26000, BudgetCurve.WithMargin(26000, -5));
    }
}
