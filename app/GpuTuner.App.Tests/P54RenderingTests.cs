using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The CPU limits on the Limits page (rule 22) and the "Power budget" page (rule 23) in the
/// window's real frame, in every state they are judged in, light and dark, at the window's
/// smallest and usual sizes: the design's rules (<see cref="DesignRules"/>), the contrast and
/// layout checks, a bound on words, and no text of the main level that wraps at the usual size.
/// The measurement's question is laid out in its dialog's content, More details closed and open.
/// Nothing is shown; every call goes to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "p54", with "main-level.txt" listing what each state's main level says.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class P54RenderingTests
{
    /// <summary>The most words one text of the main level may have, the service's sentences included.</summary>
    internal const int MostWordsPerText = 14;

    /// <summary>The most words the budget page's main level may have in any one state, headers and figures included.</summary>
    internal const int MostWordsPerPage = 80;

    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p54") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    private static int Words(string text) => text.Split(' ', StringSplitOptions.RemoveEmptyEntries).Length;

    private sealed record Rendered(List<string> Broken, List<string> Problems, List<string> Texts, List<string> Wrapped, List<string> Cpu);

    // The Limits page.

    public static TheoryData<string> LimitsStates() =>
        ["a-two-groups", "b-moved", "c-applied", "d-held", "e-all-cores", "f-none-available"];

    private static async Task<CpuLimitsTests.Started> StartLimits(string state)
    {
        var cap = state switch
        {
            "d-held" => CpuLimitsTests.Cap(
                CpuLimitsTests.Group(1, "performance", limit: 4500, guard: 3300), CpuLimitsTests.Group(0, "efficiency", guard: 2600)),
            "e-all-cores" => CpuLimitsTests.Cap(CpuLimitsTests.Group(0, "all")),
            "f-none-available" => With(CpuLimitsTests.Cap(), c =>
            {
                c["status"] = "unavailable";
                c["reason"] = "the power plan cannot be read";
            }),
            _ => CpuLimitsTests.TwoGroups(),
        };
        var s = await CpuLimitsTests.StartAsync(cap, ui: WpfHost.Ui);
        try
        {
            await s.Session.Ui.Run(() => s.Session.Window.IsElevated = () => false);
            await s.Session.Ui.Until(
                () => s.Session.Window.PowerLimitsCard.Reading.IsCompleted && s.Session.Window.PowerLimitsCard.HasReading,
                "the power policies are read");
            if (state is "b-moved" or "c-applied") await s.Move(0, 4500);
            if (state == "c-applied") await s.Session.ApplyAsync();
            return s;
        }
        catch
        {
            await s.DisposeAsync();
            throw;
        }
    }

    private static JsonObject With(JsonObject state, Action<JsonObject> change)
    {
        change(state);
        return state;
    }

    [Theory]
    [MemberData(nameof(LimitsStates))]
    public async Task EachStateOfTheCpuRowsKeepsTheRules(string state)
    {
        await using var s = await StartLimits(state);
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"{state}, {themeName}, {size.Width:0} wide";
                var shot = await Render(s.Session.Window, MainViewModel.LimitsPageIndex, theme, size, null, $"limits-{state}-{themeName}-{Name(size)}");
                Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
                Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
                var wordy = shot.Cpu.Where(t => Words(t) > MostWordsPerText).ToList();
                Assert.True(wordy.Count == 0, $"{at}: more than {MostWordsPerText} words: {string.Join("; ", wordy)}");
                if (size == LaidOutPages.Usual)
                {
                    var wrapped = shot.Wrapped.Where(shot.Cpu.Contains).ToList();
                    Assert.True(wrapped.Count == 0, $"{at}: wraps: {string.Join("; ", wrapped)}");
                }

                ExpectLimits(state, shot.Cpu, at);
                await Note($"limits-{state}", $"{themeName}-{Name(size)}", shot.Cpu);
            }
        }

        if (state == "f-none-available")
        {
            // The one line, under Details "Limits that cannot be changed".
            foreach (var (theme, themeName) in Themes)
            {
                foreach (var size in Sizes)
                {
                    var shot = await Render(s.Session.Window, MainViewModel.LimitsPageIndex, theme, size, "ReadOnlyDetails",
                        $"limits-{state}-details-{themeName}-{Name(size)}");
                    Assert.True(shot.Broken.Count == 0, string.Join("; ", shot.Broken));
                    Assert.True(shot.Problems.Count == 0, string.Join("; ", shot.Problems));
                }
            }
        }
    }

    private static void ExpectLimits(string state, List<string> cpu, string at)
    {
        List<string> expected = state switch
        {
            "a-two-groups" => ["Processor", "Performance cores", "No limit", "Efficiency cores", "No limit"],
            "b-moved" => ["Processor", "Performance cores", "Now no limit", "4500 MHz", "Efficiency cores", "No limit"],
            "c-applied" => ["Processor", "Performance cores", "Applied", "4500 MHz", "Efficiency cores", "No limit"],
            "d-held" =>
            [
                "Processor", "Performance cores", "Held at 3300 MHz by the battery guard", "4500 MHz",
                "Efficiency cores", "Held at 2600 MHz by the battery guard", "No limit",
            ],
            "e-all-cores" => ["Processor", "All cores", "No limit"],
            _ => [],
        };
        Assert.True(expected.SequenceEqual(cpu), $"{at}: {string.Join(" | ", cpu)}");
    }

    // The budget page.

    public static TheoryData<string> BudgetStates() =>
    [
        "g-nothing-stored", "h-off-stored", "i-watching", "j-stepping-down", "k-holding", "l-rising", "m-over",
        "n-cannot-watch", "o-editing", "p-measuring", "q-no-battery", "r-older-service", "r-older-service-on",
    ];

    /// <summary>The clock a little after the examples' last drain (1762791200), or two days after the drain example's.</summary>
    private static DateTimeOffset ClockFor(string state) => state switch
    {
        "i-watching" => DateTimeOffset.FromUnixTimeSeconds(1762791900 + (2 * 86400) + 600),
        "j-stepping-down" => DateTimeOffset.FromUnixTimeSeconds(1762791230),
        "k-holding" or "m-over" or "s-details" => DateTimeOffset.FromUnixTimeSeconds(1762791320),
        "l-rising" => DateTimeOffset.FromUnixTimeSeconds(1762791380),
        _ => DateTimeOffset.FromUnixTimeSeconds(1762790620),
    };

    private static async Task<BudgetSession> StartBudget(string state)
    {
        var session = await BudgetSession.StartAsync(s =>
        {
            s.Clock = ClockFor(state);
            // The Limits page's two groups, so that the hold is said in the names it shows.
            s.Fake.Cap(CpuLimitsTests.TwoGroups());
            switch (state)
            {
                case "h-off-stored":
                case "o-editing":
                    s.Fake.State(FakeBudget.Ready());
                    break;
                case "i-watching":
                    s.Fake.State(FakeBudget.Drain());
                    break;
                case "j-stepping-down":
                    s.Fake.State(FakeBudget.SteppingDown());
                    break;
                case "k-holding":
                case "s-details":
                    s.Fake.State(FakeBudget.Holding());
                    break;
                case "l-rising":
                    s.Fake.State(FakeBudget.Rising());
                    break;
                case "m-over":
                    s.Fake.State(BudgetPageTests.Over());
                    break;
                case "n-cannot-watch":
                    s.Fake.State(FakeBudget.CannotWatch());
                    break;
                case "p-measuring":
                    s.Fake.State(BudgetPageTests.Measuring());
                    break;
                case "q-no-battery":
                    s.Fake.State(BudgetPageTests.NoBattery());
                    break;
                case "r-older-service":
                    s.Fake.Respond = request => Task.FromResult<JsonNode?>(
                        request["method"]!.GetValue<string>() == Methods.GetBudget ? FakeService.Error("unknown_method") : null);
                    break;
                case "r-older-service-on":
                    s.Fake.State(FakeBudget.Older(enabled: true));
                    break;
            }
        }, ui: WpfHost.Ui);
        try
        {
            await session.Ui.Run(() => session.Window.SelectedPage = MainViewModel.BudgetPageIndex);
            await session.Settled();
            await session.Ui.Until(() => session.Cap.HasRows, "the CPU groups are read");
            if (state == "o-editing")
            {
                await session.Ui.Run(() =>
                {
                    session.Page.Edit(BudgetRow.Limit);
                    session.Page.EditText = "280";
                });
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
    [MemberData(nameof(BudgetStates))]
    public async Task EachStateOfTheBudgetPageKeepsTheRules(string state)
    {
        await using var session = await StartBudget(state);
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"{state}, {themeName}, {size.Width:0} wide";
                var shot = await Render(session.Window, MainViewModel.BudgetPageIndex, theme, size, null, $"budget-{state}-{themeName}-{Name(size)}");
                AssertBudgetShot(shot, size, at);
                await ExpectBudget(session, state, shot.Texts, at);
                await Note($"budget-{state}", $"{themeName}-{Name(size)}", shot.Texts);
            }
        }
    }

    public static TheoryData<string> DetailsParts() => ["CountedDetails", "GuardDetails", "ReserveDetails"];

    [Theory]
    [MemberData(nameof(DetailsParts))]
    public async Task EachPartOfTheBudgetsDetailsOpensAndFits(string part)
    {
        await using var session = await StartBudget("s-details");
        foreach (var (theme, themeName) in Themes)
        {
            foreach (var size in Sizes)
            {
                var at = $"{part}, {themeName}, {size.Width:0} wide";
                var shot = await Render(session.Window, MainViewModel.BudgetPageIndex, theme, size, part, $"budget-s-details-{part}-{themeName}-{Name(size)}");
                AssertBudgetShot(shot, size, at);
            }
        }

        // Closed when the page opens; no card inside; the guard's at most five lines.
        var (headers, guard) = await session.Ui.Run(() =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Usual);
            pages.Layout();
            var expanders = new[] { "CountedDetails", "GuardDetails", "ReserveDetails" }
                .Select(n => (Expander)pages.View.BudgetViewPage.FindName(n)).ToList();
            Assert.All(expanders, e => Assert.False(e.IsExpanded));
            return (expanders.Select(e => (string)e.Header).ToList(), session.Page.GuardLines.Count);
        });
        Assert.Equal(["How the total is counted", "The guard", "The reserve's measurement"], headers);
        Assert.InRange(guard, 1, 5);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task TheMeasureQuestionFitsInBothThemes(bool open)
    {
        foreach (var (theme, themeName) in Themes)
        {
            await WpfHost.Ui.Run(() => WpfHost.UseTheme(theme));
            try
            {
                await BudgetLayoutTests.AssertTheQuestionFits(
                    BudgetViewModel.MeasureQuestion, $"budget-t-question-{(open ? "details-open" : "details-closed")}-{themeName}", open, Folder);
            }
            finally
            {
                await WpfHost.Ui.Run(() => WpfHost.UseTheme(WpfHost.Usual));
            }
        }

        // The question's main text is short: the rest is under More details.
        Assert.True(Words(BudgetViewModel.MeasureQuestion.Text) <= MostWordsPerText + 1);
    }

    private static void AssertBudgetShot(Rendered shot, Size size, string at)
    {
        Assert.True(shot.Broken.Count == 0, $"{at}: {string.Join("; ", shot.Broken)}");
        Assert.True(shot.Problems.Count == 0, $"{at}: {string.Join("; ", shot.Problems)}");
        var wordy = shot.Texts.Where(t => Words(t) > MostWordsPerText).ToList();
        Assert.True(wordy.Count == 0, $"{at}: more than {MostWordsPerText} words: {string.Join("; ", wordy)}");
        var words = shot.Texts.Sum(Words);
        Assert.True(words <= MostWordsPerPage, $"{at}: {words} words on the main level");
        if (size == LaidOutPages.Usual) Assert.True(shot.Wrapped.Count == 0, $"{at}: wraps: {string.Join("; ", shot.Wrapped)}");
    }

    private static async Task ExpectBudget(BudgetSession session, string state, List<string> texts, string at)
    {
        var (word, figure, parts, act, drain) = await session.Ui.Run(() =>
            (session.Page.PillWord, session.Page.TotalFigure + session.Page.TotalOf, session.Page.PartsLine, session.Page.ActLine, session.Page.DrainLine));
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown");
        switch (state)
        {
            case "g-nothing-stored":
                Has("Off");
                Has("No total yet.");
                // The bar says its title and the service's sentences in one text.
                Has(BudgetViewModel.MissingTitle + " No adapter rating. No system reserve.");
                break;
            case "h-off-stored":
                Has("Off");
                Assert.Equal("42 W of 330 W", figure);
                Has(figure);
                Has("CPU 11 W · GPU 0 W · rest of the machine 31 W");
                break;
            case "i-watching":
                Has("Watching");
                Has("229 W of 300 W");
                Has("Last drain: 2 days ago, at 281 W.");
                break;
            case "j-stepping-down":
                Has("Holding the CPU");
                Has("298 W of 330 W");
                Has("Performance cores held at 4100 MHz, efficiency cores at 3400 MHz.");
                Has("Last drain: just now, at 297 W.");
                break;
            case "k-holding":
                Has("Holding the CPU");
                Has("264 W of 330 W");
                Has("CPU 58 W · GPU 175 W · rest of the machine 31 W");
                Has("Performance cores held at 3300 MHz, efficiency cores at 2600 MHz.");
                Has("Last drain: 2 minutes ago, at 297 W.");
                break;
            case "l-rising":
                Has(BudgetViewModel.Rising);
                Has("Last drain: 3 minutes ago, at 297 W.");
                break;
            case "m-over":
                Has("348 W of 330 W");
                Assert.True(await session.Read(p => p.IsOver));
                break;
            case "n-cannot-watch":
                Has("Cannot watch");
                Has("The machine runs on battery.");
                Has("Needs a reading of every GPU.");
                break;
            case "o-editing":
                Assert.True(await session.Read(p => p.EditingLimit));
                HasNot("The rating");
                break;
            case "p-measuring":
                Has(BudgetViewModel.Measuring);
                break;
            case "q-no-battery":
                Has(BudgetViewModel.NoBatteryLine);
                HasNot(BudgetViewModel.GuardSentence);
                Has("42 W of 330 W");
                break;
            case "r-older-service":
            case "r-older-service-on":
                Assert.Equal([BudgetViewModel.Title, BudgetViewModel.OlderService], texts);
                break;
        }

        if (state is not ("r-older-service" or "r-older-service-on" or "g-nothing-stored" or "n-cannot-watch"))
        {
            // The figure, its parts and the lines are the page's own, as the view model has them.
            Has(figure);
            if (parts.Length > 0) Has(parts);
        }

        if (act.Length > 0) Has(act);
        if (drain.Length > 0) Has(drain);
        Has(BudgetViewModel.Title);
        if (state is not ("r-older-service" or "r-older-service-on")) Has(word);
    }

    // Laying out.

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
            var page = (DependencyObject)(window.SelectedPage == MainViewModel.BudgetPageIndex ? pages.View.BudgetViewPage : pages.View.LimitsPage);
            foreach (var expander in Logical(page).OfType<Expander>()) expander.IsExpanded = expander.Name == open;
        }

        await Idle();
        pages.Layout();
        return pages;
    }

    private static async Task<Rendered> Render(MainViewModel window, int page, ThemeChoice theme, Size size, string? open, string name) =>
        await WpfHost.Ui.RunAsync(async () =>
        {
            WpfHost.UseTheme(theme);
            try
            {
                Assert.Equal(page, window.SelectedPage);
                var pages = await LayOut(window, size, open);
                var broken = DesignRules.Broken(pages.PageRoot);
                var problems = pages.Problems();
                problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                var texts = DesignRules.Texts(pages.PageRoot);
                var wrapped = Wrapped(pages.PageRoot);
                var cpuPart = (FrameworkElement)pages.View.LimitsPage.FindName("CpuPart");
                var cpu = page == MainViewModel.LimitsPageIndex && IsShown(cpuPart, pages.PageRoot) ? DesignRules.Texts(cpuPart) : [];
                if (Folder is { } folder) pages.SavePage(folder, name, size.Width);
                return new Rendered(broken, problems, texts, wrapped, cpu);
            }
            finally
            {
                WpfHost.UseTheme(WpfHost.Usual);
            }
        });

    private static bool IsShown(DependencyObject element, DependencyObject root)
    {
        for (var at = element; at is not null && !ReferenceEquals(at, root); at = VisualTreeHelper.GetParent(at))
        {
            if (at is UIElement { Visibility: not Visibility.Visible }) return false;
        }

        return true;
    }

    /// <summary>Every text of the main level under <paramref name="root"/> that takes more than one line.</summary>
    private static List<string> Wrapped(FrameworkElement root)
    {
        var wrapped = new List<string>();
        void Walk(DependencyObject at, bool inButton)
        {
            for (var i = 0; i < VisualTreeHelper.GetChildrenCount(at); i++)
            {
                var child = VisualTreeHelper.GetChild(at, i);
                if (child is UIElement { Visibility: not Visibility.Visible }) continue;
                if (child is FrameworkElement { Name: "ExpandSite" }) continue;
                if (child is TextBox) continue;
                var button = inButton || child is ButtonBase and not CheckBox;
                if (!button && child is TextBlock { Text.Length: > 0 } text && text.TextWrapping != TextWrapping.NoWrap)
                {
                    var line = double.IsNaN(text.LineHeight) ? text.FontFamily.LineSpacing * text.FontSize : text.LineHeight;
                    var height = text.ActualHeight - text.Padding.Top - text.Padding.Bottom;
                    if (height > line * 1.5) wrapped.Add(text.Text);
                }

                Walk(child, button);
            }
        }

        Walk(root, false);
        return wrapped;
    }

    /// <summary>Writes what each state's main level says into "main-level.txt", for the report and a look by eye.</summary>
    private static async Task Note(string state, string key, List<string> texts)
    {
        if (Folder is not { } folder) return;
        Directory.CreateDirectory(folder);
        var lines = new List<string> { $"[{state} {key}] {texts.Sum(Words)} words" };
        lines.AddRange(texts.Select(t => "  " + t));
        var path = Path.Combine(folder, "main-level.txt");
        await NoteGate.WaitAsync();
        try
        {
            await File.AppendAllLinesAsync(path, lines);
        }
        finally
        {
            NoteGate.Release();
        }
    }

    private static readonly SemaphoreSlim NoteGate = new(1, 1);
}
