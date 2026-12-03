using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A reload of the graphics driver as the page sees it, against the fake service: the
/// questions with three answers and what is sent for each, the wait across the connection the
/// fake drops (as the service does when the adapter is back), each way a reload ends, and the
/// lone "Reload the graphics driver now..." button. The fake restarts nothing: it only answers
/// <c>reload_driver</c>, drops the connection and comes back with the state the test chose.
/// Nothing here reaches the real service, the registry or any hardware.
/// </summary>
public sealed class OverrideReloadTests
{
    private const string Gpu = FakeOverride.Gpu;

    /// <summary>An elevated window whose fake takes every connection the window makes.</summary>
    private static async Task<OverrideSession> Start(Action<OverrideSession>? stage = null)
    {
        var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            stage?.Invoke(s);
        });
        session.KeepServing();
        return session;
    }

    /// <summary>Raised ceilings in the state named, made from the apply example.</summary>
    internal static JsonObject Ceilings(string status, bool loaded = true)
    {
        var state = FakeOverride.WithStatus(Methods.ApplyOverride, status, proof: false);
        state["own"]!["restart_needed"] = status == "written" && !loaded;
        return state;
    }

    /// <summary>The proof in the state named, made from the apply example.</summary>
    internal static JsonObject Proof(string status)
    {
        var state = FakeOverride.WithStatus(Methods.ApplyOverride, status, proof: true);
        state["own"]!["restart_needed"] = status == "written";
        return state;
    }

    /// <summary>A state in which the service has deleted this app's values, as the remove example has it.</summary>
    internal static JsonObject Closed(string status) => FakeOverride.WithStatus(Methods.RemoveOverride, status);

    private static List<string> OverrideMethods(OverrideSession session) => session.Fake.Asked()
        .Where(m => m is Methods.PlanOverride or Methods.ApplyOverride or Methods.RemoveOverride or Methods.ReloadDriver)
        .ToList();

    private static void AssertSentForTheGpu(OverrideSession session, string method) =>
        Assert.All(session.Fake.Requests(method), r => Assert.True(
            JsonNode.DeepEquals(JsonNode.Parse("{\"gpu\":\"pci-10de-2860-0100\"}"), r["params"])));

    /// <summary>The reload question for raised ceilings that are written and not loaded.</summary>
    private const string ReloadQuestionText =
        "Reload the graphics driver now?\n\n" +
        "It loads the values written to the GPU's driver settings: the service then checks at once what the " +
        "driver reports, and the override is in force, on trial, when exactly the planned change shows and " +
        "nothing else moved. If anything else shows, the service removes the values by itself.\n\n" +
        OverridePageTests.ReloadDoes + "\n\n" + OverridePageTests.TakeBack + "\n\n" + OverridePageTests.IfScreenNotBack;

    private const string InForceLine =
        "What came of the reload: the override is in force, on trial. The driver loaded the values and reported " +
        "exactly the planned change, and nothing else moved.";

    public static TheoryData<string, string, bool> Outcomes() => new()
    {
        { "on_trial", InForceLine, false },
        { "kept", "What came of the reload: the override is in force, and kept.", false },
        {
            "ineffective",
            "What came of the reload: closed as ineffective. The maximum the values set did not move, so the " +
            "override does not work on this machine; the service deleted the values.",
            true
        },
        {
            "unexpected",
            "What came of the reload: closed as unexpected. The driver reported a change that was not planned; the " +
            "service deleted the values and reloaded the driver once more.",
            true
        },
        {
            "reload_failed",
            "What came of the reload: closed as reload failed. The display adapter did not come back as it should; " +
            "the service deleted the values and restarted the adapter once more. If the screen or the GPU is still " +
            "not as it was, restart Windows.",
            true
        },
        {
            "written",
            "What came of the reload: still waiting. The driver loaded again but reports the factory values, so the " +
            "override is written and not in force.",
            true
        },
    };

    private static JsonObject OutcomeState(string status) => status switch
    {
        "on_trial" or "kept" => Ceilings(status),
        "written" => Ceilings(status, loaded: false),
        _ => Closed(status),
    };

    [Theory]
    [MemberData(nameof(Outcomes))]
    public async Task WriteAndReloadNowEndsInEachOutcomeWithItsLine(string status, string line, bool isError)
    {
        await using var session = await Start(s => s.Fake.Outcomes.Enqueue(OutcomeState(status)));
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.PlanWithOnlyWarnings());
        await session.Type(power: "230", core: "250");
        await session.Press(p => p.CheckAsync());
        session.Picks.Enqueue(LoadChoice.Now);

        await session.Press(p => p.WriteAsync());

        Assert.Equal(OverridePageTests.WriteChoiceText, session.Questions[^1]);
        Assert.Equal([Methods.PlanOverride, Methods.ApplyOverride, Methods.ReloadDriver], OverrideMethods(session));
        AssertSentForTheGpu(session, Methods.ReloadDriver);
        // The service dropped the connection after its answer, and the window came back by itself.
        Assert.Equal(2, session.Connections);
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(line, page.PlanMessage);
            Assert.Equal(isError, page.PlanMessageIsError);
            Assert.False(page.CarriesReload);
            Assert.False(page.HasReloadStateLine);
            Assert.True(session.Window.IsConnected);
            Assert.Equal(status == "written", page.ShowReload);
            Assert.False(page.IsOld);
        });
    }

    [Fact]
    public async Task WriteAtTheNextRestartAndCancelReloadNothing()
    {
        await using var session = await Start();
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.PlanWithOnlyWarnings());
        await session.Type(power: "230", core: "250");
        await session.Press(p => p.CheckAsync());

        session.Picks.Enqueue(LoadChoice.Cancel);
        await session.Press(p => p.WriteAsync());
        Assert.Equal("Nothing was written: you chose not to go on.", await session.Read(p => p.PlanMessage));
        Assert.Equal([Methods.PlanOverride], OverrideMethods(session));

        session.Picks.Enqueue(LoadChoice.AtRestart);
        await session.Press(p => p.WriteAsync());
        Assert.Equal([Methods.PlanOverride, Methods.ApplyOverride], OverrideMethods(session));
        Assert.Equal(1, session.Connections);
        await session.Ui.Run(() =>
        {
            // Written for the next restart: the button that reloads now is there.
            Assert.True(session.Page.ShowReload);
            Assert.True(session.Page.CanReload);
        });
    }

    [Fact]
    public async Task RemoveAndReloadNowEndsWithTheFactoryValuesAgain()
    {
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("kept"));
            s.Fake.RemoveLeavesPending = true;
            s.Fake.Outcomes.Enqueue(Closed("none"));
        });
        session.Picks.Enqueue(LoadChoice.Now);

        await session.Press(p => p.RemoveAsync());

        Assert.Equal(OverridePageTests.RemoveChoiceText, Assert.Single(session.Questions));
        Assert.Equal([Methods.RemoveOverride, Methods.ReloadDriver], OverrideMethods(session));
        AssertSentForTheGpu(session, Methods.RemoveOverride);
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "What came of the reload: the override is removed, and the driver reports the factory values again.",
                session.Page.KeepRemoveMessage);
            Assert.False(session.Page.KeepRemoveMessageIsError);
            Assert.Equal("GPUTuner has written no override on this GPU.", session.Page.StateText);
        });
    }

    [Fact]
    public async Task RemoveNowWithNothingLeftPendingReloadsNothing()
    {
        await using var session = await Start(s => s.Fake.State(Ceilings("written", loaded: false)));
        session.Picks.Enqueue(LoadChoice.Now);

        await session.Press(p => p.RemoveAsync());

        Assert.Equal([Methods.RemoveOverride], OverrideMethods(session));
        Assert.Equal(
            "Done: every value that was still as GPUTuner wrote it was deleted. Nothing had to be reloaded: the " +
            "driver holds none of GPUTuner's values.",
            await session.Read(p => p.KeepRemoveMessage));

        session.Picks.Enqueue(LoadChoice.Cancel);
        await session.Ui.Run(() => session.Fake.State(Ceilings("kept")));
        await session.Press(p => p.ReadAgainAsync());
        await session.Press(p => p.RemoveAsync());
        Assert.Equal([Methods.RemoveOverride], OverrideMethods(session));
    }

    public static TheoryData<string, bool> ReloadButtonStates() => new()
    {
        { "none", false },
        { "written, not loaded", true },
        { "written, loaded", false },
        { "removal_pending", true },
        { "on_trial", false },
        { "kept", false },
        { "under way", false },
    };

    [Theory]
    [MemberData(nameof(ReloadButtonStates))]
    public async Task TheLoneReloadButtonShowsOnlyWhileTheDriverHasToLoadAgain(string state, bool shown)
    {
        await using var session = await Start(s =>
        {
            s.Fake.Outcomes.Enqueue(Closed("none"));
            s.Fake.State(StateNamed(state));
        });
        JsonObject StateNamed(string name) => name switch
        {
            "none" => Closed("none"),
            "written, not loaded" => Ceilings("written", loaded: false),
            "written, loaded" => Ceilings("written", loaded: true),
            "removal_pending" => Closed("removal_pending"),
            "under way" => Under(Ceilings("written", loaded: false)),
            _ => Ceilings(name),
        };

        await session.Ui.Run(() =>
        {
            Assert.Equal(shown, session.Page.ShowReload);
            Assert.Equal(shown, session.Page.CanReload);
            Assert.Equal(shown, session.Page.ShowReloadCard);
            Assert.Equal(state == "under way", session.Page.HasReloadStateLine);
        });

        await session.Press(p => p.ReloadAsync());
        Assert.Equal(shown ? 1 : 0, session.Questions.Count);
        if (!shown) Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
    }

    private static JsonObject Under(JsonObject state)
    {
        state["reload_begun_at_unix_s"] = FakeOverride.ReloadBegun;
        return state;
    }

    [Fact]
    public async Task TheLoneReloadAsksOnceSaysWhatAReloadDoesAndLoadsTheValues()
    {
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.Outcomes.Enqueue(Ceilings("on_trial"));
        });

        session.Answers.Enqueue(false);
        await session.Press(p => p.ReloadAsync());
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal("Nothing was reloaded: you chose not to go on.", await session.Read(p => p.ReloadMessage));

        await session.Press(p => p.ReloadAsync());

        Assert.Equal([ReloadQuestionText, ReloadQuestionText], session.Questions);
        Assert.Empty(session.Choices);
        Assert.Equal([Methods.ReloadDriver], OverrideMethods(session));
        AssertSentForTheGpu(session, Methods.ReloadDriver);
        await session.Ui.Run(() =>
        {
            Assert.Equal(InForceLine, session.Page.ReloadMessage);
            Assert.False(session.Page.ReloadMessageIsError);
            Assert.True(session.Page.ShowReloadCard);
            Assert.False(session.Page.ShowReload);
            Assert.True(session.Page.CanKeep);
        });
    }

    [Fact]
    public void TheReloadQuestionForARemovalSaysWhatItIsForAndHowBusyTheGpuIs()
    {
        var pending = new OverrideState(Gpu, OverrideStatus.RemovalPending, null, null, null, null, null, null, null, null);
        Assert.Equal(
            "Reload the graphics driver now?\n\nIt lets go of the values that were deleted from the GPU's driver " +
            "settings: the service then checks that the driver reports the factory values again.\n\n" +
            OverrideViewModel.ReloadDoes + " How busy the GPU is could not be told: no reading of it has arrived.\n\n" +
            OverrideViewModel.TakeBack + "\n\n" + OverridePageTests.IfScreenNotBack,
            OverrideViewModel.ReloadQuestion(pending, null));

        var idle = new TelemetrySample(
            0, false, null, null, null, null, null, null, null, null, null, 0, null, 0, 0, null, null, null, null, null);
        Assert.Null(OverrideViewModel.BusyLine(idle));
        Assert.Equal(
            "The GPU is not idle in the latest reading: graphics 12 %, video decoder 3 %. A program is using it.",
            OverrideViewModel.BusyLine(idle with { GpuUtilPercent = 12, DecoderUtilPercent = 3 }));
        Assert.Equal(
            "How busy the GPU is could not be told: the latest reading does not say.",
            OverrideViewModel.BusyLine(idle with { GpuUtilPercent = null }));
    }

    [Fact]
    public async Task WindowsAskingForARestartIsSaidAtOnceAndNothingIsWaitedFor()
    {
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.ReloadAnswer = "windows_restart_needed";
        });

        await session.Press(p => p.ReloadAsync());

        Assert.Equal(1, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal(1, session.Connections);
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "Windows answered that it cannot restart the display adapter now: this machine needs a restart of " +
                "Windows for the driver to load again. Nothing else was done, and the override stays written, and " +
                "not loaded by the driver.",
                session.Page.ReloadMessage);
            Assert.True(session.Page.ReloadMessageIsError);
            Assert.False(session.Page.CarriesReload);
            Assert.StartsWith("Written: GPUTuner's values are in the driver's settings exactly", session.Page.StateText);
            Assert.True(session.Page.CanReload);
            Assert.True(session.Window.IsConnected);
        });
    }

    [Fact]
    public async Task NinetySecondsWithoutAnEndAreSaidAndTheWaitStops()
    {
        await using var session = await Start(s => s.Fake.State(Ceilings("written", loaded: false)));
        await session.UseClock();

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(
            () => session.Connections == 2 && session.Window.IsConnected && session.Page.HasReloadStateLine,
            "the window is back and reads the reload under way");
        Assert.True(await session.Read(p => p.CarriesReload));
        session.Clock += TimeSpan.FromSeconds(89);
        await Task.Delay(1500);
        Assert.True(await session.Read(p => p.CarriesReload));
        session.Clock += TimeSpan.FromSeconds(2);
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));

        await session.Ui.Run(() =>
        {
            Assert.Equal(
                $"No end of the reload within 90 seconds: the state still says that the reload begun " +
                $"{Format.LocalTime(FakeOverride.ReloadBegun)} is under way. The service goes on by itself; Read " +
                "again shows what holds.",
                session.Page.ReloadMessage);
            Assert.True(session.Page.ReloadMessageIsError);
            Assert.False(session.Page.CarriesReload);
            Assert.Equal(
                $"A reload of the graphics driver began {Format.LocalTime(FakeOverride.ReloadBegun)} and is under way: " +
                "the display adapter is being restarted. What came of it shows here once the driver has loaded again.",
                session.Page.ReloadStateLine);
            Assert.True(session.Page.CanReadAgain);
        });
    }

    [Fact]
    public async Task WhatThePageWaitsForSurvivesTheLossOfTheConnection()
    {
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.Outcomes.Enqueue(Ceilings("on_trial"));
            s.Fake.ReadsUnderWay = 2;
        });

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(
            () => !session.Window.IsConnected && session.Page.CarriesReload, "the connection is gone, the wait is not");
        await session.Ui.Run(() =>
        {
            Assert.Equal(OverrideViewModel.ReloadingLine, session.Page.ReloadMessage);
            Assert.False(session.Page.ReloadMessageIsError);
        });
        await session.Ui.Until(() => session.Window.IsConnected, "the window is back");
        await pressing.WaitAsync(TimeSpan.FromSeconds(15));

        Assert.Equal(InForceLine, await session.Read(p => p.ReloadMessage));
        Assert.Equal(1, session.Fake.Count(Methods.ReloadDriver));
        // The read after reconnecting and the reads once a second after it.
        Assert.True(session.Fake.Count(Methods.GetOverride) >= 4);
    }

    [Fact]
    public async Task AStateThatArrivesAsAnEventEndsTheWait()
    {
        await using var session = await Start(s => s.Fake.State(Ceilings("written", loaded: false)));
        await session.Ui.Run(() => session.Page.ReloadPoll = TimeSpan.FromHours(1));

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(
            () => session.Connections == 2 && session.Window.IsConnected && session.Page.HasReloadStateLine,
            "the window is back and reads the reload under way");
        await session.Ui.Until(() => session.Page.CanReadAgain, "the read after reconnecting is in");
        var reads = session.Fake.Count(Methods.GetOverride);
        session.Fake.State(Ceilings("on_trial"));
        await session.PushEventAsync();
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));

        Assert.Equal(InForceLine, await session.Read(p => p.ReloadMessage));
        Assert.Equal(reads, session.Fake.Count(Methods.GetOverride));
    }

    [Fact]
    public async Task ASecondGpuSelectedMeanwhileGetsNoneOfTheLinesAndTheFirstShowsThemAgain()
    {
        await using var session = await Start(s => s.Fake.State(Ceilings("written", loaded: false)));
        await session.Ui.Run(() => session.Page.ReloadPoll = TimeSpan.FromHours(1));

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(
            () => session.Connections == 2 && session.Window.IsConnected && session.Page.HasReloadStateLine,
            "the window is back and reads the reload under way");
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        await session.Ui.Until(() => session.Page.HasState && session.Page.GpuLine == "GPU: Intel(R) UHD Graphics", "the second GPU is shown");
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.HasReloadMessage);
            Assert.False(session.Page.HasReloadStateLine);
            Assert.True(session.Page.CarriesReload);
        });

        session.Fake.State(Ceilings("on_trial"));
        await session.PushEventAsync();
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.HasReloadMessage);
            Assert.False(session.Page.HasPlanMessage);
            Assert.False(session.Page.CarriesReload);
        });

        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        await session.Settled();
        await session.Ui.Run(() =>
        {
            Assert.Equal(InForceLine, session.Page.ReloadMessage);
            Assert.StartsWith("On trial:", session.Page.StateText);
        });
    }

    [Fact]
    public async Task NotElevatedTheReloadButtonIsOffAndNothingIsSent()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Fake.State(Ceilings("written", loaded: false)));

        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.ShowReload);
            Assert.False(session.Page.CanReload);
            Assert.True(session.Page.ShowAdmin);
            Assert.Equal(Elevation.Needed, session.Page.NeedsAdminTip);
        });
        await session.Press(p => p.ReloadAsync());
        await session.Press(p => p.RemoveAsync());

        Assert.Empty(session.Questions);
        Assert.Equal(0, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal(0, session.Fake.Count(Methods.RemoveOverride));
    }

    [Fact]
    public async Task AReloadWhoseAnswerIsLostIsNotSentAgainWhenTheStateShowsItUnderWay()
    {
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.LoseAnswerOnce.Add(Methods.ReloadDriver);
            s.Fake.Outcomes.Enqueue(Ceilings("on_trial"));
            s.Fake.ReadsUnderWay = 3;
        });

        await session.Press(p => p.ReloadAsync());

        Assert.Equal(1, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal(InForceLine, await session.Read(p => p.ReloadMessage));
    }

    [Fact]
    public async Task AReloadWhoseAnswerIsLostIsNotSentAgainWhenItHasEndedByTheNextRead()
    {
        // No read finds it under way: by the time the window is connected again the
        // driver reports the planned change. A second reload_driver would be refused.
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.LoseAnswerOnce.Add(Methods.ReloadDriver);
            s.Fake.Outcomes.Enqueue(Ceilings("on_trial"));
        });

        await session.Press(p => p.ReloadAsync());

        Assert.Equal(1, session.Fake.Count(Methods.ReloadDriver));
        Assert.Equal(InForceLine, await session.Read(p => p.ReloadMessage));
        Assert.False(await session.Read(p => p.ReloadMessageIsError));
    }

    /// <summary>
    /// Brief P48-X: the reload is carried out, and the connection ends before its answer can be
    /// written. The service's reload ends all the same; the fake's did not (it ended a reload
    /// only when it dropped the connection after a written answer), so the page read "under
    /// way" for ninety seconds. The page's clock stands still here: only an end ends the wait.
    /// </summary>
    [Fact]
    public async Task AReloadWhoseConnectionEndsBeforeItsAnswerIsWrittenStillEnds()
    {
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.Outcomes.Enqueue(Ceilings("on_trial"));
            s.Fake.ReloadAnswerHeld = release.Task;
        });
        await session.UseClock();
        var first = session.Connection;

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(
            () => session.Fake.Event()["data"]!["state"]!["reload_begun_at_unix_s"] is not null,
            "the reload is carried out");
        // The reload is carried out; its connection ends before the answer.
        await first.DisposeAsync();
        await session.Ui.Until(
            () => session.Connections == 2 && session.Window.IsConnected && session.Page.HasReloadStateLine,
            "the window is back and reads the reload under way");
        release.SetResult();
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));

        Assert.Equal(InForceLine, await session.Read(p => p.ReloadMessage));
        Assert.Equal(1, session.Fake.Count(Methods.ReloadDriver));
    }

    [Theory]
    [InlineData(OverrideStatus.Written, OverrideStatus.OnTrial, true)]
    [InlineData(OverrideStatus.RemovalPending, OverrideStatus.None, true)]
    [InlineData(OverrideStatus.Written, OverrideStatus.Written, false)]
    [InlineData(OverrideStatus.RemovalPending, OverrideStatus.RemovalPending, false)]
    [InlineData(OverrideStatus.Kept, OverrideStatus.None, false)]
    [InlineData(OverrideStatus.Other, OverrideStatus.OnTrial, false)]
    public void AReloadHasEndedWhenTheStatusItWasAskedInIsLeft(OverrideStatus from, OverrideStatus now, bool ended) =>
        Assert.Equal(ended, OverrideViewModel.ReloadEnded(from, now));

    [Fact]
    public async Task AReloadThatNeverArrivedIsSentAgainOnTheNextConnection()
    {
        await using var session = await Start(s =>
        {
            s.Fake.State(Ceilings("written", loaded: false));
            s.Fake.HangUpOnce.Add(Methods.ReloadDriver);
            s.Fake.Outcomes.Enqueue(Ceilings("on_trial"));
        });

        await session.Press(p => p.ReloadAsync());

        Assert.Equal(2, session.Fake.Count(Methods.ReloadDriver));
        AssertSentForTheGpu(session, Methods.ReloadDriver);
        Assert.Equal(InForceLine, await session.Read(p => p.ReloadMessage));
    }
}
