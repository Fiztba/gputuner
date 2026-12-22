using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Limits page with the raise folded into it, in the real frame, in every state the fold is
/// judged in, light and dark, at the window's smallest and usual sizes: the design's rules
/// (<see cref="DesignRules"/>), the contrast check and the layout check, and what each state says
/// on the main level. The question before a raise is laid out in its dialog's content, More
/// details closed and open. Nothing is shown; every call goes to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "p53", with "main-level.txt" listing, per state, what its main level says that
/// the page never above factory does not.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class RaiseRenderingTests
{
    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p53") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    private const string Refused = "the setting could not be stored for a reason of the service's own";

    /// <summary>The main level of the page never above factory, per theme and size: what the other states are compared with.</summary>
    private static readonly Dictionary<string, List<string>> Baseline = [];

    /// <summary>The laptop's clean state with the example's values of another program in the driver's settings.</summary>
    private static JsonObject Foreign()
    {
        var example = FakeOverride.Example(Methods.GetOverride);
        var state = FakeOverride.Clean(proofPassed: true);
        state["key_values"] = example["key_values"]!.DeepClone();
        state["map"]!["key_effect"] = example["map"]!["key_effect"]!.DeepClone();
        return state;
    }

    /// <summary>Starts a session in <paramref name="state"/>, the Limits page shown; returns what ends a held reload, if any.</summary>
    private static async Task<(OverrideSession Session, TaskCompletionSource? Release)> Start(string state)
    {
        TaskCompletionSource? release = null;
        var elevated = state != "k-not-elevated";
        var proofPassed = state is not ("d-running" or "e-refused");
        var allow = proofPassed;
        JsonObject? overrideState = state switch
        {
            "f-trial-possible" or "j-details" => FakeOverride.Raised("on_trial", RaiseSequenceTests.PowerEnd, RaiseSequenceTests.CoreEnd, RaiseSequenceTests.InputEnd),
            "g-kept" => FakeOverride.Raised("kept", RaiseSequenceTests.PowerEnd, RaiseSequenceTests.CoreEnd, RaiseSequenceTests.InputEnd),
            "h-dev-laptop" => FakeOverride.Raised("on_trial", 250000, null, 17000),
            "i-foreign" => Foreign(),
            _ => null,
        };
        var s = await RaiseSequenceTests.StartAsync(
            more: x =>
            {
                if (state == "f-trial-waiting") x.Fake.KeepWaitS = 120;
                if (state == "d-running")
                {
                    release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                    x.Fake.ReloadAnswerHeld = release.Task;
                }

                if (state == "e-refused")
                {
                    x.Fake.Respond = request => Task.FromResult<JsonNode?>(
                        request["method"]!.GetValue<string>() == Methods.SetAllowUnvalidatedOverrides
                            ? FakeOverride.Refusal("invalid_params", Refused)
                            : null);
                }
            },
            elevated: elevated, proofPassed: proofPassed, allow: allow, state: overrideState, ui: WpfHost.Ui);
        try
        {
            await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.LimitsPageIndex);
            if (overrideState is not null) await s.Ui.Run(() => s.Tuning.ReadAgain(FakeOverride.Gpu));
            await RaiseSequenceTests.Shown(s);
            await s.Ui.Until(() => s.Window.PowerLimitsCard.Reading.IsCompleted, "the power policies are read");
            switch (state)
            {
                case "b-power-above":
                case "i-foreign":
                case "k-not-elevated":
                    await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
                    break;
                case "d-running":
                    await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
                    s.KeepServing();
                    _ = s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
                    await s.Ui.Until(
                        () => s.Tuning.Phase == RaisePhase.Proving && s.Tuning.OutcomeText == TuningViewModel.ProvingLine(1),
                        "the proof's first reload is under way");
                    break;
                case "e-refused":
                case "f-trial-waiting":
                    await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
                    await RaiseSequenceTests.Apply(s);
                    break;
                case "f-trial-possible":
                case "g-kept":
                case "h-dev-laptop":
                case "j-details":
                    await s.Ui.Until(
                        () => state == "g-kept" ? s.Tuning.HasRaisedLine : s.Tuning.TrialTitle.StartsWith("Maximum", StringComparison.Ordinal),
                        "the raise in force shows");
                    break;
            }

            return (s, release);
        }
        catch
        {
            release?.TrySetResult();
            await s.DisposeAsync();
            throw;
        }
    }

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
            var raise = (FrameworkElement)pages.View.LimitsPage.FindName("RaiseDetailsPanel");
            foreach (var expander in Logical(raise).OfType<Expander>()) expander.IsExpanded = expander.Name == open;
        }

        await Idle();
        pages.Layout();
        return pages;
    }

    public static TheoryData<string> States() =>
    [
        "a-never-above", "b-power-above", "d-running", "e-refused", "f-trial-waiting", "f-trial-possible", "g-kept",
        "h-dev-laptop", "i-foreign", "k-not-elevated",
    ];

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateKeepsTheRulesAndGainsLittleOnTheMainLevel(string state)
    {
        var (s, release) = await Start(state);
        try
        {
            foreach (var (theme, themeName) in Themes)
            {
                foreach (var size in Sizes)
                {
                    var at = $"{state}, {themeName}, {size.Width:0} wide";
                    var (broken, problems, texts) = await Render(s, theme, size, null, $"{state}-{themeName}-{Name(size)}");
                    Assert.True(broken.Count == 0, $"{at}: {string.Join("; ", broken)}");
                    Assert.True(problems.Count == 0, $"{at}: {string.Join("; ", problems)}");
                    // At rest nothing is in the caution colour.
                    if (state == "a-never-above")
                    {
                        var amber = await WpfHost.Ui.RunAsync(async () =>
                        {
                            WpfHost.UseTheme(theme);
                            try
                            {
                                return Amber((await LayOut(s.Window, size, null)).PageRoot);
                            }
                            finally
                            {
                                WpfHost.UseTheme(WpfHost.Usual);
                            }
                        });
                        Assert.True(amber.Count == 0, $"{at}: in the caution colour: {string.Join("; ", amber)}");
                    }

                    var key = $"{themeName}-{Name(size)}";
                    if (state == "a-never-above") lock (Baseline) Baseline[key] = texts;
                    Expect(s, state, texts, at);
                    await Note(state, key, texts);
                }
            }
        }
        finally
        {
            release?.TrySetResult();
            await s.DisposeAsync();
        }
    }

    public static TheoryData<string> Parts() => ["RaiseDetails", "ImageDetails"];

    [Theory]
    [MemberData(nameof(Parts))]
    public async Task EachPartOfTheRaiseInDetailsOpensAndFits(string part)
    {
        var (s, _) = await Start("j-details");
        await using (s)
        {
            foreach (var (theme, themeName) in Themes)
            {
                foreach (var size in Sizes)
                {
                    var at = $"{part}, {themeName}, {size.Width:0} wide";
                    var (broken, problems, _) = await Render(s, theme, size, part, $"j-details-{part}-{themeName}-{Name(size)}");
                    Assert.True(broken.Count == 0, $"{at}: {string.Join("; ", broken)}");
                    Assert.True(problems.Count == 0, $"{at}: {string.Join("; ", problems)}");
                }
            }

            // The two parts are closed when the page opens; no card stands inside them.
            var headers = await s.Ui.Run(() =>
            {
                var pages = new LaidOutPages(s.Window, LaidOutPages.Usual);
                pages.Layout();
                var raise = (FrameworkElement)pages.View.LimitsPage.FindName("RaiseDetailsPanel");
                var expanders = Logical(raise).OfType<Expander>().ToList();
                Assert.All(expanders, e => Assert.False(e.IsExpanded));
                Assert.All(expanders, e => Assert.Empty(Logical(e).OfType<Expander>()));
                return expanders.Select(e => (string)e.Header).ToList();
            });
            Assert.Equal(["The raise", "Firmware image"], headers);
        }
    }

    [Fact]
    public async Task TheSidebarHasNoEntryForThePageThatIsGone()
    {
        await using var s = await RaiseSequenceTests.StartAsync(ui: WpfHost.Ui);
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.LimitsPageIndex);
        await RaiseSequenceTests.Shown(s);
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var texts = await WpfHost.Ui.RunAsync(async () =>
                {
                    WpfHost.UseTheme(theme);
                    try
                    {
                        var pages = await LayOut(s.Window, size, null);
                        // Overview, Limits, Clocks (the fake GPU has the memory clock offset), Profiles,
                        // Tests, Power budget.
                        Assert.Equal(6, pages.View.PageEntries.Items.Count);
                        if (Folder is { } folder) pages.SaveWindow(folder, $"sidebar-{themeName}-{Name(size)}");
                        return LaidOutPages.TextsUnder(pages.Frame);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                });
                Assert.DoesNotContain(texts, t => t.Contains("Beyond factory limits", StringComparison.Ordinal));
            }
        }
    }

    private static async Task<(List<string> Broken, List<string> Problems, List<string> Texts)> Render(
        OverrideSession s, ThemeChoice theme, Size size, string? open, string name) =>
        await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(theme);
            try
            {
                var pages = await LayOut(s.Window, size, open);
                var broken = DesignRules.Broken(pages.PageRoot);
                var problems = pages.Problems();
                problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                var texts = DesignRules.Texts(pages.PageRoot);
                if (Folder is { } folder) pages.SavePage(folder, name, size.Width);
                return (broken, problems, texts);
            }
            finally
            {
                WpfHost.UseTheme(WpfHost.Usual);
            }
        });

    /// <summary>Every visible text, glyph or band under <paramref name="root"/> drawn in the caution colour.</summary>
    private static List<string> Amber(FrameworkElement root)
    {
        var caution = ((SolidColorBrush)Application.Current.FindResource("CautionBrush")).Color;
        bool IsCaution(Brush? brush) => brush is SolidColorBrush solid && solid.Color == caution;
        var found = new List<string>();
        void Walk(DependencyObject at)
        {
            for (var i = 0; i < VisualTreeHelper.GetChildrenCount(at); i++)
            {
                var child = VisualTreeHelper.GetChild(at, i);
                if (child is UIElement { Visibility: not Visibility.Visible }) continue;
                if (child is FrameworkElement { Name: "ExpandSite" }) continue;
                if (child is TextBlock text && IsCaution(text.Foreground)) found.Add($"the text \"{text.Text}\"");
                if (child is Border border && IsCaution(border.Background)) found.Add("a band");
                Walk(child);
            }
        }

        Walk(root);
        return found;
    }

    /// <summary>Writes what <paramref name="state"/>'s main level says that the page never above factory does not.</summary>
    private static async Task Note(string state, string key, List<string> texts)
    {
        if (Folder is not { } folder || state == "a-never-above") return;
        List<string>? baseline;
        lock (Baseline) Baseline.TryGetValue(key, out baseline);
        if (baseline is null) return;
        var gained = texts.Where(t => !baseline.Contains(t)).ToList();
        var lost = baseline.Where(t => !texts.Contains(t)).ToList();
        Directory.CreateDirectory(folder);
        var lines = new List<string> { $"[{state} {key}]" };
        lines.AddRange(gained.Select(t => "  + " + t));
        lines.AddRange(lost.Select(t => "  - " + t));
        await File.AppendAllLinesAsync(Path.Combine(folder, "main-level.txt"), lines);
    }

    private static void Expect(OverrideSession s, string state, List<string> texts, string at)
    {
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown. Shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown.");
        void Starts(string text) => Assert.True(
            texts.Any(t => t.StartsWith(text, StringComparison.Ordinal)), $"{at}: nothing starts \"{text}\". Shown: {string.Join(" | ", texts)}");
        void NoneStarts(string text) => Assert.False(texts.Any(t => t.StartsWith(text, StringComparison.Ordinal)), $"{at}: \"{text}...\" is shown.");

        switch (state)
        {
            case "a-never-above":
                Has("Power limit");
                HasNot(TuningViewModel.RaiseReloadsNote);
                NoneStarts("Maximums raised");
                NoneStarts(TuningViewModel.ForeignTitle);
                break;
            case "b-power-above":
                Has(TuningViewModel.RaiseReloadsNote);
                NoneStarts("Maximums raised");
                break;
            case "d-running":
                Has(TuningViewModel.ProvingLine(1));
                HasNot(TuningViewModel.RaiseReloadsNote);
                break;
            case "e-refused":
                // One short sentence: the step's words, said once.
                Has("Not raised: " + Refused + ".");
                break;
            case "f-trial-waiting":
                // Said once, in the trial bar (its title and message are one text).
                Assert.Single(texts, t => t.StartsWith("Maximums raised", StringComparison.Ordinal));
                Assert.Single(texts, t => System.Text.RegularExpressions.Regex.IsMatch(
                    t, @"^Maximums raised to 262 W, 283\.0 A and 18\.7 A\. Keep is possible at \d\d:\d\d:\d\d\.$"));
                break;
            case "f-trial-possible":
                Assert.Single(texts, t => t.StartsWith("Maximums raised", StringComparison.Ordinal));
                Has("Maximums raised to 262 W, 283.0 A and 18.7 A. " + TuningViewModel.RaiseTrialMessage);
                break;
            case "g-kept":
                Assert.Single(texts, t => t.StartsWith("Maximums raised", StringComparison.Ordinal));
                Has("Maximums raised to 262 W, 283.0 A and 18.7 A.");
                break;
            case "h-dev-laptop":
                Assert.Single(texts, t => t.StartsWith("Maximums raised", StringComparison.Ordinal));
                Has("Maximums raised to 250 W and 17.0 A. " + TuningViewModel.RaiseTrialMessage);
                break;
            case "i-foreign":
                Starts(TuningViewModel.ForeignTitle);
                HasNot(TuningViewModel.RaiseReloadsNote);
                break;
            case "k-not-elevated":
                Has(TuningViewModel.AboveNeedsRights);
                NoneStarts(TuningViewModel.ForeignTitle);
                break;
        }
    }

    // The question.

    [Theory]
    [InlineData("first")]
    [InlineData("later")]
    public async Task TheQuestionFitsItsDialogWithMoreDetailsClosedAndOpen(string when)
    {
        await using var s = await RaiseSequenceTests.StartAsync(
            more: x => x.RaiseAnswer = false, proofPassed: when == "later", allow: when == "later", ui: WpfHost.Ui);
        await RaiseSequenceTests.Shown(s);
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        await RaiseSequenceTests.Apply(s);
        var question = Assert.Single(s.RaiseQuestions);
        Assert.Equal(when == "first", question.Text.Contains(TuningViewModel.FirstTimeWords, StringComparison.Ordinal));
        Assert.True(question.HasDetails);

        foreach (var (theme, themeName) in Themes)
        {
            foreach (var open in new[] { false, true })
            {
                await WpfHost.Ui.RunAsync(async () =>
                {
                    WpfHost.UseTheme(theme);
                    try
                    {
                        await AssertTheQuestionFits(question, open, $"c-question-{when}-{(open ? "details-open" : "details-closed")}-{themeName}");
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                });
            }
        }
    }

    /// <summary>The question laid out as its dialog gives it room (640 wide less the frame), More details closed or open.</summary>
    private static async Task AssertTheQuestionFits(Question question, bool open, string name)
    {
        Assert.Equal(["Raise and reload", "Cancel"], new[] { question.GoLabel!, question.CancelLabel });
        await QuestionLayout.AssertFits(question, open, Folder, name);
    }
}
