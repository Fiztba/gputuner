using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Overlay page (docs/ARCHITECTURE.md, "Milestone 5: the overlay"): what it writes for the
/// overlay, when it starts it, what it says when the overlay cannot be seen, and the page as the
/// window builds it, light and dark, at its smallest and usual sizes. The overlay's program is a
/// stand-in and the files are in a temporary folder: nothing is started, no registry is written.
/// </summary>
[Collection(ThemedCollection.Name)]
public sealed class OverlayPageTests : IDisposable
{
    private sealed class FakeProgram : IOverlayProgram
    {
        public bool IsThere { get; set; } = true;
        public bool IsRunning { get; set; }
        public bool Starts { get; set; } = true;
        public bool TakesTheEntry { get; set; } = true;
        public int Started { get; private set; }
        public List<bool> WithWindows { get; } = [];

        public bool Start()
        {
            Started++;
            IsRunning |= Starts;
            return Starts;
        }

        public bool StartWithWindows(bool on)
        {
            WithWindows.Add(on);
            return TakesTheEntry;
        }

        public void PauseShortcuts(bool paused) => throw new InvalidOperationException("the page has no box for keys");
    }

    private readonly string _root =
        Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), "gputuner-overlay-" + Guid.NewGuid().ToString("N"))).FullName;

    private readonly FakeProgram _program = new();
    private DateTime _now = new(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc);

    public void Dispose() => ProgramPlaceTests.RemoveTree(_root);

    private string Folder => Path.Combine(_root, "GPUTuner2");

    private OverlayViewModel Page(bool outOfReach = false)
    {
        var page = new OverlayViewModel(_program, Folder, () => !outOfReach, () => _now);
        page.Begin();
        return page;
    }

    private string Written() => JsonNode.Parse(File.ReadAllText(Path.Combine(Folder, OverlaySettings.FileName)))!.ToJsonString();

    private void Says(string state)
    {
        Directory.CreateDirectory(Folder);
        File.WriteAllText(Path.Combine(Folder, OverlayState.FileName), state);
    }

    [Fact]
    public void EveryChoiceIsWrittenAtOnceInTheOverlaysWords()
    {
        var page = Page();
        Assert.False(File.Exists(Path.Combine(Folder, OverlaySettings.FileName)), "nothing is written before a choice");
        page.Switch();
        Assert.True(page.IsOn);
        // The same words as crates/gt-overlay/src/settings.rs tests.
        Assert.Equal("""{"enabled":true,"layout":"standard","corner":"top_left","size":"medium","shortcut":"ctrl_shift_f10"}""", Written());
        page.Layouts.Single(o => o.Label == "Tuning").IsChecked = true;
        page.Corners.Single(o => o.Label == "Bottom right").IsChecked = true;
        page.Sizes.Single(o => o.Label == "Large").IsChecked = true;
        page.ShortcutIndex = 3;
        Assert.Equal("""{"enabled":true,"layout":"tuning","corner":"bottom_right","size":"large","shortcut":"ctrl_shift_insert"}""", Written());
        page.ShortcutIndex = 4;
        Assert.Contains("\"shortcut\":\"none\"", Written(), StringComparison.Ordinal);
        Assert.Equal(["Tuning"], page.Layouts.Where(o => o.IsChecked).Select(o => o.Label));

        // The next window reads them.
        var next = Page();
        Assert.True(next.IsOn);
        Assert.Equal("No shortcut", next.Shortcuts[next.ShortcutIndex]);
        Assert.Equal(["Bottom right"], next.Corners.Where(o => o.IsChecked).Select(o => o.Label));
        Assert.Equal(["Large"], next.Sizes.Where(o => o.IsChecked).Select(o => o.Label));
    }

    [Fact]
    public void EveryShortcutHasTheOverlaysWord()
    {
        var page = Page();
        var words = new List<string>();
        for (var i = 0; i < page.Shortcuts.Count; i++)
        {
            page.ShortcutIndex = (i + 2) % page.Shortcuts.Count;
            words.Add(JsonNode.Parse(Written())!["shortcut"]!.GetValue<string>());
        }

        Assert.Equal(["ctrl_shift_f11", "ctrl_shift_insert", "none", "ctrl_shift_f9", "ctrl_shift_f10"], words);
    }

    [Fact]
    public void TheSwitchStartsTheOverlayNowAndWithWindows()
    {
        var page = Page();
        Assert.Equal(0, _program.Started);
        page.Switch();
        Assert.Equal(1, _program.Started);
        page.Switch();
        // Off: the overlay reads it and ends; it is not started, and not with Windows either.
        Assert.False(page.IsOn);
        Assert.Equal(1, _program.Started);
        Assert.Equal([true, false], _program.WithWindows);
        Assert.False(page.HasProblem);
    }

    [Fact]
    public void AWindowStartsAnOverlayThatIsOnAndDoesNotRun()
    {
        Page().Switch();
        Page();
        Assert.Equal(1, _program.Started);
        _program.IsRunning = false;
        Page();
        Assert.Equal(2, _program.Started);
    }

    [Fact]
    public void WhatKeepsTheOverlayFromBeingSeenIsSaidOneAtATime()
    {
        var page = Page();
        Says("""{"exclusive":"game.exe","no_frames":"error 5","shortcut_taken":true}""");
        page.Look();
        Assert.False(page.HasProblem || page.IsShortcutTaken, "nothing while it is off");

        page.Switch();
        Assert.Equal(("Not seen in game.exe", OverlayViewModel.ExclusiveText), (page.ProblemTitle, page.ProblemText));
        Assert.True(page.IsShortcutTaken);
        page.ShortcutIndex = 4;
        Assert.False(page.IsShortcutTaken);
        Says("""{"no_frames":"error 5"}""");
        page.Look();
        Assert.Equal((OverlayViewModel.NoFramesTitle, "error 5"), (page.ProblemTitle, page.ProblemTip));
        Says("{}");
        page.Look();
        Assert.False(page.HasProblem);

        // It ended by itself.
        _program.IsRunning = false;
        page.Look();
        Assert.False(page.HasProblem, "it may still be starting");
        _now += TimeSpan.FromSeconds(5);
        page.Look();
        Assert.Equal(OverlayViewModel.NotRunningTitle, page.ProblemTitle);
        _program.IsRunning = true;
        page.Look();
        Assert.False(page.HasProblem);
    }

    [Fact]
    public void AnOverlayThatDoesNotStartIsSaidAtOnce()
    {
        _program.Starts = false;
        var page = Page();
        page.Switch();
        Assert.Equal(OverlayViewModel.NotRunningTitle, page.ProblemTitle);
        page.Switch();
        Assert.False(page.HasProblem);
        (_program.Starts, _program.TakesTheEntry) = (true, false);
        page.Switch();
        Assert.Equal(OverlayViewModel.NotWithWindowsTitle, page.ProblemTitle);
    }

    [Fact]
    public void AChoiceThatCannotBeWrittenIsNotChosen()
    {
        var elsewhere = Directory.CreateDirectory(Path.Combine(_root, "elsewhere")).FullName;
        ProgramPlaceTests.MakeJunction(Folder, elsewhere);
        var page = Page();
        page.Switch();
        page.Sizes.Single(o => o.Label == "Large").IsChecked = true;
        Assert.False(page.IsOn);
        Assert.Equal(["Medium"], page.Sizes.Where(o => o.IsChecked).Select(o => o.Label));
        Assert.Equal(OverlayViewModel.NotSavedTitle, page.ProblemTitle);
        Assert.Equal(0, _program.Started);
        Assert.Empty(Directory.GetFileSystemEntries(elsewhere));
    }

    [Fact]
    public void WhereTheUsersRightsAreOutOfReachNothingIsReadOrWritten()
    {
        Page().Switch();
        _program.IsRunning = false;
        var before = Written();
        var page = Page(outOfReach: true);
        Assert.True(page.IsOutOfReach);
        Assert.False(page.IsOn, "not read");
        page.Switch();
        page.Layouts.Single(o => o.Label == "Tuning").IsChecked = true;
        page.Look();
        Assert.Equal((before, 1), (Written(), _program.Started));
        Assert.Equal([true], _program.WithWindows);
    }

    [Fact]
    public async Task ThePageIsListedLastAndOnlyWhereTheOverlayIsInstalled()
    {
        _program.IsThere = false;
        Assert.DoesNotContain(OverlayViewModel.Page, await Entries());
        _program.IsThere = true;
        Assert.Equal(["Power budget", OverlayViewModel.Page], (await Entries())[^2..]);
    }

    private async Task<List<string>> Entries()
    {
        await using var session = await TuningSession.StartAsync(Stage, ui: WpfHost.Ui);
        await session.Settled();
        return await WpfHost.Ui.Run(() => new LaidOutPages(session.Window, LaidOutPages.Usual).View.PageEntries.Items
            .Cast<ListBoxItem>().Select(System.Windows.Automation.AutomationProperties.GetName).ToList());
    }

    private void Stage(TuningSession session)
    {
        session.Tuning.ServeLimits();
        (session.Overlay, session.UserFolder) = (_program, Folder);
    }

    public static TheoryData<string> States() => ["off", "on", "exclusive", "taken", "administrator", "out of reach"];

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfThePageKeepsTheRules(string state)
    {
        if (state is not "off") Page().Switch();
        if (state is "exclusive") Says("""{"exclusive":"game.exe"}""");
        if (state is "taken") Says("""{"shortcut_taken":true}""");
        await using var session = await TuningSession.StartAsync(s =>
        {
            Stage(s);
            s.Elevated = state is "administrator" or "out of reach";
            s.UserRights = state is not "out of reach";
        }, ui: WpfHost.Ui);
        await session.Settled();
        var shots = Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p78") : null;
        await WpfHost.Ui.RunAsync(async () =>
        {
            session.Window.OverlayCard.Begin();
            session.Window.SelectedPage = MainViewModel.OverlayPageIndex;
            foreach (var mode in new[] { ThemeMode.Light, ThemeMode.Dark })
            {
                foreach (var size in new[] { LaidOutPages.Smallest, LaidOutPages.Usual })
                {
                    WpfHost.UseTheme(new(mode, Theme.FallbackAccent, HighContrast: false));
                    var name = $"overlay-{state}-{mode.ToString().ToLowerInvariant()}-{(size.Width < 900 ? "720" : "1100")}";
                    try
                    {
                        var pages = new LaidOutPages(session.Window, size);
                        for (var i = 0; i < 3; i++)
                        {
                            pages.Layout();
                            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
                        }

                        var problems = DesignRules.Broken(pages.PageRoot);
                        problems.AddRange(pages.Problems());
                        problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                        if (shots is not null) pages.SavePage(shots, name, size.Width);
                        Assert.True(problems.Count == 0, $"{name}: {string.Join("; ", problems)}");
                        Look(pages.View.OverlayViewPage, state);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                }
            }
        });
    }

    private static void Look(OverlayView page, string state)
    {
        bool Seen(string name) => ((UIElement)page.FindName(name)).Visibility == Visibility.Visible;
        Assert.Equal(state is "out of reach", Seen("ElevatedBar"));
        Assert.Equal(state is not "out of reach", Seen("Choices"));
        Assert.Equal(state is "exclusive", Seen("ProblemBar"));
        Assert.Equal(state is "taken", Seen("TakenLine"));
        Assert.Equal(state is not ("off" or "out of reach"), ((ToggleButton)page.FindName("OnSwitch")).IsChecked);
        Assert.Equal(3, Below(page).OfType<Image>().Count(p => p.Source is { Width: > 100 }));
    }

    private static IEnumerable<DependencyObject> Below(DependencyObject root)
    {
        for (var i = 0; i < System.Windows.Media.VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = System.Windows.Media.VisualTreeHelper.GetChild(root, i);
            yield return child;
            foreach (var below in Below(child)) yield return below;
        }
    }
}
