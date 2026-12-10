using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The memory clock offset's row, on the Clocks page since local/briefs/p62-vf-b.md (the Limits
/// page before; the row and its view model are the same) (docs/ARCHITECTURE.md, "The memory clock
/// offset and the fans (2026-12-08)"), against the fake service with the controls of the
/// <c>get_controls</c> example: its signed values in every text, what Apply and Put back send
/// and say, a profile that holds it, what the service refuses, the states a control can be in,
/// and an older service that does not send it. The row of the example is pinned whole in
/// <see cref="TuningLimitsTests"/>; the keyboard and the renderings in <see cref="P60RenderingTests"/>.
/// </summary>
public sealed class MemClockOffsetTests
{
    private const string Offset = "mem_clock_offset";

    private static Task<TuningSession> StartAsync(Action<TuningSession>? stage = null, int? page = null) =>
        TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            stage?.Invoke(s);
        }, page: page);

    private static JsonNode? Sent(TuningSession session) => session.Tuning.Requests(Methods.Apply)[^1]["params"]!["values"];

    private static Task<T> Row<T>(TuningSession session, Func<LimitRowViewModel, T> read) =>
        session.Ui.Run(() => read(session.Card.Limits.Single(row => row.Id == ControlId.MemClockOffset)));

    [Fact]
    public async Task EveryTextOfTheRowHasTheSign()
    {
        await using var session = await StartAsync();

        // Above zero: the value, and the value now beside it while the slider is moved.
        Assert.Equal(150000, await session.MoveLimit(ControlId.MemClockOffset, 150000));
        Assert.Equal(("+150 MHz", "Now 0 MHz"), await Row(session, r => (r.ValueText, r.AppliedCaption)));
        await session.ApplyAsync();
        Assert.Equal("{\"mem_clock_offset_khz\":150000}", Sent(session)!.ToJsonString());
        Assert.Equal(
            "Applied and read back: the memory clock offset is now +150 MHz. " +
            "This is the first confirmed change on this GPU and driver.",
            (await session.Shot()).Message);
        Assert.Equal(
            ("+150 MHz", "Now: +150 MHz", "Applied · before 0 MHz",
             "Put back returns the memory clock offset to 0 MHz, its value from before this app's first change."),
            await Row(session, r => (r.ValueText, r.CurrentText, r.AppliedCaption, r.AppliedTip)));
        Assert.Equal(
            $"Applied by this app: memory clock offset +150 MHz, since {Format.LocalTime(1762790401)}. Put back returns " +
            "the memory clock offset to 0 MHz, the value from before this app's first change.",
            (await session.Shot()).AppliedLine);

        // Below zero: moved away from what is applied, both are named with their signs.
        Assert.Equal(-200000, await session.MoveLimit(ControlId.MemClockOffset, -200000));
        Assert.Equal(("-200 MHz", "Applied +150 MHz · before 0 MHz"), await Row(session, r => (r.ValueText, r.AppliedCaption)));

        // Plain 0, without a sign, and the ends of the range.
        Assert.Equal(0, await session.MoveLimit(ControlId.MemClockOffset, 0));
        Assert.Equal("0 MHz", await Row(session, r => r.ValueText));
        Assert.Equal(6000000, await session.MoveLimit(ControlId.MemClockOffset, 9000000));
        Assert.Equal("+6000 MHz", await Row(session, r => r.ValueText));
        Assert.Equal(-2000000, await session.MoveLimit(ControlId.MemClockOffset, -9000000));
        Assert.Equal("-2000 MHz", await Row(session, r => r.ValueText));
        Assert.Equal("-2000 MHz to +6000 MHz", await Row(session, r => r.FactoryText));
        // Nothing of the raise: no band, no caution, no question, no line about rights.
        Assert.Equal((false, false, ""), await Row(session, r => (r.HasRaise, r.IsAboveFactory, r.FactoryMaximumText)));
        Assert.Equal("", await session.Ui.Run(() => session.Card.RightsNote));
        Assert.Equal(6000000, await session.MoveLimit(ControlId.MemClockOffset, 6000000));
        Assert.Equal("", await session.Ui.Run(() => session.Card.RightsNote));
        await session.ApplyAsync();
        Assert.Empty(session.AboveQuestions);
        Assert.Equal("{\"mem_clock_offset_khz\":6000000}", Sent(session)!.ToJsonString());
    }

    [Fact]
    public async Task AnOffsetBelowZeroIsAppliedAndPutBack()
    {
        await using var session = await StartAsync();

        await session.MoveLimit(ControlId.MemClockOffset, -200000);
        // Only the moved slider goes: the temperature limit was not moved.
        Assert.True((await session.Shot()).CanApply);
        await session.ApplyAsync();
        Assert.Equal("{\"mem_clock_offset_khz\":-200000}", Sent(session)!.ToJsonString());
        Assert.Equal(
            "Applied and read back: the memory clock offset is now -200 MHz. " +
            "This is the first confirmed change on this GPU and driver.",
            (await session.Shot()).Message);
        Assert.Equal((-200000d, "Now: -200 MHz"), await Row(session, r => (r.Position, r.CurrentText)));
        Assert.Equal(TuningViewModel.AppliedWord, await session.Ui.Run(() => session.Card.PageWord));
        Assert.True((await session.Shot()).CanPutBack);

        await session.PutBackAsync();
        Assert.Equal(1, session.Tuning.Count(Methods.Revert));
        Assert.Equal(
            "Put back: the memory clock offset is 0 MHz again, as it was before this app's first change.",
            (await session.Shot()).Message);
        Assert.Equal((0d, "0 MHz", "Now: 0 MHz", ""), await Row(session, r => (r.Position, r.ValueText, r.CurrentText, r.AppliedCaption)));
        Assert.Equal(TuningViewModel.NotTunedWord, await session.Ui.Run(() => session.Card.PageWord));
    }

    [Theory]
    [InlineData(150400, 150000)]
    [InlineData(150500, 150000)]   // a tie goes to the lower value
    [InlineData(150600, 151000)]
    [InlineData(-199501, -200000)]
    [InlineData(-199499, -199000)]
    [InlineData(1.5, 0)]
    public async Task ApplySendsAWholeMultipleOfTheStep(double position, long sent)
    {
        await using var session = await StartAsync();

        Assert.Equal(sent, await session.MoveLimit(ControlId.MemClockOffset, position));
        await session.ApplyAsync();

        // The slider rested exactly on a multiple of the service's step, so the service took it.
        if (sent == 0)
        {
            // 0 is where the slider was: nothing was moved, and only the temperature limit goes.
            Assert.Equal("{\"gpu_temp_limit_mc\":87000}", Sent(session)!.ToJsonString());
            return;
        }

        Assert.Equal("{\"mem_clock_offset_khz\":" + sent + "}", Sent(session)!.ToJsonString());
        Assert.Equal(0, sent % 1000);
        Assert.False((await session.Shot()).MessageIsError);
    }

    [Fact]
    public async Task WithAnotherStepTheSliderMovesInThatStep()
    {
        await using var session = await StartAsync(s => s.Tuning.LimitControl(Offset, c => c["step"] = 5000));

        Assert.Equal((5000d, 50000d), await Row(session, r => (r.SliderStep, r.SliderLargeStep)));
        Assert.Equal(150000, await session.MoveLimit(ControlId.MemClockOffset, 152000));
        Assert.Equal(155000, await session.MoveLimit(ControlId.MemClockOffset, 153000));
        await session.ApplyAsync();
        Assert.Equal("{\"mem_clock_offset_khz\":155000}", Sent(session)!.ToJsonString());
    }

    [Fact]
    public async Task AProfileSavedFromThePageHoldsTheOffsetAndNamesIt()
    {
        await using var session = await StartAsync();

        await session.MoveLimit(ControlId.MemClockOffset, 150000);
        await session.SaveProfileAsync("Fast memory");

        var stored = session.Tuning.Stored("Fast memory")!;
        Assert.Equal(150000, stored["values"]!["mem_clock_offset_khz"]!.GetValue<long>());
        var section = await session.Section();
        Assert.Equal(
            "Saved the profile Fast memory: GPU temperature limit 87 °C, memory clock offset +150 MHz.",
            section.Message);
        var row = await session.Row("Fast memory");
        Assert.Equal("GPU temperature limit 87 °C, memory clock offset +150 MHz", row.Values);
        Assert.Equal(
            "Temperature 87 °C · Memory clock offset +150 MHz",
            await session.Ui.Run(() => session.Card.Profiles.Single(p => p.Name == "Fast memory").ShortValues));
        // A clock: the service does not let it be applied at start, and the box says so by being off.
        Assert.False(row.CanSetAtStart);

        // Applied, it is on trial, and the row shows what the profile set.
        await session.ApplyProfileAsync("Fast memory");
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":87000,\"mem_clock_offset_khz\":150000}",
            session.Tuning.Stored("Fast memory")!["values"]!.ToJsonString());
        Assert.Equal(TuningViewModel.OnTrialWord, await session.Ui.Run(() => session.Card.PageWord));
        Assert.Equal(("+150 MHz", "Applied · before 0 MHz"), await Row(session, r => (r.ValueText, r.AppliedCaption)));
    }

    [Fact]
    public async Task WhatTheServiceRefusesIsSaidInItsOwnSentence()
    {
        await using var session = await StartAsync(s =>
        {
            s.Tuning.AddProfile("Too far", new JsonObject { ["mem_clock_offset_khz"] = 7000000 });
            s.Tuning.AddProfile("Off the step", new JsonObject { ["mem_clock_offset_khz"] = 150500 });
            // A service that still judged this one safe at start; it refuses the mark when asked.
            s.Tuning.AddProfile("Marked", new JsonObject { ["mem_clock_offset_khz"] = 150000 }, state: "kept", canApplyAtStart: true);
        });

        await session.ApplyProfileAsync("Too far");
        var section = await session.Section();
        Assert.True(section.MessageIsError);
        Assert.Equal(
            "Not applied. +7000 MHz is outside the -2000 MHz to +6000 MHz this GPU allows for the memory clock offset.",
            section.Message);

        await session.ApplyProfileAsync("Off the step");
        Assert.Equal(
            "Not applied. +150.5 MHz is not a whole multiple of 1 MHz, the step of the memory clock offset.",
            (await session.Section()).Message);
        Assert.Equal("Memory clock offset +150.5 MHz", (await session.Row("Off the step")).Values);

        session.Tuning.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.PutProfile
                ? Refusal("invalid_params", "a profile that changes the memory clock offset cannot be applied at start")
                : null);
        await session.SetAtStartAsync("Marked", true);
        section = await session.Section();
        Assert.True(section.MessageIsError);
        Assert.Equal(
            "Not changed. A profile that changes the memory clock offset cannot be applied at start.",
            section.Message);
        // The two refused applies were all that was sent to apply; the mark applied nothing.
        Assert.Equal(2, session.Tuning.Count(Methods.Apply));
    }

    private static JsonNode Refusal(string code, string message)
    {
        var refusal = FakeService.Error(code);
        refusal["error"]!["message"] = message;
        return refusal;
    }

    [Fact]
    public async Task AnOlderServiceWithoutTheControlGivesNoRowAndNothingElseChanges()
    {
        await using var older = await StartAsync(s => s.Tuning.RemoveControl(Offset));
        await using var newer = await StartAsync();

        Assert.Equal(
            [ControlId.PowerLimit, ControlId.CoreRailCurrentLimit, ControlId.PlatformEnvelope],
            await older.Ui.Run(() => older.Card.Limits.Select(row => row.Id).ToList()));

        // Everything else the page holds is as it is with the control.
        static object Page(TuningViewModel card) => (
            card.PageWord, card.PageLine, card.FirstChangeNote, card.NotesText, card.TestNote, card.HasDetailsRows,
            card.CanApply, card.CanPutBack, card.HasMainRows, card.ShowNothingToChange,
            string.Join(" | ", card.Limits.Where(r => r.Id != ControlId.MemClockOffset).Select(r => r.DetailsLine + r.ValueText + r.CurrentText)));
        Assert.Equal(await newer.Ui.Run(() => Page(newer.Card)), await older.Ui.Run(() => Page(older.Card)));

        // Apply and Put back go on as before.
        await older.MoveLimit(ControlId.PowerLimit, 100000);
        await older.ApplyAsync();
        Assert.Equal("{\"power_limit_mw\":100000}", Sent(older)!.ToJsonString());
        await older.PutBackAsync();
        Assert.Equal(
            "Put back: the power limit is 115 W again, as it was before this app's first change.",
            (await older.Shot()).Message);
    }

    [Fact]
    public async Task EachStateOfTheControlIsShownAsALimitsIs()
    {
        // Unavailable: no row on the main level, one line in Details with the service's reason.
        await using (var session = await StartAsync(s => s.Tuning.LimitControl(Offset, c =>
                     {
                         c["state"] = "unavailable";
                         c["reason"] = "the graphics driver does not offer clock offsets";
                         c["min"] = null; c["max"] = null; c["step"] = null; c["current"] = null; c["note"] = null;
                     })))
        {
            Assert.Equal(
                (true, false, false, true, "Memory clock offset: not available on this GPU: the graphics driver does not offer clock offsets."),
                await Row(session, r => (r.IsUnavailable, r.HasSlider, r.IsMain, r.IsInDetails, r.DetailsLine)));
            // On the Clocks page since p62, which an unavailable offset (and no V/F curve) does not
            // give; the Limits page's Details no longer list it.
            Assert.Equal(
                (false, false),
                await session.Ui.Run(() => (session.Window.HasClocksPage, session.Card.LimitsPageRows.Any(r => r.Id == ControlId.MemClockOffset))));
        }

        // Read-only, as a range whose two ends are equal makes it: in Details with its value now.
        await using (var session = await StartAsync(s => s.Tuning.LimitControl(Offset, c =>
                     {
                         c["state"] = "read_only";
                         c["min"] = 0; c["max"] = 0; c["note"] = "the GPU reports no range for it";
                     })))
        {
            Assert.Equal(
                (false, false, true, "Memory clock offset: 0 MHz. Read-only: the GPU reports no range for it."),
                await Row(session, r => (r.CanMove, r.IsMain, r.IsInDetails, r.DetailsLine)));
            Assert.Equal(0, await session.MoveLimit(ControlId.MemClockOffset, 150000));
        }

        // Unverified, alone: its note is the Clocks page's one line that a first change is a test
        // (the Limits page's before p62); its own words stay on the row.
        await using (var session = await StartAsync(s =>
                     {
                         s.Tuning.Control(c => { c["state"] = "available"; c["note"] = null; });
                         s.Tuning.LimitControl("power_limit", c => { c["state"] = "available"; c["note"] = null; });
                     }))
        {
            Assert.Equal(TuningViewModel.FirstChangeShort, await session.Ui.Run(() => session.Card.Clocks.FirstChange));
            Assert.Equal(
                "Not yet confirmed on this GPU model and driver: the first change is a test that is read back and can be put back.",
                await Row(session, r => r.TestNote));
            Assert.Equal(("", ""), await session.Ui.Run(() => (session.Card.FirstChangeNote, session.Card.TestNote)));

            // Applied: confirmed, and the note goes.
            await session.MoveLimit(ControlId.MemClockOffset, 150000);
            await session.ApplyAsync();
            Assert.Equal("", await session.Ui.Run(() => session.Card.Clocks.FirstChange));
            Assert.Equal(TuningViewModel.AppliedWord, await session.Ui.Run(() => session.Card.PageWord));
            Assert.Equal(TuningViewModel.AppliedWord, await session.Ui.Run(() => session.Card.Clocks.Word));
        }

        // Without a value now, the slider rests at 0, not at the top of the range.
        await using (var session = await StartAsync(s => s.Tuning.LimitControl(Offset, c => c["current"] = null)))
        {
            Assert.Equal((0d, "0 MHz", "Now: n/a"), await Row(session, r => (r.Position, r.ValueText, r.CurrentText)));
        }

        // A ceiling, which no service sends for it, gives it nothing of the raise.
        await using (var session = await StartAsync(s => s.Tuning.LimitControl(Offset, c => c["ceiling"] = 9000000)))
        {
            Assert.Equal(
                (6000000d, false, "+6000 MHz"),
                await Row(session, r => (r.SliderMaximum, r.HasRaise, r.MaximumText)));
        }
    }
}
