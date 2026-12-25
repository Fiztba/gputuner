using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>Tests that change the application's theme: one at a time, so that no other test is painted in theirs.</summary>
[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class ThemedCollection
{
    public const string Name = "Themed renderings";
}

/// <summary>
/// The whole frame, sidebar and page, as the window builds it, in the five states the design is
/// judged in (a busy GPU, a resting one, bars that ask for a look, no connection, and a
/// problem), light and dark, at the window's smallest and usual sizes: laid out in memory and
/// put through the design's rules (<see cref="DesignRules"/>) and the layout check. Nothing is
/// shown; the window connects only to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_P49_SHOTS to a folder to have every rendering saved
/// there for a look by eye: the window as it opens in each state, the whole of Overview, Overview
/// with its Details open, the four other pages, and the contrast theme.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class ShellRenderingTests
{
    private const string Here = @"C:\Users\someone\Downloads\gputuner\GPUTuner.exe";

    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static string? Folder => Environment.GetEnvironmentVariable("GPUTUNER_P49_SHOTS") is { Length: > 0 } folder ? folder : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    /// <summary>What the service reports while it cannot read its journal.</summary>
    private static void TuningUnknown(TuningSession session) => session.Tuning.State(state =>
    {
        state["status"] = "unknown";
        state["last_incident"] = new JsonObject
        {
            ["at_unix_s"] = 1762790000,
            ["kind"] = "journal_unreadable",
            ["detail"] = "the tuning journal cannot be read: it is not valid JSON",
        };
    });

    /// <summary>A session in one of the states, or null for "not connected" (a window that never found the service).</summary>
    private static async Task<(TuningSession? Session, MainViewModel Window)> Start(string state)
    {
        switch (state)
        {
            case "not-connected":
            {
                var window = await WpfHost.Ui.Run(() => new MainViewModel(action => action()) { IsElevated = () => false });
                return (null, window);
            }

            case "resting":
            {
                var session = await TuningSession.StartAsync(s => IdleGpuTests.FirstSample(s, "resting"), ui: WpfHost.Ui);
                await session.Ui.Run(() => session.Window.IsElevated = () => false);
                return (session, session.Window);
            }

            case "attention":
            {
                var session = await TuningSession.StartAsync(s =>
                {
                    TuningUnknown(s);
                    s.Elevated = true;
                    s.UnprotectedPlace = Here;
                }, ui: WpfHost.Ui);
                await session.Ui.Run(() => session.Window.IsElevated = () => true);
                var assist = PowerCardCpuTests.SystemEvent(43_070);
                assist["data"]!["sample"]!["battery_assist"] = true;
                await FakeService.PushAsync(session.Connection, assist);
                await session.Ui.Until(() => session.Window.PowerCard.IsBatteryAssist, "the battery helps");
                // A third thing to say: the baseline is not at factory state. The window also
                // runs as administrator from a folder that is not protected, which gets no bar.
                await session.Ui.Run(() => session.Window.SelectedGpu!.ApplyBaseline(new Baseline(
                    new BaselineKey(null, null, null), new Dictionary<string, BaselineValue>(),
                    [new ExternalModification(ModificationKind.Other, "this app's own override values are in the driver key", "2 value(s)")],
                    Trusted: false, RecordedAtUnixS: 1_762_790_000)));
                await session.Ui.Until(() => session.Window.Overview.Bars.Count == 3, "the third bar");
                return (session, session.Window);
            }

            case "problem":
            {
                var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
                await session.Ui.Run(() =>
                {
                    session.Window.IsElevated = () => false;
                    session.Window.ReportProblem(new InvalidOperationException("the card could not take the reply"));
                });
                return (session, session.Window);
            }

            default:
            {
                var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
                await session.Ui.Run(() => session.Window.IsElevated = () => false);
                return (session, session.Window);
            }
        }
    }

    private static async Task<LaidOutPages> LayOut(MainViewModel window, Size size)
    {
        var pages = new LaidOutPages(window, size);
        pages.Layout();
        await Idle();
        // The sidebar's width follows the frame's: one more pass once it has its size.
        pages.Layout();
        await Idle();
        pages.Layout();
        return pages;
    }

    private static FrameworkElement Sidebar(LaidOutPages pages) => (FrameworkElement)pages.View.FindName("Sidebar");

    [Theory]
    [InlineData("busy")]
    [InlineData("resting")]
    [InlineData("attention")]
    [InlineData("not-connected")]
    [InlineData("problem")]
    public async Task EachStateKeepsTheRulesLightAndDarkAtBothSizes(string state)
    {
        var (session, window) = await Start(state);
        try
        {
            foreach (var (theme, themeName) in new[] { (Light, "light"), (Dark, "dark") })
            {
                foreach (var size in Sizes)
                {
                    var (broken, problems, texts, buttons) = await WpfHost.Ui.RunAsync(async () =>
                    {
                        WpfHost.UseTheme(theme);
                        try
                        {
                            var pages = await LayOut(window, size);
                            var name = $"{state}-{themeName}-{Name(size)}";
                            if (Folder is { } folder) pages.SaveWindow(folder, name);
                            var broken = new List<string>();
                            var overview = (FrameworkElement)pages.View.OverviewPage.FindName("PageRoot");
                            if (window.IsConnected) broken.AddRange(DesignRules.Broken(overview).Select(b => "Overview: " + b));
                            broken.AddRange(DesignRules.Broken(Sidebar(pages)).Select(b => "sidebar: " + b));
                            broken.AddRange(DesignRules.Broken((FrameworkElement)pages.View.FindName("ContentArea")).Select(b => "page: " + b));
                            var problems = window.IsConnected ? pages.Problems() : [];
                            problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                            var texts = DesignRules.Texts(pages.Frame);
                            var buttons = DesignRules.Buttons(pages.Frame)
                                .Select(b => AutomationProperties.GetName(b) is { Length: > 0 } n ? n : b.Content as string ?? string.Empty)
                                .ToList();
                            if (Folder is { } again && window.IsConnected)
                            {
                                pages.SavePage(again, $"{name}-overview-page", size.Width);
                            }

                            return (broken, problems, texts, buttons);
                        }
                        finally
                        {
                            WpfHost.UseTheme(WpfHost.Usual);
                        }
                    });

                    var at = $"{state}, {themeName}, {size.Width:0} wide";
                    Assert.True(broken.Count == 0, $"{at}: {string.Join("; ", broken)}");
                    Assert.True(problems.Count == 0, $"{at}: {string.Join("; ", problems)}");
                    Assert.All(buttons, b => Assert.False(string.IsNullOrWhiteSpace(b), $"{at}: a button without a name"));
                    Expect(state, window, texts, at);
                }
            }
        }
        finally
        {
            if (session is not null) await session.DisposeAsync();
            else await window.DisposeAsync();
        }
    }

    /// <summary>What each state must say on the main level.</summary>
    private static void Expect(string state, MainViewModel window, List<string> texts, string at)
    {
        switch (state)
        {
            case "not-connected":
                Assert.Contains(MainViewModel.NotRunningTitle, texts);
                Assert.Equal("Not connected", window.ConnectionWord);
                Assert.DoesNotContain(OverviewViewModel.NotTuned, texts);
                break;
            case "resting":
                Assert.Contains(OverviewViewModel.Resting, texts);
                Assert.Contains(OverviewViewModel.RestingReason, texts);
                break;
            case "attention":
                var bars = window.Overview.Bars.Select(b => b.Title).ToList();
                // The most serious first, at most three.
                Assert.Equal(
                    [OverviewViewModel.UnknownTitle, OverviewViewModel.AssistTitle, OverviewViewModel.UntrustedTitle], bars);
                Assert.Contains(OverviewViewModel.NeedsAttention, texts);
                Assert.DoesNotContain(MainViewModel.RunAsAdministratorLabel, texts);
                break;
            case "problem":
                Assert.Contains(MainViewModel.WindowProblemShort, string.Join(" ", texts));
                Assert.Contains(MainViewModel.ProblemTitleText, string.Join(" ", texts));
                break;
            default:
                Assert.Contains(window.Overview.StateWord, texts);
                Assert.Contains("112 W", texts);
                Assert.Equal("Connected", window.ConnectionWord);
                break;
        }

        Assert.True(texts.Count > 0, at);
    }

    [Theory]
    [InlineData(MainViewModel.LimitsPageIndex, "limits")]
    [InlineData(MainViewModel.ProfilesPageIndex, "profiles")]
    [InlineData(MainViewModel.BudgetPageIndex, "budget")]
    public async Task TheOtherPagesLieInsideTheFrameAndHaveOnePrimaryButtonAtMost(int page, string name)
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeLimits(), ui: WpfHost.Ui);
        await session.Settled();
        await session.Ui.Run(() =>
        {
            session.Window.IsElevated = () => false;
            session.Window.SelectedPage = page;
        });
        foreach (var (theme, themeName) in new[] { (Light, "light"), (Dark, "dark") })
        {
            foreach (var size in Sizes)
            {
                var (problems, primary) = await WpfHost.Ui.RunAsync(async () =>
                {
                    WpfHost.UseTheme(theme);
                    try
                    {
                        var pages = await LayOut(session.Window, size);
                        Assert.Equal(page, pages.Strip.SelectedIndex);
                        var problems = pages.Problems();
                        problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                        var primary = DesignRules.PrimaryButtons(pages.PageRoot).Count;
                        if (Folder is { } folder)
                        {
                            pages.SaveWindow(folder, $"page-{name}-{themeName}-{Name(size)}");
                            pages.SavePage(folder, $"page-{name}-{themeName}-{Name(size)}-whole", size.Width);
                        }

                        return (problems, primary);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                });

                Assert.True(problems.Count == 0, $"{name}, {themeName}, {size.Width:0}: {string.Join("; ", problems)}");
                Assert.InRange(primary, 0, 1);
            }
        }
    }

    [Fact]
    public async Task OverviewsDetailsHoldTheRestAndOpenWithoutBreakingTheLayout()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        await session.Ui.Run(() => session.Window.IsElevated = () => false);
        foreach (var (theme, themeName) in new[] { (Light, "light"), (Dark, "dark") })
        {
            foreach (var size in Sizes)
            {
                var (problems, closed, headers) = await WpfHost.Ui.RunAsync(async () =>
                {
                    WpfHost.UseTheme(theme);
                    try
                    {
                        var pages = await LayOut(session.Window, size);
                        var expanders = Below<Expander>(pages.PageRoot).ToList();
                        var closed = expanders.All(e => !e.IsExpanded);
                        var headers = expanders.Select(e => e.Header as string ?? string.Empty).ToList();
                        foreach (var expander in expanders) expander.IsExpanded = true;
                        pages.Layout(new Size(size.Width, 4000));
                        await Idle();
                        pages.Layout();
                        var problems = pages.Problems();
                        problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                        if (Folder is { } folder) pages.SavePage(folder, $"busy-{themeName}-{Name(size)}-details-open", size.Width);
                        return (problems, closed, headers);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                });

                Assert.True(closed, "every Details part starts closed");
                Assert.Equal(["This window", "All readings", "Power and battery", "Baseline", "About this GPU"], headers);
                Assert.True(problems.Count == 0, $"{themeName}, {size.Width:0}: {string.Join("; ", problems)}");
            }
        }
    }

    [Fact]
    public async Task InAContrastThemeEverythingIsPaintedInWindowsOwnColours()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        await session.Ui.Run(() => session.Window.IsElevated = () => false);
        var (window, text, title) = await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(new ThemeChoice(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: true));
            try
            {
                var pages = await LayOut(session.Window, LaidOutPages.Usual);
                if (Folder is { } folder) pages.SaveWindow(folder, "busy-contrast-theme-1100");
                var root = (Border)VisualTreeHelper.GetParent(pages.View);
                var gpuName = (TextBlock)pages.View.OverviewPage.FindName("GpuName");
                return (((SolidColorBrush)root.Background).Color, ((SolidColorBrush)gpuName.Foreground).Color, gpuName.Text);
            }
            finally
            {
                WpfHost.UseTheme(WpfHost.Usual);
            }
        });

        Assert.Equal(SystemColors.WindowColor, window);
        Assert.Equal(SystemColors.WindowTextColor, text);
        Assert.False(string.IsNullOrEmpty(title));
    }

    [Fact]
    public async Task TheSidebarIsIconsOnlyAtTheSmallestSizeWithTipsAndNamesAndHasItsWordsAtTheUsual()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        await session.Ui.Run(() => session.Window.IsElevated = () => false);
        foreach (var size in Sizes)
        {
            var (compact, width, labelsShown, names, tips, foot) = await WpfHost.Ui.RunAsync(async () =>
            {
                var pages = await LayOut(session.Window, size);
                // All five pages and the foot fit without the list having to scroll, even at the smallest size.
                var list = Below<ScrollViewer>(pages.View.PageEntries).First();
                Assert.True(list.ScrollableHeight == 0, $"the sidebar's list scrolls by {list.ScrollableHeight:0} at {size.Width:0} wide");
                var entries = pages.View.PageEntries.Items.Cast<ListBoxItem>().ToList();
                var labels = Below<TextBlock>(Sidebar(pages))
                    .Where(t => t.Style == pages.View.FindResource("SideLabel"))
                    .ToList();
                var foot = new[] { "RunAsAdministratorButton", "ExportButton", "SafetyButton", "ConnectionLine", "VersionLine" }
                    .ToDictionary(n => n, n => ((FrameworkElement)pages.View.FindName(n)).IsVisible || ((UIElement)pages.View.FindName(n)).Visibility == Visibility.Visible);
                return (pages.View.IsCompact, ((FrameworkElement)pages.View.FindName("Sidebar")).ActualWidth,
                    labels.Count > 0 && labels.All(l => l.Visibility == Visibility.Visible),
                    entries.Select(e => AutomationProperties.GetName(e)).ToList(),
                    entries.Select(e => e.ToolTip as string ?? string.Empty).ToList(), foot);
            });

            Assert.Equal(["Overview", "History", "Limits", "Profiles", "Power budget"], names);
            Assert.Equal(names, tips);
            if (size.Width < PagesView.CompactBelow)
            {
                Assert.True(compact);
                Assert.Equal(PagesView.SidebarNarrow, width, 0.5);
                Assert.False(labelsShown);
                Assert.False(foot["VersionLine"]);
            }
            else
            {
                Assert.False(compact);
                Assert.Equal(PagesView.SidebarWide, width, 0.5);
                Assert.True(labelsShown);
                Assert.True(foot["VersionLine"]);
            }

            Assert.True(foot["RunAsAdministratorButton"]);
            Assert.True(foot["ExportButton"]);
            Assert.True(foot["SafetyButton"]);
            Assert.True(foot["ConnectionLine"]);
        }
    }

    [Fact]
    public async Task TheFootSaysTheConnectionTheVersionAndOffersRunAsAdministratorOnlyWhenNotElevated()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        var (word, version, notElevated, elevated, export, safety) = await WpfHost.Ui.RunAsync(async () =>
        {
            session.Window.IsElevated = () => false;
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var run = (Button)pages.View.FindName("RunAsAdministratorButton");
            var notElevated = run.Visibility;
            session.Window.IsElevated = () => true;
            var again = await LayOut(session.Window, LaidOutPages.Usual);
            var elevated = ((Button)again.View.FindName("RunAsAdministratorButton")).Visibility;
            return (session.Window.ConnectionWord, ((TextBlock)pages.View.FindName("VersionLine")).Text, notElevated, elevated,
                AutomationProperties.GetName((Button)pages.View.FindName("ExportButton")),
                AutomationProperties.GetName((Button)pages.View.FindName("SafetyButton")));
        });

        Assert.Equal("Connected", word);
        Assert.StartsWith("Version ", version);
        Assert.Equal(Visibility.Visible, notElevated);
        Assert.Equal(Visibility.Collapsed, elevated);
        Assert.Equal("Export compatibility report", export);
        Assert.Equal("Safety information", safety);
    }

    private static IEnumerable<T> Below<T>(DependencyObject root) where T : DependencyObject
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T found) yield return found;
            foreach (var below in Below<T>(child)) yield return below;
        }
    }
}
