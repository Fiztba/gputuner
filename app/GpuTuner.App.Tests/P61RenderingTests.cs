using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.Controls;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Fans page as the window really builds it, laid out in the window's real frame, light and
/// dark, at the window's smallest and usual sizes: in each of the five modes (two fans, 30 to
/// 100 %), the curve with a point selected, a target on trial and the guard holding; and the
/// sidebar of a GPU without fans, which has no Fans entry. The design's rules
/// (<see cref="DesignRules"/>), the contrast check and the layout check. Nothing is shown; every
/// call goes to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "p61", with "main-level-STATE.txt" listing what each state's main level says.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class P61RenderingTests
{
    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p61") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    private static readonly JsonObject Curve = new()
    {
        ["mode"] = "curve",
        ["points"] = new JsonArray(
            new JsonObject { ["temp_mc"] = 40000, ["percent"] = 30 },
            new JsonObject { ["temp_mc"] = 55000, ["percent"] = 45 },
            new JsonObject { ["temp_mc"] = 70000, ["percent"] = 70 },
            new JsonObject { ["temp_mc"] = 85000, ["percent"] = 100 }),
    };

    private static readonly JsonObject Target = new() { ["mode"] = "target", ["temp_mc"] = 70000, ["floor_percent"] = 30 };

    public static TheoryData<string> States() =>
    [
        "a-automatic", "b-fixed", "c-max", "d-curve", "e-target", "f-curve-selected", "g-target-on-trial", "h-guard",
    ];

    private static void Applied(TuningSession s, JsonObject setting, long? commanded)
    {
        s.Tuning.ApplyElsewhere(new JsonObject { [FakeTuning.FansKey] = setting.DeepClone() });
        if (commanded is { } speed) s.Tuning.FansPart(f => f["commanded_percent"] = speed);
    }

    /// <summary>The speed each state's fans run at, and so the duty of the live sample.</summary>
    private static long Speed(string state) => state switch
    {
        "a-automatic" => 41,
        "b-fixed" => 60,
        "c-max" or "h-guard" => 100,
        "d-curve" or "f-curve-selected" => 52,
        _ => 48,
    };

    private static async Task<TuningSession> Start(string state)
    {
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeFans();
            switch (state)
            {
                case "b-fixed":
                    Applied(s, new JsonObject { ["mode"] = "fixed", ["percent"] = 60 }, 60);
                    break;
                case "c-max":
                    Applied(s, new JsonObject { ["mode"] = "max" }, 100);
                    break;
                case "d-curve" or "f-curve-selected":
                    Applied(s, Curve, 52);
                    break;
                case "e-target":
                    Applied(s, Target, 48);
                    break;
                case "g-target-on-trial":
                    s.Tuning.AddProfile("Quiet", new JsonObject { [FakeTuning.FansKey] = Target.DeepClone() });
                    s.Tuning.ApplyProfileElsewhere("Quiet");
                    s.Tuning.FansPart(f => f["commanded_percent"] = 48);
                    break;
                case "h-guard":
                    Applied(s, new JsonObject { ["mode"] = "fixed", ["percent"] = 60 }, 100);
                    s.Tuning.FansPart(f =>
                    {
                        f["guard_holds"] = true;
                        f["guard_times"] = 1;
                        f["guard_last_at_unix_s"] = 1762790401;
                    });
                    break;
            }
        }, ui: WpfHost.Ui, page: MainViewModel.FansPageIndex);
        try
        {
            await session.Settled();
            await session.Ui.Run(() =>
            {
                session.Window.IsElevated = () => false;
                // No asking while the pictures are made: what is shown is what was staged.
                session.Card.FansDelay = _ => Task.Delay(Timeout.Infinite);
            });
            var duty = Speed(state);
            await FansPageTests.PushSample(session, Degrees(state) * 1000, (1850 + duty * 10, duty), (1870 + duty * 10, duty));
            await session.Ui.Until(() => session.Card.Fans.HasRpm && session.Card.Fans.TempText == TempText(state), "the sample is shown");
            if (state == "f-curve-selected") await session.Ui.Run(() => session.Card.Fans.Curve.Selected = 1);
            return session;
        }
        catch
        {
            await session.DisposeAsync();
            throw;
        }
    }

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfThePageKeepsTheRules(string state)
    {
        await using var session = await Start(state);
        var noted = new List<string>();
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"{state}, {themeName}, {size.Width:0} wide";
                var shot = await Render(session.Window, theme, size, $"fans-{state}-{themeName}-{Name(size)}", Speed(state));
                Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
                Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
                Expect(state, shot.Texts, at);
                noted.Add($"[{themeName}-{Name(size)}]");
                noted.AddRange(shot.Texts.Select(t => "  " + t));
            }
        }

        await Note(state, noted);
    }

    /// <summary>The GPU's temperature in a state's picture: near the limit while the guard holds.</summary>
    private static int Degrees(string state) => state == "h-guard" ? 83 : 64;

    private static string TempText(string state) => $"{Degrees(state)} °C";

    private static void Expect(string state, List<string> texts, string at)
    {
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown");
        Has(FanText.Name);
        Has(TempText(state));
        Has(Format.Percent(Speed(state)));
        Assert.Contains(texts, t => t.EndsWith(" RPM", StringComparison.Ordinal));
        switch (state)
        {
            case "a-automatic":
                Has(TuningViewModel.NotTunedWord);
                HasNot(FanText.LowestSpeed);
                break;
            case "b-fixed":
                Has("Applied · before automatic");
                Has(TuningViewModel.AppliedWord);
                break;
            case "c-max":
                Has("Applied · before automatic");
                break;
            case "d-curve":
                Has("100 °C");
                break;
            case "e-target":
                Has("70 °C");
                Has(FanText.LowestSpeed);
                Has("30 %");
                break;
            case "f-curve-selected":
                Has("55 °C, 45 %");
                break;
            case "g-target-on-trial":
                Has(TuningViewModel.OnTrialWord);
                Has("Keep the profile Quiet? " + TuningViewModel.TrialMessage);
                break;
            case "h-guard":
                Has(FanText.GuardLine);
                break;
        }

        if (state != "h-guard") HasNot(FanText.GuardLine);
    }

    [Fact]
    public async Task AGpuWithoutFansHasNoFansEntry()
    {
        await using var without = await TuningSession.StartAsync(s => s.Tuning.ServeLimits(), ui: WpfHost.Ui);
        await using var with = await TuningSession.StartAsync(s => s.Tuning.ServeFans(), ui: WpfHost.Ui);
        await without.Settled();
        await with.Settled();
        foreach (var (theme, themeName) in Themes)
        {
            var names = await WpfHost.Ui.RunAsync(async () =>
            {
                WpfHost.UseTheme(theme);
                try
                {
                    without.Window.IsElevated = () => false;
                    with.Window.IsElevated = () => false;
                    var none = await LayOut(without.Window, LaidOutPages.Usual);
                    var some = await LayOut(with.Window, LaidOutPages.Usual);
                    if (Folder is { } folder)
                    {
                        none.SaveWindow(folder, $"nav-no-fans-{themeName}-1100");
                        some.SaveWindow(folder, $"nav-with-fans-{themeName}-1100");
                    }

                    // Ctrl+Tab's order is the sidebar's: Fans comes after Limits, and is skipped where it is not listed.
                    return (Entries(none), Entries(some));
                }
                finally
                {
                    WpfHost.UseTheme(WpfHost.Usual);
                }
            });
            // The limits of the example include the memory clock offset, which has the Clocks page (p62).
            Assert.Equal(["Overview", "History", "Limits", "Clocks", "Profiles", "Power budget"], names.Item1);
            Assert.Equal(["Overview", "History", "Limits", "Fans", "Profiles", "Power budget"], names.Item2);
        }
    }

    [Fact]
    public async Task TheSidebarAndThePagesFollowEachOther()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans(), ui: WpfHost.Ui);
        await s.Settled();
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(s.Window, LaidOutPages.Usual);
            var list = pages.View.PageEntries;
            // The sidebar's fourth entry is Fans, the fifth page.
            list.SelectedIndex = 3;
            Assert.Equal(MainViewModel.FansPageIndex, pages.Strip.SelectedIndex);
            Assert.Equal(MainViewModel.FansPageIndex, s.Window.SelectedPage);
            Assert.Same(pages.View.FansViewPage, pages.Strip.SelectedContent);
            // The window leads elsewhere: the sidebar follows.
            s.Window.SelectedPage = MainViewModel.ProfilesPageIndex;
            Assert.Equal("Profiles", AutomationName((ListBoxItem)list.SelectedItem));
            s.Window.SelectedPage = MainViewModel.FansPageIndex;
            Assert.Equal("Fans", AutomationName((ListBoxItem)list.SelectedItem));
        });

        // The fans go while their page is shown: the window shows Limits, and the entry goes.
        s.Tuning.RemoveControl(FakeTuning.FansKey);
        await s.PushTuningEventAsync();
        await s.Ui.Until(() => !s.Window.HasFansPage, "the page went");
        Assert.Equal(MainViewModel.LimitsPageIndex, await s.Ui.Run(() => s.Window.SelectedPage));
    }

    private static string AutomationName(ListBoxItem entry) => System.Windows.Automation.AutomationProperties.GetName(entry);

    private static List<string> Entries(LaidOutPages pages) =>
        pages.View.PageEntries.Items.Cast<ListBoxItem>().Select(AutomationName).ToList();

    [Fact]
    public async Task TheCurveEditorDrawsANamedPointForEachPoint()
    {
        await using var s = await Start("f-curve-selected");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(s.Window, LaidOutPages.Usual);
            var editor = (FanCurveEditor)pages.View.FansViewPage.FindName("CurveEditor");
            Assert.Equal("Curve", System.Windows.Automation.AutomationProperties.GetName(editor));
            Assert.Equal(
                ["40 °C, 30 %", "55 °C, 45 %", "70 °C, 70 %", "85 °C, 100 %"],
                editor.Points.Select(t => System.Windows.Automation.AutomationProperties.GetName(t)));
            Assert.All(editor.Points, t => Assert.True(t.Focusable && t.IsTabStop && t.IsEnabled));
            // The points lie left to right and bottom to top, inside the editor.
            var at = editor.Points.Select(t => (X: Canvas.GetLeft(t), Y: Canvas.GetTop(t))).ToList();
            Assert.Equal(at.OrderBy(p => p.X), at);
            Assert.Equal(at.OrderByDescending(p => p.Y), at);
            Assert.All(at, p => Assert.InRange(p.X, 0, editor.ActualWidth));
            Assert.All(at, p => Assert.InRange(p.Y, -8, editor.ActualHeight));
            // A point moved by the model moves on the editor and is named again.
            s.Card.Fans.Curve.Press(System.Windows.Input.Key.Up);
            Assert.Equal("55 °C, 46 %", System.Windows.Automation.AutomationProperties.GetName(editor.Points[1]));
            // The two small buttons are named by their words, and take a point away and add one.
            var remove = (Button)pages.View.FansViewPage.FindName("RemovePointButton");
            var add = (Button)pages.View.FansViewPage.FindName("AddPointButton");
            Assert.Equal((FanText.RemovePoint, FanText.AddPoint), ((string)remove.Content, (string)add.Content));
            remove.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            await Idle();
            Assert.Equal(3, editor.Points.Count);
            add.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            await Idle();
            Assert.Equal(4, editor.Points.Count);
        });
    }

    // Laying out.

    private sealed record Rendered(List<string> Broken, List<string> Problems, List<string> Texts);

    private static async Task<LaidOutPages> LayOut(MainViewModel window, Size size)
    {
        var pages = new LaidOutPages(window, size);
        pages.Layout();
        await Idle();
        pages.Layout();
        await Idle();
        pages.Layout();
        return pages;
    }

    private static async Task<Rendered> Render(MainViewModel window, ThemeChoice theme, Size size, string name, long speed) =>
        await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(theme);
            try
            {
                Assert.Equal(MainViewModel.FansPageIndex, window.SelectedPage);
                var pages = await LayOut(window, size);
                Assert.Equal(MainViewModel.FansPageIndex, pages.Strip.SelectedIndex);
                // The speed the fans run at and a fixed speed chosen at the same number are two
                // things, each said once: the speed now, and the setting under the mode.
                var broken = DesignRules.Broken(pages.PageRoot)
                    .Where(b => b != $"said twice: \"{Format.Percent(speed)}\"")
                    .ToList();
                var problems = pages.Problems();
                problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                var texts = DesignRules.Texts(pages.PageRoot);
                if (Folder is { } folder) pages.SavePage(folder, name, size.Width);
                return new Rendered(broken, problems, texts);
            }
            finally
            {
                WpfHost.UseTheme(WpfHost.Usual);
            }
        });

    /// <summary>Writes what a state's main level says, in each theme and size, into "main-level-STATE.txt" for a look by eye.</summary>
    private static async Task Note(string state, List<string> lines)
    {
        if (Folder is not { } folder) return;
        Directory.CreateDirectory(folder);
        await File.WriteAllLinesAsync(Path.Combine(folder, $"main-level-{state}.txt"), lines);
    }
}
