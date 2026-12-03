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

    [Fact]
    public async Task TheFirstReadShowsTheGpuItsStateItsFactoryValuesAndWhatIsInTheKey()
    {
        await using var session = await OverrideSession.StartAsync();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Beyond factory limits", page.Heading);
            Assert.Equal("GPU: NVIDIA GeForce RTX 4070 Laptop GPU", page.GpuLine);
            Assert.True(page.HasSelectionNote);
            Assert.Equal(
                "This page is about the GPU selected on the dashboard. To see another GPU, select it there.",
                page.SelectionNoteText);
            Assert.False(page.HasStatusLine);
            Assert.True(page.HasState);
            Assert.False(page.IsOld);
            Assert.Equal("GPUTuner has written no override on this GPU.", page.StateText);
            Assert.False(page.StateIsCaution);
            Assert.Empty(page.WrittenLines);
            Assert.Empty(page.AfterLines);
            Assert.Equal(
                "Firmware image: 262148 bytes, SHA-256 " +
                "5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, taken " +
                Format.LocalTime(1762790400) + ", kept in the service's data folder.",
                page.ImageLine);
            Assert.Equal("Factory values from the firmware image, firmware version 95.06.25.00.4A:", page.FactoryHeading);
            Assert.Equal(
                [
                    "Total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W (not confirmed by the driver).",
                    "Board input current: minimum 1.0 A, default 9.8 A, maximum 9.8 A.",
                    "Core rail: minimum 0.001 A, default 150.0 A, maximum 150.0 A.",
                ],
                page.FactoryRows);
            Assert.True(page.HasUnconfirmed);
            Assert.False(page.HasNoMap);
            Assert.Equal(
                [
                    "romOverride00, another program's: sets the total board power maximum to 175.0 W " +
                    "(factory 140.0 W). Bytes 0000000000f4a308000498ab0200.",
                    "romOverride01, another program's: touches nothing this app knows. Bytes 000000000041a408000498ab0200.",
                ],
                page.KeyLines);
            Assert.Equal(
                "They are in effect: the driver reports what the firmware image holds with every value applied.",
                page.KeyEffectLine);
            Assert.True(page.HasForeign);
            Assert.False(page.IsKeyEmpty);
            // The three ceilings, each beside its factory maximum.
            Assert.Equal(
                "Factory maximum: 140.0 W (not confirmed by the driver)", page.PowerInput.FactoryText);
            Assert.Equal("Factory maximum: 150.0 A", page.CoreInput.FactoryText);
            Assert.Equal("Factory maximum: 9.8 A", page.BoardInput.FactoryText);
            Assert.True(page.HasInputs);
            Assert.False(page.ShowKeep);
            Assert.False(page.ShowRemove);
            Assert.False(page.AllowChecked);
            Assert.Equal(
                "Off: no power ceiling can be raised on this machine while it is off. The proof needs no switch.",
                page.AllowLine);
        });
        Assert.Equal(Gpu, GpuOf(Assert.Single(session.Fake.Requests(Methods.GetOverride))));
    }

    [Fact]
    public async Task NotElevatedTheLineWithTheButtonShowsAndNothingThatNeedsOverrideIsSent()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
            s.Fake.State(state => state["status"] = "on_trial");
            s.Fake.State(state => state["key_values"]!.AsArray().Add(
                FakeOverride.Example(Methods.GetOverride)["key_values"]![0]!.DeepClone()));
        });

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.ShowAdmin);
            Assert.Equal(
                "Everything on this page can be read. Changing anything here needs the window to run as administrator.",
                page.AdminText);
            Assert.Equal("Restart as administrator", page.RestartLabel);
            Assert.True(page.CanRestart);
            Assert.Equal(Elevation.Needed, page.NeedsAdminTip);
            Assert.True(page.ShowKeep);
            Assert.True(page.ShowRemove);
            Assert.True(page.HasForeign);
            Assert.False(page.CanKeep);
            Assert.False(page.CanRemove);
            Assert.False(page.CanRemoveForeign);
            Assert.False(page.CanRunProof);
            Assert.False(page.CanToggleAllow);
        });

        // Checking a request only reads: anyone may.
        session.Fake.Respond = Answer(Methods.PlanOverride, _ => PlanWithOnlyWarnings());
        await session.Type(power: "230");
        Assert.True(await session.Read(p => p.CanCheck));
        await session.Press(p => p.CheckAsync());
        Assert.True(await session.Read(p => p.HasPlan));
        Assert.False(await session.Read(p => p.CanWrite));

        // Pressed all the same: nothing is asked and nothing is sent.
        await session.Press(p => p.WriteAsync());
        await session.Press(p => p.RunProofAsync());
        await session.Press(p => p.KeepAsync());
        await session.Press(p => p.RemoveAsync());
        await session.Press(p => p.RemoveForeignAsync());
        await session.Press(p => p.SetAllowAsync(true));
        Assert.Empty(session.Questions);
        Assert.All(OverrideWrites, method => Assert.Equal(0, session.Fake.Count(method)));
        Assert.False(await session.Read(p => p.AllowChecked));
    }

    [Fact]
    public async Task ElevatedThereIsNoAdministratorLine()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);

        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.ShowAdmin);
            Assert.Null(session.Page.NeedsAdminTip);
            Assert.True(session.Page.CanRemoveForeign);
            Assert.True(session.Page.CanRunProof);
            Assert.True(session.Page.CanToggleAllow);
        });
    }

    [Fact]
    public async Task TheRestartFunctionsThreeOutcomesAreSaidOrCloseTheWindow()
    {
        await using var session = await OverrideSession.StartAsync();

        session.RestartOutcome = ElevatedRestart.Declined;
        await session.Ui.Run(() => session.Page.RestartAsAdministrator());
        await session.Ui.Run(() =>
        {
            Assert.Equal("The window was not started as administrator, so it stays as it is.", session.Page.AdminMessage);
            Assert.False(session.Page.AdminMessageIsError);
        });

        session.RestartOutcome = ElevatedRestart.Failed;
        await session.Ui.Run(() => session.Page.RestartAsAdministrator());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Windows could not start the window as administrator.", session.Page.AdminMessage);
            Assert.True(session.Page.AdminMessageIsError);
        });
        Assert.Equal(0, session.Shutdowns);

        session.RestartOutcome = ElevatedRestart.Started;
        await session.Ui.Run(() => session.Page.RestartAsAdministrator());
        Assert.Equal(1, session.Shutdowns);
        Assert.Equal(3, session.Restarts);
        Assert.False(await session.Read(p => p.HasAdminMessage));
    }

    [Fact]
    public async Task ARestartRefusedBecauseTheWindowDoesNotRunFromAProtectedPlaceSaysWhereItRuns()
    {
        await using var session = await OverrideSession.StartAsync();

        session.RestartOutcome = ElevatedRestart.NotProtected;
        await session.Ui.Run(() => session.Page.RestartAsAdministrator());
        await session.Ui.Run(() =>
        {
            Assert.Equal(Elevation.NotProtectedText(Elevation.ProgramPath), session.Page.AdminMessage);
            Assert.NotEqual(Elevation.FailedText, session.Page.AdminMessage);
            Assert.True(session.Page.AdminMessageIsError);
        });
        Assert.Equal(0, session.Shutdowns);
        Assert.Equal(1, session.Restarts);
    }

    [Fact]
    public async Task WritingAsksOncePerWarningThenOnceMoreAndNamesEveryWarningInTheRequest()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = Answer(Methods.PlanOverride, _ => PlanWithOnlyWarnings());

        await session.Type(power: "230", core: "250");
        await session.Press(p => p.CheckAsync());
        var plan = Assert.Single(session.Fake.Requests(Methods.PlanOverride))["params"]!;
        Assert.Equal(Gpu, plan["gpu"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"proof\":false,\"power_ceiling_mw\":230000,\"core_rail_ceiling_ma\":250000}"),
            plan["request"]));
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Plan: raised ceilings.", page.PlanHeadingLine);
            Assert.Equal(
                [
                    "Would write romOverride00: total board power maximum, factory 140.0 W, new 230.0 W.",
                    "Would write romOverride01: core rail maximum, factory 150.0 A, new 250.0 A.",
                ],
                page.PlanValueLines);
            Assert.Equal(3, page.PlanWarningLines.Count);
            Assert.Equal("Warning: A power ceiling of 230.0 W is 1.64 times the factory maximum of 140.0 W.", page.PlanWarningLines[0]);
            Assert.Equal(
                [
                    "In the way: The request does not acknowledge the warning adapter_rating.",
                    "In the way: The request does not acknowledge the warning current_beyond_proportion.",
                ],
                page.PlanBlockerLines);
            Assert.Equal(
                "Only the warnings stand in the way: each is asked about before anything is written.",
                page.PlanVerdictLine);
            Assert.Equal("Checked: the plan is shown above. Nothing was written.", page.PlanMessage);
            Assert.True(page.CanWrite);
        });

        await session.Press(p => p.WriteAsync());

        Assert.Equal(4, session.Questions.Count);
        Assert.Equal(
            "Warning: A power ceiling of 230.0 W is 1.64 times the factory maximum of 140.0 W.\n\nGo on in spite of this?",
            session.Questions[0]);
        Assert.StartsWith("Warning: No power adapter rating is stored for this machine", session.Questions[1]);
        Assert.Equal(
            "Warning: A core rail ceiling of 250.0 A is more than the 246.5 A that raising the power from " +
            "140.0 W to 230.0 W comes to.\n\nGo on in spite of this?",
            session.Questions[2]);
        Assert.Equal(WriteChoiceText, session.Questions[3]);
        var choice = Assert.Single(session.Choices);
        Assert.Equal(
            ("Beyond factory limits", "Write and reload now", "Write; load at the next restart", "Cancel"),
            (choice.Title, choice.NowLabel, choice.AtRestartLabel, choice.CancelLabel));

        var sent = Assert.Single(session.Fake.Requests(Methods.ApplyOverride))["params"]!;
        Assert.Equal(Gpu, sent["gpu"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse(
                "{\"proof\":false,\"power_ceiling_mw\":230000,\"core_rail_ceiling_ma\":250000," +
                "\"acknowledged\":[\"far_above_factory\",\"adapter_rating\",\"current_beyond_proportion\"]}"),
            sent["request"]));
        // Then the state is read again, and the Tuning card is told to read the GPU again.
        Assert.Equal(
            [Methods.PlanOverride, Methods.GetOverride, Methods.ApplyOverride, Methods.GetOverride],
            session.Fake.Asked().SkipWhile(m => m != Methods.PlanOverride).Where(m => m.Contains("override")).ToList());
        Assert.Equal([Gpu, Gpu], session.TuningReads);
        await session.Ui.Run(() =>
        {
            Assert.StartsWith("Written: GPUTuner's values are in the driver's settings", session.Page.StateText);
            Assert.Equal(
                "Written to the driver's settings. Nothing changes for the GPU until the driver loads again: " +
                "reload it with \"Reload the graphics driver now...\", or restart Windows.",
                session.Page.PlanMessage);
        });
        // "At the next restart" reloads nothing.
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
    }

    /// <summary>What a reload does, as every question that offers one says it.</summary>
    internal const string ReloadDoes =
        "A reload restarts the GPU's display adapter, so that the graphics driver loads again. The screen goes " +
        "black for a moment, and a program that is using the GPU at that moment may lose its picture or end: " +
        "save its work, or close it, first. The GPU is not idle in the latest reading: graphics 97 %. A program " +
        "is using it.";

    internal const string IfScreenNotBack =
        "If the screen does not come back after a reload: wait thirty seconds. The GPUTuner service then " +
        "deletes the values and restarts the display adapter once more by itself. If it is still not back, " +
        "restart Windows. If Windows does not come back after the restart: start it in Safe Mode (Windows " +
        "offers it by itself after starts that failed). The NVIDIA driver is not loaded there, and the GPUTuner " +
        "service removes the values by itself. Where the service does not run, gputuner override remove " +
        "--offline from an administrator terminal deletes them.";

    internal const string TakeBack =
        "A reload cannot be taken back, but the values can: Remove on this page deletes them, and the driver " +
        "lets go of them when it loads again.";

    /// <summary>The last question before the two ceilings of the plan with only warnings are written.</summary>
    internal const string WriteChoiceText =
        "Write these values to the GPU's driver settings?\n\n" +
        "  romOverride00: total board power maximum, factory 140.0 W, new 230.0 W.\n" +
        "  romOverride01: core rail maximum, factory 150.0 A, new 250.0 A.\n\n" +
        "Nothing changes for the GPU until the graphics driver loads again: it reads these values only when it " +
        "loads.\n\n" +
        "Write and reload now: the values are written, and the graphics driver is reloaded at once. " + ReloadDoes +
        "\n\n" +
        "Write; load at the next restart: the values are written, and the driver loads them when Windows is " +
        "next restarted.\n\n" +
        "Either way the service checks what the driver reports once it has loaded them, and removes the values " +
        "by itself if it is not exactly this change. " + TakeBack + "\n\n" + IfScreenNotBack;

    /// <summary>The one question before this app's values are removed.</summary>
    internal const string RemoveChoiceText =
        "Remove GPUTuner's override values from the GPU's driver settings?\n\n" +
        "The values are deleted. A limit above the factory maximum that is applied is put back first. The " +
        "driver keeps the maximum it loaded until it loads again.\n\n" +
        "Remove and reload now: the values are deleted, and the graphics driver is reloaded at once, so that it " +
        "reports the factory values again. " + ReloadDoes + "\n\n" +
        "Remove; unload at the next restart: the values are deleted, and the driver lets go of them when " +
        "Windows is next restarted.\n\n" +
        "If the screen does not come back after a reload: wait thirty seconds. The GPUTuner service then " +
        "deletes the values and restarts the display adapter once more by itself. If it is still not back, " +
        "restart Windows.";

    /// <summary>The one question before the proof of the apply example.</summary>
    internal const string ProofChoiceText =
        "Run the proof on this GPU?\n\n" +
        "The proof writes one value that lowers the board power maximum by one watt, to show that the driver " +
        "takes this app's values. It raises nothing.\n\n" +
        "  romOverride00: total board power maximum, factory 140.0 W, new 139.0 W.\n\n" +
        "Run the whole proof now: the value is written; the graphics driver is reloaded; the service checks " +
        "what it reports; the value is removed; the driver is reloaded again, and the window checks that the " +
        "factory value is back. That is two short black screens. " + ReloadDoes + "\n\n" +
        "Write it; check at the next restart: the value is written, and the service checks it once the driver " +
        "has loaded again, at the next restart of Windows. Remove on this page takes it away afterwards.\n\n" +
        TakeBack + "\n\n" + IfScreenNotBack;

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(3)]
    public async Task DecliningAnyQuestionEndsItAndSendsNothing(int declined)
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = Answer(Methods.PlanOverride, _ => PlanWithOnlyWarnings());
        await session.Type(power: "230", core: "250");
        await session.Press(p => p.CheckAsync());
        // The three warnings are yes-or-no questions; the last question has three answers, and
        // "Cancel" declines it.
        for (var i = 0; i < declined; i++) session.Answers.Enqueue(true);
        if (declined < 3) session.Answers.Enqueue(false);
        else session.Picks.Enqueue(LoadChoice.Cancel);

        await session.Press(p => p.WriteAsync());

        Assert.Equal(declined + 1, session.Questions.Count);
        Assert.Equal(declined == 3 ? 1 : 0, session.Choices.Count);
        Assert.Equal(0, session.Fake.Count(Methods.ApplyOverride));
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal("Nothing was written: you chose not to go on.", await session.Read(p => p.PlanMessage));
        Assert.True(await session.Read(p => p.HasPlan));
    }

    [Fact]
    public async Task AWarningTheServiceStillFindsUnacknowledgedShowsTheNewPlanAndAsksNothingMore()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = request => Task.FromResult(request["method"]!.GetValue<string>() switch
        {
            Methods.PlanOverride => PlanWithOnlyWarnings(),
            Methods.ApplyOverride => FakeOverride.Refusal(
                "unacknowledged_warning", "the request does not acknowledge the warning adapter_rating"),
            _ => null,
        });
        await session.Type(power: "230");
        await session.Press(p => p.CheckAsync());

        await session.Press(p => p.WriteAsync());

        Assert.Equal(4, session.Questions.Count);
        Assert.Equal(1, session.Fake.Count(Methods.ApplyOverride));
        var replanned = session.Fake.Requests(Methods.PlanOverride);
        Assert.Equal(2, replanned.Count);
        // The plan is asked for again as it was checked: without the acknowledgements.
        Assert.True(JsonNode.DeepEquals(replanned[0]["params"], replanned[1]["params"]));
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "The plan changed since it was checked: the service named a warning that was not confirmed. " +
                "The new plan is shown above. Nothing was written.",
                session.Page.PlanMessage);
            Assert.True(session.Page.PlanMessageIsError);
            Assert.True(session.Page.HasPlan);
        });
    }

    [Fact]
    public async Task TheProofIsPlannedShownAskedAboutOnceAndWritten()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.RemoveOverride));
        });
        session.Fake.Respond = Answer(Methods.PlanOverride, _ => ProofPlan());

        await session.Press(p => p.RunProofAsync());

        var plan = Assert.Single(session.Fake.Requests(Methods.PlanOverride))["params"]!;
        Assert.True(JsonNode.DeepEquals(JsonNode.Parse("{\"proof\":true}"), plan["request"]));
        Assert.Equal(ProofChoiceText, Assert.Single(session.Questions));
        var choice = Assert.Single(session.Choices);
        Assert.Equal(
            ("Run the whole proof now", "Write it; check at the next restart", "Cancel"),
            (choice.NowLabel, choice.AtRestartLabel, choice.CancelLabel));
        // "Write it; check at the next restart", the default of this session, reloads nothing.
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal(0, session.Fake.Count(Methods.RemoveOverride));
        // As the wire example has it.
        var sent = Assert.Single(session.Fake.Requests(Methods.ApplyOverride))["params"]!;
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse(File.ReadAllText(Path.Combine(FakeService.RepositoryFolder("schemas"), "apply_override.request.json")))!["params"],
            sent));
        await session.Ui.Run(() =>
        {
            Assert.Equal("Plan: the proof, which raises nothing. It lowers the total board power maximum by 1 W.", session.Page.PlanHeadingLine);
            Assert.Equal(
                [
                    $"What GPUTuner wrote, {Format.LocalTime(1763467200)}: the proof, which raises nothing.",
                    "  romOverride00: total board power maximum, factory 140.0 W, new 139.0 W.",
                ],
                session.Page.WrittenLines);
            Assert.True(session.Page.ShowRemove);
        });
    }

    [Fact]
    public async Task AProofWithSomethingInItsWayIsShownAndNotAskedAbout()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = Answer(Methods.PlanOverride, _ =>
        {
            var plan = ProofPlan();
            plan["result"]!["plan"]!["blockers"]!.AsArray().Add(new JsonObject
            {
                ["id"] = "foreign_values",
                ["text"] = "the GPU's driver key holds 2 override values that GPUTuner did not write",
            });
            return plan;
        });

        await session.Press(p => p.RunProofAsync());

        Assert.Empty(session.Questions);
        Assert.Equal(0, session.Fake.Count(Methods.ApplyOverride));
        Assert.Equal(
            ["In the way: The GPU's driver key holds 2 override values that GPUTuner did not write."],
            await session.Read(p => p.PlanBlockerLines));
        Assert.Equal(
            "The proof cannot be written now: see what stands in the way above. Nothing was written.",
            await session.Read(p => p.PlanMessage));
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
            Assert.StartsWith("Kept: the raised ceiling passed its check", session.Page.StateText);
            Assert.False(session.Page.ShowKeep);
            Assert.True(session.Page.CanRemove);
        });

        session.Picks.Enqueue(LoadChoice.Cancel);
        await session.Press(p => p.RemoveAsync());
        Assert.Equal(0, session.Fake.Count(Methods.RemoveOverride));

        session.Picks.Enqueue(LoadChoice.AtRestart);
        await session.Press(p => p.RemoveAsync());
        Assert.Equal([RemoveChoiceText, RemoveChoiceText], session.Questions);
        Assert.All(session.Choices, c => Assert.Equal(
            ("Remove and reload now", "Remove; unload at the next restart", "Cancel"),
            (c.NowLabel, c.AtRestartLabel, c.CancelLabel)));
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

        Assert.Equal(
            "Remove the values another program wrote: romOverride00, romOverride01?\n\n" +
            "They are saved first to a file in the service's data folder. The driver keeps what it loaded " +
            "from them until it loads again, and GPUTuner writes no override before that: afterwards this " +
            "page offers \"Reload the graphics driver now...\" beside a restart of Windows, unless an " +
            "override of GPUTuner's is in the driver's settings beside them; then Windows has to be restarted.",
            Assert.Single(session.Questions));
        Assert.Equal(1, session.Fake.Count(Methods.RemoveForeignOverride));
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "Removed 2 values that GPUTuner did not write: romOverride00, romOverride01. They were saved " +
                "first, to saved-overrides-1763640000000.json in the service's data folder. The driver keeps " +
                "what it loaded from them until it loads again, and GPUTuner writes no override before that: " +
                "reload it now with \"Reload the graphics driver now...\" on this page, or restart Windows.",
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
    public async Task AnOlderServiceWithoutTheForeignRemovalCostsThatButtonOnly()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = Answer(Methods.RemoveForeignOverride, _ => FakeService.Error("unknown_method"));

        await session.Press(p => p.RemoveForeignAsync());

        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.ShowForeignOlder);
            Assert.Equal(
                "The installed service is older than this window and cannot remove another program's values. " +
                "Run gputuner service install again from an administrator terminal.",
                session.Page.ForeignOlderText);
            Assert.False(session.Page.CanRemoveForeign);
            Assert.False(session.Page.HasForeignMessage);
            Assert.True(session.Page.HasState);
            Assert.True(session.Page.CanRunProof);
            Assert.False(session.Page.HasStatusLine);
        });
    }

    [Fact]
    public async Task SwitchingTheAllowSettingOnAsksFirstAndTheBoxShowsWhatTheServiceStored()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);

        session.Answers.Enqueue(false);
        await session.Press(p => p.SetAllowAsync(true));
        Assert.Equal(OverrideViewModel.AllowQuestion, Assert.Single(session.Questions));
        Assert.Equal(0, session.Fake.Count(Methods.SetAllowUnvalidatedOverrides));
        Assert.False(await session.Read(p => p.AllowChecked));
        Assert.StartsWith(
            "Allow power ceilings that have not been validated on this machine?\n\nValidation, a thermal soak",
            OverrideViewModel.AllowQuestion);
        Assert.Contains("Without this switch no ceiling can be raised here", OverrideViewModel.AllowQuestion);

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

    [Theory]
    [InlineData("no_map")]
    [InlineData("foreign_values")]
    [InlineData("proof_needed")]
    [InlineData("restart_needed")]
    [InlineData("invalid_params")]
    [InlineData("out_of_range")]
    [InlineData("not_available")]
    public async Task EachRefusalOfAWriteIsShownInTheServicesSentence(string code)
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = request => Task.FromResult(request["method"]!.GetValue<string>() switch
        {
            Methods.PlanOverride => ProofPlan(),
            Methods.ApplyOverride => FakeOverride.Refusal(code, "the service's own reason for " + code),
            _ => null,
        });

        await session.Press(p => p.RunProofAsync());

        await session.Ui.Run(() =>
        {
            Assert.Equal("Not written. The service's own reason for " + code + ".", session.Page.PlanMessage);
            Assert.True(session.Page.PlanMessageIsError);
            Assert.False(session.Page.ShowAdmin);
            Assert.True(session.Window.IsConnected);
        });
        // A refusal is an answer: what holds is read again, after the plan and after the refusal.
        Assert.Equal(3, session.Fake.Count(Methods.GetOverride));
    }

    [Fact]
    public async Task NotPermittedIsSaidAsNeedsAdministratorWithTheButton()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = Answer(
            Methods.RemoveForeignOverride, _ => FakeOverride.Refusal("access_denied", "this needs an elevated administrator"));

        await session.Press(p => p.RemoveForeignAsync());

        await session.Ui.Run(() =>
        {
            Assert.Equal("Needs administrator: This needs an elevated administrator.", session.Page.ForeignMessage);
            Assert.True(session.Page.ShowAdmin);
            Assert.Equal(
                "The service refused a change on this page because the window does not run as administrator. " +
                "Changing anything here needs the window to run as administrator.",
                session.Page.AdminText);
        });
    }

    [Fact]
    public async Task TheServicesOwnRefusalOfAPlanIsShownInItsSentence()
    {
        await using var session = await OverrideSession.StartAsync();
        session.Fake.Respond = Answer(
            Methods.PlanOverride, _ => FakeOverride.Refusal("out_of_range", "a power ceiling of 2000 W is not a number this app plans"));

        await session.Type(power: "2000");
        await session.Press(p => p.CheckAsync());

        Assert.Equal(
            "Not checked. A power ceiling of 2000 W is not a number this app plans.",
            await session.Read(p => p.PlanMessage));
        Assert.False(await session.Read(p => p.HasPlan));
    }

    [Fact]
    public async Task WhatTheWindowCanSeeIsWrongIsSaidBesideTheBoxAndNothingIsSent()
    {
        await using var session = await OverrideSession.StartAsync();

        async Task Expect(CeilingInput input, string text, string error)
        {
            await session.Ui.Run(() => input.Text = text);
            await session.Ui.Run(() =>
            {
                Assert.Equal(error, input.Error);
                Assert.True(input.HasError);
                Assert.False(session.Page.CanCheck);
            });
        }

        await Expect(session.Page.PowerInput, "abc", "Not a number: give the power ceiling in whole watts, for example 200.");
        await Expect(session.Page.PowerInput, "230.5", "The power ceiling is set in whole watts.");
        await Expect(session.Page.PowerInput, "140", "The power ceiling has to be above the factory maximum of 140.0 W.");
        await Expect(session.Page.PowerInput, "-5", "Not a number: give the power ceiling in whole watts, for example 200.");
        await session.Ui.Run(() => session.Page.PowerInput.Text = string.Empty);
        await Expect(session.Page.CoreInput, "160.55", "Core rail current ceiling is set in tenths of an ampere.");
        await Expect(session.Page.CoreInput, "150", "Core rail current ceiling has to be above the factory maximum of 150.0 A.");
        await Expect(
            session.Page.BoardInput, "ten",
            "Not a number: give the board input current ceiling in amperes, with \".\" as the decimal point, for example 160.5.");
        // On a Windows whose decimal separator is a comma the box still reads only a ".", and says so.
        await Expect(
            session.Page.CoreInput, "250,5",
            "Not a number: give the core rail current ceiling in amperes, with \".\" as the decimal point, for example 160.5.");
        await session.Ui.Run(() => session.Page.CoreInput.Text = string.Empty);
        await session.Press(p => p.CheckAsync());
        Assert.Equal(0, session.Fake.Count(Methods.PlanOverride));

        // Right values can be checked; changing one takes the plan away.
        await session.Type(power: "230", core: "250.5", board: "");
        Assert.True(await session.Read(p => p.CanCheck));
        await session.Press(p => p.CheckAsync());
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"proof\":false,\"power_ceiling_mw\":230000,\"core_rail_ceiling_ma\":250500}"),
            Assert.Single(session.Fake.Requests(Methods.PlanOverride))["params"]!["request"]));
        Assert.True(await session.Read(p => p.HasPlan));
        await session.Type(power: "231");
        Assert.False(await session.Read(p => p.HasPlan));
        Assert.False(await session.Read(p => p.HasPlanMessage));
    }

    [Fact]
    public async Task AWriteThatGoesUnansweredSaysTheOutcomeIsUnknownAndDropsTheConnection()
    {
        await using var session = await OverrideSession.StartAsync(
            s => s.Elevated = true, callTimeout: TimeSpan.FromMilliseconds(400));
        session.Fake.Respond = async request => request["method"]!.GetValue<string>() switch
        {
            Methods.PlanOverride => ProofPlan(),
            Methods.ApplyOverride => await Task.Delay(TimeSpan.FromSeconds(3)).ContinueWith(_ => (JsonNode?)null),
            _ => null,
        };

        await session.Press(p => p.RunProofAsync());

        await session.Ui.Until(() => !session.Window.IsConnected, "the window has dropped the connection");
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "The GPUTuner service did not answer in time, so it is not known whether the values were " +
                "written to the driver's settings. Reconnecting to read what holds.",
                session.Page.PlanMessage);
            Assert.True(session.Page.PlanMessageIsError);
            // What was shown stays, marked old.
            Assert.True(session.Page.IsOld);
            Assert.Equal("GPUTuner has written no override on this GPU.", session.Page.StateText);
        });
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
    public async Task AnOlderServiceLeavesThePageWithOneLine()
    {
        await using var session = await OverrideSession.StartAsync(
            s => s.Fake.Respond = Answer(Methods.GetOverride, _ => FakeService.Error("unknown_method")));

        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "The installed service is older than this window, so this page cannot be shown. Run gputuner " +
                "service install again from an administrator terminal.",
                session.Page.StatusLine);
            Assert.False(session.Page.HasState);
            Assert.False(session.Page.ShowAdmin);
            Assert.False(session.Page.CanReadAgain);
            Assert.False(session.Page.CanCheck);
        });
        // The rest of the window works as before.
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task AGpuWithoutAMapOffersNoCeilingAndAButtonToGiveAnImage()
    {
        await using var session = await OverrideSession.StartAsync();

        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        await session.Settled();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("GPU: Intel(R) UHD Graphics", page.GpuLine);
            Assert.Equal("No firmware image has been given to the service for this GPU.", page.ImageLine);
            Assert.Equal("No map of the factory values: no firmware image has been given for this GPU.", page.NoMapLine);
            Assert.Equal("Give a firmware image...", page.ImageButtonText);
            Assert.Equal(OverrideViewModel.ImageNote, page.ImageNoteText);
            Assert.False(page.HasInputs);
            Assert.True(page.ShowNoInputs);
            Assert.True(page.IsKeyEmpty);
            Assert.False(page.PowerInput.IsOffered);
        });
        Assert.Equal(FakeOverride.OtherGpu, GpuOf(session.Fake.Requests(Methods.GetOverride)[^1]));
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
