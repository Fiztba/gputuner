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

    private static Task<LaidOutPages> ShowAsync(OverrideSession session, int tab) =>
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
    private static async Task<List<(Size Size, List<string> Texts, List<(string, bool)> Buttons, List<string> Problems)>>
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

    private static void AssertNothingClipped(IEnumerable<(Size Size, List<string> Texts, List<(string, bool)> Buttons, List<string> Problems)> shots)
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
                "Factory values", page.ImageLine, page.FactoryHeading, .. page.FactoryRows, page.UnconfirmedNoteText,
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
        Assert.Contains(OverrideViewModel.HowToGiveImage, shots[0].Texts);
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
            Assert.Equal(["Dashboard", "Beyond factory limits"], tabs.Select(AutomationProperties.GetName));
            Assert.Equal(["_Dashboard", "_Beyond factory limits"], tabs.Select(t => (string)t.Header));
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
