using System.IO;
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
/// The "Power budget" page, its question and the dashboard's line of it as the window really
/// builds them, bound to a view model connected to the fake service and laid out in memory. No
/// window is opened, and nothing reaches the real service or any hardware. The page's every state
/// in both themes is in <see cref="P54RenderingTests"/>.
/// </summary>
public sealed class BudgetLayoutTests
{
    private static string? Shots => Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? folder : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    internal static Task<LaidOutPages> ShowAsync(BudgetSession session, Size? size = null) =>
        session.Ui.RunAsync(async () =>
        {
            var pages = new LaidOutPages(session.Window, size ?? LaidOutPages.Usual);
            pages.Strip.SelectedIndex = MainViewModel.BudgetPageIndex;
            await Idle();
            pages.Layout();
            await Idle();
            pages.Layout();
            return pages;
        });

    /// <summary>
    /// Lays a question out as its dialog does, More details closed or open, and checks that it
    /// fits; saves a picture of it into <paramref name="folder"/> when one is given.
    /// </summary>
    internal static Task AssertTheQuestionFits(Question question, string name, bool detailsOpen = false, string? folder = null) =>
        WpfHost.Ui.RunAsync(() => QuestionLayout.AssertFits(question, detailsOpen, folder, name));

    [Fact]
    public async Task TheWindowGivesTheBudgetPageItsQuestion()
    {
        // Without it "Measure..." has nobody to ask, and nothing it does is ever sent. The window
        // is built and never shown; it connects to nothing.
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

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task TheMeasureQuestionFitsWithItsDetailsClosedAndOpenAndCancelIsTheDefault(bool open) =>
        await AssertTheQuestionFits(BudgetViewModel.MeasureQuestion, open ? "budget-dialog-measure-details" : "budget-dialog-measure", open, Shots);

    [Fact]
    public async Task EveryControlHasANameAndCanBeReachedWithTheKeyboard()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(BudgetPageTests.Measuring()), ui: WpfHost.Ui);
        await session.Ui.Run(() => session.Page.Edit(BudgetRow.Limit));
        var pages = await ShowAsync(session);

        await session.Ui.Run(() =>
        {
            var controls = Below(pages.PageRoot).OfType<Control>()
                .Where(c => c is Button or TextBox or CheckBox).ToList();
            Assert.NotEmpty(controls);
            foreach (var control in controls)
            {
                var name = AutomationProperties.GetName(control);
                Assert.False(string.IsNullOrWhiteSpace(name), $"A {control.GetType().Name} ({(control as ContentControl)?.Content}) has no name.");
                Assert.True(control.Focusable && control.IsTabStop, $"{name} cannot be reached with the keyboard.");
            }

            var names = controls.Select(AutomationProperties.GetName).ToList();
            Assert.Contains("Battery guard", names);
            Assert.Contains("Total draw limit in watts", names);
            Assert.Contains("Save the total draw limit", names);
            Assert.Contains("Use the adapter rating as the limit", names);
            Assert.Contains("Cancel the measurement", names);
            // Power budget is the sidebar's last entry; the Clocks and Fans entries before it come and go with the GPU.
            var entry = (ListBoxItem)pages.View.PageEntries.Items[pages.View.PageEntries.Items.Count - 1];
            Assert.Equal("Power budget", AutomationProperties.GetName(entry));
            Assert.True(entry.Focusable);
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
            var laidOut = new LaidOutDashboard(session.Window, LaidOutPages.Smallest.Width, card: "PowerLines");
            await Idle();
            laidOut.Layout();
            return laidOut;
        });
        foreach (var width in new[] { LaidOutPages.Smallest.Width, LaidOutPages.Usual.Width })
        {
            var (texts, problems, line, tile) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Shots is { } folder) board.SaveCard(folder, $"power-budget-{state}-{width:0}");
                return (board.ShownTexts(), board.Problems(), session.Page.CardLine, session.Window.Overview.Budget.Value);
            });

            // The card's line of the budget is in Overview's Details, after the battery's and the CPU's lines;
            // the Power card itself says the state in a word.
            Assert.Equal("Battery", texts[0]);
            Assert.Contains(line, texts);
            Assert.True(texts.IndexOf(line) > texts.IndexOf("CPU package"));
            Assert.DoesNotContain(texts, t => t.StartsWith("Stored adapter rating", StringComparison.Ordinal));
            Assert.Equal(state == "holding" ? "Holding the CPU" : "Off", tile);
            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }

        var expected = state == "holding" ? "Power budget: holding the CPU." : "Power budget: off.";
        Assert.Equal(expected, await session.Read(p => p.CardLine));

        // The Power card's way to the page shows the budget's page.
        await session.Ui.RunAsync(async () =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Smallest);
            await Idle();
            pages.Layout();
            Assert.Same(pages.View.OverviewPage, pages.Strip.SelectedContent);
            var button = board.Named("BudgetPageButton");
            Assert.Equal("Open the Power budget page", AutomationProperties.GetName(button));
            button.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            await Idle();
            pages.Layout();
            Assert.Equal(MainViewModel.BudgetPageIndex, pages.Strip.SelectedIndex);
            Assert.Same(pages.View.BudgetViewPage, pages.Strip.SelectedContent);
            Assert.Same(session.Page, pages.View.BudgetViewPage.DataContext);
        });
    }
}
