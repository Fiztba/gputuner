using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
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
/// The Clocks page (local/briefs/p62-vf-b.md, as P63-B changed it: offsets in the GPU's steps,
/// a shape sent from the shape mode) as the window really builds it, laid out in the window's real
/// frame, light and dark, at the window's smallest and usual sizes, with the development laptop's
/// real curve, its step of 15 MHz and its range of -990 to +990 MHz, and the memory clock offset of
/// the <c>get_controls</c> example: the GPU's own curve; +90 MHz pending; +90 MHz with a voltage
/// limit of 900 mV, applied from that shape, and on trial; the points mode with a point selected;
/// the curve read-only; and the Limits page without the memory clock offset's row. The design's
/// rules (<see cref="DesignRules"/>), the contrast check and the layout check. Nothing is shown;
/// every call goes to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "p63" (P62-B's own are kept in "p62"), with "main-level-STATE.txt" listing what
/// each state's main level says.
/// Two of the design's rules are set aside here, each for one reason: a voltage in mV is what the
/// page is about (the brief asks for mV; the rule names mV as a unit people do not read), and "0
/// MHz" may stand both as the curve's offset and as the memory clock offset's, two rows' values.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed partial class P62RenderingTests
{
    private const string MemRow = "Memory clock offset";

    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p63") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    private const string ReadOnlyReason = "this graphics driver offers no way to set the V/F curve";

    public static TheoryData<string> States() =>
    [
        "a-own", "b-offset-pending", "c-limit-applied", "d-limit-on-trial", "e-points-selected", "f-read-only",
    ];

    /// <summary>+90 MHz, flat above 900 mV, as the wire has it: the shape.</summary>
    private static JsonNode Undervolt() =>
        JsonSerializer.SerializeToNode(VfSetting.OfShape(new VfShapeSetting(90000, 900000)), JsonOptions.Wire)!;

    private static async Task<TuningSession> Start(string state, int page = MainViewModel.ClocksPageIndex)
    {
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve(state == "f-read-only"
                ? c =>
                {
                    c["state"] = "read_only";
                    c["note"] = ReadOnlyReason;
                }
                : null);
            switch (state)
            {
                case "c-limit-applied":
                    s.Tuning.ApplyElsewhere(new JsonObject { [FakeTuning.VfKey] = Undervolt() });
                    break;
                case "d-limit-on-trial":
                    s.Tuning.AddProfile("Undervolt", new JsonObject { [FakeTuning.VfKey] = Undervolt() });
                    s.Tuning.ApplyProfileElsewhere("Undervolt");
                    break;
                case "e-points-selected":
                    s.Tuning.ApplyElsewhere(new JsonObject
                    {
                        [FakeTuning.VfKey] = FakeTuning.RealOffsets(0, (index, _) => index == 72 ? 15000 : 0),
                    });
                    break;
            }
        }, ui: WpfHost.Ui, page: page);
        try
        {
            await session.Settled();
            await session.Ui.Run(() => session.Window.IsElevated = () => false);
            if (state == "b-offset-pending") await session.Ui.Run(() => session.Card.Clocks.OffsetSteps = 6);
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
                var shot = await Render(session.Window, theme, size, $"clocks-{state}-{themeName}-{Name(size)}", MainViewModel.ClocksPageIndex);
                Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
                Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
                Expect(state, shot.Texts, at);
                noted.Add($"[{themeName}-{Name(size)}]");
                noted.AddRange(shot.Texts.Select(t => "  " + t));
            }
        }

        await Note(state, noted);
    }

    private static void Expect(string state, List<string> texts, string at)
    {
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown");
        Has(VfText.Page);
        Has(MemRow);
        Has("2000 MHz");
        // Nothing of the Limits page, and no words added beyond the page's labels.
        HasNot("Power limit");
        switch (state)
        {
            case "a-own":
                Has(VfText.Offset);
                Has(VfText.VoltageLimit);
                Has(VfText.NoLimit);
                Has(TuningViewModel.NotTunedWord);
                break;
            case "b-offset-pending":
                Has("+90 MHz");
                Has(VfText.NoLimit);
                Has("Now the GPU's own");
                break;
            case "c-limit-applied":
                Has("+90 MHz");
                Has("900 mV");
                Has(TuningViewModel.AppliedWord);
                Has("Applied · before the GPU's own");
                break;
            case "d-limit-on-trial":
                Has("900 mV");
                Has(TuningViewModel.OnTrialWord);
                Has("Keep the profile Undervolt? " + TuningViewModel.TrialMessage);
                break;
            case "e-points-selected":
                Has("900 mV, 2250 MHz, +15 MHz");
                HasNot(VfText.Offset);
                HasNot(VfText.VoltageLimit);
                break;
            case "f-read-only":
                Has("Read-only: " + ReadOnlyReason + ".");
                break;
        }
    }

    [Fact]
    public async Task TheLimitsPageHasNoMemoryClockOffset()
    {
        await using var session = await Start("a-own", MainViewModel.LimitsPageIndex);
        await session.Ui.Until(
            () => session.Window.PowerLimitsCard.Reading.IsCompleted && session.Window.PowerLimitsCard.HasReading,
            "the power policies are read");
        var noted = new List<string>();
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"limits, {themeName}, {size.Width:0} wide";
                var shot = await Render(session.Window, theme, size, $"limits-without-memory-clock-{themeName}-{Name(size)}", MainViewModel.LimitsPageIndex);
                Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
                Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
                Assert.Contains("Power limit", shot.Texts);
                Assert.DoesNotContain(shot.All, t => t.StartsWith(MemRow, StringComparison.Ordinal));
                Assert.DoesNotContain(shot.All, t => t.Contains("V/F", StringComparison.Ordinal));
                noted.Add($"[{themeName}-{Name(size)}]");
                noted.AddRange(shot.Texts.Select(t => "  " + t));
            }
        }

        await Note("g-limits", noted);
    }

    [Fact]
    public async Task TheCurveIsDrawnAsLinesAndTheSelectedPointOnIt()
    {
        await using var session = await Start("e-points-selected");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var editor = (VfCurveEditor)pages.View.ClocksViewPage.FindName("CurveEditor");
            // Two lines through all 127 points each: the GPU's own, and the curve as set.
            Assert.Equal((127, 127), editor.LinePoints);
            var first = editor.SelectedAt!.Value;
            Assert.InRange(first.X, 0, editor.ActualWidth);
            Assert.InRange(first.Y, 0, editor.ActualHeight);
            Assert.Equal("900 mV, 2250 MHz, +15 MHz", System.Windows.Automation.AutomationProperties.GetName(editor));
            Assert.True(editor.Focusable);

            // The keys move the dot: right along the voltage, up with the offset.
            session.Card.Clocks.Curve.Press(System.Windows.Input.Key.Right);
            var right = editor.SelectedAt!.Value;
            Assert.True(right.X > first.X, $"{right.X} after {first.X}");
            session.Card.Clocks.Curve.Press(System.Windows.Input.Key.PageUp);
            Assert.True(editor.SelectedAt!.Value.Y < right.Y);

            // In the shape mode there is no dot, and the keys are the sliders'.
            session.Card.Clocks.Options[0].IsChecked = true;
            await Idle();
            Assert.Null(editor.SelectedAt);
            Assert.False(editor.Focusable);
            Assert.Equal((127, 127), editor.LinePoints);
        });
    }

    [Theory]
    [InlineData(15000, 66d, "+90 MHz", "-990 MHz")]
    [InlineData(1000, 1000d, "+6 MHz", "-1000 MHz")]
    public async Task TheSlidersStepByTheControlsStepAndByPoints(long step, double end, string sixSteps, string bottom)
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve(stepKhz: step);
        }, ui: WpfHost.Ui, page: MainViewModel.ClocksPageIndex);
        await session.Settled();
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var offset = (Slider)pages.View.ClocksViewPage.FindName("OffsetSlider");
            var limit = (Slider)pages.View.ClocksViewPage.FindName("LimitSlider");
            // The offset's slider is in steps of the curve: its ends are the control's range in steps.
            Assert.Equal((-end, end, 0d, 1d, 5d), (offset.Minimum, offset.Maximum, offset.Value, offset.SmallChange, offset.LargeChange));
            Assert.Equal((0d, 125d, 125d, 1d), (limit.Minimum, limit.Maximum, limit.Value, limit.SmallChange));

            // The commands the keys give (P60RenderingTests.Press): the arrows one step, Page Up five.
            Slider.IncreaseLarge.Execute(null, offset);
            Slider.IncreaseSmall.Execute(null, offset);
            Assert.Equal(sixSteps, session.Card.Clocks.OffsetText);
            Slider.MinimizeValue.Execute(null, offset);
            Assert.Equal(bottom, session.Card.Clocks.OffsetText);
            Slider.DecreaseSmall.Execute(null, limit);
            Assert.Equal("1235 mV", session.Card.Clocks.LimitText);
            Slider.MaximizeValue.Execute(null, limit);
            Assert.Equal(VfText.NoLimit, session.Card.Clocks.LimitText);
        });
    }

    [Fact]
    public async Task TheClocksEntryStandsAfterLimitsAndBeforeFans()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ServeVfCurve();
            s.Tuning.ServeFans();
        }, ui: WpfHost.Ui);
        await session.Settled();
        var names = await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            if (Folder is { } folder) pages.SaveWindow(folder, "nav-clocks-dark-1100");
            var list = pages.View.PageEntries;
            list.SelectedIndex = 2;
            Assert.Equal(MainViewModel.ClocksPageIndex, pages.Strip.SelectedIndex);
            Assert.Same(pages.View.ClocksViewPage, pages.Strip.SelectedContent);
            return list.Items.Cast<ListBoxItem>().Select(e => System.Windows.Automation.AutomationProperties.GetName(e)).ToList();
        });
        Assert.Equal(["Overview", "Limits", "Clocks", "Fans", "Profiles", "Power budget"], names);

        // Both controls go while the page is shown: the window shows Limits, and the entry goes.
        session.Tuning.RemoveControl(FakeTuning.VfKey);
        session.Tuning.RemoveControl("mem_clock_offset");
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => !session.Window.HasClocksPage, "the page went");
        Assert.Equal(MainViewModel.LimitsPageIndex, await session.Ui.Run(() => session.Window.SelectedPage));
    }

    // Laying out.

    private sealed record Rendered(List<string> Broken, List<string> Problems, List<string> Texts, List<string> All);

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

    /// <summary>A voltage in mV, which the rule about internals names as a unit people do not read.</summary>
    [GeneratedRegex(@"\d\s?mV\b")]
    private static partial Regex Millivolts();

    /// <summary>
    /// A rule broken only because a voltage is in mV, which this page is about, or because "0 MHz"
    /// stands as the values of two rows, the curve's offset and the memory clock offset.
    /// </summary>
    private static bool SetAside(string broken)
    {
        if (broken == "said twice: \"0 MHz\"") return true;
        const string Internal = "an internal outside Details: \"";
        if (!broken.StartsWith(Internal, StringComparison.Ordinal)) return false;
        var text = broken[Internal.Length..^1];
        return DesignRules.Internals([Millivolts().Replace(text, "0")]).Count == 0;
    }

    private static async Task<Rendered> Render(MainViewModel window, ThemeChoice theme, Size size, string name, int page) =>
        await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(theme);
            try
            {
                Assert.Equal(page, window.SelectedPage);
                var pages = await LayOut(window, size);
                Assert.Equal(page, pages.Strip.SelectedIndex);
                var broken = DesignRules.Broken(pages.PageRoot).Where(b => !SetAside(b)).ToList();
                var problems = pages.Problems();
                problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                var texts = DesignRules.Texts(pages.PageRoot);
                var all = LaidOutPages.TextsUnder(pages.PageRoot);
                if (Folder is { } folder) pages.SavePage(folder, name, size.Width);
                return new Rendered(broken, problems, texts, all);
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
