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
/// The Clocks page (contract, "The owner on the Clocks page") as the window really builds it, laid
/// out in the window's real frame, light and dark, at the window's smallest and usual sizes, with
/// the development laptop's real curve, its step of 15 MHz and its range of -990 to +990 MHz, and
/// the memory clock of the <c>get_controls</c> example: the GPU's own curve; an undervolt set and
/// not applied; +90 MHz with a voltage limit of 900 mV, applied, and on trial; a point pulled by
/// hand; the curve read-only; and the Limits page without the memory clock's row. The design's
/// rules (<see cref="DesignRules"/>), the contrast check and the layout check; the curve taken and
/// pulled with the pointer; the rows' boxes and buttons. Nothing is shown; every call goes to the
/// fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "p69" (the page with its two modes is in "p63"), with "main-level-STATE.txt"
/// listing what each state's main level says.
/// One of the design's rules is set aside here: a voltage in mV is what the page is about (the rule
/// names mV as a unit people do not read).
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed partial class P62RenderingTests
{

    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p69") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    private const string ReadOnlyReason = "this graphics driver offers no way to set the V/F curve";

    public static TheoryData<string> States() =>
    [
        "a-own", "b-undervolt-pending", "c-limit-applied", "d-limit-on-trial", "e-pulled-by-hand", "f-read-only",
    ];

    /// <summary>A reading of the GPU at that voltage and that core clock.</summary>
    private static TelemetrySample Working(long uv, long khz) => JsonSerializer.Deserialize<TelemetrySample>(
        $"{{\"core_voltage_uv\":{uv},\"core_clock_khz\":{khz}}}", JsonOptions.Wire)!;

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
            }
        }, ui: WpfHost.Ui, page: page);
        try
        {
            await session.Settled();
            await session.Ui.Run(() => session.Window.IsElevated = () => false);
            await session.Ui.Run(() =>
            {
                var clocks = session.Card.Clocks;
                if (state == "b-undervolt-pending")
                {
                    clocks.CoreClock.Type("90");
                    clocks.VoltageLimit.Type("900");
                    clocks.MemoryClock.Type("600");
                }

                if (state == "e-pulled-by-hand")
                {
                    clocks.CoreClock.Type("45");
                    clocks.Curve.Selected = clocks.Curve.Nearest(850);
                    clocks.Curve.PullTo(2250);
                }

                // The GPU works on its curve: 840 mV at 2040 MHz.
                clocks.Observe(Working(840_000, 2_040_000));
            });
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
                Assert.Equal(BoxesOf(state), shot.Boxes);
                noted.Add($"[{themeName}-{Name(size)}]");
                noted.AddRange(shot.Texts.Select(t => "  " + t));
            }
        }

        await Note(state, noted);
    }

    /// <summary>The three rows' values in their boxes.</summary>
    private static string[] BoxesOf(string state) => state switch
    {
        "b-undervolt-pending" => ["+90 MHz", "900 mV", "+600 MHz"],
        "c-limit-applied" or "d-limit-on-trial" => ["+90 MHz", "900 mV", "+0 MHz"],
        "e-pulled-by-hand" => ["+45 MHz", VfText.NoLimit, "+0 MHz"],
        _ => ["+0 MHz", VfText.NoLimit, "+0 MHz"],
    };

    private static void Expect(string state, List<string> texts, string at)
    {
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown");
        Has(VfText.Page);
        Has(VfText.MemoryClock);
        Has("2000 MHz");
        Has(VfText.GpusOwn);
        Has(VfText.GpuNow);
        Has(VfText.CoreClock);
        Has(VfText.VoltageLimit);
        // The words the owner does not want, and the service's own, are nowhere.
        Assert.DoesNotContain(texts, t => t.Contains("offset", StringComparison.OrdinalIgnoreCase) || t is "Shape" or "Points");
        // Nothing of the Limits page, and no words added beyond the page's labels.
        HasNot("Power limit");
        switch (state)
        {
            case "a-own":
                HasNot(VfText.YourCurve);
                Has(TuningViewModel.NotTunedWord);
                break;
            case "b-undervolt-pending":
                Has("900 mV, 2340 MHz");
                Has(VfText.YourCurve);
                Has(VfText.NotAppliedYet);
                break;
            case "c-limit-applied":
                Has("900 mV, 2340 MHz");
                Has(TuningViewModel.AppliedWord);
                break;
            case "d-limit-on-trial":
                Has(TuningViewModel.OnTrialWord);
                Has("Keep the profile Undervolt? " + TuningViewModel.TrialMessage);
                break;
            case "e-pulled-by-hand":
                Has("850 mV, 2250 MHz");
                Has(VfText.Custom);
                break;
            case "f-read-only":
                Has("Read-only: " + ReadOnlyReason + ".");
                HasNot(VfText.YourCurve);
                break;
        }
    }

    [Fact]
    public async Task TheLimitsPageHasNoMemoryClock()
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
                Assert.DoesNotContain(shot.All, t => t.StartsWith(VfText.MemoryClock, StringComparison.Ordinal));
                Assert.DoesNotContain(shot.All, t => t.Contains("V/F", StringComparison.Ordinal));
                noted.Add($"[{themeName}-{Name(size)}]");
                noted.AddRange(shot.Texts.Select(t => "  " + t));
            }
        }

        await Note("g-limits", noted);
    }

    [Fact]
    public async Task TheCurveIsTakenAndPulledWhereItIsDrawn()
    {
        await using var session = await Start("a-own");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var clocks = session.Card.Clocks;
            var editor = (VfCurveEditor)pages.View.ClocksViewPage.FindName("CurveEditor");
            // One line while nothing is changed, through the points from 600 to 1100 mV; the ring where the GPU is.
            var drawn = clocks.Curve.Stock.Count(p => p.Mv is >= 600 and <= 1100);
            Assert.Equal((drawn, 0), editor.LinePoints);
            Assert.Equal(editor.At(840, 2040), editor.NowAt!.Value);
            Assert.Null(editor.SelectedAt);
            Assert.True(editor.Focusable);
            Assert.Equal(VfText.Name, System.Windows.Automation.AutomationProperties.GetName(editor));

            // The pointer over the curve, a little beside it: the nearest point is named, and nothing changes.
            editor.MoveTo(editor.At(901, 2250) + new Vector(0, 12));
            Assert.Equal("900 mV, 2250 MHz", editor.BubbleText);
            Assert.False(clocks.Moved);

            // Taken there and pulled up, it goes by as much as the pointer does, not to where the pointer is.
            var at = editor.At(900, 2250) + new Vector(0, 12);
            editor.Take(at);
            Assert.Equal(-1, clocks.Curve.Offsets.Points.ToList().FindIndex(p => p.OffsetKhz != 0));
            editor.MoveTo(at + (editor.At(900, 2340) - editor.At(900, 2250)));
            Assert.Equal(("900 mV, 2340 MHz", 90000L), (editor.BubbleText, clocks.Curve.OffsetAt(71)));
            Assert.Equal(editor.At(900, 2340), editor.SelectedAt!.Value);
            Assert.Equal((drawn, drawn), editor.LinePoints);
            Assert.True(clocks.Plan.IsCustom);
            // Back down in the same drag, and what came along went back with it.
            editor.MoveTo(at);
            Assert.False(clocks.Plan.IsCustom);
            Assert.False(clocks.Moved);

            // Far above the plot, it stops at the plane's end, and the plane grows only once it is let go.
            var axes = clocks.Curve.Axes;
            editor.MoveTo(new Point(at.X, -500));
            Assert.Equal(axes, clocks.Curve.Axes);
            Assert.InRange(clocks.Curve.MhzAt(71), axes.MaxMhz - 15, axes.MaxMhz + 15);
            editor.Release();
            Assert.True(clocks.Curve.Axes.MaxMhz > axes.MaxMhz);
            clocks.CoreClock.Reset();

            // A press beside the curve takes nothing and lets go of the point.
            editor.Take(editor.At(700, 2400));
            editor.MoveTo(editor.At(700, 2000));
            editor.Release();
            Assert.Equal((-1, false), (clocks.Curve.Selected, clocks.Moved));

            // The limit waits at the right edge; pulled in, the curve is flat from there. Its line stays with the pointer.
            editor.Take(editor.At(1100, 1500));
            editor.MoveTo(editor.At(902, 1700));
            Assert.Equal(("900 mV", "900 mV, 2250 MHz"), (clocks.VoltageLimit.ValueText, editor.BubbleText));
            editor.MoveTo(editor.At(300, 1700));
            Assert.Equal("720 mV", clocks.VoltageLimit.ValueText);
            editor.MoveTo(editor.At(1100, 1700));
            Assert.Equal((VfText.NoLimit, VfText.NoLimit), (clocks.VoltageLimit.ValueText, editor.BubbleText));
            editor.MoveTo(editor.At(900, 1700));
            editor.Release();
            Assert.Equal("900 mV", clocks.VoltageLimit.ValueText);

            // The flat part hangs on the limit's own point: pulled up anywhere on it, all of it rises.
            editor.Take(editor.At(1000, 2250));
            editor.MoveTo(editor.At(1000, 2310));
            editor.Release();
            Assert.Equal((71, 2310d), (clocks.Curve.Selected, clocks.Curve.LimitMhz));
        });
    }

    [Fact]
    public async Task ACurveThatCannotBeChangedIsDrawnAndNotTaken()
    {
        await using var session = await Start("f-read-only");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var editor = (VfCurveEditor)pages.View.ClocksViewPage.FindName("CurveEditor");
            Assert.True(editor.LinePoints.Stock > 50);
            Assert.False(editor.Focusable);
            editor.Take(editor.At(900, 2250));
            editor.MoveTo(editor.At(900, 2400));
            editor.Release();
            Assert.Equal((-1, false), (session.Card.Clocks.Curve.Selected, session.Card.Clocks.Curve.IsChanged));
        });
    }

    [Fact]
    public async Task ARowsBoxButtonsAndSliderSayTheSameValue()
    {
        await using var session = await Start("a-own");
        await WpfHost.Ui.RunAsync(async () =>
        {
            var pages = await LayOut(session.Window, LaidOutPages.Usual);
            var clocks = session.Card.Clocks;
            var row = (StepRowView)pages.View.ClocksViewPage.FindName("CoreClockRow");
            var box = (TextBox)row.FindName("ValueBox");
            var slider = (ZeroSlider)row.FindName("ValueSlider");
            var reset = (Button)row.FindName("ResetButton");
            Assert.Equal(("+0 MHz", 0d, 0d, Visibility.Collapsed), (box.Text, slider.Value, slider.Zero, reset.Visibility));

            // Typed: taken at once, so that Apply can be pressed, while the box stays as it was typed
            // until it is left or Enter is pressed.
            box.Text = "";
            box.Text = "-";
            Assert.False(clocks.Moved);
            box.Text = "100";
            Assert.Equal(("100", 7d, true), (box.Text, slider.Value, session.Card.CanApplyPending));
            // What the service sends meanwhile does not disturb it.
            clocks.CoreClock.Refresh();
            Assert.Equal("100", box.Text);
            row.Commit();
            Assert.Equal(("+105 MHz", 7d, Visibility.Visible), (box.Text, slider.Value, reset.Visibility));
            // No number: the box shows what is there again.
            box.Text = "fast";
            row.Commit();
            Assert.Equal("+105 MHz", box.Text);
            // Escape: the value from before the typing.
            box.Text = "30";
            Assert.Equal(2d, slider.Value);
            row.Cancel();
            Assert.Equal(("+105 MHz", 7d), (box.Text, slider.Value));
            // The value changed elsewhere while something was typed: that counts.
            box.Text = "30";
            clocks.CoreClock.Step(1);
            Assert.Equal(("+45 MHz", 3d), (box.Text, slider.Value));
            // Left as it is, nothing is taken for a change.
            clocks.CoreClock.Reset();
            row.Commit();
            Assert.Equal(("+0 MHz", false), (box.Text, clocks.Moved));

            // The slider lands on steps; the buttons go one each.
            slider.Value = 2.4;
            Assert.Equal(("+30 MHz", 2d), (box.Text, clocks.CoreClock.Position));
            Press((System.Windows.Controls.Primitives.RepeatButton)row.FindName("UpButton"));
            Assert.Equal(("+45 MHz", 3d), (box.Text, slider.Value));
            Press((System.Windows.Controls.Primitives.RepeatButton)row.FindName("DownButton"));
            Press(reset);
            Assert.Equal(("+0 MHz", 0d, Visibility.Collapsed), (box.Text, slider.Value, reset.Visibility));

            // The voltage limit's slider is filled from its right end, where there is none.
            var limit = (ZeroSlider)((StepRowView)pages.View.ClocksViewPage.FindName("VoltageLimitRow")).FindName("ValueSlider");
            Assert.Equal((100d, 100d, 100d), (limit.Value, limit.Zero, limit.Maximum));
            limit.Value = 71.3;
            Assert.Equal("900 mV", clocks.VoltageLimit.ValueText);
            limit.Value = limit.Maximum;
            Assert.Equal(VfText.NoLimit, clocks.VoltageLimit.ValueText);
        });
    }

    private static void Press(System.Windows.Controls.Primitives.ButtonBase button) =>
        button.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));

    [Theory]
    [InlineData(0, 10)]
    [InlineData(50, 150)]
    [InlineData(100, 290)]
    [InlineData(-20, 10)]
    public void TheFillGoesToWhereTheThumbIs(double value, double at) => Assert.Equal(at, ZeroFill.At(value, 0, 100, 300));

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
            list.SelectedIndex = 3;
            Assert.Equal(MainViewModel.ClocksPageIndex, pages.Strip.SelectedIndex);
            Assert.Same(pages.View.ClocksViewPage, pages.Strip.SelectedContent);
            return list.Items.Cast<ListBoxItem>().Select(e => System.Windows.Automation.AutomationProperties.GetName(e)).ToList();
        });
        Assert.Equal(["Overview", "History", "Limits", "Clocks", "Fans", "Profiles", "Power budget"], names);

        // Both controls go while the page is shown: the window shows Limits, and the entry goes.
        session.Tuning.RemoveControl(FakeTuning.VfKey);
        session.Tuning.RemoveControl("mem_clock_offset");
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => !session.Window.HasClocksPage, "the page went");
        Assert.Equal(MainViewModel.LimitsPageIndex, await session.Ui.Run(() => session.Window.SelectedPage));
    }

    // Laying out.

    private sealed record Rendered(List<string> Broken, List<string> Problems, List<string> Texts, List<string> All, List<string> Boxes);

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
    /// A rule broken only because a voltage is in mV, which this page is about.
    /// </summary>
    private static bool SetAside(string broken)
    {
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
