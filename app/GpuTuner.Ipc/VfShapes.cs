using System.Globalization;

namespace GpuTuner.Ipc;

/// <summary>What a set of offsets makes of a curve (<see cref="VfShapes.ShapeOf"/>).</summary>
public enum VfShapeKind
{
    /// <summary>Every offset 0: the curve the GPU came with.</summary>
    Own,

    /// <summary>Every point moved by the same offset.</summary>
    Offset,

    /// <summary>The offset at and below the point at the voltage limit, and flat at that point's frequency above it.</summary>
    Limit,

    /// <summary>Any other curve.</summary>
    Other,
}

/// <summary>
/// A set of offsets as a shape worth a name. <see cref="OffsetKhz"/> is the offset of
/// <see cref="VfShapeKind.Offset"/> and <see cref="VfShapeKind.Limit"/>; <see cref="LimitUv"/> the
/// voltage of the point the curve is flat from; <see cref="Changed"/> how many points of
/// <see cref="VfShapeKind.Other"/> have an offset other than 0.
/// </summary>
public sealed record VfShape(VfShapeKind Kind, long OffsetKhz = 0, long LimitUv = 0, int Changed = 0)
{
    public static VfShape Own { get; } = new(VfShapeKind.Own);

    public static VfShape Offset(long offsetKhz) => new(VfShapeKind.Offset, offsetKhz);

    public static VfShape Limit(long offsetKhz, long limitUv) => new(VfShapeKind.Limit, offsetKhz, limitUv);

    public static VfShape Other(int changed) => new(VfShapeKind.Other, Changed: changed);

    /// <summary>
    /// The shape in words, as the service's command line says it: "the GPU's own", "offset +45
    /// MHz", "offset +45 MHz, voltage limit 900 mV" ("voltage limit 900 mV" with no offset),
    /// "changed at 12 points".
    /// </summary>
    public string Text() => Kind switch
    {
        VfShapeKind.Own => "the GPU's own",
        VfShapeKind.Offset => "offset " + VfShapes.OffsetText(OffsetKhz),
        VfShapeKind.Limit when OffsetKhz == 0 => "voltage limit " + VfShapes.MillivoltsText(LimitUv),
        VfShapeKind.Limit => "offset " + VfShapes.OffsetText(OffsetKhz) + ", voltage limit " + VfShapes.MillivoltsText(LimitUv),
        _ when Changed == 1 => "changed at 1 point",
        _ => $"changed at {Changed} points",
    };
}

/// <summary>Why a shape cannot be made from a curve; the message is the service's sentence for it.</summary>
public sealed class VfShapeException(string message) : Exception(message);

/// <summary>
/// The two shapes of the V/F curve that are worth a name, made exactly as the service makes them
/// (gt-core, <c>vf.rs</c>: <c>offset_in_steps</c>, <c>offset_shape</c>, <c>limit_shape</c>,
/// <c>make_shape</c>, <c>shape_of</c>, <c>curve_name</c>), so that the window, the command line and
/// the service make the same offsets for the same input (docs/ARCHITECTURE.md, "The V/F curve:
/// design (2026-12-08)" and its "Decided 2026-12-10"). The curve's step is passed in: it is the
/// control's <c>step</c>, which the service finds from the curve; the window never finds it itself.
/// Pure; nothing here judges the result against the GPU's range or the rule that a curve may not
/// fall: the service does.
/// </summary>
public static class VfShapes
{
    /// <summary>
    /// The smallest step of a V/F curve, in kHz: whole MHz (gt-core <c>VF_STEP_FLOOR_KHZ</c>). The
    /// step taken for a control that gives none.
    /// </summary>
    public const long StepFloorKhz = 1000;

    /// <summary>The most points a setting holds (the driver's table has 255 slots, the first without an offset).</summary>
    public const int MostPoints = 254;

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// <summary>The points of <paramref name="curve"/> that can be changed, in its order.</summary>
    public static IReadOnlyList<VfPointNow> Changeable(IEnumerable<VfPointNow>? curve) =>
        (curve ?? []).Where(point => point is { Editable: true }).ToList();

    /// <summary>
    /// The part of <paramref name="offsetKhz"/> the frequency follows on a curve that moves in steps
    /// of <paramref name="stepKhz"/>: the offset brought down to the step, toward minus infinity
    /// (+10 MHz on a step of 15 MHz is 0, -10 MHz is -15 MHz). A step that is not positive leaves
    /// the offset as it is.
    /// </summary>
    public static long OffsetInSteps(long offsetKhz, long stepKhz) =>
        stepKhz <= 0 ? offsetKhz : FloorDiv(offsetKhz, stepKhz) * stepKhz;

    /// <summary>True when <paramref name="offsetKhz"/> is a multiple of <paramref name="stepKhz"/>.</summary>
    public static bool IsOnStep(long offsetKhz, long stepKhz) => OffsetInSteps(offsetKhz, stepKhz) == offsetKhz;

    /// <summary>An offset as text: "+45 MHz", "-30 MHz", "0 MHz".</summary>
    public static string OffsetText(long offsetKhz) =>
        ((decimal)offsetKhz / 1000m).ToString("+0.###;-0.###;0", Inv) + " MHz";

    /// <summary>A frequency as text: "1950 MHz".</summary>
    public static string FrequencyText(long khz) => ((decimal)khz / 1000m).ToString("0.###", Inv) + " MHz";

    /// <summary>A voltage in microvolts as text in mV: "900 mV", "706.25 mV".</summary>
    public static string MillivoltsText(long uv) => ((decimal)uv / 1000m).ToString("0.###", Inv) + " mV";

    /// <summary>
    /// The shape <i>offset</i>: every changeable point of <paramref name="curve"/> moved by
    /// <paramref name="offsetKhz"/>; 0 is the GPU's own curve.
    /// </summary>
    /// <exception cref="VfShapeException">The curve has no point that can be changed, or more than a setting holds.</exception>
    public static VfOffsets OffsetShape(IReadOnlyList<VfPointNow>? curve, long offsetKhz)
    {
        var points = PointsOf(curve);
        return VfOffsets.Of(points.Select(point => new VfOffset(point.Index, Clamp(offsetKhz))));
    }

    /// <summary>
    /// The shape <i>voltage limit</i>: at and below the last changeable point whose voltage is at
    /// or under <paramref name="limitUv"/>, every point has <paramref name="offsetKhz"/>; every
    /// point above it ends at that point's frequency with the offset, its own offset brought down to
    /// the curve's step <paramref name="stepKhz"/> (<see cref="OffsetInSteps"/>). On a curve whose
    /// frequencies are on the step, with an offset on the step, every offset made is on the step.
    /// An offset it needs may lie outside the range the GPU reports.
    /// </summary>
    /// <exception cref="VfShapeException">No changeable point, a voltage or frequency not read, or none at or under the limit.</exception>
    public static VfOffsets LimitShape(IReadOnlyList<VfPointNow>? curve, long offsetKhz, long limitUv, long stepKhz)
    {
        var points = PointsOf(curve);
        return ShapeAt(points, offsetKhz, LimitAt(points, limitUv), stepKhz);
    }

    /// <summary>
    /// The offsets a shape <paramref name="asked"/> makes on <paramref name="curve"/>, and the shape
    /// as what is applied holds it (gt-core <c>make_shape</c>): its limit the voltage of the point
    /// it was taken at (a limit of 905 mV taken at the point at 900 mV is 900 mV); a limit at or
    /// above the last changeable point holds nothing flat and is no limit.
    /// </summary>
    /// <exception cref="VfShapeException">The shape cannot be made from this curve: the service's sentence.</exception>
    public static VfSetting MakeShape(IReadOnlyList<VfPointNow>? curve, VfShapeSetting asked, long stepKhz)
    {
        if (asked.LimitUv is not { } limitUv) return VfSetting.Made(OffsetShape(curve, asked.OffsetKhz), asked);
        var points = PointsOf(curve);
        var at = LimitAt(points, limitUv);
        var offsets = ShapeAt(points, asked.OffsetKhz, at, stepKhz);
        var taken = at + 1 == points.Count ? null : points[at].VoltageUv;
        return VfSetting.Made(offsets, new VfShapeSetting(asked.OffsetKhz, taken));
    }

    /// <summary>
    /// What a curve whose offsets in force are <paramref name="inForce"/> is called, with
    /// <paramref name="applied"/> what this app applied to it, if anything (gt-core
    /// <c>curve_name</c>): while the offsets in force are the offsets written, a curve written from
    /// a shape is called by that shape, whatever <see cref="ShapeOf"/> would find on the curve now
    /// (the GPU's own curve may have moved under it); otherwise, and for offsets another program
    /// set, <see cref="ShapeOf"/> names it.
    /// </summary>
    public static VfShape CurveName(IReadOnlyList<VfPointNow>? curve, VfOffsets inForce, VfSetting? applied, long stepKhz) =>
        applied is { Offsets: { } written, Shape: { } shape } && written.Equals(inForce)
            ? shape.Shape()
            : ShapeOf(curve, inForce, stepKhz);

    /// <summary>
    /// Which shape <paramref name="offsets"/> make on <paramref name="curve"/>, a curve that moves
    /// in steps of <paramref name="stepKhz"/>: the GPU's own (every offset 0), an offset (every
    /// point the same), an offset with a voltage limit (what <see cref="LimitShape"/> makes, at the
    /// voltage of the last point before the flat stretch), or another curve. Offsets that are not
    /// for the changeable points of the curve are another curve.
    /// </summary>
    public static VfShape ShapeOf(IReadOnlyList<VfPointNow>? curve, VfOffsets offsets, long stepKhz)
    {
        var named = offsets.Points ?? [];
        var other = VfShape.Other(offsets.Changed);
        if (offsets.IsOwn) return VfShape.Own;
        IReadOnlyList<VfPointNow> points;
        try
        {
            points = PointsOf(curve);
        }
        catch (VfShapeException)
        {
            return other;
        }

        var same = points.Count == named.Count && points.Zip(named).All(pair => pair.First.Index == pair.Second.Index);
        if (!same) return other;
        var first = named[0].OffsetKhz;
        if (named.All(point => point.OffsetKhz == first)) return VfShape.Offset(first);

        // The last point from which the flat stretch makes these offsets: a stretch of equal
        // frequencies at the top of the offset part gives the same offsets from each of its
        // points, and the last is what the voltage limit then finds again.
        for (var at = points.Count - 1; at >= 0; at--)
        {
            VfOffsets made;
            try
            {
                made = ShapeAt(points, first, at, stepKhz);
            }
            catch (VfShapeException)
            {
                continue;
            }

            if (!made.Equals(offsets)) continue;
            return points[at].VoltageUv is { } limitUv ? VfShape.Limit(first, limitUv) : other;
        }

        return other;
    }

    /// <summary>
    /// The offsets as a shape in words without the curve they are for: "the GPU's own curve",
    /// "offset +45 MHz" when every point has the same offset, else "a curve changed at N points".
    /// </summary>
    public static string Text(VfOffsets offsets)
    {
        var points = offsets.Points ?? [];
        if (offsets.IsOwn) return "the GPU's own curve";
        if (points.Count > 0 && points.All(point => point.OffsetKhz == points[0].OffsetKhz))
        {
            return VfShape.Offset(points[0].OffsetKhz).Text();
        }

        return "a curve " + VfShape.Other(offsets.Changed).Text();
    }

    /// <summary>The changeable points, or the service's sentence for a curve with none or with too many.</summary>
    private static IReadOnlyList<VfPointNow> PointsOf(IReadOnlyList<VfPointNow>? curve)
    {
        var points = Changeable(curve);
        if (points.Count == 0) throw new VfShapeException("this GPU's V/F curve has no point that can be changed");
        if (points.Count > MostPoints)
        {
            throw new VfShapeException(
                $"this GPU's V/F curve has {points.Count} points that can be changed, more than this app handles");
        }

        return points;
    }

    /// <summary>The position among <paramref name="points"/> of the last changeable point whose voltage is at or under <paramref name="limitUv"/>, or the service's sentence for none.</summary>
    private static int LimitAt(IReadOnlyList<VfPointNow> points, long limitUv)
    {
        int? at = null;
        for (var position = 0; position < points.Count; position++)
        {
            var voltage = points[position].VoltageUv
                          ?? throw new VfShapeException($"the voltage of point {points[position].Index} of the V/F curve could not be read");
            if (voltage <= limitUv) at = position;
        }

        return at ?? throw new VfShapeException(
            $"no point of the V/F curve that can be changed is at or under {MillivoltsText(limitUv)}: " +
            $"the lowest is at {MillivoltsText(points[0].VoltageUv ?? 0)}");
    }

    /// <summary>
    /// The offsets that make the shape with the flat stretch starting after the changeable point at
    /// position <paramref name="at"/>, on a curve that moves in steps of <paramref name="stepKhz"/>.
    /// </summary>
    private static VfOffsets ShapeAt(IReadOnlyList<VfPointNow> points, long offsetKhz, int at, long stepKhz)
    {
        var top = StockOf(points[at]) + offsetKhz;
        var made = new List<VfOffset>(points.Count);
        for (var position = 0; position < points.Count; position++)
        {
            // Ends at the frequency of the point at the limit, its own offset brought down to the curve's step.
            var offset = position <= at ? offsetKhz : OffsetInSteps(top - StockOf(points[position]), stepKhz);
            made.Add(new VfOffset(points[position].Index, Clamp(offset)));
        }

        return VfOffsets.Of(made);
    }

    private static long StockOf(VfPointNow point) =>
        point.FrequencyKhz ?? throw new VfShapeException($"the frequency of point {point.Index} of the V/F curve could not be read");

    /// <summary>Division rounded towards minus infinity, as Rust's <c>div_euclid</c> is for a positive divisor.</summary>
    private static long FloorDiv(long a, long b)
    {
        var q = a / b;
        return a % b != 0 && (a < 0) != (b < 0) ? q - 1 : q;
    }

    /// <summary>An offset kept within what a point of the setting holds (a 32-bit number of kHz), as the service saturates it.</summary>
    private static long Clamp(long offsetKhz) => Math.Clamp(offsetKhz, int.MinValue, int.MaxValue);
}
