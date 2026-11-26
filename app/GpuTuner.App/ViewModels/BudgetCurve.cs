using System.Globalization;
using System.Windows;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// A figure on one of the picture's axes: where it stands along its axis, its words, and the top
/// left corner of the box its words are written in (<see cref="BudgetCurve.LabelWidth"/> wide).
/// </summary>
public sealed record CurveTick(double At, string Label, double LabelLeft, double LabelTop);

/// <summary>
/// The CPU's curve as the budget page draws it, in the picture's own units (0,0 at the top
/// left). Everything comes from one budget state: the measured points, the same points with
/// the state's margin on each draw up to the curve's last rise, the CPU's share as a level line,
/// the standing cap as an upright line, and the last rise marked on the measured line.
/// </summary>
/// <param name="Plot">The area inside the axes.</param>
/// <param name="Measured">The measured points, in rising order of cap.</param>
/// <param name="WithMargin">
/// The same points with every draw read <c>CurveMarginPercent</c> higher, up to the last rise;
/// empty from an older service, which gives neither the margin nor the last rise.
/// </param>
/// <param name="ShareY">The height of the CPU's share; null when the state gives none.</param>
/// <param name="CapX">Where the standing cap stands; null when the state gives none.</param>
/// <param name="RiseEnd">The curve's last rise on the measured line; null when the state gives none.</param>
public sealed record CurvePicture(
    double Width,
    double Height,
    Rect Plot,
    IReadOnlyList<Point> Measured,
    IReadOnlyList<Point> WithMargin,
    double? ShareY,
    double? CapX,
    Point? RiseEnd,
    IReadOnlyList<CurveTick> XTicks,
    IReadOnlyList<CurveTick> YTicks);

/// <summary>
/// Works out <see cref="CurvePicture"/> from a budget state. It computes no rule of the
/// budget's: the cap, the share and the last rise are the state's own fields. The only
/// arithmetic is the margin on each point (as the service reads it, in whole milliwatts
/// rounded down), the reading of the drawn line between two points, and the scaling to the
/// picture.
/// </summary>
public static class BudgetCurve
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// <summary>Room left of the plot for the figures in watts.</summary>
    internal const double LeftRoom = 46;

    /// <summary>Room under the plot for the figures in megahertz.</summary>
    internal const double BottomRoom = 26;

    /// <summary>Room above the plot.</summary>
    internal const double TopRoom = 12;

    /// <summary>Room right of the plot, so that the last figure in megahertz fits.</summary>
    internal const double RightRoom = 30;

    /// <summary>The width of the box a figure on an axis is written in.</summary>
    public const double LabelWidth = 40;

    /// <summary>The curve's points in rising order of cap, as the wire is meant to give them.</summary>
    public static IReadOnlyList<CurvePoint> Rising(BudgetState? state) =>
        (state?.CpuCurve ?? []).Where(p => p is not null).OrderBy(p => p.CapMhz).ToList();

    /// <summary>A draw as the budget reads it with <paramref name="percent"/> on top, in whole milliwatts.</summary>
    public static long WithMargin(long mw, long percent) => mw * (100 + Math.Max(percent, 0)) / 100;

    /// <summary>
    /// The draw the measured line gives at <paramref name="capMhz"/>: a point's own, or read on
    /// the straight line between the two points beside it; below the first point the first
    /// point's, above the last the last point's. Null for no curve.
    /// </summary>
    public static long? DrawAt(IReadOnlyList<CurvePoint> rising, long capMhz)
    {
        if (rising.Count == 0) return null;
        if (capMhz <= rising[0].CapMhz) return rising[0].Mw;
        if (capMhz >= rising[^1].CapMhz) return rising[^1].Mw;
        for (var i = 1; i < rising.Count; i++)
        {
            var (a, b) = (rising[i - 1], rising[i]);
            if (capMhz > b.CapMhz) continue;
            var span = Math.Max(b.CapMhz - a.CapMhz, 1);
            return a.Mw + (b.Mw - a.Mw) * (capMhz - a.CapMhz) / span;
        }

        return rising[^1].Mw;
    }

    /// <summary>
    /// The points of the line with the margin: each measured point up to the last rise with
    /// its draw read the margin higher, and the last rise itself where it falls between two
    /// points. Empty without a margin or a last rise.
    /// </summary>
    public static IReadOnlyList<CurvePoint> MarginLine(IReadOnlyList<CurvePoint> rising, long percent, long? riseEndMhz)
    {
        if (percent <= 0 || riseEndMhz is not { } end || rising.Count == 0) return [];
        var line = rising.Where(p => p.CapMhz <= end).Select(p => new CurvePoint(p.CapMhz, WithMargin(p.Mw, percent))).ToList();
        if (line.Count > 0 && line[^1].CapMhz < end && end < rising[^1].CapMhz && DrawAt(rising, end) is { } at)
        {
            line.Add(new CurvePoint(end, WithMargin(at, percent)));
        }

        return line;
    }

    /// <summary>
    /// The picture of <paramref name="state"/>'s curve at <paramref name="width"/> by
    /// <paramref name="height"/>; null when the state has no curve.
    /// </summary>
    public static CurvePicture? Draw(BudgetState? state, double width, double height)
    {
        var rising = Rising(state);
        if (state is null || rising.Count == 0) return null;
        var clamp = state.Clamp;
        var margin = MarginLine(rising, state.CurveMarginPercent, state.CurveRiseEndMhz);

        // The span of caps: the points, the standing cap and the last rise.
        var caps = rising.Select(p => p.CapMhz).ToList();
        if (clamp?.StandingCapMhz is { } standing) caps.Add(standing);
        if (state.CurveRiseEndMhz is { } rise) caps.Add(rise);
        long low = caps.Min(), high = caps.Max();
        if (high - low < 1000)
        {
            // One point, or points close together: room on both sides.
            var middle = (low + high) / 2;
            low = Math.Max(0, middle - 500);
            high = low + 1000;
        }

        // The span of draws: from nothing to above the highest of the lines and the share.
        var top = Math.Max(rising.Max(p => p.Mw), margin.Count > 0 ? margin.Max(p => p.Mw) : 0);
        if (clamp?.CpuShareMw is { } share) top = Math.Max(top, share);
        var step = WattStep(top);
        var topMw = Math.Max(step, (long)Math.Ceiling(top * 1.05 / step) * step);

        var plot = new Rect(LeftRoom, TopRoom, Math.Max(width - LeftRoom - RightRoom, 1), Math.Max(height - TopRoom - BottomRoom, 1));
        double X(long mhz) => plot.Left + plot.Width * (mhz - low) / (high - low);
        double Y(long mw) => plot.Bottom - plot.Height * Math.Clamp(mw, 0, topMw) / topMw;

        var mhzStep = high - low <= 2500 ? 500 : 1000;
        var xTicks = new List<CurveTick>();
        for (var at = (low + mhzStep - 1) / mhzStep * mhzStep; at <= high; at += mhzStep)
        {
            xTicks.Add(new CurveTick(X(at), at.ToString(Inv), X(at) - LabelWidth / 2, plot.Bottom + 4));
        }

        var yTicks = new List<CurveTick>();
        for (var at = 0L; at <= topMw; at += step)
        {
            yTicks.Add(new CurveTick(Y(at), (at / 1000).ToString(Inv), 0, Y(at) - 8));
        }

        Point? riseEnd = state.CurveRiseEndMhz is { } end && DrawAt(rising, end) is { } endDraw
            ? new Point(X(end), Y(endDraw))
            : null;
        return new CurvePicture(
            width,
            height,
            plot,
            rising.Select(p => new Point(X(p.CapMhz), Y(p.Mw))).ToList(),
            margin.Select(p => new Point(X(p.CapMhz), Y(p.Mw))).ToList(),
            clamp?.CpuShareMw is { } level ? Y(level) : null,
            clamp?.StandingCapMhz is { } cap ? X(cap) : null,
            riseEnd,
            xTicks,
            yTicks);
    }

    /// <summary>A step in watts that gives between three and seven figures up the side.</summary>
    private static long WattStep(long topMw)
    {
        foreach (var watts in new long[] { 5, 10, 20, 25, 50, 100, 200, 500 })
        {
            if (topMw * 1.05 / (watts * 1000) <= 6) return watts * 1000;
        }

        return 1_000_000;
    }
}
