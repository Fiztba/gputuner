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
/// The Tests page (docs/ARCHITECTURE.md, "Milestone 3: validation", slices C and D) as the window
/// really builds it from the fake service's answers, in the window's real frame, light and dark, at
/// its smallest and usual sizes. The figures of the passes and of one comparison are those of the
/// first real runs, 2026-12-21. Also the Profiles page with what a stability test means for "Start with Windows".
/// The design's rules, the contrast check and the layout check. Nothing is shown and no test runs.
/// </summary>
/// <remarks>
/// Set GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in its subfolder "p73". One of
/// the design's rules is set aside: a voltage in mV, which a V/F curve's values are given in.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed partial class P67RenderingTests
{
    /// <summary>The figures of the first real run are the fake's (<see cref="FakeTuning.Result"/>).</summary>
    private const string Tune = "Undervolt";

    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly (ThemeChoice Theme, string Name)[] Themes =
    [
        (new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false), "light"),
        (new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false), "dark"),
    ];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p73") : null;

    private static JsonObject Shape(long offsetKhz, long limitUv) => new()
    {
        [FakeTuning.VfKey] = JsonSerializer.SerializeToNode(VfSetting.OfShape(new VfShapeSetting(offsetKhz, limitUv)), JsonOptions.Wire),
    };

    public static TheoryData<string> States() =>
    [
        "a-not-tested", "b-running", "c-passed", "d-failed", "e-unplugged", "f-new-driver", "g-details", "h-refused",
        "i-warming-up", "j-measuring", "k-compared", "l-compared-hot", "m-compare-next", "n-settling", "o-raised",
    ];

    private static void Stage(TuningSession s, string state)
    {
        s.Tuning.ServeLimits();
        s.Tuning.ServeVfCurve();
        s.Tuning.ServeTests();
        s.Tuning.Tested(FakeTuning.Pass(s.Now - 26 * 60, ending: FakeTuning.Ending(settled: state != "g-details")));
        if (state == "g-details") return;
        // Where it is about the comparison, the profile is kept already.
        s.Tuning.AddProfile(Tune, Shape(90000, 900000), state[0] >= 'i' ? "kept" : "untested");
        switch (state)
        {
            case "b-running":
                s.Tuning.TestRuns(220);
                break;
            case "n-settling":
                s.Tuning.TestRuns(660);
                break;
            case "o-raised":
                s.Tuning.Tested(FakeTuning.Pass(s.Now - 240, ending: FakeTuning.Ending(raisedMw: 225_000, battery: true)), profile: Tune);
                break;
            case "c-passed":
                s.Tuning.Tested(FakeTuning.Pass(s.Now - 240), profile: Tune);
                break;
            case "d-failed":
                s.Tuning.Tested(
                    FakeTuning.Result("failed", "the GPU gave a wrong answer after 3 min 12 s: 3 of 1024 float answers were wrong. What was applied was put back", s.Now - 20),
                    profile: Tune);
                return; // It is no longer applied.
            case "e-unplugged":
                s.Tuning.Tested(FakeTuning.Result("not_finished", "the power adapter was unplugged after 4 min 10 s", s.Now - 20), profile: Tune);
                break;
            case "f-new-driver":
                s.Tuning.Tested(FakeTuning.Pass(s.Now - 3 * 86400, driver: "565.90"), profile: Tune);
                break;
            case "i-warming-up" or "j-measuring" or "k-compared" or "l-compared-hot" or "m-compare-next":
                s.Tuning.Tested(FakeTuning.Pass(s.Now - 720), profile: Tune);
                if (state == "i-warming-up") s.Tuning.TestRuns(110, kind: "comparison");
                if (state == "j-measuring") s.Tuning.TestRuns(246, kind: "comparison", piece: 3);
                if (state == "k-compared") s.Tuning.Tested(FakeTuning.Compared(s.Now - 60, (309, true), (-200, true), 130_200, 84_500, heat: false), profile: Tune);
                if (state == "l-compared-hot") s.Tuning.Tested(FakeTuning.Compared(s.Now - 60), profile: Tune);
                break;
        }

        s.Tuning.ApplyProfileElsewhere(Tune);
    }

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfThePageKeepsTheRules(string state)
    {
        await using var session = await TuningSession.StartAsync(s => Stage(s, state), ui: WpfHost.Ui);
        await session.Settled();
        await session.Ui.Until(() => session.Window.HasTestsPage, "the page is listed");
        if (state == "h-refused")
        {
            session.TestAnswer = _ => Task.FromResult("A calibration of the adapter budget is under way; start the test after it.");
            await session.Ui.RunAsync(session.Window.TestsCard.StartAsync);
        }

        await session.Ui.Run(() =>
        {
            session.Window.SelectedPage = MainViewModel.TestsPageIndex;
            var page = session.Window.TestsCard;
            page.ObserveSample(FakeTuning.Gpu, Sample(141600, 83000, 96000));
            if (state == "e-unplugged") page.ObserveSystem(new SystemSample(0, false, true, false, true, null, 80, false));
        });
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                await Render(session.Window, theme, size, $"tests-{state}-{themeName}-{(size.Width < 900 ? "720" : "1100")}", state);
            }
        }
    }

    [Fact]
    public Task TheProfilesPageSaysWhichProfileNeedsATest() => RenderProfiles("profiles", laptop: true);

    [Fact]
    public Task TheProfilesPageOfAPcWithoutABatteryHasOneSwitch() => RenderProfiles("profiles-desktop", laptop: false);

    private static async Task RenderProfiles(string name, bool laptop)
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
            s.Tuning.ServeTests();
            s.Tuning.AddProfile(Tune, Shape(90000, 900000), "kept", true, true);
            s.Tuning.Tested(FakeTuning.Pass(s.Now - 86400, driver: "565.90"), profile: Tune);
            s.Tuning.AddProfile("Memory overclock", new JsonObject { ["memory_clock_offset_khz"] = 800000 }, "kept");
            s.Tuning.AddProfile("Quiet", new JsonObject { ["gpu_temp_limit_mc"] = 78000, ["power_limit_mw"] = 110000 }, "kept", true, true);
        }, ui: WpfHost.Ui, page: MainViewModel.ProfilesPageIndex);
        await session.Settled();
        await session.Ui.Until(() => session.Card.Profiles[0].HasTestNote, "the notes are there");
        if (laptop)
        {
            session.Tuning.MarkElsewhere(Tune, mains: true, battery: false);
            session.Tuning.MarkElsewhere("Quiet", mains: false, battery: true);
            await session.PushProfilesEventAsync();
            await session.Ui.Until(() => session.Card.Profiles[2] is { ApplyAtStart: false, ApplyOnBattery: true }, "each has its own");
        }
        else
        {
            session.Tuning.MarkElsewhere("Quiet", mains: false, battery: false);
            await session.PushProfilesEventAsync();
            await session.WithoutBattery();
            await session.Ui.Until(() => session.Card.Profiles[2] is { ApplyAtStart: false, HasBattery: false }, "one switch");
        }

        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                await Render(session.Window, theme, size, $"{name}-{themeName}-{(size.Width < 900 ? "720" : "1100")}", "profiles");
            }
        }
    }

    [Fact]
    public async Task ThePageIsListedAfterProfilesAndItsButtonsLeadToTheService()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
            s.Tuning.ServeTests();
        }, ui: WpfHost.Ui);
        await session.Settled();
        await session.Ui.Until(() => session.Window.HasTestsPage, "the page is listed");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var list = pages.View.PageEntries;
            var names = list.Items.Cast<ListBoxItem>().Select(e => System.Windows.Automation.AutomationProperties.GetName(e)).ToList();
            Assert.Equal(["Overview", "History", "Limits", "Clocks", "Profiles", "Tests", "Power budget"], names);
            list.SelectedIndex = names.IndexOf(TestsViewModel.Page);
            Assert.Equal(MainViewModel.TestsPageIndex, session.Window.SelectedPage);
            await Idle();
            pages.Layout();
            Press(pages.View.TestsViewPage, "StartButton");
            await Idle();
            Assert.Equal([(FakeTuning.Gpu, TestKind.Stability)], session.TestsStarted);
        });
        session.Tuning.TestRuns(5);
        await session.PushTestEventAsync();
        await session.Ui.Until(() => session.Window.TestsCard.CanStop, "it runs");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            Press((FrameworkElement)pages.View.TestsViewPage.FindName("StabilityRun"), "StopButton");
            await Idle();
        });
        await session.Ui.Until(() => session.Tuning.Count(Methods.CancelTest) == 1, "the service was asked to stop it");
    }

    [Fact]
    public async Task CompareAndItsStopLeadToTheServiceToo()
    {
        await using var session = await TuningSession.StartAsync(s => Stage(s, "m-compare-next"), ui: WpfHost.Ui);
        await session.Settled();
        await session.Ui.Until(() => session.Window.HasTestsPage && session.Window.TestsCard.CompareIsPrimary, "comparing is next");
        await WpfHost.Ui.RunAsync(async () =>
        {
            session.Window.SelectedPage = MainViewModel.TestsPageIndex;
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            Press(pages.View.TestsViewPage, "CompareButton");
            await Idle();
            Assert.Equal([(FakeTuning.Gpu, TestKind.Comparison)], session.TestsStarted);
        });
        session.Tuning.TestRuns(5, kind: "comparison");
        await session.PushTestEventAsync();
        await session.Ui.Until(() => session.Window.TestsCard.IsComparing, "it runs");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            Press((FrameworkElement)pages.View.TestsViewPage.FindName("SpeedRun"), "StopButton");
            await Idle();
        });
        await session.Ui.Until(() => session.Tuning.Count(Methods.CancelTest) == 1, "the service was asked to stop it");
    }

    private static void Press(FrameworkElement page, string name)
    {
        var button = (Button)page.FindName(name);
        Assert.True(button is { IsEnabled: true, Visibility: Visibility.Visible }, name);
        button.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
    }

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

    /// <summary>A rule broken only because a voltage is in mV, or because two values are both no difference.</summary>
    private static bool SetAside(string broken)
    {
        if (broken == $"said twice: \"{TestsViewModel.NoDifference}\"") return true;
        const string Internal = "an internal outside Details: \"";
        return broken.StartsWith(Internal, StringComparison.Ordinal)
            && DesignRules.Internals([Millivolts().Replace(broken[Internal.Length..^1], "0")]).Count == 0;
    }

    private static async Task Render(MainViewModel window, ThemeChoice theme, Size size, string name, string state) =>
        await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(theme);
            try
            {
                var pages = await LayOut(window, size);
                Assert.Equal(window.SelectedPage, pages.Strip.SelectedIndex);
                if (state is "g-details" or "k-compared")
                {
                    ((Expander)pages.View.TestsViewPage.FindName(state == "g-details" ? "LastTestDetails" : "LastComparisonDetails")).IsExpanded = true;
                    await Idle();
                    pages.Layout();
                }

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
