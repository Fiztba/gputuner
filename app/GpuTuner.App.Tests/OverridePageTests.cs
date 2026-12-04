using System.IO;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The "Beyond factory limits" page against the fake service: what it reads and shows, what it
/// sends and asks, and what it does when the service refuses, is older, or does not answer.
/// Nothing here reaches the real service, the registry or any hardware; the window's rights and
/// the restart as administrator are the test's own.
/// </summary>
public sealed class OverridePageTests
{
    private const string Gpu = FakeOverride.Gpu;

    private static string GpuOf(JsonNode request) => request["params"]!["gpu"]!.GetValue<string>();

    /// <summary>The plan example with every blocker but the unacknowledged warnings taken away.</summary>
    internal static JsonNode PlanWithOnlyWarnings()
    {
        var answer = FakeService.Example(Methods.PlanOverride);
        var blockers = answer["result"]!["plan"]!["blockers"]!.AsArray();
        foreach (var blocker in blockers.ToList())
        {
            if (blocker!["id"]!.GetValue<string>() != "unacknowledged_warning") blockers.Remove(blocker);
        }

        return answer;
    }

    /// <summary>The proof's plan: the apply example's value, nothing in the way.</summary>
    internal static JsonNode ProofPlan() => FakeOverride.Ok(new JsonObject
    {
        ["plan"] = new JsonObject
        {
            ["gpu"] = Gpu,
            ["proof"] = true,
            ["values"] = FakeService.Example(Methods.ApplyOverride)["result"]!["state"]!["own"]!["values"]!.DeepClone(),
            ["warnings"] = new JsonArray(),
            ["blockers"] = new JsonArray(),
        },
    });

    internal static Func<JsonNode, Task<JsonNode?>> Answer(string method, Func<JsonNode, JsonNode?> answer) =>
        request => Task.FromResult(request["method"]!.GetValue<string>() == method ? answer(request) : null);

    private static readonly string[] OverrideWrites =
    [
        Methods.ApplyOverride, Methods.KeepOverride, Methods.RemoveOverride, Methods.RemoveForeignOverride,
        Methods.SetAllowUnvalidatedOverrides,
    ];

    internal const string ScreenNotBack =
        "If the screen stays black: wait 30 seconds. The service then removes the values and restarts the adapter " +
        "by itself. If it is still black, restart Windows.";

    /// <summary>What to do if the screen or Windows does not come back, as the lone reload says it.</summary>
    internal const string ScreenOrWindowsNotBack =
        ScreenNotBack + " If Windows does not start: start it in Safe Mode, where the service removes the values by " +
        "itself. Without the service: gputuner override remove --offline, from an administrator terminal.";

    /// <summary>The one question before this app's values are removed, the GPU busy, word for word.</summary>
    internal static void AssertTheRemoveQuestion(Question question)
    {
        Assert.Equal("Remove the raise?", question.Title);
        Assert.Equal(
            [
                "The maximums go back to factory; a limit above it is put back first.",
                "Reloading now blacks the screen for a few seconds, and a running game may close.",
            ],
            question.Lines);
        Assert.Equal(
            ("Remove and reload", "Remove at restart", "Cancel"),
            (question.GoLabel, question.OtherLabel, question.CancelLabel));
        Assert.True(question.IsCaution);
        Assert.Equal(
            "The driver keeps the raised maximums until it loads again: at once with a reload, or at the next restart " +
            "of Windows.\n\n" +
            "A reload restarts the display adapter, so that the driver loads again. The GPU is not idle in the latest " +
            "reading: graphics 97 %. A program is using it.\n\n" +
            ScreenNotBack,
            question.Details);
    }

    [Fact]
    public async Task KeepWhileOnTrialAndRemoveAfterOneQuestion()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
            s.Fake.State(state => state["status"] = "on_trial");
        });
        Assert.True(await session.Read(p => p.CanKeep));

        await session.Press(p => p.KeepAsync());
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"gpu\":\"pci-10de-2860-0100\"}"),
            Assert.Single(session.Fake.Requests(Methods.KeepOverride))["params"]));
        await session.Ui.Run(() =>
        {
            Assert.Equal("Kept: GPUTuner's override stays in place, and it is no longer on trial.", session.Page.KeepRemoveMessage);
            Assert.StartsWith("Kept: the raised maximum passed its check", session.Page.StateText);
            Assert.False(session.Page.ShowKeep);
            Assert.True(session.Page.CanRemove);
        });

        session.Picks.Enqueue(ViewModels.Answer.Cancel);
        await session.Press(p => p.RemoveAsync());
        Assert.Equal(0, session.Fake.Count(Methods.RemoveOverride));

        session.Picks.Enqueue(ViewModels.Answer.Other);
        await session.Press(p => p.RemoveAsync());
        Assert.Equal(2, session.Questions.Count);
        Assert.All(session.Questions, AssertTheRemoveQuestion);
        Assert.Equal(session.Questions, session.Choices);
        Assert.Equal(1, session.Fake.Count(Methods.RemoveOverride));
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
        await session.Ui.Run(() =>
        {
            Assert.Equal("Done: every value that was still as GPUTuner wrote it was deleted.", session.Page.KeepRemoveMessage);
            Assert.False(session.Page.ShowRemove);
            Assert.True(session.Page.IsKeyEmpty);
        });
        Assert.Equal([Gpu, Gpu], session.TuningReads);
    }

    [Fact]
    public async Task AQuestionThatCannotBeShownOrThrowsIsACancelAndSendsNothing()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
        });
        Assert.True(await session.Read(p => p.CanRemove));

        foreach (Func<ViewModels.Question, ViewModels.Answer>? ask in
                 new Func<ViewModels.Question, ViewModels.Answer>?[] { null, _ => throw new InvalidOperationException("no window to show it over") })
        {
            await session.Ui.Run(() => session.Page.Ask = ask);
            await session.Press(p => p.RemoveAsync());
            await session.Press(p => p.SetAllowAsync(true));
        }

        Assert.Equal(0, session.Fake.Count(Methods.RemoveOverride));
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal(0, session.Fake.Count(Methods.SetAllowUnvalidatedOverrides));
        Assert.False(await session.Read(p => p.AllowChecked));
    }

    /// <summary>
    /// Brief P41-R, R1: inside the two minutes after a reload the state names the seconds left;
    /// "Keep" is off with one line saying when it becomes available, and the page reads once more
    /// at that time (one read, no poll), which brings it back on.
    /// </summary>
    [Fact]
    public async Task InsideTheTwoMinutesAfterAReloadKeepIsOffUntilTheStateNamesNoWait()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
            s.Fake.State(state => state["status"] = "on_trial");
        });
        Assert.True(await session.Read(p => p.CanKeep));
        Assert.False(await session.Read(p => p.HasKeepWaitLine));
        lock (session.KeepDelays) Assert.Empty(session.KeepDelays);

        await session.UseClock();
        session.Fake.State(state => state["keep_possible_in_s"] = 115);
        await session.PushEventAsync();
        await session.Ui.Until(() => session.Page.HasKeepWaitLine, "the wait is shown");
        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.ShowKeep);
            Assert.False(session.Page.CanKeep);
            Assert.True(session.Page.CanRemove);
            Assert.Equal(OverrideViewModel.KeepAvailableText(session.Clock + TimeSpan.FromSeconds(115)), session.Page.KeepWaitLine);
            Assert.StartsWith("Keep becomes available at ", session.Page.KeepWaitLine);
            Assert.EndsWith(", once the two minutes after the reload of the graphics driver are over.", session.Page.KeepWaitLine);
        });
        (TimeSpan Delay, TaskCompletionSource Ends) first;
        lock (session.KeepDelays) first = Assert.Single(session.KeepDelays);
        Assert.Equal(TimeSpan.FromSeconds(116), first.Delay);
        Assert.Equal(0, session.Fake.Count(Methods.KeepOverride));

        // The two minutes end: the page reads once, and the state names no wait any more.
        var reads = session.Fake.Count(Methods.GetOverride);
        session.Fake.State(state => state.Remove("keep_possible_in_s"));
        first.Ends.SetResult();
        await session.Ui.Until(() => session.Fake.Count(Methods.GetOverride) == reads + 1, "one read at the end of the wait");
        await session.Settled();
        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.CanKeep);
            Assert.False(session.Page.HasKeepWaitLine);
        });
        lock (session.KeepDelays) Assert.Single(session.KeepDelays);
        await session.Press(p => p.KeepAsync());
        Assert.Single(session.Fake.Requests(Methods.KeepOverride));
    }

    [Fact]
    public async Task TheEventThatEndsTheWaitBringsKeepBackAndTheReadForAnOldWaitIsNotMade()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
            s.Fake.State(state =>
            {
                state["status"] = "on_trial";
                state["keep_possible_in_s"] = 30;
            });
        });
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.CanKeep);
            Assert.True(session.Page.HasKeepWaitLine);
        });

        // The service settles the two minutes and says so in its event.
        session.Fake.State(state => state.Remove("keep_possible_in_s"));
        await session.PushEventAsync();
        await session.Ui.Until(() => session.Page.CanKeep, "Keep is on again");
        Assert.False(await session.Read(p => p.HasKeepWaitLine));

        var reads = session.Fake.Count(Methods.GetOverride);
        List<TaskCompletionSource> waits;
        lock (session.KeepDelays) waits = session.KeepDelays.Select(d => d.Ends).ToList();
        Assert.NotEmpty(waits);
        foreach (var ends in waits) ends.SetResult();
        await Task.Delay(200);
        await session.Settled();
        Assert.Equal(reads, session.Fake.Count(Methods.GetOverride));
    }

    [Fact]
    public async Task TheProofOnTrialCannotBeKept()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.ApplyOverride));
            s.Fake.State(state => state["status"] = "on_trial");
        });

        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.ShowKeep);
            Assert.False(session.Page.CanKeep);
            Assert.True(session.Page.CanRemove);
            Assert.StartsWith("The proof passed:", session.Page.StateText);
        });
    }

    [Fact]
    public async Task AnotherProgramsValuesAreRemovedAfterOneQuestionThatNamesThem()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);

        await session.Press(p => p.RemoveForeignAsync());

        var question = Assert.Single(session.Questions);
        Assert.Equal("Remove another program's values?", question.Title);
        Assert.Equal(
            ["They are saved to a file first.", "The driver keeps them until it reloads or Windows restarts."],
            question.Lines);
        Assert.Equal(("Remove", "Cancel"), (question.GoLabel, question.CancelLabel));
        Assert.Null(question.OtherLabel);
        Assert.False(question.IsCaution);
        Assert.Equal(
            "Values: romOverride00, romOverride01.\n\n" +
            "Afterwards \"Reload the graphics driver now...\" is offered beside a restart of Windows; with GPUTuner's " +
            "own values beside them, only a restart. GPUTuner writes no override until then.",
            question.Details);
        Assert.Equal(1, session.Fake.Count(Methods.RemoveForeignOverride));
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "Removed 2 values that GPUTuner did not write: romOverride00, romOverride01. They were saved " +
                "first, to saved-overrides-1763640000000.json in the service's data folder. The driver keeps " +
                "what it loaded from them until it loads again, and GPUTuner writes no override before that: " +
                "reload it now with \"Reload the graphics driver now...\", or restart Windows.",
                session.Page.ForeignMessage);
            // The removal is pending, and the reload is offered for it beside the restart.
            Assert.True(session.Page.ShowReload);
            Assert.StartsWith("Removal pending: GPUTuner has deleted values another program wrote", session.Page.StateText);
            Assert.False(session.Page.ForeignMessageIsError);
            Assert.False(session.Page.HasForeign);
            Assert.True(session.Page.IsKeyEmpty);
        });
    }

    [Fact]
    public async Task SwitchingTheAllowSettingOnAsksFirstAndTheBoxShowsWhatTheServiceStored()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);

        session.Answers.Enqueue(false);
        await session.Press(p => p.SetAllowAsync(true));
        var question = Assert.Single(session.Questions);
        Assert.Same(OverrideViewModel.AllowQuestion, question);
        Assert.Equal(0, session.Fake.Count(Methods.SetAllowUnvalidatedOverrides));
        Assert.False(await session.Read(p => p.AllowChecked));
        Assert.Equal("Allow raises that are not validated?", question.Title);
        Assert.Equal(
            ["No validation exists yet; without this no maximum can be raised.", "It holds for the whole machine until it is switched off."],
            question.Lines);
        Assert.Equal(("Allow", "Cancel"), (question.GoLabel, question.CancelLabel));
        Assert.True(question.IsCaution);
        Assert.Equal("Validation would be a thermal soak that shows a raised maximum is safe on this machine.", question.Details);

        await session.Press(p => p.SetAllowAsync(true));
        Assert.Equal(2, session.Questions.Count);
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"allow\":true}"),
            Assert.Single(session.Fake.Requests(Methods.SetAllowUnvalidatedOverrides))["params"]));
        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.AllowChecked);
            Assert.Equal("Switched on for this machine.", session.Page.AllowMessage);
            Assert.StartsWith("On: a power ceiling may be raised", session.Page.AllowLine);
        });

        // Switching it off asks nothing.
        await session.Press(p => p.SetAllowAsync(false));
        Assert.Equal(2, session.Questions.Count);
        Assert.False(await session.Read(p => p.AllowChecked));
        Assert.Equal("Switched off for this machine.", await session.Read(p => p.AllowMessage));

        // A refusal leaves the box showing what is stored.
        session.Fake.Respond = Answer(
            Methods.SetAllowUnvalidatedOverrides, _ => FakeOverride.Refusal("not_available", "the settings file is locked"));
        await session.Press(p => p.SetAllowAsync(true));
        Assert.False(await session.Read(p => p.AllowChecked));
        Assert.Equal("Not changed. The settings file is locked.", await session.Read(p => p.AllowMessage));
    }

    [Fact]
    public async Task AFailedReadKeepsTheOldStateMarkedOld()
    {
        await using var session = await OverrideSession.StartAsync();
        session.Fake.Respond = Answer(Methods.GetOverride, _ => FakeOverride.Refusal("internal", "the journal is busy"));

        await session.Press(p => p.ReadAgainAsync());

        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "The override's state could not be read. The journal is busy. " +
                "What is shown is from an earlier reading and may be out of date.",
                session.Page.StatusLine);
            Assert.True(session.Page.StatusIsCaution);
            Assert.True(session.Page.IsOld);
            Assert.True(session.Page.HasState);
            Assert.Equal("GPUTuner has written no override on this GPU.", session.Page.StateText);
        });
    }

    [Fact]
    public async Task AnEventReplacesTheStateAndHasTheTuningCardReadTheGpuAgain()
    {
        await using var session = await OverrideSession.StartAsync();
        var reads = session.Fake.Count(Methods.GetOverride);
        var controls = session.Fake.Count(Methods.GetControls);
        session.Fake.State(FakeService.EventExample("override")["data"]!["state"]!.DeepClone().AsObject());

        await session.PushEventAsync();

        await session.Ui.Until(() => session.Page.StateText.StartsWith("Kept:"), "the event's state is shown");
        Assert.Equal([Gpu], await session.Ui.Run(() => session.TuningReads.ToList()));
        // Shown as it came: not read again.
        Assert.Equal(reads, session.Fake.Count(Methods.GetOverride));
        // The Tuning card did read the GPU again.
        await session.Ui.Until(() => session.Fake.Count(Methods.GetControls) > controls, "the Tuning card reads the GPU again");
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                [
                    $"What GPUTuner wrote, {Format.LocalTime(1763553600)}: raised ceilings.",
                    "  romOverride00: total board power maximum, factory 140.0 W, new 150.0 W.",
                ],
                session.Page.WrittenLines);
            Assert.Equal(4, session.Page.AfterLines.Count);
            Assert.True(session.Page.ShowRemove);
            Assert.False(session.Page.ShowKeep);
        });
    }

    [Fact]
    public async Task AStatusThisVersionDoesNotKnowIsSaidSo()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Fake.State(state => state["status"] = "brand_new"));

        Assert.Equal(
            "The service reports a state of the override that this version of the window does not know.",
            await session.Read(p => p.StateText));
        Assert.True(await session.Read(p => p.StateIsCaution));
    }
}
