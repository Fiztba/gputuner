using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Tests page against the fake service, and the program that runs the test. Nothing
/// here starts the command line, reaches the real service or loads a GPU: the session answers in
/// the command line's place.
/// </summary>
public sealed class TestsPageTests
{
    private static JsonObject Curve(long offsetKhz = 90000) => new()
    {
        [FakeTuning.VfKey] = JsonSerializer.SerializeToNode(VfSetting.OfShape(new VfShapeSetting(offsetKhz, 900000)), JsonOptions.Wire),
    };

    private static async Task<TuningSession> Start(Action<TuningSession>? stage = null)
    {
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
            s.Tuning.ServeTests();
            stage?.Invoke(s);
        });
        await session.Settled();
        await session.Ui.Until(() => session.Window.HasTestsPage, "the page is listed");
        return session;
    }

    private static TestsViewModel Page(TuningSession session) => session.Window.TestsCard;

    [Fact]
    public async Task AServiceWithoutTestsHasNoPageAndNoNotes()
    {
        await using var session = await TuningSession.StartAsync(s =>
            s.Tuning.AddProfile("Fast", new JsonObject { ["memory_clock_offset_khz"] = 800000 }, "kept"));
        await session.Settled();
        await session.Ui.RunAsync(() => Page(session).Reading);
        await session.Ui.Run(() =>
        {
            Assert.False(session.Window.HasTestsPage);
            Assert.Equal(string.Empty, session.Card.Profiles.Single().TestNote);
            Assert.False(Page(session).CanStart);
        });
    }

    [Fact]
    public async Task ATestIsStartedFollowedAndEndsAsPassed()
    {
        await using var session = await Start();
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal((TestsViewModel.OwnSettings, string.Empty), (page.Name, page.Values));
            Assert.Equal((TestsViewModel.NotTestedWord, StateKind.Information), (page.Badge, page.BadgeKind));
            Assert.Equal((true, true, TestsViewModel.LengthNote), (page.CanStart, page.StartIsPrimary, page.StartNote));
            Assert.False(page.HasFigures);
        });

        var ended = session.HoldTest();
        var run = session.Ui.RunAsync(page.StartAsync);
        await session.Ui.Until(() => page.StartWord == TestsViewModel.StartingText, "it says that it starts");
        await session.Ui.Run(() => Assert.False(page.CanStart));
        // Another press meanwhile starts nothing.
        await session.Ui.RunAsync(page.StartAsync);
        Assert.Equal([(FakeTuning.Gpu, TestKind.Stability)], session.TestsStarted);

        session.Tuning.TestRuns(220);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.IsRunning, "it runs");
        await session.Ui.Run(() =>
        {
            Assert.Equal(("6:20 left", 600d, 220d), (page.TimeLeft, page.Seconds, page.Lasted));
            Assert.Equal((true, TestsViewModel.StopText, false), (page.CanStop, page.StopWord, page.HasBar));
            page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83400, 96000));
            page.ObserveSample(FakeTuning.OtherGpu, Sample(5000, 40000, null));
            Assert.Equal(("142 W", "83 °C", "96 °C"), (page.Power, page.CoreTemp, page.HotspotTemp));
        });

        // It has had its ten minutes and is still getting warmer: when it ends is not known.
        session.Tuning.TestRuns(660);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.HasStabilityNote, "it goes on");
        await session.Ui.Run(() =>
            Assert.Equal((TestsViewModel.HeatSettling, "Up to 9 min left", 1200d, 660d), (page.StabilityNote, page.TimeLeft, page.Seconds, page.Lasted)));

        session.Tuning.Tested(FakeTuning.Pass(session.Now, ending: FakeTuning.Ending()));
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.IsIdle, "it ended");
        ended.SetResult(string.Empty);
        await run;
        await session.Ui.Run(() =>
        {
            Assert.Equal((TestsViewModel.PassedWord, StateKind.Fine, "just now"), (page.Badge, page.BadgeKind, page.BadgeNote));
            Assert.Equal((false, false), (page.HasStabilityNote, page.HasPassedRemark));
            // Nothing is left to do: Start steps back, no bar, and the figures are in Details.
            Assert.Equal((true, false, true, false, false), (page.CanStart, page.StartIsPrimary, page.StartIsStandard, page.HasBar, page.HasProblem));
            Assert.Equal(
                [
                    "Tested", "Ended", "Result", "Core voltage tested", "Memory tested", "Power", "Temperature", "Power at the end",
                    "Heat at the end", "Graphics driver",
                ],
                page.Figures.Select(row => row.Name));
            Assert.Equal("Every answer was right for 10 min.", page.Figures[2].Reason);
            Assert.Equal("720 to 940 mV", page.Figures[3].Reason);
            Assert.Equal("130 W on average, 150 W at most", page.Figures[5].Reason);
            Assert.Equal("140 W at full load, held by the temperature limit", page.Figures[7].Reason);
            Assert.Equal("Core 85 °C, hotspot 97 °C", page.Figures[8].Reason);
            // The list stays the same object while the result does.
            var figures = page.Figures;
            page.ObserveSample(FakeTuning.Gpu, Sample(20000, 50000, 60000));
            session.Card.RenderAgain();
            Assert.Same(figures, page.Figures);
        });
    }

    [Fact]
    public async Task WhyATestDidNotBeginIsSaidInTheServicesWords()
    {
        await using var session = await Start();
        var page = Page(session);
        session.TestAnswer = _ => Task.FromResult("A calibration of the adapter budget is under way; start the test after it.");
        await session.Ui.RunAsync(page.StartAsync);
        await session.Ui.Run(() =>
        {
            Assert.Equal("A calibration of the adapter budget is under way; start the test after it.", page.Problem);
            Assert.True(page.CanStart);
        });

        // A program that is not there; the line of before is gone.
        session.TestAnswer = _ => throw new FileNotFoundException(TestProgram.NotInstalled);
        await session.Ui.RunAsync(page.StartAsync);
        await session.Ui.Run(() => Assert.Equal(TestProgram.NotInstalled, page.Problem));

        // A test that ended before the window heard of it: its result is on the page and says more.
        session.TestAnswer = _ =>
        {
            session.Tuning.Tested(FakeTuning.Result("not_finished", "the load could not go on after 0 s: no GPU has these ids", session.Now));
            return Task.FromResult("The test was not finished, so it says nothing.");
        };
        await session.Ui.RunAsync(page.StartAsync);
        await session.Ui.Run(() =>
        {
            Assert.False(page.HasProblem);
            Assert.Equal((true, StateKind.Attention, TestsViewModel.NotFinishedTitle), (page.HasBar, page.BarKind, page.BarTitle));
            Assert.Equal("The load could not go on after 0 s.", page.BarMessage);
            // It says nothing about the settings.
            Assert.Equal(TestsViewModel.NotTestedWord, page.Badge);
        });
    }

    [Fact]
    public async Task StopAsksTheServiceAndLeavesNothingBehind()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 3600));
            s.Tuning.TestRuns(30);
        });
        var page = Page(session);
        await session.Ui.Until(() => page.CanStop, "it can be stopped");
        await session.Ui.RunAsync(page.StopAsync);
        Assert.Equal(1, session.Tuning.Count(Methods.CancelTest));
        await session.Ui.Run(() => Assert.Equal((TestsViewModel.StoppingText, false), (page.StopWord, page.CanStop)));

        session.Tuning.TestStopped();
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.IsIdle, "it ended");
        await session.Ui.Run(() =>
            Assert.Equal((TestsViewModel.PassedWord, "1 hour ago", false, false), (page.Badge, page.BadgeNote, page.HasBar, page.HasProblem)));
    }

    [Fact]
    public async Task AStopThatIsRefusedSaysWhyAndOneThatCameTooLateSaysNothing()
    {
        await using var session = await Start(s => s.Tuning.TestRuns(30));
        var page = Page(session);
        var code = "access_denied";
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == Methods.CancelTest ? FakeService.Error(code) : null);
        await session.Ui.Until(() => page.CanStop, "it can be stopped");
        await session.Ui.RunAsync(page.StopAsync);
        await session.Ui.Run(() => Assert.StartsWith("Not stopped. ", page.Problem, StringComparison.Ordinal));
        code = "not_available";
        await session.Ui.RunAsync(page.StopAsync);
        await session.Ui.Run(() => Assert.Equal((string.Empty, true), (page.Problem, page.CanStop)));
    }

    [Fact]
    public async Task AProfileOnTrialThatPassedIsOfferedToBeKept()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve());
            s.Tuning.ApplyProfileElsewhere("Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal(("Undervolt", "Core clock +90 MHz, voltage limit 900 mV"), (page.Name, page.Values));
            // Not asked before the test: Start is the thing to do.
            Assert.Equal((TestsViewModel.NotTestedWord, false, true), (page.Badge, page.AsksToKeep, page.StartIsPrimary));
        });

        session.Tuning.Tested(FakeTuning.Pass(session.Now), profile: "Undervolt");
        await session.PushProfilesEventAsync();
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.AsksToKeep, "it asks");
        await session.Ui.Run(() =>
        {
            Assert.Equal((TestsViewModel.PassedWord, false, true), (page.Badge, page.StartIsPrimary, page.CanKeep));
            Assert.Equal("Keep the profile Undervolt?", page.KeepTitle);
        });
        await session.Ui.RunAsync(page.KeepAsync);
        Assert.Equal(1, session.Tuning.Count(Methods.Keep));
        await session.Ui.Until(() => !page.AsksToKeep, "it was kept");
        await session.Ui.Run(() => Assert.Equal((TestsViewModel.PassedWord, false), (page.Badge, page.HasProblem)));
    }

    [Fact]
    public async Task AFailureIsABarUntilSomethingIsAppliedOrADayIsOver()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 7200));
            s.Tuning.AddProfile("Undervolt", Curve(), "failed");
            s.Tuning.Tested(
                FakeTuning.Result("failed", "the GPU gave a wrong answer after 3 min 12 s: 3 of 1024 float answers were wrong. What was applied was put back", s.Now - 20),
                profile: "Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal((true, StateKind.Problem, "Undervolt failed"), (page.HasBar, page.BarKind, page.BarTitle));
            Assert.Equal("The GPU gave a wrong answer after 3 min 12 s. " + TestsViewModel.PutBack, page.BarMessage);
            // The card is about what is applied now.
            Assert.Equal((TestsViewModel.OwnSettings, TestsViewModel.PassedWord), (page.Name, page.Badge));
            Assert.Contains("3 of 1024", page.Figures.Single(row => row.Name == "Result").Reason);
            Assert.Equal("Undervolt", page.Figures[0].Reason);
        });

        // A day later it is in Details only.
        session.Now += TestsViewModel.BarSeconds;
        await session.Ui.Run(() => Assert.Equal((false, true), (page.HasBar, page.HasFigures)));
        session.Now -= TestsViewModel.BarSeconds;

        // Applied again, it is the card that says it.
        session.Tuning.ApplyProfileElsewhere("Undervolt");
        session.Tuning.State(state => state["applied_at_unix_s"] = session.Now - 5);
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => page.Name == "Undervolt", "it is applied");
        await session.Ui.Run(() => Assert.Equal((false, TestsViewModel.FailedWord, StateKind.Problem), (page.HasBar, page.Badge, page.BadgeKind)));
    }

    [Fact]
    public async Task ThatTheSettingsWerePutBackIsSaidOnlyWhenTheyWere()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.ApplyElsewhere(Curve());
            s.Tuning.Tested(
                FakeTuning.Result("failed", "the GPU stopped answering after 9 s. What was applied could not be put back: the driver refused", s.Now),
                values: Curve());
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal("The settings failed", page.BarTitle);
            Assert.EndsWith(TestsViewModel.NotPutBack, page.BarMessage, StringComparison.Ordinal);
        });

        // Before the tuning state says so, nothing is claimed.
        session.Tuning.Tested(
            FakeTuning.Result("failed", "the GPU stopped answering after 9 s. What was applied was put back", session.Now + 1), values: Curve());
        await session.PushTestEventAsync();
        await session.Ui.Until(() => !page.BarMessage.Contains("could not", StringComparison.Ordinal), "the newer one shows");
        await session.Ui.Run(() => Assert.DoesNotContain(TestsViewModel.PutBack, page.BarMessage));
    }

    [Fact]
    public async Task AFailureOfTheGpusOwnSettingsSaysThatNoTuneIsToBlame()
    {
        await using var session = await Start(s => s.Tuning.Tested(
            FakeTuning.Result("failed", "the GPU gave a wrong answer after 9 s: 1 of 1024 float answers were wrong", s.Now)));
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal(TestsViewModel.OwnSettingsFailedTitle, page.BarTitle);
            Assert.Equal("The GPU gave a wrong answer after 9 s.", page.BarMessage);
            Assert.Equal(TestsViewModel.FailedWord, page.Badge);
        });
    }

    [Theory]
    [InlineData("565.90", FakeTuning.Firmware, TestsViewModel.OlderDriver, "Tested on an older graphics driver")]
    [InlineData("572.16", FakeTuning.Firmware, TestsViewModel.OtherDriver, "Tested on another graphics driver")]
    [InlineData(FakeTuning.Driver, "95.06.25.00.09", TestsViewModel.OlderFirmware, "Tested on older GPU firmware")]
    public async Task APassOfAnotherDriverOrFirmwareStaysAPassAndIsWarnedAbout(string driver, string firmware, string which, string note)
    {
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve(), "kept", applyAtStart: true, canApplyAtStart: true);
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 90000, driver, firmware), profile: "Undervolt");
            s.Tuning.ApplyProfileElsewhere("Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal((TestsViewModel.PassedWord, StateKind.Attention, which), (page.Badge, page.BadgeKind, page.BadgeNote));
            // A new test is the user's choice: nothing asks for it.
            Assert.Equal((false, true, false), (page.StartIsPrimary, page.CanStart, page.HasBar));
            Assert.Equal(note, session.Card.Profiles.Single().TestNote);
        });
    }

    [Theory]
    [InlineData("566.14", "572.16", true)]
    [InlineData("572.16", "566.14", false)]
    [InlineData("999.99", "1000.01", true)]
    [InlineData("95.06.25.00.4A", "95.06.25.00.9", false)]
    [InlineData("95.06.25.00.09", "95.06.25.00.4a", true)]
    [InlineData("95.06.25.00.4a", "95.06.25.00.4A", false)]
    public void VersionsAreComparedPartByPart(string then, string now, bool older) =>
        Assert.Equal(older, TestsViewModel.IsOlder(then, now));

    [Fact]
    public async Task WhatAPassAloneWouldNotSayStandsOnTheCard()
    {
        await using var session = await Start(s =>
            s.Tuning.Tested(FakeTuning.Pass(s.Now, ending: FakeTuning.Ending(raisedMw: 225_000, settled: false, battery: true))));
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            // Neither is a failure: the pass is as any other.
            Assert.Equal((TestsViewModel.PassedWord, StateKind.Fine, false), (page.Badge, page.BadgeKind, page.HasBar));
            Assert.Equal("Held at 140 W by the temperature limit, so 225 W was not tested.\n" + TestsViewModel.BatteryHelped, page.PassedRemark);
            Assert.Equal(
                ["140 W at full load, held by the temperature limit", "Core 85 °C, hotspot 97 °C; still getting warmer", "225 W, not reached", "It had to help the power adapter"],
                page.Figures.Skip(7).Take(4).Select(row => row.Reason));
        });

        // Not while another test runs.
        session.Tuning.TestRuns(5);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.IsTesting && !page.HasPassedRemark, "it runs again");
    }

    [Fact]
    public void ARaisedLimitThatWasReachedOrIsNotKnownToBeMissedIsNotRemarkedOn()
    {
        static TestEnding Of(long? drawn, long? raised, LimiterReason? by) => new(true, drawn, by, raised, null, null, null, false);
        Assert.Equal(string.Empty, TestsViewModel.RemarkOf(Of(202_500, 225_000, null)));
        Assert.Equal(string.Empty, TestsViewModel.RemarkOf(Of(null, 225_000, null)));
        Assert.Equal(string.Empty, TestsViewModel.RemarkOf(Of(140_000, null, LimiterReason.Thermal)));
        Assert.Equal("The GPU drew 202 W, so 225 W was not tested.", TestsViewModel.RemarkOf(Of(202_400, 225_000, LimiterReason.Power)));
    }

    [Fact]
    public async Task OnlyProfilesThatNeedATestSaySo()
    {
        await using var session = await Start(s =>
        {
            s.Elevated = true;
            s.Tuning.AddProfile("Fast", new JsonObject { ["memory_clock_offset_khz"] = 800000 }, "kept");
            s.Tuning.AddProfile("Tested", Curve(), "kept", applyAtStart: true, canApplyAtStart: true);
            s.Tuning.Tested(FakeTuning.Pass(s.Now), profile: "Tested");
            s.Tuning.AddProfile("Quiet", new JsonObject { ["power_limit_mw"] = 110000 }, "kept", applyAtStart: true, canApplyAtStart: true);
            // Above the factory maximum: only a limit, but one that needs a pass too.
            s.Tuning.AddProfile("Raised", new JsonObject { ["power_limit_mw"] = 190000 }, "kept", canApplyAtStart: true);
            s.Tuning.AddProfile("Raised and tested", new JsonObject { ["power_limit_mw"] = 200000 }, "kept", canApplyAtStart: true);
            s.Tuning.Tested(FakeTuning.Pass(s.Now), profile: "Raised and tested");
        });
        await session.Ui.Run(() => Assert.Equal(
            [
                ("Fast", TestsViewModel.AutomaticNotTested, false), ("Tested", string.Empty, true), ("Quiet", string.Empty, true),
                ("Raised", TestsViewModel.AutomaticNotTested, false), ("Raised and tested", string.Empty, true),
            ],
            session.Card.Profiles.Select(row => (row.Name, row.TestNote, row.CanSetAtStart))));
    }

    [Fact]
    public async Task WithAnotherValueBesideItAResultIsNotTheProfiles()
    {
        var both = Curve();
        both["power_limit_mw"] = 110000;
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve(), "kept");
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 60), profile: "Undervolt");
            s.Tuning.ApplyProfileElsewhere("Undervolt");
            s.Tuning.State(state => state["applied"]!["power_limit_mw"] = 110000);
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal((TestsViewModel.AppliedSettings, TestsViewModel.NotTestedWord), (page.Name, page.Badge));
            Assert.Contains("Power 110 W", page.Values);
        });

        // Its own result is found by the values.
        JsonObject? applied = null;
        session.Tuning.State(state => applied = state["applied"]!.DeepClone().AsObject());
        session.Tuning.Tested(FakeTuning.Pass(session.Now), values: applied);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.Badge == TestsViewModel.PassedWord, "its own result shows");
    }

    [Fact]
    public async Task WhatStandsInTheWayOfAStartIsSaidBesideTheButton()
    {
        await using var session = await Start();
        var page = Page(session);
        void Blocked(string note) => Assert.Equal((false, note), (page.CanStart, page.StartNote));
        await session.Ui.Run(() =>
        {
            SystemSample On(bool? ac) => new(0, ac, true, false, ac == false, null, 80, false);
            page.ObserveSystem(On(false));
            Blocked(TestsViewModel.OnBatteryNote);
            // Not known is not "on battery": the service decides.
            page.ObserveSystem(On(null));
            Assert.True(page.CanStart);
        });

        session.Tuning.TestRuns(10, FakeTuning.OtherGpu);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => !page.CanStart, "another GPU is tested");
        await session.Ui.Run(() =>
        {
            Blocked(TestsViewModel.OtherGpuNote);
            Assert.True(page.IsIdle);
        });

        // A kind of test this window does not know, on this GPU: it is not one of the page's.
        session.Tuning.TestRuns(10, kind: "soak");
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.StartNote == TestsViewModel.OtherTestNote, "this GPU is tested");
        await session.Ui.Run(() => Assert.Equal((true, false, false), (page.IsIdle, page.CanStart, page.CanCompare)));

        session.Tuning.TestStopped();
        session.Tuning.State(state => state["status"] = "unknown");
        await session.PushTestEventAsync();
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => page.Name == TestsViewModel.NotKnownName, "what is applied is not known");
        await session.Ui.Run(() => Blocked(TestsViewModel.NotKnownNote));
    }

    [Fact]
    public async Task AComparisonIsNoResultOfTheStabilityTest()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.ApplyElsewhere(Curve());
            JsonObject? applied = null;
            s.Tuning.State(state => applied = state["applied"]!.DeepClone().AsObject());
            s.Tuning.Tested(FakeTuning.Compared(s.Now), values: applied);
        });
        var page = Page(session);
        await session.Ui.Run(() =>
            Assert.Equal((TestsViewModel.NotTestedWord, false, false, true), (page.Badge, page.HasBar, page.HasFigures, page.HasTiles)));
    }

    // The comparison.

    private static string[] Tiles(TestsViewModel page) => page.Tiles.Select(tile => $"{tile.Label}: {tile.Value}{(tile.IsSame ? " (same)" : "")}").ToArray();

    [Fact]
    public async Task AComparisonIsStartedFollowedAndShowsWhatTheTuneDoes()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve(), "kept");
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 600), profile: "Undervolt");
            s.Tuning.ApplyProfileElsewhere("Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            // It has passed: comparing is the thing to do next.
            Assert.Equal((true, true, false, TestsViewModel.CompareLengthNote), (page.CanCompare, page.CompareIsPrimary, page.StartIsPrimary, page.CompareNote));
            Assert.Equal((TestsViewModel.AgainstOwn, false, false), (page.SpeedNote, page.HasTiles, page.HasComparedAgo));
        });

        var ended = session.HoldTest();
        var run = session.Ui.RunAsync(page.CompareAsync);
        await session.Ui.Until(() => page.CompareWord == TestsViewModel.StartingText, "it says that it starts");
        await session.Ui.Run(() => Assert.Equal((TestsViewModel.StartText, false, false), (page.StartWord, page.CanStart, page.CanCompare)));
        Assert.Equal([(FakeTuning.Gpu, TestKind.Comparison)], session.TestsStarted);

        // The warm-up ends when the heat has settled: how long that takes is not known before.
        session.Tuning.TestRuns(110, kind: "comparison");
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.IsComparing, "it runs");
        await session.Ui.Run(() =>
        {
            Assert.Equal(("Up to 6 min left", TestsViewModel.WarmingUp, 460d, 110d), (page.TimeLeft, page.SpeedNote, page.Seconds, page.Lasted));
            // The other card keeps its result, and nothing can be started.
            Assert.Equal((false, true, false, true), (page.IsTesting, page.ShowsBadge, page.IsIdle, page.CanStop));
        });
        session.Tuning.TestRuns(210, kind: "comparison", piece: 1);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.SpeedNote == TestsViewModel.Measuring, "it measures");
        await session.Ui.Run(() => Assert.Equal(("2:24 left", 354d), (page.TimeLeft, page.Seconds)));

        session.Tuning.Tested(FakeTuning.Compared(session.Now), profile: "Undervolt");
        await session.PushProfilesEventAsync();
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.IsIdle && page.HasTiles, "it ended");
        ended.SetResult(string.Empty);
        await run;
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                ["Full load: No difference (same)", "Light load: 1.4 % faster", "Memory: No difference (same)", "Power: 4 W less", "Temperature: No difference (same)"],
                Tiles(page));
            Assert.Equal(("just now", TestsViewModel.HeatHeld, false, true), (page.ComparedAgo, page.ComparedRemark, page.CompareIsPrimary, page.CompareIsStandard));
            // What was measured in full is in Details; the pass of the stability test is as it was.
            Assert.Equal(
                ["Compared", "Ended", "Full load", "Light load", "Memory", "Power at full load", "Core temperature", "Warm-up", "Graphics driver"],
                page.ComparedFigures.Select(row => row.Name));
            Assert.Equal(("Undervolt", "No difference (measured +0.19 %)", "1.4 % faster"), (page.ComparedFigures[0].Reason, page.ComparedFigures[2].Reason, page.ComparedFigures[3].Reason));
            Assert.Equal(("138 W, with the GPU's own settings 142 W", "3:30 min"), (page.ComparedFigures[5].Reason, page.ComparedFigures[7].Reason));
            Assert.Equal((TestsViewModel.PassedWord, true, false), (page.Badge, page.HasFigures, page.HasBar));
            // The lists stay the same objects while the result does.
            var (tiles, figures) = (page.Tiles, page.ComparedFigures);
            page.ObserveSample(FakeTuning.Gpu, Sample(20000, 50000, 60000));
            session.Card.RenderAgain();
            Assert.Same(tiles, page.Tiles);
            Assert.Same(figures, page.ComparedFigures);
        });
    }

    [Fact]
    public async Task WithoutATuneThereIsNothingToCompare()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 600));
            s.Tuning.Tested(FakeTuning.Compared(s.Now - 60), values: Curve());
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal((false, false, TestsViewModel.NothingAppliedNote), (page.CanCompare, page.CompareIsPrimary, page.CompareNote));
            // The comparison of a tune that is not applied is in Details only.
            Assert.Equal((false, true, true), (page.HasTiles, page.HasComparedFigures, page.CanStart));
        });
        await session.Ui.RunAsync(page.CompareAsync);
        Assert.Empty(session.TestsStarted);

        // What stands in the way of both is said once, on the card above.
        await session.Ui.Run(() =>
        {
            page.ObserveSystem(new SystemSample(0, false, true, false, true, null, 80, false));
            Assert.Equal((TestsViewModel.OnBatteryNote, string.Empty, false), (page.StartNote, page.CompareNote, page.CanCompare));
        });
    }

    [Fact]
    public async Task AComparisonIsNotAskedForBeforeTheTuneIsKnownToBeStableOrWhileKeepIs()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve());
            s.Tuning.ApplyProfileElsewhere("Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() => Assert.Equal((true, false, true), (page.StartIsPrimary, page.CompareIsPrimary, page.CanCompare)));
        session.Tuning.Tested(FakeTuning.Pass(session.Now), profile: "Undervolt");
        await session.PushProfilesEventAsync();
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.AsksToKeep, "it asks to keep it");
        await session.Ui.Run(() => Assert.Equal((false, false), (page.StartIsPrimary, page.CompareIsPrimary)));
        await session.Ui.RunAsync(page.KeepAsync);
        await session.Ui.Until(() => page.CompareIsPrimary, "then comparing is next");
    }

    [Fact]
    public async Task AWrongAnswerDuringAComparisonIsAFailureLikeAnother()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve(), "failed");
            var failed = FakeTuning.Result(
                "failed", "the GPU gave a wrong answer after 4 min 2 s: 1 of 1024 float answers were wrong. What was applied was put back", s.Now - 20);
            failed["kind"] = "comparison";
            s.Tuning.Tested(failed, profile: "Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            Assert.Equal((true, "Undervolt failed"), (page.HasBar, page.BarTitle));
            Assert.Equal("The GPU gave a wrong answer after 4 min 2 s. " + TestsViewModel.PutBack, page.BarMessage);
            Assert.Equal(["Compared", "Ended", "Result", "Graphics driver"], page.ComparedFigures.Select(row => row.Name));
        });

        // Applied again, the card says it: the profile holds it as its stability test.
        session.Tuning.ApplyProfileElsewhere("Undervolt");
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => page.Name == "Undervolt", "it is applied");
        await session.Ui.Run(() => Assert.Equal((TestsViewModel.FailedWord, false), (page.Badge, page.HasTiles)));
    }

    [Fact]
    public void EveryValueIsSaidAsADifferenceAndLittleOnesAsNone()
    {
        static Comparison Of(int full, bool clear, long? powerOwn, long? powerTune, long? coreOwn, long? coreTune) => new(
            new Difference(full, clear), new Difference(-200, true), new Difference(4, true), powerOwn, powerTune, coreOwn, coreTune, 60, true);
        static string[] Said(Comparison found) => TestsViewModel.TilesOf(found).Select(tile => tile.Value).ToArray();
        const string Same = TestsViewModel.NoDifference;

        Assert.Equal(["3.1 % faster", "2.0 % slower", Same, "12 W less", "3 °C cooler"], Said(Of(309, true, 142_000, 130_000, 87_000, 84_000)));
        Assert.Equal(["12.0 % slower", "2.0 % slower", Same, "21 W more", "1 °C warmer"], Said(Of(-1204, true, 115_000, 136_000, 80_000, 80_600)));
        // Not clear, under 1 % of the power, the same whole degree.
        Assert.Equal([Same, "2.0 % slower", Same, Same, Same], Said(Of(309, false, 142_000, 140_700, 87_000, 87_400)));
        // On a small GPU a watt is more than that.
        Assert.Equal("1 W less", Said(Of(0, true, 35_000, 34_000, 60_000, 60_000))[3]);
        // What was not read has no tile.
        Assert.Equal(3, Said(Of(0, true, null, 140_000, null, null)).Length);
    }

    [Theory]
    [InlineData(460, "Up to 8 min left")]
    [InlineData(361, "Up to 7 min left")]
    [InlineData(360, "Up to 6 min left")]
    [InlineData(0, "Up to 1 min left")]
    public void TheTimeOfAWarmUpIsSaidInWholeMinutes(long seconds, string text) => Assert.Equal(text, TestsViewModel.AtMostLeftText(seconds));

    [Fact]
    public async Task ASpeedThatHadNotSettledIsSaid()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.AddProfile("Undervolt", Curve(), "kept");
            s.Tuning.Tested(FakeTuning.Compared(s.Now - 60, settled: false, heat: false), profile: "Undervolt");
            s.Tuning.ApplyProfileElsewhere("Undervolt");
        });
        var page = Page(session);
        await session.Ui.Run(() => Assert.Equal((TestsViewModel.NotSettled, "1 minute ago"), (page.ComparedRemark, page.ComparedAgo)));
    }

    [Fact]
    public async Task ThePageIsListedAfterProfilesOnceTheServiceAnswered()
    {
        await using var session = await Start();
        await session.Ui.Run(() =>
        {
            session.Window.SelectedPage = MainViewModel.TestsPageIndex;
            Assert.Equal(MainViewModel.TestsPageIndex, session.Window.SelectedPage);
        });
    }

    private static TelemetrySample Sample(long powerMw, long coreMc, long? hotspotMc) => new(
        0, false, powerMw, null, null, coreMc, hotspotMc, null, null, null, null, null, null, null, null, null, null, null, null, null);

    // The program.

    private const string Folder = @"C:\Program Files\GPUTuner2";

    [Fact]
    public void TheProgramIsTheOneBesideTheWindowAndNeverTheWindowItself()
    {
        var there = Path.Combine(Folder, "gputuner.exe");
        string Find(string? window, bool elevated = false, bool exists = true, bool trusted = true) => TestProgram.Find(
            window, elevated, path => exists && path == there,
            path => trusted ? PlaceVerdict.Pass(path) : PlaceVerdict.Fail(path, path, "can be changed"));
        void Refused(Func<string> find) =>
            Assert.Equal(TestProgram.NotInstalled, Assert.Throws<FileNotFoundException>(find).Message);

        Assert.Equal(there, Find(Path.Combine(Folder, "gputuner-window.exe")));
        Assert.Equal(there, Find(Path.Combine(Folder, "gputuner-window.exe"), elevated: true));
        Refused(() => Find(Path.Combine(Folder, "gputuner-window.exe"), exists: false));
        // Before it is installed the window's own name is the command line's, but for its capitals.
        Refused(() => Find(Path.Combine(Folder, "GPUTuner.exe")));
        // As administrator, only what passes the trust check.
        Refused(() => Find(Path.Combine(Folder, "gputuner-window.exe"), elevated: true, trusted: false));
        Refused(() => Find(null));
        Assert.Equal(["test", "stability", "--gpu", "nvidia:2757:0", "--yes"], TestProgram.Arguments("nvidia:2757:0", TestKind.Stability));
        Assert.Equal(["test", "compare", "--gpu", "nvidia:2757:0", "--yes"], TestProgram.Arguments("nvidia:2757:0", TestKind.Comparison));
    }

    [Theory]
    [InlineData("gputuner: a test needs the power adapter: plug it in and start again\r\n", "A test needs the power adapter: plug it in and start again.")]
    [InlineData("gputuner: one\ngputuner: not permitted.\nMore for a terminal\n(the service said: x)\n", "Not permitted.")]
    [InlineData("gputuner: \n", TestProgram.SaidNothing)]
    [InlineData("", TestProgram.SaidNothing)]
    public void TheLastThingItSaidIsWhatIsShown(string said, string shown) =>
        Assert.Equal(shown, TestProgram.LastWords(said));

    [Fact]
    public async Task ItsLastWordsAreReadWhenItEndsBadlyAndNothingWhenItEndsWell()
    {
        // Windows' own command interpreter in place of the command line.
        var cmd = Path.Combine(Environment.SystemDirectory, "cmd.exe");
        Assert.Equal("No good.", await TestProgram.RunAsync(cmd, ["/D", "/C", "echo gputuner: no good>&2&exit 1"]));
        Assert.Equal(string.Empty, await TestProgram.RunAsync(cmd, ["/D", "/C", "echo gputuner: 1 min of 10 min>&2&exit 0"]));
        await Assert.ThrowsAnyAsync<Exception>(() => TestProgram.RunAsync(@"C:\no such folder\gputuner.exe", []));
    }
}
