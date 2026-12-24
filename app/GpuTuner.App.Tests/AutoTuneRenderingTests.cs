using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The auto-tuner on the Clocks page (docs/ARCHITECTURE.md, "Milestone 6: the auto-tuner", slice B)
/// as the window really builds it from the fake service's answers, in the window's real frame, light
/// and dark, at its smallest and usual sizes; and "Lower by 30 MHz" on the Profiles page. The
/// design's rules, the contrast check and the layout check. Nothing is shown and no search runs.
/// </summary>
/// <remarks>
/// Set GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in its subfolder "autotune-page".
/// One of the design's rules is set aside: a voltage in mV, which the curve's axis is given in.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed partial class AutoTuneRenderingTests
{
    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly (ThemeChoice Theme, string Name)[] Themes =
    [
        (new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false), "light"),
        (new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false), "dark"),
    ];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "autotune-page") : null;

    public static TheoryData<string> States() =>
    [
        "a-idle", "b-ask", "c-ask-on-battery", "d-starting", "e-climbing", "f-proving", "g-recovering", "h-found", "i-found-in-doubt",
        "j-left", "k-nothing", "l-own-errors", "m-ended", "n-refused", "o-ask-quieter", "p-fitting", "q-found-quieter", "r-nothing-quieter",
        "s-ask-memory", "t-climbing-memory", "u-found-memory", "v-left-memory", "w-ask-memory-only",
        "x-stopped", "y-stopped-memory",
    ];

    private static void Stage(TuningSession s, string state)
    {
        s.Tuning.ServeLimits();
        s.Tuning.ServeVfCurve();
        s.Tuning.ServeTests();
        s.Tuning.ServeSearch();
        switch (state)
        {
            case "e-climbing":
                Applied(s, 120000);
                s.Tuning.SearchRuns(s.Now, "climbing", 120000, 90000, 440, 1840);
                break;
            case "f-proving":
                Applied(s, 150000);
                s.Tuning.SearchRuns(s.Now, "proving", 150000, 180000, 1100, 980);
                break;
            case "g-recovering":
                s.Tuning.SearchRuns(s.Now, "recovering", 0, 180000, 840, 1290);
                break;
            case "h-found":
                s.Tuning.SearchFound(s.Now - 30, 150000);
                break;
            case "i-found-in-doubt":
                s.Tuning.SearchFound(s.Now - 30, 150000, failedBefore: 30000);
                break;
            case "j-left":
                s.Tuning.SearchWasCutShort(210000);
                break;
            case "k-nothing":
                s.Tuning.SearchEnded(s.Now - 60, "nothing", "nothing above the GPU's own settings held");
                break;
            case "l-own-errors":
                s.Tuning.SearchEnded(s.Now - 60, "own_errors", "the GPU gave a wrong answer at its own settings");
                break;
            case "p-fitting":
                s.Tuning.ApplyElsewhere(FakeTuning.Raised(150000, 905000, 131000));
                s.Tuning.SearchRuns(s.Now, "fitting", 150000, 180000, 880, 1410, goal: "quieter", powerLimitMw: 131000);
                break;
            case "q-found-quieter":
                s.Tuning.QuietFound(s.Now - 30, 150000, 123000);
                break;
            case "r-nothing-quieter":
                s.Tuning.SearchEnded(s.Now - 60, "nothing", "no setting with +30 MHz was as fast for less power", "quieter");
                break;
            case "t-climbing-memory":
                s.Tuning.ApplyElsewhere(FakeTuning.MemoryRaised(600000));
                s.Tuning.SearchRuns(s.Now, "climbing", 600000, 400000, 490, 2010, goal: "memory", memoryGain: 221);
                break;
            case "u-found-memory":
                s.Tuning.MemoryFound(s.Now - 30, 800000);
                break;
            case "v-left-memory":
                s.Tuning.SearchWasCutShort(1200000, "memory");
                break;
            case "x-stopped":
                s.Tuning.SearchWasCutShort(150000, stopped: true);
                break;
            case "y-stopped-memory":
                s.Tuning.SearchWasCutShort(600000, "memory", stopped: true);
                break;
            case "w-ask-memory-only":
                s.Tuning.LimitControl(FakeTuning.VfKey, c => c["state"] = "unavailable");
                break;
            case "m-ended":
                s.Tuning.SearchEnded(s.Now - 60, "ended", "the power adapter was unplugged after 9 min");
                break;
        }
    }

    /// <summary>What a search tries is applied, without a profile.</summary>
    private static void Applied(TuningSession s, long offsetKhz) => s.Tuning.ApplyElsewhere(FakeTuning.Raised(offsetKhz));

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfThePageKeepsTheRules(string state)
    {
        await using var session = await TuningSession.StartAsync(s => Stage(s, state), ui: WpfHost.Ui, page: MainViewModel.ClocksPageIndex);
        await session.Settled();
        var page = session.Window.AutoTuneCard;
        await session.Ui.Until(() => page.State is not null, "the search was read");
        await session.Ui.Until(() => session.Card.Clocks.HasCurve != (state == "w-ask-memory-only"), "the curve is there");
        await session.Ui.Run(() =>
        {
            if (state is "b-ask" or "c-ask-on-battery" or "d-starting" or "n-refused" or "o-ask-quieter" or "s-ask-memory" or "w-ask-memory-only") page.Open();
            if (state == "o-ask-quieter") page.IsQuieter = true;
            if (state == "s-ask-memory") page.IsMemory = true;
            if (state == "c-ask-on-battery") page.ObserveSystem(new SystemSample(0, false, true, false, true, null, 80, false));
        });
        TaskCompletionSource<string>? held = null;
        Task run = Task.CompletedTask;
        if (state == "d-starting")
        {
            held = session.HoldSearch();
            run = session.Ui.RunAsync(page.StartAsync);
            await session.Ui.Until(() => page.StartWord == TestsViewModel.StartingText, "it is starting");
        }

        if (state == "n-refused")
        {
            session.SearchAnswer = () => Task.FromResult("A calibration of the adapter budget is under way; start the auto-tuner after it.");
            await session.Ui.RunAsync(page.StartAsync);
        }

        await session.Ui.Run(() => page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83000, 96000) with { MemoryTempMc = 86000 }));
        // What each state is there to show, so that a picture is never of something else.
        var shows = (page.ShowsOpen, page.IsAsked, page.IsRunning, page.IsDone, page.HasLeft, page.HasEnded, page.HasProblem);
        Assert.Equal(
            state switch
            {
                "a-idle" => (true, false, false, false, false, false, false),
                "b-ask" or "c-ask-on-battery" or "d-starting" or "o-ask-quieter" or "s-ask-memory" or "w-ask-memory-only" => (false, true, false, false, false, false, false),
                "e-climbing" or "f-proving" or "g-recovering" or "p-fitting" or "t-climbing-memory" => (false, false, true, false, false, false, false),
                "h-found" or "i-found-in-doubt" or "q-found-quieter" or "u-found-memory" => (false, false, false, true, false, false, false),
                "j-left" or "v-left-memory" or "x-stopped" or "y-stopped-memory" => (true, false, false, false, true, false, false),
                "n-refused" => (false, true, false, false, false, false, true),
                _ => (true, false, false, false, false, true, false),
            },
            shows);
        await RenderAll(session.Window, "clocks-" + state);
        held?.SetResult(string.Empty);
        await run;
    }

    [Fact]
    public async Task AProfileThatFailedIsOfferedLowerOnItsRow()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
            s.Tuning.ServeTests();
            s.Tuning.AddProfile(FakeTuning.AutoTuned, FakeTuning.Raised(150000), "failed", detail: "the GPU gave a wrong answer after 8 min");
            s.Tuning.AddProfile("Quiet", new JsonObject { ["gpu_temp_limit_mc"] = 78000, ["power_limit_mw"] = 110000 }, "kept", true, true);
        }, ui: WpfHost.Ui, page: MainViewModel.ProfilesPageIndex);
        await session.Settled();
        await session.Ui.Until(() => session.Card.Profiles[0].ShowsLower, "it is offered");
        await RenderAll(session.Window, "profiles-failed");
    }

    [Fact]
    public async Task EveryButtonLeadsToItsCall()
    {
        await using var session = await TuningSession.StartAsync(s => Stage(s, "j-left"), ui: WpfHost.Ui, page: MainViewModel.ClocksPageIndex);
        await session.Settled();
        var page = session.Window.AutoTuneCard;
        await session.Ui.Until(() => page.HasLeft, "one was cut short");
        await Press(session, "TryLowerButton");
        Assert.Equal([(FakeTuning.Gpu, (SearchGoal?)null)], session.SearchesStarted);
        await Press(session, "DiscardButton");
        await session.Ui.Until(() => !page.HasLeft, "it is forgotten");
        await Press(session, "AutoTuneButton", ofThePage: true);
        await session.Ui.Until(() => page.IsAsked, "it asks");
        await Press(session, "CancelButton");
        await session.Ui.Until(() => !page.IsAsked, "it is as it was");
        await Press(session, "AutoTuneButton", ofThePage: true);
        await Choose(session, "QuieterButton");
        await Press(session, "StartButton");
        Assert.Equal([(FakeTuning.Gpu, null), (FakeTuning.Gpu, SearchGoal.Quieter)], session.SearchesStarted);

        session.Tuning.SearchRuns(session.Now, "climbing", 60000, 30000, 200, 2000);
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => page.IsRunning, "it runs");
        await Press(session, "StopButton");
        await session.Ui.Until(() => session.Tuning.Count(Methods.CancelSearch) == 1, "the service was asked to stop it");

        session.Tuning.SearchFound(session.Now, 150000);
        await session.PushProfilesEventAsync();
        await session.PushTuningEventAsync();
        await session.PushSearchEventAsync();
        await session.Ui.Until(() => page.IsDone, "it found something");
        await Press(session, "PutBackFound");
        await session.Ui.Until(() => page.ShowsSettings && session.Tuning.Count(Methods.Revert) == 1, "it is put back");
        await session.ApplyProfileAsync(FakeTuning.AutoTuned);
        await session.Ui.Until(() => page.IsDone, "applied again, it waits for Keep again");
        await Press(session, "KeepButton");
        await session.Ui.Until(() => session.Tuning.Count(Methods.Keep) == 1, "it is kept");
    }

    private static Task Press(TuningSession session, string name, bool ofThePage = false) => WpfHost.Ui.RunAsync(async () =>
    {
        var pages = await LayOut(session.Window, LaidOutPages.Usual);
        var clocks = pages.View.ClocksViewPage;
        var button = (Button)(ofThePage ? clocks.FindName(name) : ((FrameworkElement)clocks.FindName("AutoTune")).FindName(name));
        Assert.True(button is { IsEnabled: true, IsVisible: true } || button is { IsEnabled: true, Visibility: Visibility.Visible }, name);
        button.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
        await Idle();
    });

    /// <summary>One of the goals is put down, which lifts the other.</summary>
    private static Task Choose(TuningSession session, string name) => WpfHost.Ui.RunAsync(async () =>
    {
        var pages = await LayOut(session.Window, LaidOutPages.Usual);
        var part = (FrameworkElement)pages.View.ClocksViewPage.FindName("AutoTune");
        ((RadioButton)part.FindName(name)).SetCurrentValue(System.Windows.Controls.Primitives.ToggleButton.IsCheckedProperty, true);
        await Idle();
        Assert.False(((RadioButton)part.FindName("FasterButton")).IsChecked);
    });

    private static TelemetrySample Sample(long powerMw, long coreMc, long hotspotMc) => new(
        0, false, powerMw, null, null, coreMc, hotspotMc, null, null, null, null, null, null, null, null, null, null, null, null, null);

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static async Task<LaidOutPages> LayOut(MainViewModel window, Size size)
    {
        var pages = new LaidOutPages(window, size);
        for (var i = 0; i < 3; i++)
        {
            pages.Layout();
            await Idle();
        }

        pages.Layout();
        return pages;
    }

    [GeneratedRegex(@"\d\s?mV\b")]
    private static partial Regex Millivolts();

    /// <summary>A rule broken only because a voltage is in mV, or because a value is said in the row and on the curve.</summary>
    private static bool SetAside(string broken)
    {
        const string Internal = "an internal outside Details: \"";
        return broken.StartsWith(Internal, StringComparison.Ordinal)
            && DesignRules.Internals([Millivolts().Replace(broken[Internal.Length..^1], "0")]).Count == 0;
    }

    private static async Task RenderAll(MainViewModel window, string name)
    {
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                await Render(window, theme, size, $"{name}-{themeName}-{(size.Width < 900 ? "720" : "1100")}");
            }
        }
    }

    private static Task Render(MainViewModel window, ThemeChoice theme, Size size, string name) => WpfHost.Ui.RunAsync(async () =>
    {
        WpfHost.UseTheme(theme);
        try
        {
            var pages = await LayOut(window, size);
            Assert.Equal(window.SelectedPage, pages.Strip.SelectedIndex);
            var broken = DesignRules.Broken(pages.PageRoot).Where(b => !SetAside(b)).ToList();
            var problems = pages.Problems();
            problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
            if (Folder is { } folder) pages.SavePage(folder, name, size.Width);
            Assert.True(broken.Count == 0, $"{name}: {string.Join("; ", broken)}");
            Assert.True(problems.Count == 0, $"{name}: {string.Join("; ", problems)}");
        }
        finally
        {
            WpfHost.UseTheme(WpfHost.Usual);
        }
    });
}
