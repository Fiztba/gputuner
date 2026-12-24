using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The auto-tuner's part of the Clocks page against the fake service, and what the window asks of the
/// command line. Nothing here starts that program, reaches the real service or loads a GPU: the
/// session answers in the program's place.
/// </summary>
public sealed class AutoTunePageTests
{
    private static async Task<TuningSession> Start(Action<TuningSession>? stage = null)
    {
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
            s.Tuning.ServeTests();
            s.Tuning.ServeSearch();
            stage?.Invoke(s);
        });
        await session.Settled();
        await session.Ui.RunAsync(() => Page(session).Reading);
        await session.Ui.Until(() => Page(session).State is not null, "the search was read");
        return session;
    }

    private static AutoTuneViewModel Page(TuningSession session) => session.Window.AutoTuneCard;

    private static async Task Push(TuningSession session, Func<AutoTuneViewModel, bool> until, string what)
    {
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => until(Page(session)), what);
    }

    private static TelemetrySample Sample(long powerMw, long coreMc, long? hotspotMc) => new(
        0, false, powerMw, null, null, coreMc, hotspotMc, null, null, null, null, null, null, null, null, null, null, null, null, null);

    [Fact]
    public async Task AServiceWithoutAnAutoTunerLeavesThePageAsItWas()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
        });
        await session.Settled();
        await session.Ui.RunAsync(() => Page(session).Reading);
        await session.Ui.Run(() =>
        {
            var page = Page(session);
            Assert.Equal((false, true, false), (page.ShowsOpen, page.ShowsSettings, page.HasProblem));
            page.Open();
            Assert.False(page.IsAsked);
            Assert.True(session.Card.Clocks.CoreClock.CanMove);
        });
    }

    [Fact]
    public async Task AGpuWhoseClocksCannotBeChangedIsOfferedNone()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.RemoveControl("mem_clock_offset");
            s.Tuning.ServeSearch();
        });
        await session.Settled();
        await session.Ui.Until(() => Page(session).State is not null, "the search was read");
        await session.Ui.Run(() => Assert.Equal((false, true), (Page(session).ShowsOpen, Page(session).ShowsSettings)));
    }

    [Fact]
    public async Task AGoalIsOfferedOnlyWhereItsClockCanBeChanged()
    {
        // The memory clock alone: nothing else can be chosen, and Start is for it.
        await using (var session = await TuningSession.StartAsync(s =>
                     {
                         s.Tuning.ServeLimits();
                         s.Tuning.ServeSearch();
                     }))
        {
            await session.Settled();
            await session.Ui.Until(() => Page(session).ShowsOpen, "it is offered");
            await session.Ui.RunAsync(() =>
            {
                var page = Page(session);
                Assert.Equal((false, true), (page.OffersCore, page.OffersMemory));
                Assert.Equal((false, false, true), (page.IsFaster, page.IsQuieter, page.IsMemory));
                page.Open();
                return page.StartAsync();
            });
            await session.Ui.Run(() => Assert.Equal([(FakeTuning.Gpu, SearchGoal.Memory)], session.SearchesStarted));
        }

        // The core clock alone, chosen while the memory clock could still be changed.
        await using (var session = await Start())
        {
            var page = Page(session);
            await session.Ui.Run(() =>
            {
                Assert.Equal((true, true), (page.OffersCore, page.OffersMemory));
                page.IsMemory = true;
                Assert.Equal((SearchGoal.Memory, AutoTuneViewModel.LengthNote), (page.Goal, page.LengthLine));
            });
            session.Tuning.RemoveControl("mem_clock_offset");
            await session.PushTuningEventAsync();
            await session.Ui.Until(() => !page.OffersMemory, "it is not listed any more");
            await session.Ui.Run(() => Assert.Equal((true, false), (page.IsFaster, page.IsMemory)));
        }
    }

    [Fact]
    public async Task TheButtonAsksFirstAndCancelLeavesEverythingAsItWas()
    {
        await using var session = await Start();
        await session.Ui.Run(() =>
        {
            var page = Page(session);
            Assert.Equal((true, true, false), (page.ShowsOpen, page.CanOpen, page.IsAsked));
            page.Open();
            // Nothing can be set while it asks, so that nothing half set is lost under a search.
            Assert.Equal((true, false, false), (page.IsAsked, page.ShowsSettings, page.ShowsOpen));
            Assert.False(session.Card.Clocks.CoreClock.CanMove);
            Assert.Equal((AutoTuneViewModel.LengthNote, true, "Start", true), (page.LengthLine, page.HasSaveLine, page.StartWord, page.CanStart));
            page.Close();
            Assert.Equal((false, true, true), (page.IsAsked, page.ShowsSettings, page.ShowsOpen));
            Assert.True(session.Card.Clocks.CoreClock.CanMove);
            Assert.Empty(session.SearchesStarted);
        });
    }

    [Fact]
    public async Task ASearchIsStartedFollowedAndItsResultKept()
    {
        await using var session = await Start();
        var page = Page(session);
        var ended = session.HoldSearch();
        var run = session.Ui.RunAsync(() =>
        {
            page.Open();
            return page.StartAsync();
        });
        await session.Ui.Until(() => page.StartWord == TestsViewModel.StartingText, "it is starting");
        await session.Ui.Run(() =>
        {
            Assert.Equal([(FakeTuning.Gpu, SearchGoal.Faster)], session.SearchesStarted);
            Assert.Equal((true, false, false), (page.IsAsked, page.CanStart, page.CanOpen));
            // A second press starts nothing more, and it cannot be cancelled before the service has it.
            _ = page.StartAsync();
            page.Close();
            Assert.Single(session.SearchesStarted);
            Assert.True(page.IsAsked);
        });

        session.Tuning.SearchRuns(session.Now, "settling", 0, null, 3, 2400);
        await Push(session, p => p.IsRunning, "it runs");
        await session.Ui.Run(() =>
        {
            Assert.Equal((false, false, false), (page.IsAsked, page.ShowsSettings, page.ShowsOpen));
            Assert.Equal(("Warming up", "About 40 min left", string.Empty, false), (page.Doing, page.TimeLeft, page.Held, page.HasHeld));
            page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83000, 96000));
            Assert.Equal(("142 W", "83 °C", "96 °C", true), (page.Power, page.CoreTemp, page.HotspotTemp, page.HasHotspot));
            page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83000, null));
            Assert.False(page.HasHotspot);
        });

        session.Tuning.SearchRuns(session.Now, "climbing", 120000, 90000, 420, 1980);
        await Push(session, p => p.HasHeld, "it climbs");
        await session.Ui.Run(() =>
        {
            Assert.Equal(("Trying +120 MHz", "+90 MHz", "About 33 min left"), (page.Doing, page.Held, page.TimeLeft));
            Assert.Equal((420d, 2400d), (page.Lasted, page.Seconds));
            // The time goes on between two events, and never below a minute.
            session.Now += 61;
            page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83000, null));
            Assert.Equal(("About 32 min left", 481d, 2400d), (page.TimeLeft, page.Lasted, page.Seconds));
            session.Now += 5000;
            page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83000, null));
            Assert.Equal("About 1 min left", page.TimeLeft);
        });

        foreach (var (stage, words) in new[]
                 {
                     ("recovering", "Waiting for the graphics driver"), ("proving", "Testing +120 MHz"),
                     ("comparing", "Comparing +120 MHz"), ("from_later", "Tuning"),
                 })
        {
            session.Tuning.SearchRuns(session.Now, stage, 120000, 120000, 900, 1200);
            await Push(session, p => p.Doing == words, words);
            await session.Ui.Run(() => Assert.False(page.HasHeld));
        }

        session.Tuning.SearchFound(session.Now, 120000);
        await session.PushProfilesEventAsync();
        await session.PushTuningEventAsync();
        await Push(session, p => p.IsDone, "it found something");
        ended.SetResult(string.Empty);
        await run;
        await session.Ui.Run(() =>
        {
            Assert.Equal((FakeTuning.AutoTuned, "+120 MHz", false, false), (page.FoundName, page.FoundValue, page.ShowsSettings, page.ShowsOpen));
            Assert.Equal((false, true, false, true, true), (page.HasDoubt, page.KeepIsPrimary, page.KeepIsStandard, page.CanKeep, page.CanPutBack));
            // The memory is not among them: a search does not touch it.
            Assert.Equal(
                [
                    ("Full load", TestsViewModel.NoDifference), ("Light load", "6.6 % faster"), ("Power", "14 W less"),
                    ("Temperature", "1 °C cooler"),
                ],
                page.Tiles.Select(tile => (tile.Label, tile.Value)));
            var tiles = page.Tiles;
            page.ObserveSample(FakeTuning.Gpu, Sample(20000, 50000, null));
            Assert.Same(tiles, page.Tiles);
        });

        await session.Ui.RunAsync(page.KeepAsync);
        await session.Ui.Until(() => page.ShowsSettings, "the page is the user's again");
        await session.Ui.Run(() =>
        {
            Assert.Equal(1, session.Tuning.Count(Methods.Keep));
            Assert.Equal((false, true, true, false), (page.IsDone, page.ShowsOpen, session.Card.Clocks.CoreClock.CanMove, page.HasEnded));
        });
    }

    [Fact]
    public async Task ASearchForLessPowerIsChosenBeforeTheStartAndSaysTheWattsItSaved()
    {
        await using var session = await Start();
        var page = Page(session);
        var ended = session.HoldSearch();
        var run = session.Ui.RunAsync(() =>
        {
            page.Open();
            Assert.Equal((true, false), (page.IsFaster, page.IsQuieter));
            page.IsQuieter = true;
            // As the button that goes up says it.
            page.IsFaster = false;
            Assert.Equal((false, true, true), (page.IsFaster, page.IsQuieter, page.CanStart));
            Assert.Equal(AutoTuneViewModel.QuieterLengthNote, page.LengthLine);
            return page.StartAsync();
        });
        await session.Ui.Until(() => page.StartWord == TestsViewModel.StartingText, "it is starting");
        await session.Ui.Run(() =>
        {
            Assert.Equal([(FakeTuning.Gpu, SearchGoal.Quieter)], session.SearchesStarted);
            // What was started cannot become another one.
            page.IsFaster = true;
            Assert.True(page.IsQuieter);
        });

        foreach (var (stage, limit, words) in new[]
                 {
                     ("climbing", (long?)null, "Trying +120 MHz"), ("fitting", null, "Comparing +120 MHz"),
                     ("fitting", 131000, "Comparing +120 MHz at 131 W"), ("proving", 131000, "Testing +120 MHz at 131 W"),
                 })
        {
            session.Tuning.SearchRuns(session.Now, stage, 120000, 150000, 900, 1200, goal: "quieter", powerLimitMw: limit);
            await Push(session, p => p.Doing == words, words);
        }

        session.Tuning.QuietFound(session.Now, 120000, 123_000);
        await session.PushProfilesEventAsync();
        await session.PushTuningEventAsync();
        await Push(session, p => p.IsDone, "it found something");
        ended.SetResult(string.Empty);
        await run;
        await session.Ui.Run(() =>
        {
            Assert.Equal((FakeTuning.AutoTunedQuiet, "19 W less", true), (page.FoundName, page.FoundValue, page.KeepIsPrimary));
            // The power is the number above them, and what is as it was is said for the full load alone.
            Assert.Equal(
                [("Full load", TestsViewModel.NoDifference), ("Temperature", "4 °C cooler")],
                page.Tiles.Select(tile => (tile.Label, tile.Value)));
        });
    }

    [Fact]
    public async Task ASearchForTheMemoryClockSaysHowFastTheMemoryIs()
    {
        await using var session = await Start();
        var page = Page(session);
        var ended = session.HoldSearch();
        var run = session.Ui.RunAsync(() =>
        {
            page.Open();
            page.IsMemory = true;
            Assert.Equal((false, false, true), (page.IsFaster, page.IsQuieter, page.IsMemory));
            return page.StartAsync();
        });
        await session.Ui.Until(() => page.StartWord == TestsViewModel.StartingText, "it is starting");
        await session.Ui.Run(() => Assert.Equal([(FakeTuning.Gpu, SearchGoal.Memory)], session.SearchesStarted));

        foreach (var (stage, offset, held, gain, words, speed) in new[]
                 {
                     ("settling", 0, (long?)null, (int?)null, "Warming up", ""),
                     ("climbing", 200000, null, null, "Trying memory +200 MHz", ""),
                     ("climbing", 600000, 400000, 221, "Trying memory +600 MHz", "2.2 % faster"),
                     ("climbing", 800000, 600000, 2, "Trying memory +800 MHz", TestsViewModel.NoDifference),
                     ("proving", 600000, 800000, 310, "Testing memory +600 MHz", "3.1 % faster"),
                 })
        {
            session.Tuning.SearchRuns(session.Now, stage, offset, held, 600, 1500, goal: "memory", memoryGain: gain);
            await Push(session, p => p.Doing == words, words);
            await session.Ui.Run(() =>
            {
                Assert.Equal((speed, speed.Length > 0), (page.MemorySpeed, page.HasMemorySpeed));
                Assert.Equal(stage == "climbing" && held is not null, page.HasHeld);
            });
        }

        // The memory's temperature takes the place of the hotspot's, where the GPU has it.
        await session.Ui.Run(() =>
        {
            page.ObserveSample(FakeTuning.Gpu, Sample(140000, 80000, 92000));
            Assert.Equal((false, false), (page.HasHotspot, page.HasMemoryTemp));
            page.ObserveSample(FakeTuning.Gpu, Sample(140000, 80000, 92000) with { MemoryTempMc = 84000 });
            Assert.Equal((false, true, "84 °C"), (page.HasHotspot, page.HasMemoryTemp, page.MemoryTemp));
        });

        session.Tuning.MemoryFound(session.Now, 600000);
        await session.PushProfilesEventAsync();
        await session.PushTuningEventAsync();
        await Push(session, p => p.IsDone, "it found something");
        ended.SetResult(string.Empty);
        await run;
        await session.Ui.Run(() =>
        {
            Assert.Equal((FakeTuning.AutoTunedMemory, "+600 MHz", true), (page.FoundName, page.FoundValue, page.KeepIsPrimary));
            // The memory first, and of the rest only what is not as it was.
            Assert.Equal([("Memory", "5.5 % faster"), ("Full load", "0.4 % slower")], page.Tiles.Select(tile => (tile.Label, tile.Value)));
        });
    }

    [Fact]
    public async Task WhatASearchForTheMemoryClockLeftIsSaidOfTheMemory()
    {
        await using (var session = await Start(s => s.Tuning.SearchEnded(s.Now - 60, "nothing", "the memory got no faster", "memory")))
        {
            await session.Ui.Until(() => Page(session).HasEnded, "it is told");
            await session.Ui.Run(() => Assert.Equal("No faster memory setting found on this GPU", Page(session).EndedTitle));
        }

        await using (var session = await Start(s => s.Tuning.SearchWasCutShort(1200000, "memory")))
        {
            await session.Ui.Until(() => Page(session).HasLeft, "one was cut short");
            await session.Ui.Run(() => Assert.Equal("The PC went down while trying memory +1200 MHz", Page(session).LeftTitle));
        }

        await using (var session = await Start(s => s.Tuning.MemoryFound(s.Now - 30, 600000, failedBefore: 400000)))
        {
            await session.Ui.Until(() => Page(session).HasDoubt, "less had failed before");
            await session.Ui.Run(() => Assert.StartsWith("Memory +400 MHz failed a test ", Page(session).DoubtTitle, StringComparison.Ordinal));
        }
    }

    [Fact]
    public async Task ASearchForLessPowerThatFoundNoneSaysSo()
    {
        await using var session = await Start(s => s.Tuning.SearchEnded(s.Now - 60, "nothing", "no setting with +120 MHz was as fast for less power", "quieter"));
        await session.Ui.Until(() => Page(session).HasEnded, "it is told");
        await session.Ui.Run(() => Assert.Equal("No quieter setting found on this GPU", Page(session).EndedTitle));
    }

    [Fact]
    public async Task WhatWasFoundIsPutBackFromThePageAndStaysInTheList()
    {
        await using var session = await Start(s => s.Tuning.SearchFound(s.Now, 150000));
        var page = Page(session);
        await session.Ui.Until(() => page.IsDone, "it is there when the window opens");
        await session.Ui.RunAsync(page.PutBackAsync);
        await session.Ui.Until(() => page.ShowsSettings, "the page is the user's again");
        await session.Ui.Run(() =>
        {
            Assert.Equal((1, true, false), (session.Tuning.Count(Methods.Revert), page.ShowsOpen, page.HasEnded));
            Assert.Equal([FakeTuning.AutoTuned], session.Card.Profiles.Select(row => row.Name));
        });
    }

    [Fact]
    public async Task WhatLessFailedAtBeforeIsSaidAndNothingIsRecommended()
    {
        await using var session = await Start(s => s.Tuning.SearchFound(s.Now, 150000, failedBefore: 30000));
        var page = Page(session);
        await session.Ui.Until(() => page.IsDone, "it found something");
        await session.Ui.Run(() =>
        {
            Assert.Equal((true, "+30 MHz failed a test 10 hours ago"), (page.HasDoubt, page.DoubtTitle));
            Assert.Equal((false, true, true), (page.KeepIsPrimary, page.KeepIsStandard, page.CanKeep));
        });
    }

    [Fact]
    public async Task WhatWasFoundIsShownWithoutAComparisonToo()
    {
        await using var session = await Start(s => s.Tuning.SearchFound(s.Now, 150000, compared: false));
        var page = Page(session);
        await session.Ui.Until(() => page.IsDone, "it found something");
        await session.Ui.Run(() => Assert.Equal((false, true), (page.HasTiles, page.CanKeep)));
    }

    [Fact]
    public async Task WhatStandsInTheWayOfAStartIsSaidInPlaceOfItsLength()
    {
        await using var session = await Start();
        var page = Page(session);
        await session.Ui.Run(() =>
        {
            page.Open();
            page.ObserveSystem(new SystemSample(0, false, true, false, true, null, 80, false));
            Assert.Equal((AutoTuneViewModel.OnBatteryNote, false, false), (page.LengthLine, page.HasSaveLine, page.CanStart));
            _ = page.StartAsync();
            Assert.Empty(session.SearchesStarted);
            page.ObserveSystem(new SystemSample(0, true, false, false, true, null, 80, false));
            Assert.True(page.CanStart);
        });

        session.Tuning.TestRuns(40);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.LengthLine == AutoTuneViewModel.TestNote, "a test is in the way");
        session.Tuning.TestStopped();
        await session.PushTestEventAsync();
        await session.Ui.Until(() => page.CanStart, "nothing is in the way");

        session.Tuning.SearchRuns(session.Now, "climbing", 60000, 30000, 200, 2000, gpu: FakeTuning.OtherGpu);
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => !page.CanStart, "the other GPU is being tuned");
        await session.Ui.Run(() => Assert.Equal((false, true), (page.IsRunning, page.ShowsSettings)));
    }

    [Fact]
    public async Task WhyASearchDidNotBeginIsSaidInTheServicesWords()
    {
        await using var session = await Start();
        var page = Page(session);
        session.SearchAnswer = () => Task.FromResult("The profile Quiet is on trial; keep it or put it back first.");
        await session.Ui.RunAsync(() =>
        {
            page.Open();
            return page.StartAsync();
        });
        await session.Ui.Run(() =>
        {
            Assert.Equal("The profile Quiet is on trial; keep it or put it back first.", page.Problem);
            Assert.Equal((true, true, true), (page.IsAsked, page.CanStart, page.CanOpen));
        });

        // A program that is not there; and Cancel takes the line away.
        session.SearchAnswer = () => throw new System.IO.FileNotFoundException(TestProgram.NotInstalled);
        await session.Ui.RunAsync(page.StartAsync);
        await session.Ui.Run(() =>
        {
            Assert.Equal(TestProgram.NotInstalled, page.Problem);
            page.Close();
            Assert.Equal((false, true), (page.HasProblem, page.ShowsSettings));
        });
    }

    [Fact]
    public async Task ASearchThatEndedBeforeTheWindowHeardOfItIsReadAndNotCalledNotBegun()
    {
        await using var session = await Start();
        var page = Page(session);
        session.SearchAnswer = () =>
        {
            session.Tuning.SearchEnded(session.Now, "own_errors", "the GPU gave a wrong answer at its own settings");
            return Task.FromResult("The GPU gave a wrong answer at its own settings.");
        };
        await session.Ui.RunAsync(() =>
        {
            page.Open();
            return page.StartAsync();
        });
        await session.Ui.Run(() =>
        {
            Assert.Equal((false, false, true), (page.HasProblem, page.IsAsked, page.HasEnded));
            Assert.Equal((TestsViewModel.OwnSettingsFailedTitle, StateKind.Problem), (page.EndedTitle, page.EndedKind));
        });
    }

    [Fact]
    public async Task StopAsksTheServiceWhoeverStartedIt()
    {
        await using var session = await Start(s => s.Tuning.SearchRuns(s.Now, "climbing", 60000, 30000, 200, 2000));
        var page = Page(session);
        await session.Ui.Until(() => page.CanStop, "it runs when the window opens");
        await session.Ui.RunAsync(page.StopAsync);
        await session.Ui.Run(() =>
        {
            Assert.Equal((1, false, TestsViewModel.StoppingText), (session.Tuning.Count(Methods.CancelSearch), page.CanStop, page.StopWord));
            Assert.Empty(session.SearchesStarted);
        });

        // The user's own stop is no result: the page is as it was, without a bar.
        session.Tuning.SearchEnded(session.Now, null);
        await Push(session, p => p.ShowsSettings, "it stopped");
        await session.Ui.Run(() => Assert.Equal((false, true), (page.HasEnded, page.ShowsOpen)));
    }

    [Fact]
    public async Task AStopThatFailedIsSaidAndOneThatCameTooLateIsNot()
    {
        await using var session = await Start(s => s.Tuning.SearchRuns(s.Now, "climbing", 60000, 30000, 200, 2000));
        var page = Page(session);
        await session.Ui.Until(() => page.CanStop, "it runs");
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == Methods.CancelSearch ? FakeService.Error("access_denied") : null);
        await session.Ui.RunAsync(page.StopAsync);
        await session.Ui.Run(() =>
        {
            Assert.StartsWith(AutoTuneViewModel.NotStoppedPrefix, page.Problem);
            Assert.True(page.CanStop);
        });

        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == Methods.CancelSearch ? FakeService.Error("not_available") : null);
        await session.Ui.RunAsync(page.StopAsync);
        await session.Ui.Run(() => Assert.False(page.HasProblem));
    }

    [Fact]
    public async Task ASearchThePcWentDownUnderIsGoneOnWithOrDiscarded()
    {
        await using var session = await Start(s => s.Tuning.SearchWasCutShort(180000));
        var page = Page(session);
        await session.Ui.Until(() => page.HasLeft, "it is told");
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                ("The PC went down while trying +180 MHz", AutoTuneViewModel.NothingApplied),
                (page.LeftTitle, page.LeftMessage));
            // The page stays the user's, and a new search is not barred.
            Assert.Equal((true, true, true, true), (page.ShowsSettings, page.ShowsOpen, page.CanStart, page.CanDiscard));
            Assert.Equal(StateKind.Attention, page.LeftKind);
            // Try lower is the primary button, so that Apply is not.
            Assert.Equal((false, true), (page.ApplyIsPrimary, page.ApplyIsStandard));
        });
        await session.Ui.RunAsync(page.TryLowerAsync);
        await session.Ui.Run(() => Assert.Equal([(FakeTuning.Gpu, (SearchGoal?)null)], session.SearchesStarted));

        await session.Ui.RunAsync(page.DiscardAsync);
        await session.Ui.Run(() =>
        {
            Assert.Equal((1, false, false), (session.Tuning.Count(Methods.DiscardSearch), page.HasLeft, page.HasProblem));
            Assert.Equal((true, false), (page.ApplyIsPrimary, page.ApplyIsStandard));
        });
    }

    [Fact]
    public async Task AfterAStopTheSearchIsGoneOnWithBelowWhatItTriedOrDiscarded()
    {
        await using var session = await Start(s => s.Tuning.SearchRuns(s.Now, "climbing", 600000, 400000, 490, 2010, goal: "memory"));
        var page = Page(session);
        await session.Ui.Until(() => page.IsRunning, "it runs");
        await session.Ui.RunAsync(page.StopAsync);
        await session.Ui.Run(() => Assert.False(page.HasLeft));

        session.Tuning.SearchWasCutShort(600000, "memory", stopped: true);
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => page.HasLeft, "it has stopped");
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                ("Stopped at memory +600 MHz", AutoTuneViewModel.NothingApplied, StateKind.Information),
                (page.LeftTitle, page.LeftMessage, page.LeftKind));
            Assert.Equal((false, true, true, true), (page.IsRunning, page.ShowsSettings, page.ShowsOpen, page.CanDiscard));
        });
        await session.Ui.RunAsync(page.TryLowerAsync);
        await session.Ui.Run(() => Assert.Equal([(FakeTuning.Gpu, (SearchGoal?)null)], session.SearchesStarted));
        await session.Ui.RunAsync(page.DiscardAsync);
        await session.Ui.Run(() => Assert.Equal((false, false), (page.HasLeft, page.HasProblem)));

        // Stopped with nothing raised, it leaves nothing.
        session.Tuning.SearchRuns(session.Now, "settling", 0, null, 100, 2400);
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => page.IsRunning, "another one runs");
        session.Tuning.SearchEnded(session.Now, null);
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => !page.IsRunning, "it has stopped");
        await session.Ui.Run(() => Assert.Equal((false, false, false), (page.HasLeft, page.HasEnded, page.HasProblem)));
    }

    [Fact]
    public async Task ASearchThatWasCutShortWaitsWhileAProfileIsOnTrial()
    {
        await using var session = await Start(s =>
        {
            s.Tuning.SearchWasCutShort(180000);
            s.Tuning.AddProfile("Quiet", new JsonObject { ["gpu_temp_limit_mc"] = 78000 });
        });
        var page = Page(session);
        await session.Ui.Until(() => page.HasLeft, "it is told");
        await session.ApplyProfileAsync("Quiet");
        await session.Ui.Until(() => session.Card.HasTrial && !page.HasLeft, "the trial is asked about first");
        await session.KeepProfileAsync("Quiet");
        await session.Ui.Until(() => page.HasLeft, "then it is told again");
    }

    [Theory]
    [InlineData("nothing", "No faster setting held on this GPU", StateKind.Information, "Nothing was changed.")]
    [InlineData("own_errors", TestsViewModel.OwnSettingsFailedTitle, StateKind.Problem, "Nothing was changed.")]
    [InlineData("ended", "The auto-tuner did not finish", StateKind.Attention, "The power adapter was unplugged after 9 min.")]
    [InlineData("stopped", "The auto-tuner did not finish", StateKind.Attention, "The power adapter was unplugged after 9 min.")]
    public async Task HowItEndedIsSaidForADay(string outcome, string title, StateKind kind, string message)
    {
        await using var session = await Start(s => s.Tuning.SearchEnded(s.Now - 60, outcome, "the power adapter was unplugged after 9 min"));
        var page = Page(session);
        await session.Ui.Until(() => page.HasEnded, "it is told");
        await session.Ui.Run(() =>
        {
            Assert.Equal((title, kind, message), (page.EndedTitle, page.EndedKind, page.EndedMessage));
            Assert.Equal((true, true), (page.ShowsSettings, page.ShowsOpen));
            // It is not in the way of the question whether to start another.
            page.Open();
            Assert.Equal((true, false), (page.IsAsked, page.HasEnded));
            page.Close();
            session.Now += TestsViewModel.BarSeconds;
            page.ObserveSample(FakeTuning.Gpu, Sample(20000, 50000, null));
            Assert.False(page.HasEnded);
        });
    }

    [Fact]
    public async Task HowItEndedGoesAwayOnceSomethingWasAppliedSince()
    {
        await using var session = await Start(s => s.Tuning.SearchEnded(s.Now - 7300, "nothing"));
        var page = Page(session);
        await session.Ui.Until(() => page.HasEnded, "it is told");
        // The fake's applied values carry the time 1762790401, two hours before the session's clock.
        session.Tuning.ApplyElsewhere(84000);
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => !page.HasEnded, "it is out of date");
    }

    [Fact]
    public async Task ARefusedReadIsSaidAndALostConnectionLeavesWhatWasShown()
    {
        await using (var session = await TuningSession.StartAsync(s =>
                     {
                         s.Tuning.ServeLimits();
                         s.Tuning.ServeVfCurve();
                         s.Tuning.ServeSearch();
                         s.Tuning.Respond = request => Task.FromResult(
                             request["method"]!.GetValue<string>() == Methods.GetSearch ? FakeService.Error("internal") : null);
                     }))
        {
            await session.Ui.Until(() => Page(session).HasProblem, "it is told");
            await session.Ui.Run(() => Assert.StartsWith(AutoTuneViewModel.ReadFailedPrefix, Page(session).Problem));
        }

        await using var other = await Start(s => s.Tuning.SearchRuns(s.Now, "climbing", 60000, 30000, 200, 2000));
        await other.Ui.Until(() => Page(other).IsRunning, "it runs");
        await other.Connection.DisposeAsync();
        await other.Ui.Until(() => !Page(other).CanStop, "the connection is gone");
        await other.Ui.Run(() => Assert.Equal((true, "Trying +60 MHz"), (Page(other).IsRunning, Page(other).Doing)));
        await other.AcceptAsync();
        await other.Ui.Until(() => Page(other).CanStop, "it is read again");
    }

    [Fact]
    public async Task AnotherGpuHasNoneOfIt()
    {
        await using var session = await Start(s => s.Tuning.SearchRuns(s.Now, "climbing", 60000, 30000, 200, 2000));
        var page = Page(session);
        await session.Ui.Until(() => page.IsRunning, "it runs");
        await session.Ui.Run(() =>
        {
            session.Window.SelectedGpu = session.Window.Gpus.Single(gpu => gpu.Id == FakeTuning.OtherGpu);
            Assert.Equal((false, true, false), (page.IsRunning, page.ShowsSettings, page.ShowsOpen));
        });
    }

    [Fact]
    public void TheCommandLineIsAskedArgumentByArgument()
    {
        foreach (var (goal, word) in new[] { ((SearchGoal?)SearchGoal.Faster, "faster"), (SearchGoal.Quieter, "quieter"), (SearchGoal.Memory, "memory"), (null, "continue") })
        {
            Assert.Equal(["tune", "auto", word, "--gpu", FakeTuning.Gpu, "--yes"], TestProgram.SearchArguments(FakeTuning.Gpu, goal));
        }

        Assert.Equal(TestProgram.SearchSaidNothing, TestProgram.LastWords(string.Empty, TestProgram.SearchSaidNothing));
    }

    // ---- "Lower by 30 MHz" on the Profiles page ---------------------------------------------

    [Theory]
    [InlineData("failed", 150000L, true)]
    [InlineData("suspect", 60000L, true)]
    [InlineData("failed", 30000L, false)]
    [InlineData("kept", 150000L, false)]
    [InlineData("untested", 150000L, false)]
    public async Task AFailedProfileWithARaisedCoreClockIsOfferedLower(string state, long offsetKhz, bool offered)
    {
        await using var session = await Start(s => s.Tuning.AddProfile("Fast", FakeTuning.Raised(offsetKhz), state));
        await session.Ui.Run(() => Assert.Equal(offered, session.Card.Profiles.Single().ShowsLower));
    }

    [Fact]
    public async Task LoweringChangesOnlyTheCoreClockAndLeavesItUntested()
    {
        await using var session = await Start(s =>
        {
            var values = new JsonObject
            {
                [FakeTuning.VfKey] = JsonSerializer.SerializeToNode(VfSetting.OfShape(new VfShapeSetting(150000, 900000)), JsonOptions.Wire),
                ["power_limit_mw"] = 120000,
            };
            s.Tuning.AddProfile("Fast", values, "failed", true, true, "the GPU gave a wrong answer");
        });
        await session.Ui.Run(() =>
        {
            var row = session.Card.Profiles.Single();
            Assert.Equal((true, true), (row.ShowsLower, row.CanLower));
            Assert.Equal("Lower the core clock of the profile Fast by 30 MHz", row.LowerLabel);
        });
        await session.LowerProfileAsync("Fast");
        await session.Ui.Run(() =>
        {
            var row = session.Card.Profiles.Single();
            Assert.Equal((ProfileState.Untested, false), (row.Profile.State, row.ShowsLower));
            Assert.Equal((120000, 900000, 120000), (
                row.Profile.Values.VfCurve!.Shape!.OffsetKhz, row.Profile.Values.VfCurve.Shape.LimitUv, session.Tuning.Stored("Fast")!["values"]!["power_limit_mw"]!.GetValue<int>()));
            Assert.False(row.ApplyAtStart);
            Assert.StartsWith("Lowered the profile Fast: ", session.Card.ProfileMessage);
            Assert.Contains("+120 MHz", session.Card.ProfileMessage);
            Assert.False(session.Card.ProfileMessageIsError);
        });
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task ARefusalToLowerIsSaidAndChangesNothing()
    {
        await using var session = await Start(s => s.Tuning.AddProfile("Fast", FakeTuning.Raised(150000), "failed"));
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == Methods.PutProfile ? FakeService.Error("internal") : null);
        await session.LowerProfileAsync("Fast");
        await session.Ui.Run(() =>
        {
            Assert.True(session.Card.ProfileMessageIsError);
            Assert.StartsWith("Not changed. ", session.Card.ProfileMessage);
            Assert.True(session.Card.Profiles.Single().ShowsLower);
        });
    }
}
