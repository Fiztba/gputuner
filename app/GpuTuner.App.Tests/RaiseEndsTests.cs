using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>The sliders' ends of rule 1: 1.5 times the factory maximum, in exact integer arithmetic.</summary>
public sealed class RaiseEndsTests
{
    [Fact]
    public void TheDevelopmentLaptopsEndsAre262W283AAnd18Point7A()
    {
        var power = RaiseEnds.PowerEndMw(175000);
        Assert.Equal(262000, power);
        Assert.Equal(283000, RaiseEnds.CurrentEndMa(189000, power, 175000));
        Assert.Equal(18700, RaiseEnds.CurrentEndMa(12434, power, 175000));
        Assert.Equal("262 W", Format.LimitWatts(power));
        Assert.Equal("283.0 A", Format.Amperes(283000));
        Assert.Equal("18.7 A", Format.Amperes(18700));
    }

    [Theory]
    [InlineData(140000L, 210000L)]
    [InlineData(175001L, 262000L)] // 262.5015 W: the highest whole watt within it
    [InlineData(175667L, 263000L)] // 263.5005 W
    [InlineData(1000L, 0L)] // 1.5 W: no whole watt above 1 W fits within it
    public void ThePowerEndIsTheHighestWholeWattWithinOneAndAHalfTimes(long factory, long expected)
    {
        var end = RaiseEnds.PowerEndMw(factory);
        if (expected <= factory) Assert.Null(end);
        else Assert.Equal(expected, end);
    }

    [Theory]
    [InlineData(null)]
    [InlineData(0L)]
    [InlineData(-175000L)]
    [InlineData(1L)]
    [InlineData(1333L)]
    [InlineData(long.MaxValue)]
    public void AMissingZeroOddOrOverflowingPowerMaximumHasNoEnd(long? factory) =>
        Assert.Null(RaiseEnds.PowerEndMw(factory));

    [Fact]
    public void AnOddFactoryMaximumStillGivesAnEndAboveIt()
    {
        // 3001 mW: 4.5015 W, so the end is 4 W.
        Assert.Equal(4000, RaiseEnds.PowerEndMw(3001));
        // A current rounds up to the next 0.1 A: 1001 * 4000 / 3001 is 1334.2 mA, so 1.4 A.
        Assert.Equal(1400, RaiseEnds.CurrentEndMa(1001, 4000, 3001));
    }

    [Theory]
    [InlineData(null, 262000L, 175000L)]
    [InlineData(0L, 262000L, 175000L)]
    [InlineData(189000L, null, 175000L)]
    [InlineData(189000L, 262000L, null)]
    [InlineData(189000L, 262000L, 0L)]
    [InlineData(189000L, 0L, 175000L)]
    [InlineData(long.MaxValue, long.MaxValue, 1L)]
    public void AMissingZeroOrOverflowingCurrentHasNoEnd(long? factory, long? powerEnd, long? powerFactory) =>
        Assert.Null(RaiseEnds.CurrentEndMa(factory, powerEnd, powerFactory));

    [Fact]
    public void TheRangeReachesTheEndAndKeepsTheMaximumInForce()
    {
        var control = new ControlInfo(
            ControlId.PowerLimit, CapabilityState.Available, "milliwatts", 35000, 175000, 1000, 175000, null, false, null);
        var range = LimitRange.From(control, "milliwatts", 262000)!.Value;
        Assert.Equal(262000, range.Top);
        Assert.Equal(175000, range.InForce);
        Assert.True(range.WouldRaise(176000));
        Assert.False(range.WouldRaise(175000));
        // An end below what is in force counts for nothing.
        Assert.Equal(175000, LimitRange.From(control, "milliwatts", 150000)!.Value.Top);
    }
}
