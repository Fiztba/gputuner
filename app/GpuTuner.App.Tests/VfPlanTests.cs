using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The plan behind the Clocks page (<see cref="VfPlan"/>), pure, on the development laptop's real
/// curve: what it draws is what the service makes of the same two numbers; a point pulled by hand
/// takes along what is in its way; the core clock moves what was pulled, and the limit cuts it; the
/// curve never falls and the offsets stay in the range and on the step whatever is done; and a set
/// of offsets read back is the plan it came from. Also the part of the plane that is drawn
/// (<see cref="VfCurveModel.AxesOf"/>).
/// </summary>
public sealed class VfPlanTests
{
    private const long Step = FakeTuning.LaptopStepKhz;

    /// <summary>The changeable point at 900 mV (2250 MHz), counted from 0.</summary>
    private const int At900Mv = 71;

    private static readonly List<VfPointNow> Real =
        FakeTuning.RealCurve.Select(p => new VfPointNow(p[0], p[1], p[2], p[0] == 0 ? null : 0, p[0] != 0)).ToList();

    private static VfPlan Own(long step = Step) =>
        VfPlan.Own(VfShapes.Changeable(Real), step, -VfShapes.OffsetInSteps(1_000_000, step), VfShapes.OffsetInSteps(1_000_000, step));

    private static VfPlan Read(VfOffsets offsets, long step = Step) => VfPlan.From(Real, step, Own(step).Min, Own(step).Max, offsets);

    [Theory]
    [InlineData(15000)]
    [InlineData(1000)]
    public void TheCoreClockAndTheLimitAreWhatTheServiceMakesOfThem(long step)
    {
        foreach (var steps in new[] { -8, -1, 0, 1, 6, 20 })
        {
            var plan = Own(step).WithBase(steps * step);
            Assert.Equal(VfShapes.OffsetShape(Real, steps * step), plan.Offsets);
            Assert.Equal(VfSetting.OfShape(new VfShapeSetting(steps * step, null)), plan.Setting);
            for (var i = plan.LowestLimit; i < plan.Last; i++)
            {
                var limited = plan.WithLimit(i);
                var uv = plan.Points[i].VoltageUv!.Value;
                Assert.Equal((i, uv), (limited.Limit, limited.LimitUv));
                Assert.Equal(VfShapes.LimitShape(Real, steps * step, uv, step), limited.Offsets);
                Assert.Equal(VfSetting.OfShape(new VfShapeSetting(steps * step, uv)), limited.Setting);
                Assert.All(limited.Offsets.Points, point => Assert.InRange(point.OffsetKhz, plan.Min, plan.Max));
            }
        }
    }

    [Fact]
    public void TheLimitGoesNoLowerThanTheRangeAllows()
    {
        // 720 mV, 1605 MHz: the top at 2595 MHz comes down by 990. One lower would need 1005.
        Assert.Equal(720_000, Own().WithLimit(0).LimitUv);
        Assert.Equal(-990_000, Own().WithLimit(0).OffsetAt(Own().Last));
        Assert.Equal(700_000, Own().WithBase(90_000).WithLimit(0).LimitUv);
        // The last point is no limit, and so is anything after it.
        Assert.False(Own().WithLimit(500).HasLimit);
        Assert.Null(Own().WithLimit(500).LimitUv);
        // Points that cannot be moved at all: the only limit there is is none to speak of, at the curve's top.
        var fixedCurve = VfPlan.Own(VfShapes.Changeable(Real), Step, 0, 0);
        Assert.Equal(1_075_000, fixedCurve.WithLimit(0).LimitUv);
        Assert.True(fixedCurve.WithLimit(0).Offsets.IsOwn);
    }

    [Fact]
    public void APulledPointTakesAlongWhatIsInItsWay()
    {
        // 900 mV up by 45 MHz to 2295: 910 mV (2265) and 915 mV (2280) come along, 920 mV (2295) is there already.
        var up = Own().WithPoint(At900Mv, 45_000);
        Assert.Equal([45_000L, 30_000L, 15_000L, 0L], Enumerable.Range(At900Mv, 4).Select(up.OffsetAt));
        Assert.Equal(3, up.Offsets.Changed);
        Assert.True(up.IsCustom);
        Assert.Equal(VfSetting.OfPoints(up.Offsets), up.Setting);

        // Down by 45 MHz to 2205: 895 mV (2220) comes along, 890 mV (2205) is there already.
        var down = Own().WithPoint(At900Mv, -45_000);
        Assert.Equal([0L, -15_000L, -45_000L, 0L], Enumerable.Range(At900Mv - 2, 4).Select(down.OffsetAt));

        // To the nearest step, and no further than the range.
        Assert.Equal(15_000, Own().WithPoint(At900Mv, 8_000).OffsetAt(At900Mv));
        Assert.Equal(990_000, Own().WithPoint(At900Mv, 50_000_000).OffsetAt(At900Mv));
        Assert.Equal(-990_000, Own().WithPoint(At900Mv, -50_000_000).OffsetAt(At900Mv));
        // Pulled back to where it was, nothing is left of it.
        Assert.False(Own().WithPoint(At900Mv, 0).IsCustom);
    }

    [Fact]
    public void TheCoreClockMovesWhatWasPulledAndTheLimitCutsIt()
    {
        var pulled = Own().WithPoint(At900Mv, 45_000).WithBase(30_000);
        Assert.Equal((75_000L, 30_000L), (pulled.OffsetAt(At900Mv), pulled.OffsetAt(At900Mv - 1)));
        Assert.Equal(2_325_000, pulled.FrequencyAt(At900Mv));

        // A limit above it leaves it; one at it holds the curve at its frequency; one under it hides it.
        Assert.True(pulled.WithLimit(At900Mv + 20).IsCustom);
        var at = pulled.WithLimit(At900Mv);
        Assert.True(at.IsCustom);
        Assert.All(Enumerable.Range(At900Mv, at.Last - At900Mv + 1), i => Assert.Equal(2_325_000, at.FrequencyAt(i)));
        var under = pulled.WithLimit(At900Mv - 10);
        Assert.False(under.IsCustom);
        Assert.Equal(VfSetting.OfShape(new VfShapeSetting(30_000, under.LimitUv)), under.Setting);

        // A point on the flat part hangs on the limit's own.
        var flat = Own().WithLimit(At900Mv).WithPoint(At900Mv + 30, 30_000);
        Assert.Equal((At900Mv, 30_000L), (flat.Limit, flat.OffsetAt(At900Mv)));
        Assert.Equal(2_280_000, flat.FrequencyAt(flat.Last));

        // Without what was pulled, the core clock and the limit are left.
        Assert.Equal(Own().WithBase(30_000).WithLimit(At900Mv), at.WithoutHand());
    }

    [Theory]
    [InlineData(15000)]
    [InlineData(1000)]
    public void WhateverIsDoneTheCurveNeverFallsAndIsReadBackAsItIs(long step)
    {
        var chance = new Random(69);
        for (var round = 0; round < 200; round++)
        {
            var plan = Own(step);
            for (var act = 0; act < 8; act++)
            {
                plan = chance.Next(4) switch
                {
                    0 => plan.WithBase(chance.Next(-20, 21) * step),
                    1 => plan.WithLimit(chance.Next(0, plan.Last + 1)),
                    _ => plan.WithPoint(chance.Next(0, plan.Last + 1), chance.Next(-300_000, 300_001)),
                };
            }

            // Kept in the range by the plan itself, wherever its limit still can be (the service judges the rest).
            var offsets = plan.Offsets;
            if (plan.Limit >= plan.LowestLimit) Assert.All(offsets.Points, point => Assert.InRange(point.OffsetKhz, plan.Min, plan.Max));
            Assert.All(offsets.Points, point => Assert.True(VfShapes.IsOnStep(point.OffsetKhz, step)));
            var frequencies = Enumerable.Range(0, plan.Last + 1).Select(i => plan.FrequencyAt(i)!.Value).ToList();
            Assert.All(frequencies.Zip(frequencies.Skip(1)), pair => Assert.True(pair.Second >= pair.First, $"round {round}: {pair.First} before {pair.Second}"));

            Assert.Equal(offsets, Read(offsets, step).Offsets);
        }
    }

    [Fact]
    public void OffsetsAreReadAsTheTwoNumbersWhereTheyAreThem()
    {
        Assert.Equal(Own(), Read(VfShapes.OffsetShape(Real, 0)));
        Assert.Equal(Own().WithBase(45_000), Read(VfShapes.OffsetShape(Real, 45_000)));
        Assert.Equal(Own().WithBase(45_000).WithLimit(At900Mv), Read(VfShapes.LimitShape(Real, 45_000, 900_000, Step)));

        // One pulled by hand, with a limit: the core clock is what most points have, the limit is found, the rest is by hand.
        var custom = Own().WithBase(45_000).WithPoint(At900Mv - 20, 90_000).WithLimit(At900Mv);
        var read = Read(custom.Offsets);
        Assert.Equal((45_000L, At900Mv, true), (read.Base, read.Limit, read.IsCustom));
        Assert.Equal(custom, read);

        // The shape it was applied from says it where the offsets no longer do.
        var shape = VfPlan.From(Real, Step, Own().Min, Own().Max, VfShapes.OffsetShape(Real, 15_000), new VfShapeSetting(90_000, 905_000));
        Assert.Equal(Own().WithBase(90_000).WithLimit(At900Mv), shape);
    }

    [Fact]
    public void AnOffsetOffTheStepStaysUntilAPointIsPulled()
    {
        var elsewhere = Read(VfShapes.OffsetShape(Real, 10_000));
        Assert.Equal((10_000L, false), (elsewhere.Base, elsewhere.IsCustom));
        var pulled = elsewhere.WithPoint(At900Mv, 45_000);
        Assert.Equal((15_000L, 45_000L), (pulled.Base, pulled.OffsetAt(At900Mv)));
        Assert.All(pulled.Offsets.Points, point => Assert.True(VfShapes.IsOnStep(point.OffsetKhz, Step)));
    }

    [Fact]
    public void ACurveWithoutPointsHasAPlanThatChangesNothing()
    {
        var none = VfPlan.From([], Step, 0, 0, null);
        Assert.Equal((0L, false, 0), (none.Base, none.HasLimit, none.LowestLimit));
        Assert.Equal(none, none.WithPoint(0, 15_000));
        Assert.Equal(none, none.WithBase(15_000).WithLimit(3));
    }

    [Fact]
    public void ThePlaneIsThePartTheGpuWorksIn()
    {
        static List<(double, double)> Drawn(VfPlan plan) =>
            plan.Points.Select((point, i) => (point.VoltageUv!.Value / 1000.0, plan.FrequencyAt(i)!.Value / 1000.0)).ToList();
        var own = Drawn(Own());

        // From 600 mV, where the GPU's own curve is at four tenths of its top, to 1100, just above where it reaches it.
        Assert.Equal(new VfAxes(600, 1100, 1000, 2800), VfCurveModel.AxesOf(own, own, null));
        // It does not jump about under a slider: +90 MHz has room in it.
        Assert.Equal(new VfAxes(600, 1100, 1000, 2800), VfCurveModel.AxesOf(own, Drawn(Own().WithBase(90_000)), null));
        // It grows where the curve needs it, upward and downward, and for a limit outside it.
        Assert.Equal(new VfAxes(600, 1100, 1000, 3050), VfCurveModel.AxesOf(own, Drawn(Own().WithBase(300_000)), null));
        Assert.Equal(new VfAxes(600, 1100, 500, 2800), VfCurveModel.AxesOf(own, Drawn(Own().WithBase(-300_000)), null));
        Assert.Equal(new VfAxes(500, 1100, 0, 2800), VfCurveModel.AxesOf(own, own, 580));
        Assert.Equal(new VfAxes(600, 1200, 1000, 2800), VfCurveModel.AxesOf(own, own, 1150));
        // Too few points to draw.
        Assert.Equal(new VfAxes(0, 100, 0, 500), VfCurveModel.AxesOf([], [], null));
    }
}
