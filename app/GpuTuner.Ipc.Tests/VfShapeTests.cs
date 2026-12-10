using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The window's port of the shapes (<see cref="VfShapes"/>) on the cases the service's own tests
/// use (crates/gt-core/src/vf_tests.rs as of P63-A), with the same curves made the same way, so
/// that the window makes the same offsets as the Rust code for the same input. Each test names the
/// Rust test it follows. The curve's step is passed in, as the window has it from the control: 15
/// MHz for the laptop's curves, as <c>vf_step_khz</c> finds it there. Then the same on the
/// development laptop's real curve (local/analysis/vf/read.txt), where its long flat top matters.
/// </summary>
public sealed class VfShapeTests
{
    /// <summary><c>STEP</c>: the step of the laptop's curve, in kHz.</summary>
    private const long Step = 15000;

    // The curves of vf_tests.rs.

    /// <summary><c>laptop_voltage_uv</c>: 450 mV, then 10 mV apart for 32 points and 5 mV apart after, up to 1240 mV.</summary>
    private static long LaptopVoltageUv(long i) => (450 + 10 * Math.Min(i, 32) + 5 * Math.Max(i - 32, 0)) * 1000;

    /// <summary><c>laptop_frequency_khz</c>: 210 MHz to 2595 MHz in steps of 15 MHz (integer division, as in Rust).</summary>
    private static long LaptopFrequencyKhz(long i) => (210 + 15 * (i * 159 / 126)) * 1000;

    /// <summary><c>laptop(offset)</c>: 127 points, the first fixed, every offset <paramref name="offsetKhz"/>.</summary>
    private static List<VfPointNow> Laptop(long offsetKhz = 0) =>
        Enumerable.Range(0, 127)
            .Select(i => new VfPointNow(i, LaptopVoltageUv(i), LaptopFrequencyKhz(i), i >= 1 ? offsetKhz : null, i >= 1))
            .ToList();

    /// <summary><c>real_laptop(offset)</c>: the laptop's curve as it was read, every offset <paramref name="offsetKhz"/>.</summary>
    private static List<VfPointNow> RealLaptop(long offsetKhz = 0) =>
        RealCurve.Select(p => new VfPointNow(p[0], p[1], p[2], p[0] == 0 ? null : offsetKhz, p[0] != 0)).ToList();

    /// <summary><c>offsets(n, f)</c>: offsets for points 1 to <paramref name="n"/>.</summary>
    private static VfOffsets Offsets(int n, Func<long, long> offset) =>
        VfOffsets.Of(Enumerable.Range(1, n).Select(i => new VfOffset(i, offset(i))));

    /// <summary><c>shape(offset, limit)</c>.</summary>
    private static VfShapeSetting Shape(long offsetKhz, long? limitUv) => new(offsetKhz, limitUv);

    [Fact]
    public void TheLaptopCurveIsAsMeasured()
    {
        // the_laptop_curve_is_as_measured
        var curve = Laptop();
        Assert.Equal(127, curve.Count);
        Assert.Equal(126, VfShapes.Changeable(curve).Count);
        Assert.Equal((450000L, 1240000L), (LaptopVoltageUv(0), LaptopVoltageUv(126)));
        Assert.Equal((210000L, 2595000L), (LaptopFrequencyKhz(0), LaptopFrequencyKhz(126)));
        var real = RealLaptop();
        Assert.Equal((127, 126), (real.Count, VfShapes.Changeable(real).Count));
        // the_step_of_the_laptops_curve_as_read_is_15_mhz: every frequency of both is on the step
        // the control gives (the window is given the step; it does not find it).
        Assert.All(curve.Concat(real), p => Assert.Equal(0, p.FrequencyKhz!.Value % Step));
    }

    [Fact]
    public void AnOffsetIsBroughtDownToTheStep()
    {
        // an_offset_is_brought_down_to_the_step_and_a_range_inward (the offset; the range is the control's)
        Assert.Equal(0, VfShapes.OffsetInSteps(10000, Step));
        Assert.Equal(45000, VfShapes.OffsetInSteps(50000, Step));
        Assert.Equal(45000, VfShapes.OffsetInSteps(45000, Step));
        Assert.Equal(-15000, VfShapes.OffsetInSteps(-10000, Step));
        Assert.Equal(-30000, VfShapes.OffsetInSteps(-30000, Step));
        // A step that is not positive leaves the offset as it is.
        Assert.Equal(10000, VfShapes.OffsetInSteps(10000, 0));
        Assert.Equal((true, false, true), (VfShapes.IsOnStep(45000, Step), VfShapes.IsOnStep(50000, Step), VfShapes.IsOnStep(50000, 1000)));
    }

    [Fact]
    public void TheWordsWithoutACurve()
    {
        // the_words_without_a_curve
        Assert.Equal("the GPU's own curve", VfShapes.Text(Offsets(126, _ => 0)));
        Assert.Equal("offset +45 MHz", VfShapes.Text(Offsets(126, _ => 45000)));
        Assert.Equal("offset -30 MHz", VfShapes.Text(Offsets(126, _ => -30000)));
        Assert.Equal("a curve changed at 26 points", VfShapes.Text(Offsets(126, i => i > 100 ? -15000 : 0)));
        Assert.Equal("a curve changed at 1 point", VfShapes.Text(Offsets(3, i => i == 2 ? 1000 : 0)));
    }

    [Fact]
    public void ASettingIsPointsOrAShapeAndItsWordsAreTheShapesWhereThereIsOne()
    {
        // a_setting_is_points_or_a_shape_on_the_wire_and_what_is_applied_is_both (the forms and the
        // words; the wire itself is in VfCurveClientTests)
        var points = VfOffsets.Of([new VfOffset(1, 15000)]);
        var asPoints = VfSetting.OfPoints(points);
        var limit = VfSetting.OfShape(Shape(45000, 900000));
        var plain = VfSetting.OfShape(Shape(45000, null));
        var made = VfSetting.Made(points, Shape(45000, 900000));
        Assert.True(made.IsBoth && !limit.IsBoth && !asPoints.IsBoth);
        Assert.Equal(limit, made.Asked());
        Assert.Equal(asPoints, asPoints.Asked());
        Assert.Equal("offset +45 MHz, voltage limit 900 mV", limit.Text());
        Assert.Equal("offset +45 MHz, voltage limit 900 mV", made.Text());
        Assert.Equal("offset +45 MHz", plain.Text());
        Assert.Equal("the GPU's own curve", VfSetting.OfShape(Shape(0, null)).Text());
        Assert.Equal("voltage limit 900 mV", VfSetting.OfShape(Shape(0, 900000)).Text());
        Assert.Equal("offset +15 MHz", asPoints.Text());
    }

    [Fact]
    public void TheOffsetShapeBothWays()
    {
        // the_offset_shape_both_ways
        var curve = Laptop();
        var made = VfShapes.OffsetShape(curve, 45000);
        Assert.Equal(Offsets(126, _ => 45000), made);
        Assert.Equal(VfShape.Offset(45000), VfShapes.ShapeOf(curve, made, Step));
        Assert.Equal("offset +45 MHz", VfShapes.ShapeOf(curve, made, Step).Text());
        var own = VfShapes.OffsetShape(curve, 0);
        Assert.Equal(VfShape.Own, VfShapes.ShapeOf(curve, own, Step));
        Assert.Equal("the GPU's own", VfShapes.ShapeOf(curve, own, Step).Text());
        var none = Assert.Throws<VfShapeException>(() => VfShapes.OffsetShape([], 0));
        Assert.Equal("this GPU's V/F curve has no point that can be changed", none.Message);
        // an_offset_on_every_point_within_the_range_is_accepted: the shapes the Rust test validates.
        foreach (var offset in new long[] { 0, 45000, -30000, 990000, -990000 })
        {
            Assert.Equal(Offsets(126, _ => offset), VfShapes.OffsetShape(curve, offset));
        }
    }

    [Fact]
    public void TheVoltageLimitShapeBothWays()
    {
        // the_voltage_limit_shape_both_ways
        var curve = Laptop();
        var made = VfShapes.LimitShape(curve, 45000, 1000000, Step);
        // Point 78 is at 1000 mV: it and every point below have the offset.
        Assert.Equal(1000000, LaptopVoltageUv(78));
        var top = LaptopFrequencyKhz(78) + 45000;
        foreach (var point in made.Points)
        {
            if (point.Index <= 78) Assert.Equal(45000, point.OffsetKhz);
            else Assert.Equal(top, LaptopFrequencyKhz(point.Index) + point.OffsetKhz);
        }

        var shape = VfShapes.ShapeOf(curve, made, Step);
        Assert.Equal(VfShape.Limit(45000, 1000000), shape);
        Assert.Equal("offset +45 MHz, voltage limit 1000 mV", shape.Text());
        Assert.Equal("offset +45 MHz, voltage limit 900 mV", VfShape.Limit(45000, 900000).Text());
        // A limit between two points is taken at the one at or below it.
        Assert.Equal(made, VfShapes.LimitShape(curve, 45000, 1004999, Step));
        // No offset: only the limit is named.
        Assert.Equal("voltage limit 1000 mV", VfShapes.ShapeOf(curve, VfShapes.LimitShape(curve, 0, 1000000, Step), Step).Text());
        // At or above the top point it is the offset alone.
        Assert.Equal(VfShapes.OffsetShape(curve, 45000), VfShapes.LimitShape(curve, 45000, 1300000, Step));
        // Under the lowest changeable point there is nothing to take it at.
        var below = Assert.Throws<VfShapeException>(() => VfShapes.LimitShape(curve, 0, 455000, Step));
        Assert.Equal("no point of the V/F curve that can be changed is at or under 455 mV: the lowest is at 460 mV", below.Message);
    }

    [Fact]
    public void EveryOffsetAShapeMakesOnTheLaptopsCurveIsOnItsStep()
    {
        // every_offset_a_shape_makes_on_the_laptops_curve_is_on_its_step
        var curve = RealLaptop();
        foreach (var offset in new long[] { -90000, -15000, 0, 15000, 45000, 105000 })
        {
            for (var limitMv = 460L; limitMv <= 1240; limitMv += 5)
            {
                var made = VfShapes.LimitShape(curve, offset, limitMv * 1000, Step);
                Assert.All(made.Points, p => Assert.True(p.OffsetKhz % Step == 0, $"{offset} {limitMv} {p}"));
            }
        }

        // Flat from 900 mV with +45 MHz: the top sits 300 MHz lower, on a step.
        Assert.Equal(2250000 + 45000 - 2595000, VfShapes.LimitShape(curve, 45000, 900000, Step).Points[125].OffsetKhz);
    }

    [Fact]
    public void ALowVoltageLimitNeedsOffsetsOutsideTheLaptopsRange()
    {
        // a_low_voltage_limit_needs_offsets_outside_the_laptops_range: flat from 630 mV (point 18,
        // 540 MHz) asks the top point (2595 MHz) for -2055 MHz. The window does not judge it: the
        // service refuses it as out of range, and nothing is clamped here.
        var made = VfShapes.LimitShape(Laptop(), 0, 630000, Step);
        Assert.Equal(540000, LaptopFrequencyKhz(18));
        Assert.Equal(-2055000, made.Points[^1].OffsetKhz);
        Assert.Contains(made.Points, p => p.OffsetKhz < -990000);
    }

    [Fact]
    public void TheFlatStretchBringsItsOffsetsDownToTheStep()
    {
        // the_flat_stretch_brings_its_offsets_down_to_the_step: point 3 sits half a MHz above a
        // whole MHz, so that curve's step is 1 MHz; 0.5 MHz under is brought down to -1 MHz.
        var curve = Laptop();
        curve[3] = curve[3] with { FrequencyKhz = LaptopFrequencyKhz(2) + 500 };
        var made = VfShapes.LimitShape(curve, 0, LaptopVoltageUv(2), 1000);
        Assert.Equal(new VfOffset(3, -1000), made.Points[2]);

        // The step is the one passed in. On the real curve, flat from 900 mV with +45 MHz (2295 MHz),
        // point 73 (2265 MHz) needs +30 MHz exactly; read at 2285 MHz it needs +10 MHz, which a
        // step of 15 MHz brings down to 0 and a step of 1 MHz leaves as it is.
        var real = RealLaptop();
        Assert.Equal(new VfOffset(73, 30000), VfShapes.LimitShape(real, 45000, 900000, Step).Points[72]);
        real[73] = real[73] with { FrequencyKhz = 2265000 + 5000 + 15000 };
        Assert.Equal(new VfOffset(73, 0), VfShapes.LimitShape(real, 45000, 900000, Step).Points[72]);
        Assert.Equal(new VfOffset(73, 10000), VfShapes.LimitShape(real, 45000, 900000, 1000).Points[72]);
    }

    [Fact]
    public void AFlatStretchOfTheCurveItselfIsFoundAgainAtItsLastPoint()
    {
        // a_flat_stretch_of_the_curve_itself_is_found_again_at_its_last_point: points 40 to 42
        // have one frequency without offset.
        var curve = Laptop();
        foreach (var i in new[] { 41, 42 }) curve[i] = curve[i] with { FrequencyKhz = LaptopFrequencyKhz(40) };
        var made = VfShapes.LimitShape(curve, 30000, LaptopVoltageUv(40), Step);
        Assert.Equal(VfShape.Limit(30000, LaptopVoltageUv(42)), VfShapes.ShapeOf(curve, made, Step));
        Assert.Equal(made, VfShapes.LimitShape(curve, 30000, LaptopVoltageUv(42), Step));
    }

    [Fact]
    public void AnyOtherCurveIsNamedByHowManyPointsChanged()
    {
        // any_other_curve_is_named_by_how_many_points_changed
        var curve = Laptop();
        var odd = Offsets(126, i => i % 2 == 0 ? 15000 : 0);
        Assert.Equal(VfShape.Other(63), VfShapes.ShapeOf(curve, odd, Step));
        Assert.Equal("changed at 63 points", VfShapes.ShapeOf(curve, odd, Step).Text());
        // Offsets for other points are another curve, whatever they hold.
        Assert.Equal(VfShape.Other(5), VfShapes.ShapeOf(curve, Offsets(5, _ => 15000), Step));
        Assert.Equal("changed at 1 point", VfShape.Other(1).Text());
    }

    [Fact]
    public void AShapeIsMadeWithItsLimitAtTheVoltageOfItsPoint()
    {
        // a_shape_is_made_with_its_limit_at_the_voltage_of_its_point
        var curve = RealLaptop();
        // 905 mV is between the points at 900 mV and 910 mV.
        var made = VfShapes.MakeShape(curve, Shape(45000, 905000), Step);
        Assert.Equal(Shape(45000, 900000), made.Shape);
        Assert.Equal(VfShapes.LimitShape(curve, 45000, 900000, Step), made.Offsets);
        Assert.Equal("offset +45 MHz, voltage limit 900 mV", made.Text());
        // At or above the last point nothing is flat: no limit.
        var top = VfShapes.MakeShape(curve, Shape(45000, 1300000), Step);
        Assert.Equal(Shape(45000, null), top.Shape);
        Assert.Equal(VfShapes.OffsetShape(curve, 45000), top.Offsets);
        // No limit: the offset everywhere; 0 is the GPU's own curve.
        var own = VfShapes.MakeShape(curve, Shape(0, null), Step);
        Assert.True(own.Offsets!.IsOwn);
        Assert.Equal("the GPU's own curve", own.Text());
        var below = Assert.Throws<VfShapeException>(() => VfShapes.MakeShape(curve, Shape(0, 300000), Step));
        Assert.Equal("no point of the V/F curve that can be changed is at or under 300 mV: the lowest is at 460 mV", below.Message);
    }

    /// <summary>
    /// The curve <paramref name="curve"/> holding <paramref name="written"/>: each changeable point's
    /// offset. Its own frequency is as it was (the service shows the own frequency).
    /// </summary>
    private static List<VfPointNow> On(List<VfPointNow> curve, VfOffsets written) =>
        curve.Select(p => p.Editable ? p with { OffsetKhz = written.Points.Single(w => w.Index == p.Index).OffsetKhz } : p).ToList();

    [Fact]
    public void ALimitMadeOnOneDayKeepsItsNameWhileItsOffsetsStayThoughTheCurveMoves()
    {
        // a_limit_made_on_one_day_keeps_its_name_while_its_offsets_stay_though_the_curve_moves
        var dayOne = RealLaptop();
        var applied = VfShapes.MakeShape(dayOne, Shape(45000, 900000), Step);
        var written = applied.Offsets!;
        var now = On(dayOne, written);
        Assert.Equal(VfShape.Limit(45000, 900000), VfShapes.CurveName(now, written, applied, Step));

        // The next day 29 points from 925 mV up read a step higher, 14 between 470 mV and 775 mV a
        // step lower; the offsets in force are untouched.
        var dayTwo = dayOne.Select(p =>
        {
            var uv = p.VoltageUv!.Value;
            long shift = uv >= 925000 ? 15000 : uv is >= 470000 and <= 775000 && p.Index % 3 == 0 ? -15000 : 0;
            return p with { FrequencyKhz = p.FrequencyKhz + shift };
        }).ToList();
        var later = On(dayTwo, written);
        Assert.NotEqual(VfShape.Limit(45000, 900000), VfShapes.ShapeOf(later, written, Step));
        Assert.Equal(VfShape.Limit(45000, 900000), VfShapes.CurveName(later, written, applied, Step));
        // Made afresh that day, the same shape makes a flat top again.
        var again = VfShapes.MakeShape(dayTwo, Shape(45000, 900000), Step);
        Assert.Equal(VfShape.Limit(45000, 900000), VfShapes.ShapeOf(dayTwo, again.Offsets!, Step));
        // Offsets in force that are not the ones written are named by what they make; so are
        // points applied without a shape.
        var other = Offsets(126, _ => 15000);
        Assert.Equal(VfShape.Offset(15000), VfShapes.CurveName(later, other, applied, Step));
        Assert.Equal(VfShape.Offset(15000), VfShapes.CurveName(later, other, VfSetting.OfPoints(other), Step));
        Assert.Equal(VfShape.Offset(15000), VfShapes.CurveName(later, other, null, Step));
    }

    [Fact]
    public void WhatClientsAreShownNamesTheCurve()
    {
        // what_clients_are_shown_gives_the_curve_back (the name; the window has no curve to rebuild)
        var ten = new VfCurveInfo(Offsets(126, _ => 10000), null, RealLaptop(10000), null);
        Assert.Equal(VfShape.Offset(10000), ten.Name(Step));
        var made = VfShapes.MakeShape(RealLaptop(), Shape(45000, 905000), Step);
        var held = new VfCurveInfo(made.Offsets, made, On(RealLaptop(), made.Offsets!), 0);
        Assert.Equal(VfShape.Limit(45000, 900000), held.Name(Step));
        Assert.Null((held with { Offsets = null }).Name(Step));
    }

    [Fact]
    public void MillivoltsAreShownWithNoMoreDecimalsThanNeeded()
    {
        // millivolts_are_shown_with_no_more_decimals_than_needed
        Assert.Equal("900 mV", VfShapes.MillivoltsText(900000));
        Assert.Equal("706.25 mV", VfShapes.MillivoltsText(706250));
        Assert.Equal("1 mV", VfShapes.MillivoltsText(1000));
        Assert.Equal(("+45 MHz", "-30 MHz", "0 MHz"), (VfShapes.OffsetText(45000), VfShapes.OffsetText(-30000), VfShapes.OffsetText(0)));
    }

    // The development laptop's real curve.

    /// <summary>The 127 points of local/analysis/vf/read.txt: index, voltage in uV, frequency in kHz; every offset 0, the first point fixed.</summary>
    internal static readonly long[][] RealCurve =
    [
        [0, 450000, 210000], [1, 460000, 210000], [2, 465000, 210000], [3, 470000, 255000], [4, 475000, 285000],
        [5, 485000, 330000], [6, 490000, 375000], [7, 495000, 420000], [8, 500000, 450000], [9, 510000, 495000],
        [10, 515000, 525000], [11, 520000, 570000], [12, 525000, 615000], [13, 535000, 645000], [14, 540000, 690000],
        [15, 545000, 720000], [16, 550000, 750000], [17, 560000, 795000], [18, 565000, 825000], [19, 570000, 870000],
        [20, 575000, 900000], [21, 585000, 945000], [22, 590000, 975000], [23, 595000, 1005000], [24, 600000, 1050000],
        [25, 610000, 1080000], [26, 615000, 1110000], [27, 620000, 1140000], [28, 625000, 1170000], [29, 635000, 1215000],
        [30, 640000, 1245000], [31, 645000, 1275000], [32, 650000, 1305000], [33, 660000, 1335000], [34, 665000, 1365000],
        [35, 670000, 1395000], [36, 675000, 1425000], [37, 685000, 1455000], [38, 690000, 1470000], [39, 695000, 1500000],
        [40, 700000, 1530000], [41, 710000, 1545000], [42, 715000, 1575000], [43, 720000, 1605000], [44, 725000, 1620000],
        [45, 735000, 1650000], [46, 740000, 1665000], [47, 745000, 1695000], [48, 750000, 1710000], [49, 760000, 1725000],
        [50, 765000, 1755000], [51, 770000, 1770000], [52, 775000, 1800000], [53, 785000, 1815000], [54, 790000, 1830000],
        [55, 795000, 1860000], [56, 800000, 1890000], [57, 810000, 1920000], [58, 815000, 1935000], [59, 820000, 1965000],
        [60, 825000, 1995000], [61, 835000, 2010000], [62, 840000, 2040000], [63, 845000, 2055000], [64, 850000, 2085000],
        [65, 860000, 2100000], [66, 865000, 2130000], [67, 870000, 2145000], [68, 875000, 2160000], [69, 885000, 2190000],
        [70, 890000, 2205000], [71, 895000, 2220000], [72, 900000, 2250000], [73, 910000, 2265000], [74, 915000, 2280000],
        [75, 920000, 2295000], [76, 925000, 2310000], [77, 935000, 2340000], [78, 940000, 2355000], [79, 945000, 2370000],
        [80, 950000, 2400000], [81, 960000, 2415000], [82, 965000, 2430000], [83, 970000, 2445000], [84, 975000, 2445000],
        [85, 985000, 2460000], [86, 990000, 2475000], [87, 995000, 2490000], [88, 1000000, 2505000], [89, 1010000, 2505000],
        [90, 1015000, 2520000], [91, 1020000, 2535000], [92, 1025000, 2535000], [93, 1035000, 2550000], [94, 1040000, 2550000],
        [95, 1045000, 2565000], [96, 1050000, 2565000], [97, 1060000, 2580000], [98, 1065000, 2580000], [99, 1070000, 2580000],
        [100, 1075000, 2595000], [101, 1085000, 2595000], [102, 1090000, 2595000], [103, 1095000, 2595000], [104, 1100000, 2595000],
        [105, 1110000, 2595000], [106, 1115000, 2595000], [107, 1120000, 2595000], [108, 1125000, 2595000], [109, 1135000, 2595000],
        [110, 1140000, 2595000], [111, 1145000, 2595000], [112, 1150000, 2595000], [113, 1160000, 2595000], [114, 1165000, 2595000],
        [115, 1170000, 2595000], [116, 1175000, 2595000], [117, 1185000, 2595000], [118, 1190000, 2595000], [119, 1195000, 2595000],
        [120, 1200000, 2595000], [121, 1210000, 2595000], [122, 1215000, 2595000], [123, 1220000, 2595000], [124, 1225000, 2595000],
        [125, 1235000, 2595000], [126, 1240000, 2595000],
    ];

    [Fact]
    public void OnTheRealCurveAVoltageLimitOf900MvIsFoundAgain()
    {
        var curve = RealLaptop();
        Assert.Equal(127, curve.Count);
        var made = VfShapes.LimitShape(curve, 90000, 900000, Step);
        // Point 72 is 900 mV at 2250 MHz; above it every point ends at 2340 MHz.
        Assert.All(made.Points.Where(p => p.Index <= 72), p => Assert.Equal(90000, p.OffsetKhz));
        Assert.All(made.Points.Where(p => p.Index > 72), p => Assert.Equal(2340000, RealCurve[p.Index][2] + p.OffsetKhz));
        Assert.Equal(-255000, made.Points[^1].OffsetKhz);
        Assert.Equal(VfShape.Limit(90000, 900000), VfShapes.ShapeOf(curve, made, Step));
        Assert.Equal("offset +90 MHz, voltage limit 900 mV", VfShapes.ShapeOf(curve, made, Step).Text());
    }

    [Fact]
    public void OnTheRealCurveALimitInItsFlatTopIsTheOffsetAlone()
    {
        // From 1075 mV up the real curve is flat at 2595 MHz: a limit there changes nothing.
        var curve = RealLaptop();
        Assert.Equal(VfShapes.OffsetShape(curve, 45000), VfShapes.LimitShape(curve, 45000, 1100000, Step));
        Assert.Equal(VfShape.Offset(45000), VfShapes.ShapeOf(curve, VfShapes.LimitShape(curve, 45000, 1100000, Step), Step));
        // Just under it, the stretch of 2580 MHz from 1060 to 1070 mV is found at its last point.
        var made = VfShapes.LimitShape(curve, 45000, 1060000, Step);
        Assert.Equal(VfShape.Limit(45000, 1070000), VfShapes.ShapeOf(curve, made, Step));
    }
}
