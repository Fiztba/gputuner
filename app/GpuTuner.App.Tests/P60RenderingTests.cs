using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Threading;
using GpuTuner.App.Controls;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The memory clock's row, on the Clocks page since local/briefs/p62-vf-b.md (the Limits
/// page before), as the window really builds it: set to an exact value and stepped with the keyboard, and laid
/// out in the window's real frame, light and dark, at the window's smallest and usual sizes, at 0
/// and on trial at +150 MHz on the Clocks page, and unavailable, on the Limits page, which then
/// says nothing of it anywhere: the design's
/// rules (<see cref="DesignRules"/>), the contrast check and the layout check. Nothing is shown;
/// every call goes to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "p60", with "main-level-STATE.txt" listing what each state's main level says.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class P60RenderingTests
{
    private const string RowName = "Memory clock";

    private const string UnavailableLine =
        "Memory clock: not available on this GPU: the graphics driver does not offer clock offsets.";

    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p60") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    // The keyboard.

    [Fact]
    public async Task AnExactValueIsSetWithTheKeyboard()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeLimits(), ui: WpfHost.Ui, page: MainViewModel.ClocksPageIndex);
        var (board, row) = await session.Ui.RunAsync(async () =>
        {
            var board = await LayOut(session.Window, LaidOutPages.Usual, null);
            return (board, (StepRowView)board.View.ClocksViewPage.FindName("MemoryClockRow"));
        });

        await session.Ui.Run(() =>
        {
            var box = (TextBox)row.FindName("ValueBox");
            var slider = (ZeroSlider)row.FindName("ValueSlider");
            Assert.True(slider.IsEnabled && box.IsEnabled);
            Assert.Equal((-1000000d, 2000000d, 0d, 0d), (slider.Minimum, slider.Maximum, slider.Value, slider.Zero));

            // The slider's and the box's keys: Page Up five steps of 50 MHz, the arrows one; any other key is left alone.
            for (var i = 0; i < 3; i++) Assert.True(row.Press(Key.PageUp));
            Assert.Equal("+750 MHz", box.Text);
            Assert.True(row.Press(Key.Right) && row.Press(Key.Up) && row.Press(Key.Left));
            Assert.Equal(("+800 MHz", 800000d), (box.Text, slider.Value));
            Assert.False(row.Press(Key.Home) || row.Press(Key.Tab));

            // Any whole MHz is typed.
            box.Text = "148";
            row.Commit();
            Assert.Equal(("+148 MHz", 148000d), (box.Text, slider.Value));
        });

        await session.ApplyAsync();
        Assert.Equal(
            "{\"memory_clock_offset_khz\":148000}",
            session.Tuning.Requests(Methods.Apply)[^1]["params"]!["values"]!.ToJsonString());

        await session.Ui.RunAsync(async () =>
        {
            await Idle();
            // Below zero, and beyond what the slider spans at first: it grows to the control's own ends.
            var box = (TextBox)row.FindName("ValueBox");
            var slider = (ZeroSlider)row.FindName("ValueSlider");
            box.Text = "-204 MHz";
            row.Commit();
            Assert.Equal(("-204 MHz", -204000d), (box.Text, slider.Value));
            box.Text = "2990";
            row.Commit();
            Assert.Equal((-1000000d, 3000000d, 2990000d), (slider.Minimum, slider.Maximum, slider.Value));
            Slider.MinimizeValue.Execute(null, slider);
            Assert.Equal("-1000 MHz", box.Text);
            // Back within what is commonly used, it spans that again.
            Assert.Equal((-1000000d, 2000000d), (slider.Minimum, slider.Maximum));
            box.Text = "2990";
            row.Commit();
            Slider.MaximizeValue.Execute(null, slider);
            Assert.Equal("+3000 MHz", box.Text);
            board.Layout();
            Assert.Equal(["+3000 MHz"], LaidOutPages.BoxesUnder(board.PageRoot));
            Assert.Equal(MainViewModel.ClocksPageIndex, board.Strip.SelectedIndex);
        });
    }

    // The renderings.

    public static TheoryData<string> States() => ["a-at-zero", "b-on-trial", "c-unavailable"];

    /// <summary>
    /// The page a state is drawn on: the row's own, Clocks; unavailable, there is no Clocks page
    /// (the GPU lists no V/F curve here), and the Limits page is drawn without it.
    /// </summary>
    private static int PageOf(string state) => state == "c-unavailable" ? MainViewModel.LimitsPageIndex : MainViewModel.ClocksPageIndex;

    private static string PageName(string state) => state == "c-unavailable" ? "limits" : "clocks";

    private static async Task<TuningSession> Start(string state)
    {
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            switch (state)
            {
                case "b-on-trial":
                    s.Tuning.AddProfile("Fast memory", new JsonObject { ["memory_clock_offset_khz"] = 150000 });
                    s.Tuning.ApplyProfileElsewhere("Fast memory");
                    break;
                case "c-unavailable":
                    s.Tuning.LimitControl("mem_clock_offset", c =>
                    {
                        c["state"] = "unavailable";
                        c["reason"] = "the graphics driver does not offer clock offsets";
                        c["min"] = null; c["max"] = null; c["step"] = null; c["current"] = null; c["note"] = null;
                    });
                    break;
            }
        }, ui: WpfHost.Ui, page: PageOf(state));
        try
        {
            await session.Ui.Run(() => session.Window.IsElevated = () => false);
            await session.Settled();
            // The power policies are read where they are shown: under the Limits page's Details.
            if (PageOf(state) == MainViewModel.LimitsPageIndex)
            {
                await session.Ui.Until(
                    () => session.Window.PowerLimitsCard.Reading.IsCompleted && session.Window.PowerLimitsCard.HasReading,
                    "the power policies are read");
            }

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
    public async Task EachStateOfTheRowKeepsTheRules(string state)
    {
        await using var session = await Start(state);
        var noted = new List<string>();
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"{state}, {themeName}, {size.Width:0} wide";
                var shot = await Render(session.Window, theme, size, null, $"{PageName(state)}-{state}-{themeName}-{Name(size)}", PageOf(state));
                Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
                Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
                Expect(state, shot.Texts, shot.Boxes, at);
                noted.Add($"[{themeName}-{Name(size)}]");
                noted.AddRange(shot.Texts.Select(t => "  " + t));
            }
        }

        await Note(state, noted);
        if (state != "c-unavailable") return;

        // The row is no longer the Limits page's: not even its line under Details "Limits that
        // cannot be changed". Unavailable, it has no Clocks page either.
        Assert.False(await session.Ui.Run(() => session.Window.HasClocksPage));
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"{state} details, {themeName}, {size.Width:0} wide";
                var shot = await Render(
                    session.Window, theme, size, "ReadOnlyDetails", $"limits-{state}-details-{themeName}-{Name(size)}", MainViewModel.LimitsPageIndex);
                Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
                Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
                Assert.False(shot.All.Contains(UnavailableLine), $"{at}: {string.Join(" | ", shot.All)}");
                Assert.DoesNotContain(shot.All, t => t.StartsWith(RowName, StringComparison.Ordinal));
            }
        }
    }

    private static void Expect(string state, List<string> texts, List<string> boxes, string at)
    {
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown");
        switch (state)
        {
            case "a-at-zero":
                Has(VfText.Page);
                Has(RowName);
                Assert.Equal(["+0 MHz"], boxes);
                Has(TuningViewModel.NotTunedWord);
                Has(TuningViewModel.FirstChangeShort);
                // On a page of its own: none of the Limits page's rows.
                HasNot("Power limit");
                break;
            case "b-on-trial":
                Has(RowName);
                Assert.Equal(["+150 MHz"], boxes);
                Has(TuningViewModel.OnTrialWord);
                Has("Keep the profile Fast memory? " + TuningViewModel.TrialMessage);
                break;
            case "c-unavailable":
                HasNot(RowName);
                HasNot(UnavailableLine);
                Has("Power limit");
                break;
        }

        // Nothing about what the memory clock will be, and no word of the raise on this row.
        Assert.DoesNotContain(texts, t => t.Contains("Factory maximum", StringComparison.Ordinal) && t.Contains("MHz", StringComparison.Ordinal));
    }

    // Laying out.

    private sealed record Rendered(List<string> Broken, List<string> Problems, List<string> Texts, List<string> All, List<string> Boxes);

    private static IEnumerable<DependencyObject> Logical(DependencyObject root)
    {
        foreach (var child in LogicalTreeHelper.GetChildren(root).OfType<DependencyObject>())
        {
            yield return child;
            foreach (var below in Logical(child)) yield return below;
        }
    }

    private static async Task<LaidOutPages> LayOut(MainViewModel window, Size size, string? open)
    {
        var pages = new LaidOutPages(window, size);
        pages.Layout();
        await Idle();
        pages.Layout();
        if (open is not null)
        {
            foreach (var expander in Logical(pages.View.LimitsPage).OfType<Expander>()) expander.IsExpanded = expander.Name == open;
        }

        await Idle();
        pages.Layout();
        return pages;
    }

    private static async Task<Rendered> Render(MainViewModel window, ThemeChoice theme, Size size, string? open, string name, int page) =>
        await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(theme);
            try
            {
                Assert.Equal(page, window.SelectedPage);
                var pages = await LayOut(window, size, open);
                Assert.Equal(page, pages.Strip.SelectedIndex);
                var broken = DesignRules.Broken(pages.PageRoot);
                var problems = pages.Problems();
                problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                var texts = DesignRules.Texts(pages.PageRoot);
                var all = LaidOutPages.TextsUnder(pages.PageRoot);
                if (Folder is { } folder) pages.SavePage(folder, name, size.Width);
                return new Rendered(broken, problems, texts, all, LaidOutPages.BoxesUnder(pages.PageRoot));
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
