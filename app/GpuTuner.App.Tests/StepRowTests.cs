using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The rows of the Clocks page (<see cref="StepRowViewModel"/>): what may be typed into their
/// boxes and what it becomes, the steps, the way back to nothing changed, and what the sliders
/// span. Against the fake service, with the laptop's real curve and the example's memory clock.
/// </summary>
public sealed class StepRowTests
{
    private static Task<TuningSession> StartAsync() => TuningSession.StartAsync(s =>
    {
        s.Tuning.ServeLimits();
        s.Tuning.ServeVfCurve();
    });

    private static Task<T> Clocks<T>(TuningSession session, Func<ClocksViewModel, T> read) => session.Ui.Run(() => read(session.Card.Clocks));

    [Fact]
    public async Task WhatIsTypedIsTakenWithOrWithoutItsUnitAndLandsOnAStep()
    {
        await using var session = await StartAsync();
        (bool Taken, string Shown) Type(StepRowViewModel row, string typed) => (row.Type(typed), row.ValueText);

        await session.Ui.Run(() =>
        {
            var core = session.Card.Clocks.CoreClock;
            Assert.Equal((true, "+90 MHz"), Type(core, "90"));
            Assert.Equal((true, "+45 MHz"), Type(core, "+45 MHz"));
            Assert.Equal((true, "-30 MHz"), Type(core, " -30mhz "));
            // To the nearest step of the curve, and no further than its range.
            Assert.Equal((true, "+105 MHz"), Type(core, "100"));
            Assert.Equal((true, "+105 MHz"), Type(core, "99,5"));
            Assert.Equal((true, "+990 MHz"), Type(core, "5000"));
            // Nothing at all is no change.
            Assert.Equal((true, "+0 MHz"), Type(core, ""));
            // No number: what is there stays.
            Type(core, "60");
            foreach (var typed in new[] { "abc", "1e3", "12 34", "1,000.5", "NaN", "900 mV", "99999999" }) Assert.Equal((false, "+60 MHz"), Type(core, typed));

            var limit = session.Card.Clocks.VoltageLimit;
            Assert.Equal((true, "900 mV"), Type(limit, "900"));
            // The last point at or under what is typed, as the service takes it, and the lowest possible under all.
            Assert.Equal((true, "900 mV"), Type(limit, "909 mV"));
            Assert.Equal((true, "710 mV"), Type(limit, "300"));
            Assert.Equal((false, "710 mV"), Type(limit, "high"));
            Assert.Equal((true, VfText.NoLimit), Type(limit, "none"));
            Type(limit, "850");
            Assert.Equal((true, VfText.NoLimit), Type(limit, "no limit"));
            Type(limit, "850");
            Assert.Equal((true, VfText.NoLimit), Type(limit, " "));

            // The memory clock takes any whole MHz of its range.
            var memory = session.Card.Clocks.MemoryClock;
            Assert.Equal((true, "+613 MHz"), Type(memory, "613"));
            Assert.Equal((true, "-200 MHz"), Type(memory, "-200"));
            Assert.Equal((true, "+6000 MHz"), Type(memory, "9000"));
            Assert.Equal((false, "+6000 MHz"), Type(memory, "fast"));
            Assert.Equal((true, "+0 MHz"), Type(memory, "0"));
        });
    }

    [Fact]
    public async Task WhileItIsTypedOnlyAValueThatCanBeSetIsTaken()
    {
        await using var session = await StartAsync();
        await session.Ui.Run(() =>
        {
            var limit = session.Card.Clocks.VoltageLimit;
            string After(StepRowViewModel row, string typed)
            {
                row.Type(typed, whileTyping: true);
                return row.ValueText;
            }

            // On the way to 900 mV: 9 and 90 are no limit that could be meant.
            Assert.Equal([VfText.NoLimit, VfText.NoLimit, "900 mV"], new[] { "9", "90", "900" }.Select(typed => After(limit, typed)));
            // An empty box is not yet no limit; on the way to 1000 the 1, 10 and 100 leave it.
            Assert.Equal(["900 mV", "900 mV", "900 mV", "1000 mV"], new[] { "", "1", "100", "1000" }.Select(typed => After(limit, typed)));
            var core = session.Card.Clocks.CoreClock;
            Assert.Equal(["+0 MHz", "+90 MHz", "+900 MHz", "+900 MHz"], new[] { "-", "90", "900", "9000" }.Select(typed => After(core, typed)));
            var memory = session.Card.Clocks.MemoryClock;
            Assert.Equal(["+7 MHz", "+750 MHz", "+750 MHz"], new[] { "7", "750", "75000" }.Select(typed => After(memory, typed)));
        });
    }

    [Fact]
    public async Task TheMemoryClockStepsByFiftyAndItsSliderByTwentyFive()
    {
        await using var session = await StartAsync();
        await session.Ui.Run(() =>
        {
            var memory = session.Card.Clocks.MemoryClock;
            string After(Action act)
            {
                act();
                return memory.ValueText;
            }

            // The slider spans what is commonly used of -2000 to +6000 MHz.
            Assert.Equal((-1_000_000d, 2_000_000d, 0d, 0d), (memory.Minimum, memory.Maximum, memory.Zero, memory.Position));
            Assert.Equal((false, false), (memory.IsChanged, memory.CanReset));
            Assert.Equal("+50 MHz", After(() => memory.Step(1)));
            Assert.Equal((true, true), (memory.IsChanged, memory.CanReset));
            Assert.Equal("+300 MHz", After(() => memory.Step(StepRowViewModel.LargeSteps)));
            Assert.Equal("+625 MHz", After(() => memory.Position = 613_000));

            // From between two steps to the next one on that side.
            memory.Type("613");
            Assert.Equal("+650 MHz", After(() => memory.Step(1)));
            memory.Type("613");
            Assert.Equal("+600 MHz", After(() => memory.Step(-1)));
            memory.Type("-613");
            Assert.Equal("-600 MHz", After(() => memory.Step(1)));
            memory.Type("-613");
            Assert.Equal("-650 MHz", After(() => memory.Step(-1)));

            // A value outside the slider's span: it grows to the control's whole range.
            memory.Type("3000");
            Assert.Equal((-2_000_000d, 6_000_000d, 3_000_000d), (memory.Minimum, memory.Maximum, memory.Position));
            Assert.Equal("+0 MHz", After(memory.Reset));
            Assert.Equal(2_000_000d, memory.Maximum);
            // Nothing is left to apply.
            Assert.False(session.Card.CanApplyPending);
        });
    }

    [Fact]
    public async Task TheCoreClocksSliderSpansWhatIsCommonlyUsedAndGrowsForMore()
    {
        await using var session = await StartAsync();
        Assert.Equal((-20d, 20d, 0d), await Clocks(session, c => (c.CoreClock.Minimum, c.CoreClock.Maximum, c.CoreClock.Position)));
        await session.Ui.Run(() => session.Card.Clocks.CoreClock.Type("450"));
        Assert.Equal((-66d, 66d, 30d), await Clocks(session, c => (c.CoreClock.Minimum, c.CoreClock.Maximum, c.CoreClock.Position)));
        await session.Ui.Run(() => session.Card.Clocks.CoreClock.Step(-StepRowViewModel.LargeSteps));
        Assert.Equal("+375 MHz", await Clocks(session, c => c.CoreClock.ValueText));

        Assert.Equal(
            ("Core clock down", "Core clock up", "Reset core clock"),
            await Clocks(session, c => (c.CoreClock.DownName, c.CoreClock.UpName, c.CoreClock.ResetName)));
    }

    [Fact]
    public async Task WhileACallRunsNothingMoves()
    {
        await using var session = await StartAsync();
        await session.Ui.Run(() =>
        {
            var clocks = session.Card.Clocks;
            clocks.CoreClock.Type("90");
            clocks.Allow(false);
            Assert.Equal((false, false), (clocks.CoreClock.CanMove, clocks.CoreClock.CanReset));
            Assert.False(clocks.CoreClock.Type("30"));
            clocks.CoreClock.Step(1);
            clocks.CoreClock.Reset();
            clocks.VoltageLimit.Position = 60;
            Assert.Equal(("+90 MHz", VfText.NoLimit), (clocks.CoreClock.ValueText, clocks.VoltageLimit.ValueText));
            clocks.Allow(true);
            Assert.True(clocks.CoreClock.CanReset);
        });
    }
}
