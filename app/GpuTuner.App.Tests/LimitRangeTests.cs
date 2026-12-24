using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Which values a limit's slider offers, and how its values are named and carried: the parts
/// of the limit rows that need no service.
/// </summary>
public sealed class LimitRangeTests
{
    private static ControlInfo Control(
        long? min, long? max, long? step, long? ceiling = null, string unit = ControlUnits.Milliamperes,
        ControlId id = ControlId.InputCurrentLimit) =>
        new(id, CapabilityState.Available, unit, min, max, step, Current: max, Applied: null,
            ReduceOnly: false, Note: null, Ceiling: ceiling);

    private static LimitRange Range(long? min, long? max, long? step, long? ceiling = null) =>
        LimitRange.From(Control(min, max, step, ceiling), ControlUnits.Milliamperes)!.Value;

    [Theory]
    // The power limit on a whole-watt grid: every whole watt is offered.
    [InlineData(35000, 140000, 1000, 80400, 80000)]
    [InlineData(35000, 140000, 1000, 80500, 80000)]   // a tie goes to the lower value
    [InlineData(35000, 140000, 1000, 80501, 81000)]
    [InlineData(35000, 140000, 1000, 10, 35000)]       // never below the minimum
    [InlineData(35000, 140000, 1000, 999999, 140000)]  // never above the top
    // The input current with a maximum off the tenth-of-an-ampere grid (12.434 A): the
    // maximum itself is offered, as are the tenths below it.
    [InlineData(1000, 12434, 100, 12434, 12434)]
    [InlineData(1000, 12434, 100, 12420, 12434)]
    [InlineData(1000, 12434, 100, 12410, 12400)]
    [InlineData(1000, 12434, 100, 12300, 12300)]
    // A minimum off the grid (1 mA): it is offered, and so is every tenth above it.
    [InlineData(1, 189000, 100, 1, 1)]
    [InlineData(1, 189000, 100, 40, 1)]
    [InlineData(1, 189000, 100, 60, 100)]
    [InlineData(1, 189000, 100, 189000, 189000)]
    public void TheSliderOffersTheEndsAndEveryMultipleOfTheStepBetweenThem(
        long min, long max, long step, long asked, long offered)
    {
        Assert.Equal(offered, Range(min, max, step).Snap(asked));
    }

    [Fact]
    public void ACeilingAboveTheFactoryMaximumExtendsTheSliderAndIsOfferedAsItIs()
    {
        var range = Range(35000, 140000, 1000, ceiling: 150000);
        Assert.Equal(150000, range.Top);
        Assert.Equal(140000, range.Max);
        Assert.True(range.HasRaise);
        Assert.Equal(145000, range.Snap(145200));
        Assert.Equal(150000, range.Snap(151000));
        Assert.True(range.IsAbove(141000));
        Assert.False(range.IsAbove(140000));
        // The coloured stretch runs from the factory maximum to the ceiling, as shares of the track.
        Assert.Equal((double)(105000m / 115000m), range.CautionFrom);
        Assert.Equal(1, range.CautionTo);

        // A ceiling off the grid is offered as it is, and so is the factory maximum on the way.
        var current = Range(1000, 12434, 100, ceiling: 13050);
        Assert.Equal(13050, current.Snap(13040));
        Assert.Equal(13000, current.Snap(13020));
        Assert.Equal(12434, current.Snap(12440));
        Assert.Equal(12500, current.Snap(12480));

        // A ceiling at or below the factory maximum changes nothing.
        Assert.False(Range(35000, 140000, 1000, ceiling: 140000).HasRaise);
        Assert.Equal(140000, Range(35000, 140000, 1000, ceiling: 100000).Top);
        Assert.Equal(1, Range(35000, 140000, 1000).CautionFrom);
    }

    [Fact]
    public void ARangeThatCannotBeOfferedIsNone()
    {
        Assert.Null(LimitRange.From(null, ControlUnits.Milliamperes));
        Assert.Null(LimitRange.From(Control(null, 140000, 1000), ControlUnits.Milliamperes));
        Assert.Null(LimitRange.From(Control(35000, null, 1000), ControlUnits.Milliamperes));
        Assert.Null(LimitRange.From(Control(35000, 140000, null), ControlUnits.Milliamperes));
        Assert.Null(LimitRange.From(Control(35000, 140000, 0), ControlUnits.Milliamperes));
        Assert.Null(LimitRange.From(Control(35000, 140000, -100), ControlUnits.Milliamperes));
        Assert.Null(LimitRange.From(Control(140001, 140000, 1000), ControlUnits.Milliamperes));
        // In a unit the row does not show.
        Assert.Null(LimitRange.From(Control(35000, 140000, 1000), ControlUnits.Milliwatts));
        // One value is still a range.
        Assert.Equal(80000, LimitRange.From(Control(80000, 80000, 1000), ControlUnits.Milliamperes)!.Value.Snap(1));
    }

    [Fact]
    public void EndsFarApartDoNotOverflowAndAPositionThatIsNotANumberIsIgnored()
    {
        var wide = Range(long.MinValue + 1, long.MaxValue - 1, 1_000_000_000_000);
        Assert.Equal(long.MaxValue - 1, wide.Snap(long.MaxValue));
        Assert.Equal(long.MinValue + 1, wide.Snap(long.MinValue));
        Assert.Equal(0, wide.Snap(1));
        Assert.Equal(long.MaxValue - 1, wide.SnapPosition(double.MaxValue));
        Assert.Equal(long.MinValue + 1, wide.SnapPosition(double.MinValue));
        Assert.InRange(wide.CautionFrom, 1, 1);

        var range = Range(1000, 12434, 100);
        Assert.Null(range.SnapPosition(double.NaN));
        Assert.Null(range.SnapPosition(double.PositiveInfinity));
        Assert.Null(range.SnapPosition(double.NegativeInfinity));
        Assert.Equal(12400, range.SnapPosition(12401.7));
        Assert.Equal(1000, range.SnapPosition(-5));
    }

    [Fact]
    public void ValuesAreShownWithTheirUnitAndNoMoreDigitsThanTheyHave()
    {
        Assert.Equal("175 W", LimitKinds.Power.Show(175000));
        Assert.Equal("175.5 W", LimitKinds.Power.Show(175500));
        Assert.Equal("0.001 W", LimitKinds.Envelope.Show(1));
        Assert.Equal("189.0 A", LimitKinds.CoreRail.Show(189000));
        Assert.Equal("12.434 A", LimitKinds.Input.Show(12434));
        Assert.Equal("0.001 A", LimitKinds.MemoryRail.Show(1));
        Assert.Equal("80 °C", LimitKinds.Temp.Show(80000));
        Assert.Equal("n/a", LimitKinds.Power.Show(null));
        // What the memory clock is changed by, in MHz with its sign; no change has one too.
        Assert.Equal("+150 MHz", LimitKinds.MemClockOffset.Show(150000));
        Assert.Equal("-200 MHz", LimitKinds.MemClockOffset.Show(-200000));
        Assert.Equal("+0 MHz", LimitKinds.MemClockOffset.Show(0));
        Assert.Equal("+6000 MHz", LimitKinds.MemClockOffset.Show(6000000));
        Assert.Equal("-2000 MHz", LimitKinds.MemClockOffset.Show(-2000000));
        Assert.Equal("+1 MHz", LimitKinds.MemClockOffset.Show(1000));
        Assert.Equal("+150.5 MHz", LimitKinds.MemClockOffset.Show(150500));
        Assert.Equal("n/a", LimitKinds.MemClockOffset.Show(null));

        // The names are the command line's; the memory clock's is other tuning programs' (the owner, 2026-12-21).
        Assert.Equal(
            ["Power limit", "Core rail current limit", "Input current limit", "Memory rail current limit", "Platform power budget",
             "Memory clock"],
            LimitKinds.Rows.Select(kind => kind.Heading));
        Assert.Equal("memory_clock_offset_khz", LimitKinds.MemClockOffset.Key);
        Assert.Equal(LimitKinds.MemClockOffset, LimitKinds.Row(ControlId.MemClockOffset));
        // It rests at 0, and none of the raise applies to it; the limits have no such value.
        Assert.Equal(0, LimitKinds.MemClockOffset.Neutral);
        Assert.Null(LimitKinds.Power.Neutral);
        Assert.False(LimitKinds.MemClockOffset.Raisable);
        Assert.Equal("the GPU temperature limit", LimitKinds.Temp.InSentence);
        Assert.Equal(
            [ControlId.PowerLimit, ControlId.CoreRailCurrentLimit, ControlId.InputCurrentLimit],
            LimitKinds.All.Where(kind => kind.Raisable).Select(kind => kind.Id));
    }

    [Fact]
    public void ValuesTravelByTheirWireNamesAndNothingIsLostOrWrittenTwice()
    {
        var values = LimitValues.Make([(LimitKinds.Temp, 80000), (LimitKinds.Power, 145000), (LimitKinds.Input, 12434)]);
        Assert.Equal(80000, values.GpuTempLimitMc);
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":80000,\"power_limit_mw\":145000,\"input_current_limit_ma\":12434}",
            System.Text.Json.JsonSerializer.Serialize(values, JsonOptions.Wire));
        Assert.Equal(145000, LimitValues.Get(values, LimitKinds.Power));
        Assert.Null(LimitValues.Get(values, LimitKinds.CoreRail));
        Assert.Equal(
            [(LimitKinds.Temp, 80000L), (LimitKinds.Power, 145000L), (LimitKinds.Input, 12434L)],
            LimitValues.Known(values));
        Assert.False(LimitValues.HasUnknown(values));

        // Read from the wire as a newer service sends it, with a field this window does not know.
        var read = System.Text.Json.JsonSerializer.Deserialize<TuningValues>(
            "{\"platform_envelope_mw\":300000,\"fan_speed_percent\":60}", JsonOptions.Wire)!;
        Assert.Equal([(LimitKinds.Envelope, 300000L)], LimitValues.Known(read));
        Assert.True(LimitValues.HasUnknown(read));
        // The memory clock offset is known: signed, and below zero too.
        var offset = System.Text.Json.JsonSerializer.Deserialize<TuningValues>(
            "{\"platform_envelope_mw\":300000,\"memory_clock_offset_khz\":-200000}", JsonOptions.Wire)!;
        Assert.Equal([(LimitKinds.Envelope, 300000L), (LimitKinds.MemClockOffset, -200000L)], LimitValues.Known(offset));
        Assert.False(LimitValues.HasUnknown(offset));
        Assert.Equal(
            "{\"memory_clock_offset_khz\":-200000}",
            System.Text.Json.JsonSerializer.Serialize(LimitValues.Make([(LimitKinds.MemClockOffset, -200000)]), JsonOptions.Wire));
        Assert.True(LimitValues.IsEmpty(new TuningValues()));
        Assert.True(LimitValues.IsEmpty(null));
    }
}
