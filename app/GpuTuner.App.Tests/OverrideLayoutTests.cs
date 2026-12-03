using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The strip and the "Beyond factory limits" page as the window really builds them, bound to a
/// view model connected to the fake service and laid out in memory at the window's smallest and
/// usual sizes, with the longest texts the page can show. No window is opened, and nothing
/// reaches the real service, the registry or any hardware.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class OverrideLayoutTests
{
    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    internal static Task<LaidOutPages> ShowAsync(OverrideSession session, int tab) =>
        session.Ui.RunAsync(async () =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Usual);
            pages.Strip.SelectedIndex = tab;
            await Idle();
            pages.Layout();
            await Idle();
            pages.Layout();
            return pages;
        });

    /// <summary>Lays the page out at each size; returns its texts, buttons and problems at each.</summary>
    internal static async Task<List<(Size Size, List<string> Texts, List<(string, bool)> Buttons, List<string> Problems)>>
        AtEverySize(OverrideSession session, LaidOutPages pages, string state)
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
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    pages.SavePage(folder, $"override-{state}-{size.Width:0}", size.Width);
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

    [Fact]
    public async Task TheLongestTextsFitAtTheSmallestAndTheUsualSize()
    {
        var plans = 0;
        await using var session = await OverrideSession.StartAsync(
            s =>
            {
                s.Elevated = true;
                s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
                s.Fake.State(state =>
                {
                    state["status"] = "on_trial";
                    foreach (var foreign in FakeOverride.Example(Methods.GetOverride)["key_values"]!.AsArray())
                    {
                        state["key_values"]!.AsArray().Add(foreign!.DeepClone());
                    }
                });
            },
            ui: WpfHost.Ui);
        JsonObject Current() => (JsonObject)session.Fake.Event()["data"]!["state"]!.DeepClone();
        session.Fake.Respond = request => Task.FromResult(request["method"]!.GetValue<string>() switch
        {
            // First a plan that could be written, then the example with every blocker in it.
            Methods.PlanOverride when Interlocked.Increment(ref plans) == 1 => OnlyWarnings(),
            Methods.ApplyOverride => FakeOverride.Refusal(
                "unacknowledged_warning", "the request does not acknowledge the warning adapter_rating"),
            Methods.RemoveOverride => FakeOverride.Ok(new JsonObject
            {
                ["state"] = Current(),
                ["left"] = new JsonArray(FakeOverride.Example(Methods.GetOverride)["key_values"]![0]!.DeepClone()),
            }),
            Methods.RemoveForeignOverride => Foreign(Current()),
            Methods.SetAllowUnvalidatedOverrides => FakeOverride.Refusal(
                "not_available",
                "the service cannot store its settings now, because its data folder is not one it trusts; " +
                "see the service's log for the folder and what was wrong with it"),
            _ => null,
        });

        await session.Type(power: "230", core: "250", board: "12.5");
        await session.Press(p => p.CheckAsync());
        await session.Press(p => p.WriteAsync());
        await session.Press(p => p.RemoveAsync());
        await session.Press(p => p.RemoveForeignAsync());
        await session.Press(p => p.SetAllowAsync(true));
        session.Elevated = false;
        session.RestartOutcome = ElevatedRestart.Failed;
        await session.Ui.Run(() => session.Page.RestartAsAdministrator());

        var pages = await ShowAsync(session, tab: 1);
        var shots = await AtEverySize(session, pages, "longest");

        AssertNothingClipped(shots);
        var texts = shots[0].Texts;
        Assert.Equal(texts, shots[1].Texts);
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            string[] expected =
            [
                page.Heading, page.GpuLine, page.SelectionNoteText, page.AdminText, page.AdminMessage,
                "State", page.StateText, .. page.WrittenLines, .. page.AfterLines,
                "Factory values", page.ImageLine, page.ImageNoteText, page.FactoryHeading, .. page.FactoryRows, page.UnconfirmedNoteText,
                "In the driver's settings now", .. page.KeyLines, page.KeyEffectLine, page.ForeignNoteText,
                page.ForeignMessage,
                "Raise a ceiling", page.RaiseNoteText,
                "Power ceiling", "W", page.PowerInput.FactoryText,
                "Core rail current ceiling", "A", page.CoreInput.FactoryText,
                "Board input current ceiling", "A", page.BoardInput.FactoryText,
                page.PlanHeadingLine, .. page.PlanValueLines, .. page.PlanWarningLines, .. page.PlanBlockerLines,
                page.PlanVerdictLine, page.ProofSuggestedText, page.PlanMessage,
                "Keep or remove", page.KeepRemoveMessage,
                "Validation", page.AllowText, page.AllowLine, page.AllowMessage,
            ];
            Assert.Equal(expected, texts);
            Assert.Equal(OverrideViewModel.PlanChanged, page.PlanMessage);
            Assert.Equal(6, page.PlanBlockerLines.Count);
            Assert.Contains("Left alone", page.KeepRemoveMessage);
        });
        // Not elevated: every button that needs the override level is there and off.
        Assert.Equal(
            [
                ("Read again", true), ("Restart as administrator", true),
                ("Replace the firmware image...", false),
                ("Remove the other program's values...", false), ("Check this request", true),
                ("Write to the driver's settings...", false), ("Run the proof...", false), ("Keep", false),
                ("Remove...", false),
            ],
            shots[0].Buttons);
    }

    private static JsonNode OnlyWarnings()
    {
        var answer = FakeService.Example(Methods.PlanOverride);
        var blockers = answer["result"]!["plan"]!["blockers"]!.AsArray();
        foreach (var blocker in blockers.ToList())
        {
            if (blocker!["id"]!.GetValue<string>() != "unacknowledged_warning") blockers.Remove(blocker);
        }

        return answer;
    }

    private static JsonNode Foreign(JsonObject state)
    {
        var answer = FakeService.Example(Methods.RemoveForeignOverride);
        answer["result"]!["state"] = state;
        return answer;
    }

    [Fact]
    public async Task TheProofsStepsTheReloadButtonAndItsLinesFitAtTheSmallestAndTheUsualSize()
    {
        await using var session = await OverrideSession.StartAsync(
            s =>
            {
                s.Elevated = true;
                s.Fake.State(OverrideReloadTests.Closed("none"));
                s.Fake.RemoveLeavesPending = true;
                // The proof passes, and the second reload leaves the removal pending: the chain
                // stops at its last step with its longest line.
                s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
                s.Fake.Outcomes.Enqueue(OverrideReloadTests.Closed("removal_pending"));
            },
            ui: WpfHost.Ui);
        session.KeepServing();
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.ProofPlan());
        session.Picks.Enqueue(LoadChoice.Now);
        await session.Press(p => p.RunProofAsync());
        // Two reloads, each with its outcome: a third would find none left and stay under way.
        Assert.Equal(2, session.Fake.Count(Methods.ReloadDriver));
        // Then the lone reload, which Windows answers with "restart Windows".
        session.Fake.ReloadAnswer = "windows_restart_needed";
        await session.Press(p => p.ReloadAsync());

        var pages = await ShowAsync(session, tab: 1);
        var shots = await AtEverySize(session, pages, "reload-stopped");

        AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(4, page.StepLines.Count);
            foreach (var line in page.StepLines) Assert.Contains(line, shots[0].Texts);
            Assert.Contains(page.PlanMessage, shots[0].Texts);
            Assert.Contains(OverrideViewModel.ReloadHeading, shots[0].Texts);
            Assert.Contains(page.ReloadMessage, shots[0].Texts);
            Assert.StartsWith("Windows answered", page.ReloadMessage);
            Assert.StartsWith("Removal pending:", page.StateText);
        });
        Assert.Contains(("Reload the graphics driver now...", true), shots[0].Buttons);

        // Not elevated, the button is there and off.
        session.Elevated = false;
        await session.Press(p => p.ReadAgainAsync());
        shots = await AtEverySize(session, pages, "reload-not-elevated");
        AssertNothingClipped(shots);
        Assert.Contains(("Reload the graphics driver now...", false), shots[0].Buttons);
        Assert.Contains(("Restart as administrator", true), shots[0].Buttons);
    }

    [Fact]
    public async Task AReloadUnderWayFitsAtTheSmallestAndTheUsualSize()
    {
        await using var session = await OverrideSession.StartAsync(
            s =>
            {
                s.Elevated = true;
                s.Fake.State(OverrideReloadTests.Ceilings("written", loaded: false));
                s.Fake.DropOnReload = false;
            },
            ui: WpfHost.Ui);
        await session.UseClock();
        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(() => session.Page.HasReloadStateLine && session.Page.CarriesReload, "the reload is under way");

        var pages = await ShowAsync(session, tab: 1);
        var shots = await AtEverySize(session, pages, "reload-under-way");

        AssertNothingClipped(shots);
        Assert.Contains(await session.Read(p => p.ReloadStateLine), shots[0].Texts);
        Assert.Contains(OverrideViewModel.ReloadingLine, shots[0].Texts);
        // While it is under way nothing that changes something can be pressed.
        Assert.DoesNotContain(shots[0].Buttons, b => b.Item1 == "Reload the graphics driver now...");
        Assert.Contains(("Remove...", false), shots[0].Buttons);
        Assert.Contains(("Run the proof...", false), shots[0].Buttons);

        session.Clock += TimeSpan.FromSeconds(91);
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));
    }

    /// <summary>
    /// Inside the two minutes after a reload (brief P41-R): "Keep" is there and off, and the line
    /// that says when it becomes available shows under it, whole, at both sizes.
    /// </summary>
    [Fact]
    public async Task TheWaitForKeepAfterAReloadFitsAtTheSmallestAndTheUsualSize()
    {
        await using var session = await OverrideSession.StartAsync(
            s =>
            {
                s.Elevated = true;
                s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
                s.Fake.State(state =>
                {
                    state["status"] = "on_trial";
                    state["keep_possible_in_s"] = 115;
                });
            },
            ui: WpfHost.Ui);

        var pages = await ShowAsync(session, tab: 1);
        var shots = await AtEverySize(session, pages, "keep-wait");

        AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        var line = await session.Read(p => p.KeepWaitLine);
        Assert.StartsWith("Keep becomes available at ", line);
        Assert.Contains(line, shots[0].Texts);
        Assert.Contains(("Keep", false), shots[0].Buttons);
        Assert.Contains(("Remove...", true), shots[0].Buttons);
    }

    /// <summary>The longest question with three answers the page can ask: three raised ceilings, a busy GPU.</summary>
    private static LoadQuestion LongestQuestion()
    {
        var plan = System.Text.Json.JsonSerializer.Deserialize<PlanOverrideResult>(
            FakeService.Example(Methods.PlanOverride)["result"]!.ToJsonString(), JsonOptions.Wire)!.Plan!;
        var three = plan with
        {
            Values = [.. plan.Values!, plan.Values![1] with { Name = "romOverride02" }],
        };
        var busy = new TelemetrySample(
            0, false, null, null, null, null, null, null, null, null, null, 100, 100, 100, 100, null, null, null, null, null);
        LoadQuestion[] all =
        [
            OverrideViewModel.WriteChoice(three, busy), OverrideViewModel.ProofChoice(three, busy),
            OverrideViewModel.RemoveChoice(busy),
        ];
        return all.MaxBy(q => q.Text.Length)!;
    }

    [Fact]
    public async Task TheDialogWithItsLongestTextFitsWithoutClippingAndCancelIsTheDefault()
    {
        await WpfHost.Ui.RunAsync(async () =>
        {
            var question = LongestQuestion();
            var view = new LoadChoiceView { DataContext = question };
            // What the dialog's window gives its content: 640 wide less its frame.
            var root = new Border
            {
                Child = view,
                Width = 624,
                Background = (System.Windows.Media.Brush)Application.Current.FindResource("WindowBrush"),
                UseLayoutRounding = true,
            };
            System.Windows.Documents.TextElement.SetFontFamily(root, new System.Windows.Media.FontFamily("Segoe UI"));
            System.Windows.Documents.TextElement.SetFontSize(root, 13);
            root.Measure(new Size(624, double.PositiveInfinity));
            root.Arrange(new Rect(root.DesiredSize));
            root.UpdateLayout();
            await Idle();
            root.UpdateLayout();

            var scroller = (ScrollViewer)view.FindName("TextScroller");
            var text = (TextBlock)view.FindName("QuestionText");
            Assert.Equal(question.Text, text.Text);
            // The whole text is shown without scrolling, and nothing else is cut.
            Assert.True(
                scroller.ExtentHeight <= scroller.ViewportHeight + 0.5,
                $"The text needs {scroller.ExtentHeight:0} of {scroller.ViewportHeight:0}.");
            var buttons = new[] { "NowButton", "AtRestartButton", "CancelButton" }
                .Select(n => (Button)view.FindName(n)).ToList();
            Assert.Equal(
                [question.NowLabel, question.AtRestartLabel, "Cancel"],
                buttons.Select(b => (string)b.Content));
            foreach (var button in buttons)
            {
                Assert.True(button.ActualWidth > 0 && button.ActualHeight > 0, $"{button.Content} has no size.");
                Assert.Null(System.Windows.Controls.Primitives.LayoutInformation.GetLayoutClip(button));
                var box = button.TransformToAncestor(root).TransformBounds(new Rect(button.RenderSize));
                Assert.True(box.Left >= 0 && box.Right <= root.ActualWidth + 0.5, $"{button.Content} lies outside the dialog.");
                var label = (ContentPresenter)System.Windows.Media.VisualTreeHelper.GetChild(
                    System.Windows.Media.VisualTreeHelper.GetChild(button, 0), 0);
                Assert.True(label.ActualWidth <= button.ActualWidth, $"{button.Content} is cut.");
            }

            Assert.True(buttons[2].IsDefault);
            Assert.True(buttons[2].IsCancel);
            Assert.False(buttons[0].IsDefault || buttons[1].IsDefault);
            // A dialog that fits a laptop's screen at 150 %.
            Assert.True(root.ActualHeight < 900, $"The dialog is {root.ActualHeight:0} high.");
        });
    }

    [Fact]
    public async Task WrongInputsAreSaidBesideTheirBoxesAndFit()
    {
        await using var session = await OverrideSession.StartAsync(ui: WpfHost.Ui);
        await session.Type(power: "two hundred and thirty", core: "150.25", board: "9.8");

        var pages = await ShowAsync(session, tab: 1);
        var shots = await AtEverySize(session, pages, "wrong-inputs");

        AssertNothingClipped(shots);
        Assert.Contains("Not a number: give the power ceiling in whole watts, for example 200.", shots[0].Texts);
        Assert.Contains("Core rail current ceiling is set in tenths of an ampere.", shots[0].Texts);
        Assert.Contains("Board input current ceiling has to be above the factory maximum of 9.8 A.", shots[0].Texts);
        Assert.Contains(("Check this request", false), shots[0].Buttons);
    }

    [Fact]
    public async Task AGpuWithoutAMapAndAnOlderServiceFit()
    {
        await using var session = await OverrideSession.StartAsync(ui: WpfHost.Ui);
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        await session.Settled();
        var pages = await ShowAsync(session, tab: 1);

        var shots = await AtEverySize(session, pages, "no-map");
        AssertNothingClipped(shots);
        Assert.Contains(OverrideViewModel.NoInputs, shots[0].Texts);
        Assert.Contains(OverrideViewModel.ImageNote, shots[0].Texts);
        Assert.DoesNotContain(shots[0].Buttons, b => b.Item1 == "Check this request");

        session.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.GetOverride ? FakeService.Error("unknown_method") : null);
        await session.Press(p => p.ReadAgainAsync());
        shots = await AtEverySize(session, pages, "older-service");
        AssertNothingClipped(shots);
        Assert.Equal(["Beyond factory limits", "GPU: Intel(R) UHD Graphics", OverrideViewModel.SelectionNote, OverrideViewModel.OlderService], shots[0].Texts);
    }

    [Fact]
    public async Task TheStripSwitchesPagesAndCanBeReachedByName()
    {
        await using var session = await OverrideSession.StartAsync(ui: WpfHost.Ui);
        var pages = await ShowAsync(session, tab: 0);

        await session.Ui.RunAsync(async () =>
        {
            var strip = pages.Strip;
            var tabs = strip.Items.OfType<TabItem>().ToList();
            Assert.Equal(["Dashboard", "Beyond factory limits", "Adapter budget"], tabs.Select(AutomationProperties.GetName));
            Assert.Equal(["_Dashboard", "_Beyond factory limits", "_Adapter budget"], tabs.Select(t => (string)t.Header));
            Assert.All(tabs, t => Assert.True(t.Focusable));
            Assert.Equal("Pages", AutomationProperties.GetName(strip));

            // The dashboard is the window's DashboardView, bound to the window's view model as before.
            Assert.Same(pages.View.DashboardPage, strip.SelectedContent);
            Assert.Same(session.Window, pages.View.DashboardPage.DataContext);
            Assert.True(pages.View.DashboardPage.IsVisible || pages.View.DashboardPage.IsLoaded || pages.View.DashboardPage.ActualWidth > 0);
            Assert.Equal(0, pages.View.OverrideViewPage.ActualWidth);

            strip.SelectedIndex = 1;
            await Idle();
            pages.Layout();
            Assert.Same(pages.View.OverrideViewPage, strip.SelectedContent);
            Assert.Same(session.Page, pages.View.OverrideViewPage.DataContext);
            Assert.True(pages.View.OverrideViewPage.ActualWidth > 0);
            Assert.Contains("Beyond factory limits", pages.ShownTexts());

            strip.SelectedIndex = 0;
            await Idle();
            pages.Layout();
            Assert.Same(pages.View.DashboardPage, strip.SelectedContent);
            Assert.True(pages.View.DashboardPage.ActualWidth > 0);
        });
    }

    [Fact]
    public async Task TheDashboardOnItsPageShowsWhatItShowedBefore()
    {
        await using var session = await OverrideSession.StartAsync(ui: WpfHost.Ui);
        var pages = await ShowAsync(session, tab: 0);

        await session.Ui.RunAsync(async () =>
        {
            // The dashboard laid out on its own, as the window used to show it, and on its page.
            var alone = new LaidOutDashboard(session.Window, LaidOutPages.Usual.Width);
            await Idle();
            alone.Layout();
            var before = LaidOutPages.TextsUnder(alone.View);
            var after = LaidOutPages.TextsUnder(pages.View.DashboardPage);
            Assert.NotEmpty(before);
            Assert.Contains("Tuning", after);
            Assert.Contains("Capabilities", after);
            Assert.Equal(before, after);
        });
    }
}
