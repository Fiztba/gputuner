using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The "Adapter budget" page, its two questions and the dashboard's line of it as the window
/// really builds them, bound to a view model connected to the fake service and laid out in
/// memory at the window's smallest and usual sizes. No window is opened, and nothing reaches the
/// real service or any hardware.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class BudgetLayoutTests
{
    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static string? Shots => Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? folder : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    internal static Task<LaidOutPages> ShowAsync(BudgetSession session) =>
        session.Ui.RunAsync(async () =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Usual);
            pages.Strip.SelectedIndex = MainViewModel.BudgetPageIndex;
            await Idle();
            pages.Layout();
            await Idle();
            pages.Layout();
            return pages;
        });

    /// <summary>Lays the page out at each size; returns its texts, buttons and problems at each.</summary>
    internal static async Task<List<(Size Size, List<string> Texts, List<(string, bool)> Buttons, List<string> Problems)>>
        AtEverySize(BudgetSession session, LaidOutPages pages, string state)
    {
        var shots = new List<(Size, List<string>, List<(string, bool)>, List<string>)>();
        foreach (var size in Sizes)
        {
            shots.Add(await session.Ui.RunAsync(async () =>
            {
                pages.Layout(size);
                await Idle();
                pages.Layout();
                var shot = (size, pages.ShownTexts(), pages.ShownButtons(), pages.Problems());
                if (Shots is { } folder)
                {
                    pages.SavePage(folder, $"budget-{state}-{size.Width:0}", size.Width);
                    pages.Layout(size);
                }

                return shot;
            }));
        }

        return shots;
    }

    internal static void AssertNothingClipped(IEnumerable<(Size Size, List<string> Texts, List<(string, bool)> Buttons, List<string> Problems)> shots)
    {
        foreach (var (size, _, _, problems) in shots)
        {
            Assert.True(problems.Count == 0, $"At {size.Width:0} by {size.Height:0}: {string.Join("; ", problems)}.");
        }
    }

    private static JsonObject Measuring()
    {
        var state = FakeBudget.Ready();
        state["calibration"] = new JsonObject
        {
            ["step"] = "cpu_minimum",
            ["phase"] = "loaded",
            ["started_at_unix_s"] = 1762790600,
            ["ends_at_unix_s"] = 1762790782,
            ["cap_mhz"] = 1500,
            ["last_point"] = new JsonObject { ["cap_mhz"] = 1000, ["mw"] = 24600 },
        };
        return state;
    }

    [Fact]
    public async Task OffAndReadyFitsAtTheSmallestAndTheUsualSize()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()), ui: WpfHost.Ui);
        var pages = await ShowAsync(session);

        var shots = await AtEverySize(session, pages, "off-ready");

        AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        var texts = shots[0].Texts;
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            // The CPU frequency cap's one line comes before the budget's own parts.
            Assert.Equal([page.Heading, page.PurposeText, CpuCapViewModel.NoCap, "State", page.StateText], texts.Take(5));
            Assert.Contains(page.LimitNoteText, texts);
            Assert.Contains(page.StandingLine, texts);
            foreach (var line in page.CurveWords) Assert.Contains(line, texts);
            foreach (var line in page.AdviceLines) Assert.Contains(line, texts);
            Assert.DoesNotContain(page.NeedsHeadingText, texts);
            // Off: no measuring card, since nothing runs and the outcome is the event's own.
            Assert.Contains(page.OutcomeLine, texts);
        });
        Assert.Equal(
            [
                ("Read again", true), ("Switch on...", true), ("Save", true), ("Clear", true), ("Save", true),
                ("Use the rating", false), ("Save", true), ("Measure...", true), ("Measure...", true),
                ("Forget what was learned", true),
            ],
            shots[0].Buttons);
    }

    [Fact]
    public async Task OnAndHoldingWithTheCurveFitsAtTheSmallestAndTheUsualSize()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Holding()), ui: WpfHost.Ui);
        var pages = await ShowAsync(session);

        var shots = await AtEverySize(session, pages, "on-holding");

        AssertNothingClipped(shots);
        var texts = shots[0].Texts;
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasCurve);
            Assert.True(page.HasMarginLine);
            Assert.Contains(page.ClampStatusLine, texts);
            foreach (var line in page.LiveLines) Assert.Contains(line, texts);
            // The table: a row per point, the draw read with the margin up to the last rise only.
            Assert.Contains("4500 MHz", texts);
            Assert.Contains("153.0 W", texts);
            Assert.Contains("174.8 W", texts);
            Assert.Equal(string.Empty, page.CurveRows[^1].ReadAs);
            // The figures on the axes are drawn.
            Assert.Contains("4000", texts);
            Assert.Contains("200", texts);
            Assert.Contains("share 124.0 W", texts);
            Assert.Contains("cap 3200 MHz", texts);
        });
        Assert.Contains(("Switch off", true), shots[0].Buttons);
    }

    [Fact]
    public async Task ACalibrationUnderWayFitsAtTheSmallestAndTheUsualSize()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()), ui: WpfHost.Ui);
        session.Clock = DateTimeOffset.FromUnixTimeSeconds(1762790640);
        var pages = await ShowAsync(session);

        var shots = await AtEverySize(session, pages, "measuring");

        AssertNothingClipped(shots);
        var texts = shots[0].Texts;
        Assert.Contains("Measuring the CPU's curve, with every core busy: at most 142 s left.", texts);
        Assert.Contains("Now measuring the point at 1500 MHz.", texts);
        Assert.Contains("1000 MHz: 24.6 W; the next point is at 1500 MHz.", texts);
        Assert.Contains(BudgetViewModel.LeavePluggedIn, texts);
        Assert.Contains(("Cancel the measurement", true), shots[0].Buttons);
        // The measure buttons and "Switch on" are off while one runs.
        Assert.Contains(("Measure...", false), shots[0].Buttons);
        Assert.DoesNotContain(("Measure...", true), shots[0].Buttons);
        Assert.Contains(("Switch on...", false), shots[0].Buttons);
    }

    [Fact]
    public async Task OffWithThingsMissingFits()
    {
        await using var session = await BudgetSession.StartAsync(ui: WpfHost.Ui);
        var pages = await ShowAsync(session);

        var shots = await AtEverySize(session, pages, "missing");
        AssertNothingClipped(shots);
        Assert.Contains(BudgetViewModel.NeedsHeading, shots[0].Texts);
        Assert.Contains("• " + BudgetViewModel.NeedsCurve, shots[0].Texts);
        Assert.Contains(BudgetViewModel.NoCurve, shots[0].Texts);
        Assert.Contains(("Switch on...", false), shots[0].Buttons);

    }

    [Fact]
    public async Task AnOlderServiceFits()
    {
        await using var session = await BudgetSession.StartAsync(
            s => s.Fake.Respond = request => Task.FromResult<JsonNode?>(
                request["method"]!.GetValue<string>() == Methods.GetBudget ? FakeService.Error("unknown_method") : null),
            ui: WpfHost.Ui);
        var pages = await ShowAsync(session);

        var shots = await AtEverySize(session, pages, "older-service");
        AssertNothingClipped(shots);
        Assert.Equal(
            // A service that knows the cap but not the budget: the cap's one line still shows.
            [BudgetViewModel.Title, BudgetViewModel.Purpose, BudgetViewModel.OlderService, CpuCapViewModel.NoCap],
            shots[0].Texts);
        Assert.Equal([("Read again", false)], shots[0].Buttons);
    }

    /// <summary>Lays a question out as its dialog does and checks that it fits; saves a picture of it.</summary>
    internal static async Task AssertTheQuestionFits(BudgetQuestion question, string name)
    {
        await WpfHost.Ui.RunAsync(async () =>
        {
            var view = new BudgetQuestionView { DataContext = question };
            // What the dialog's window gives its content: 640 wide less its frame.
            var root = new Border
            {
                Child = view,
                Width = 624,
                Background = (Brush)Application.Current.FindResource("WindowBrush"),
                UseLayoutRounding = true,
            };
            System.Windows.Documents.TextElement.SetFontFamily(root, new FontFamily("Segoe UI"));
            System.Windows.Documents.TextElement.SetFontSize(root, 13);
            System.Windows.Documents.TextElement.SetForeground(root, (Brush)Application.Current.FindResource("TextBrush"));
            root.Measure(new Size(624, double.PositiveInfinity));
            root.Arrange(new Rect(root.DesiredSize));
            root.UpdateLayout();
            await Idle();
            root.UpdateLayout();

            var scroller = (ScrollViewer)view.FindName("TextScroller");
            Assert.Equal(question.Text, ((TextBlock)view.FindName("QuestionText")).Text);
            Assert.True(
                scroller.ExtentHeight <= scroller.ViewportHeight + 0.5,
                $"The text needs {scroller.ExtentHeight:0} of {scroller.ViewportHeight:0}.");
            var go = (Button)view.FindName("GoButton");
            var cancel = (Button)view.FindName("CancelButton");
            Assert.Equal([question.GoLabel, "Cancel"], new[] { go, cancel }.Select(b => (string)b.Content));
            foreach (var button in new[] { go, cancel })
            {
                Assert.True(button.ActualWidth > 0 && button.ActualHeight > 0, $"{button.Content} has no size.");
                Assert.Null(System.Windows.Controls.Primitives.LayoutInformation.GetLayoutClip(button));
                var box = button.TransformToAncestor(root).TransformBounds(new Rect(button.RenderSize));
                Assert.True(box.Left >= 0 && box.Right <= root.ActualWidth + 0.5, $"{button.Content} lies outside the dialog.");
                Assert.False(string.IsNullOrEmpty(AutomationProperties.GetName(button)));
            }

            Assert.True(cancel.IsDefault);
            Assert.True(cancel.IsCancel);
            Assert.False(go.IsDefault);
            Assert.True(root.ActualHeight < 900, $"The dialog is {root.ActualHeight:0} high.");

            if (Shots is { } folder)
            {
                Directory.CreateDirectory(folder);
                var bitmap = new RenderTargetBitmap((int)root.ActualWidth, (int)Math.Ceiling(root.ActualHeight), 96, 96, PixelFormats.Pbgra32);
                bitmap.Render(root);
                var encoder = new PngBitmapEncoder();
                encoder.Frames.Add(BitmapFrame.Create(bitmap));
                using var file = File.Create(Path.Combine(folder, name + ".png"));
                encoder.Save(file);
            }
        });
    }

    [Fact]
    public async Task TheWindowGivesTheBudgetPageItsQuestion()
    {
        // Without it "Switch on...", both "Measure..." and "Forget what was learned" have nobody
        // to ask, and nothing they do is ever sent. The window is built and never shown; it
        // connects to nothing.
        var asks = await WpfHost.Ui.Run(() =>
        {
            var window = new MainWindow();
            try
            {
                return ((MainViewModel)window.DataContext).BudgetCard.Ask is not null;
            }
            finally
            {
                window.Close();
            }
        });

        Assert.True(asks);
    }

    [Fact]
    public async Task TheSwitchOnQuestionFitsAndCancelIsTheDefault()
    {
        var state = System.Text.Json.JsonSerializer.Deserialize<BudgetState>(FakeBudget.Ready().ToJsonString(), JsonOptions.Wire)!;
        await AssertTheQuestionFits(BudgetViewModel.SwitchOnQuestion(state), "budget-dialog-switch-on");
    }

    [Theory]
    [InlineData(CalibrationStep.CpuMinimum, "budget-dialog-measure-curve")]
    [InlineData(CalibrationStep.Reserve, "budget-dialog-measure-reserve")]
    public async Task TheMeasureQuestionsFitAndCancelIsTheDefault(CalibrationStep step, string name) =>
        await AssertTheQuestionFits(BudgetViewModel.MeasureQuestion(step), name);

    [Fact]
    public async Task EveryControlHasANameAndCanBeReachedWithTheKeyboard()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()), ui: WpfHost.Ui);
        var pages = await ShowAsync(session);

        await session.Ui.Run(() =>
        {
            var controls = Below(pages.PageRoot).OfType<Control>().Where(c => c is Button or TextBox).ToList();
            Assert.NotEmpty(controls);
            foreach (var control in controls)
            {
                var name = AutomationProperties.GetName(control);
                Assert.False(string.IsNullOrWhiteSpace(name), $"A {control.GetType().Name} has no name.");
                Assert.True(control.Focusable && control.IsTabStop, $"{name} cannot be reached with the keyboard.");
            }

            Assert.Contains(controls, c => AutomationProperties.GetName(c) == "Cancel the measurement under way");
            Assert.Contains(controls, c => AutomationProperties.GetName(c) == "Total draw limit in watts");
            Assert.Contains(controls, c => AutomationProperties.GetName(c) == "Forget the limit the drain guard learned");
            var tab = pages.Strip.Items.OfType<TabItem>().Last();
            Assert.Equal("Adapter budget", AutomationProperties.GetName(tab));
            Assert.Equal("_Adapter budget", tab.Header);
            Assert.True(tab.Focusable);
            Assert.Equal("Drawing of the CPU's curve", AutomationProperties.GetName((FrameworkElement)pages.View.BudgetViewPage.FindName("Drawing")));
        });
    }

    private static IEnumerable<DependencyObject> Below(DependencyObject root)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            yield return child;
            if (child is TextBox) continue;
            foreach (var below in Below(child)) yield return below;
        }
    }

    [Theory]
    [InlineData("missing")]
    [InlineData("ready")]
    [InlineData("holding")]
    public async Task ThePowerCardsLineOfTheBudgetFitsAndLeadsToThePage(string state)
    {
        await using var session = await BudgetSession.StartAsync(
            s => s.Fake.State(state switch
            {
                "ready" => FakeBudget.Ready(),
                "holding" => FakeBudget.Holding(),
                _ => FakeBudget.Example(Methods.GetBudget),
            }),
            ui: WpfHost.Ui);

        var board = await session.Ui.RunAsync(async () =>
        {
            var laidOut = new LaidOutDashboard(session.Window, LaidOutPages.Smallest.Width, card: "PowerPanel");
            await Idle();
            laidOut.Layout();
            return laidOut;
        });
        foreach (var width in new[] { LaidOutPages.Smallest.Width, LaidOutPages.Usual.Width })
        {
            var (texts, problems, line) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Shots is { } folder) board.Save(folder, $"power-budget-{state}-{width:0}");
                return (board.ShownTexts(), board.Problems(), session.Page.CardLine);
            });

            Assert.Equal("Power", texts[0]);
            Assert.Equal(line, texts[^1]);
            Assert.DoesNotContain(texts, t => t.StartsWith("Stored adapter rating", StringComparison.Ordinal));
            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }

        var expected = state switch
        {
            "ready" => "Adapter budget: off; switched on, it would hold every core to 2400 MHz; limit learned: 285.0 W.",
            "holding" => "Adapter budget: on, every core held to 3200 MHz on mains.",
            _ => "Adapter budget: off; it still needs numbers that are missing.",
        };
        Assert.Equal(expected, await session.Read(p => p.CardLine));

        // Its button shows the budget's page in the strip.
        await session.Ui.RunAsync(async () =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Smallest);
            await Idle();
            pages.Layout();
            Assert.Same(pages.View.DashboardPage, pages.Strip.SelectedContent);
            var button = board.Named("BudgetPageButton");
            Assert.Equal("Open the Adapter budget page", AutomationProperties.GetName(button));
            button.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            await Idle();
            pages.Layout();
            Assert.Equal(MainViewModel.BudgetPageIndex, pages.Strip.SelectedIndex);
            Assert.Same(pages.View.BudgetViewPage, pages.Strip.SelectedContent);
            Assert.Same(session.Page, pages.View.BudgetViewPage.DataContext);
        });
    }
}
