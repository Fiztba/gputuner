using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The input current a power limit needs (the owner's item 4): the factory input current maximum
/// times the power limit as its slider stands, over the factory power maximum, to the nearest
/// tenth of an ampere; the attention look while the input current chosen lies below it, compared
/// exactly in milliamperes and milliwatts; nothing where it cannot be worked out.
/// </summary>
public sealed class CurrentEstimateTests
{
    [Theory]
    // The owner's numbers: 12.434 A x 250 W / 175 W = 17.762... A.
    [InlineData(250000, 175000, 12434, "250 W needs about 17.8 A")]
    [InlineData(150000, 175000, 12434, "150 W needs about 10.7 A")]
    // The factory pair itself.
    [InlineData(175000, 175000, 12434, "175 W needs about 12.4 A")]
    [InlineData(0, 175000, 12434, "0 W needs about 0.0 A")]
    public void TheFigureIsTheProportionToTheNearestTenth(long power, long powerMax, long inputMax, string text)
    {
        var needed = CurrentEstimate.NeededMa(power, powerMax, inputMax);
        Assert.NotNull(needed);
        Assert.Equal(text, CurrentEstimate.Text(power, needed.Value));
    }

    [Fact]
    public void TheArithmeticIsExact()
    {
        Assert.Equal(12434m * 250000m / 175000m, CurrentEstimate.NeededMa(250000, 175000, 12434));
        Assert.Equal(12434m, CurrentEstimate.NeededMa(175000, 175000, 12434));
        // A tenth that lies exactly half way is rounded up, never to the even neighbour.
        Assert.Equal("10.3 A", CurrentEstimate.Amperes(10250m));
        Assert.Equal("10.4 A", CurrentEstimate.Amperes(10350m));
    }

    [Theory]
    [InlineData(null, 175000L, 12434L)]
    [InlineData(250000L, null, 12434L)]
    [InlineData(250000L, 175000L, null)]
    [InlineData(250000L, 0L, 12434L)]
    [InlineData(250000L, -5L, 12434L)]
    [InlineData(250000L, 175000L, 0L)]
    public void NothingWhereItCannotBeWorkedOut(long? power, long? powerMax, long? inputMax) =>
        Assert.Null(CurrentEstimate.NeededMa(power, powerMax, inputMax));

    [Fact]
    public void TheAttentionLookComparesExactlyAndNotTheRoundedText()
    {
        // 250 W needs 17762.857... mA.
        Assert.True(CurrentEstimate.IsShort(12434, 250000, 175000, 12434));
        Assert.True(CurrentEstimate.IsShort(17762, 250000, 175000, 12434));
        Assert.False(CurrentEstimate.IsShort(17763, 250000, 175000, 12434));
        // The text says 17.8 A, yet 17.8 A is enough and 17.7 A is not.
        Assert.False(CurrentEstimate.IsShort(17800, 250000, 175000, 12434));
        Assert.True(CurrentEstimate.IsShort(17700, 250000, 175000, 12434));
        // The factory pair: no attention.
        Assert.False(CurrentEstimate.IsShort(12434, 175000, 175000, 12434));
        // Large values do not overflow.
        Assert.True(CurrentEstimate.IsShort(long.MaxValue / 2, long.MaxValue, long.MaxValue, long.MaxValue));
        Assert.False(CurrentEstimate.IsShort(1, 1, 0, 1));
    }

    [Fact]
    public void TheExplanationIsOneSentenceThatNamesTheEstimateAndThePair()
    {
        var text = CurrentEstimate.Explanation(175000, 12434);
        Assert.Equal(
            "The current shown for a power limit is an estimate, worked out from the firmware's own pair of " +
            "maxima (175 W and 12.434 A); the real draw depends on the input voltage, which is not read.",
            text);
        Assert.Single(DesignRules.Sentences(text));
    }

    /// <summary>
    /// A power limit with a factory maximum of 175 W and a ceiling of 260 W, and an input current
    /// limit that can be set, with a factory maximum of 12.434 A and a ceiling of 18 A.
    /// </summary>
    internal static void Stage(TuningSession s, string inputState = "available", long? inputMax = 12434, long powerMax = 175000)
    {
        s.Tuning.ServeLimits();
        s.Tuning.LimitControl("power_limit", c =>
        {
            c["state"] = "available";
            c["min"] = 35000;
            c["max"] = powerMax;
            c["ceiling"] = 260000;
            c["step"] = 1000;
            c["current"] = 175000;
            c["applied"] = null;
            c["note"] = null;
        });
        s.Tuning.AddControl(new JsonObject
        {
            ["id"] = "input_current_limit", ["state"] = inputState, ["unit"] = "milliamperes",
            ["min"] = 1000, ["max"] = inputMax, ["step"] = 100, ["current"] = 12434, ["applied"] = null,
            ["reduce_only"] = false, ["ceiling"] = 18000, ["note"] = null,
            ["reason"] = inputState == "unavailable" ? "not offered by this driver" : null,
        });
    }

    private static Task<(string Text, bool Short, string Note)> Hint(TuningSession session) => session.Ui.Run(() =>
    {
        var input = session.Card.Limits.Single(r => r.Id == ControlId.InputCurrentLimit);
        return (input.HintText, input.HintIsShort, session.Card.EstimateNote);
    });

    [Fact]
    public async Task TheInputCurrentRowFollowsThePowerSliderAsItStands()
    {
        await using var session = await TuningSession.StartAsync(s => Stage(s));

        // The factory pair: the figure, no attention.
        Assert.Equal(("175 W needs about 12.4 A", false, CurrentEstimate.Explanation(175000, 12434)), await Hint(session));

        // The power slider moved above the factory maximum; nothing applied yet.
        Assert.Equal(250000, await session.MoveLimit(ControlId.PowerLimit, 250000));
        Assert.Equal(("250 W needs about 17.8 A", true, CurrentEstimate.Explanation(175000, 12434)), await Hint(session));

        // The input current moved up: 17.7 A is still short, 17.8 A is enough.
        Assert.Equal(17700, await session.MoveLimit(ControlId.InputCurrentLimit, 17700));
        Assert.True((await Hint(session)).Short);
        Assert.Equal(17800, await session.MoveLimit(ControlId.InputCurrentLimit, 17800));
        Assert.Equal(("250 W needs about 17.8 A", false, CurrentEstimate.Explanation(175000, 12434)), await Hint(session));

        // Lower power: the figure follows.
        Assert.Equal(150000, await session.MoveLimit(ControlId.PowerLimit, 150000));
        Assert.Equal("150 W needs about 10.7 A", (await Hint(session)).Text);
        Assert.False((await Hint(session)).Short);
        // Only the input current row has the figure.
        Assert.All(await session.Ui.Run(() => session.Card.Limits.Where(r => r.Id != ControlId.InputCurrentLimit).Select(r => r.HintText).ToList()), Assert.Empty);
    }

    [Theory]
    [InlineData("unavailable", 12434L, 175000L)]
    [InlineData("available", null, 175000L)]
    [InlineData("available", 12434L, 0L)]
    public async Task NothingIsShownWhenAControlIsUnavailableOrHasNoFactoryMaximum(string inputState, long? inputMax, long powerMax)
    {
        await using var session = await TuningSession.StartAsync(s => Stage(s, inputState, inputMax, powerMax));

        Assert.Equal(("", false, ""), await Hint(session));
    }

    [Fact]
    public async Task NothingIsShownWithoutAPowerLimit()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            Stage(s);
            s.Tuning.LimitControl("power_limit", c => { c["state"] = "unavailable"; c["reason"] = "not offered"; });
        });

        Assert.Equal(("", false, ""), await Hint(session));
    }
}
