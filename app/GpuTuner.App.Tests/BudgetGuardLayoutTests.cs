using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The page's part "Drain guard" and its question as the window really builds them, laid out
/// in memory at the window's smallest and usual sizes. No window is opened, and nothing reaches
/// the real service or any hardware.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class BudgetGuardLayoutTests
{
    [Fact]
    public async Task WatchingWithNothingLearnedFitsAtTheSmallestAndTheUsualSize()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Settled()), ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "guard-watching");

        BudgetLayoutTests.AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        var texts = shots[0].Texts;
        // The part comes last, under the clamp's live part.
        var heading = texts.LastIndexOf(BudgetViewModel.GuardHeading);
        Assert.True(heading > texts.IndexOf(await session.Read(p => p.ClampStatusLine)));
        Assert.Equal(
            [BudgetViewModel.GuardHeading, BudgetViewModel.Watching, "Learned limit", BudgetViewModel.NothingLearned],
            texts.Skip(heading));
        Assert.DoesNotContain(shots[0].Buttons, b => b.Item1 == BudgetViewModel.ForgetLabel);
    }

    [Fact]
    public async Task ALearnedLimitASagAndAProofNotLearnedFromFitAtTheSmallestAndTheUsualSize()
    {
        // The budget event's wire example: off, a limit learned, a sag that ended, a proof not learned from.
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()), ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "guard-learned");

        BudgetLayoutTests.AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        var texts = shots[0].Texts;
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            var heading = texts.LastIndexOf(BudgetViewModel.GuardHeading);
            var expected = new List<string> { BudgetViewModel.GuardHeading, page.GuardStatusLine, "Learned limit" };
            expected.AddRange(page.LearnedLines);
            expected.Add("Newest sag");
            expected.AddRange(page.SagLines);
            expected.Add(page.SagNoteText);
            expected.Add("Not learned from");
            expected.AddRange(page.NotLearnedLines);
            Assert.Equal(expected, texts.Skip(heading));
            Assert.Contains(page.LimitLine, texts);
            Assert.EndsWith("; in use: 285.0 W, learned.", page.LimitLine);
            Assert.Contains(page.AllowanceLine, texts);
        });
        Assert.Equal((BudgetViewModel.ForgetLabel, true), shots[0].Buttons[^1]);
    }

    [Fact]
    public async Task SettlingAndASettingAsideForTheBatteryFitAtTheSmallestAndTheUsualSize()
    {
        var state = FakeBudget.Holding();
        var guard = state["guard"]!.AsObject();
        guard["settling_until_unix_s"] = 1762790985;
        guard["battery_aside"] = new System.Text.Json.Nodes.JsonObject
        {
            ["at_unix_s"] = 1762790900,
            ["gpus"] = new System.Text.Json.Nodes.JsonArray("pci-10de-2860-0100"),
            ["put_back"] = false,
        };
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(state), ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "guard-settling-aside");

        BudgetLayoutTests.AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        var texts = shots[0].Texts;
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.StartsWith("Settling: ", page.GuardStatusLine);
            Assert.True(page.HasBatteryAside);
            Assert.True(page.BatteryAsideIsCaution);
            var heading = texts.LastIndexOf(BudgetViewModel.GuardHeading);
            var expected = new List<string> { BudgetViewModel.GuardHeading, page.GuardStatusLine, "Learned limit" };
            expected.AddRange(page.LearnedLines);
            expected.Add("Set aside for the battery");
            expected.Add(page.BatteryAsideLine);
            Assert.Equal(expected, texts.Skip(heading));
        });
    }

    [Fact]
    public async Task TheForgetQuestionFitsAndCancelIsTheDefault()
    {
        var state = System.Text.Json.JsonSerializer.Deserialize<BudgetState>(FakeBudget.Ready().ToJsonString(), JsonOptions.Wire)!;
        await BudgetLayoutTests.AssertTheQuestionFits(BudgetViewModel.ForgetQuestion(state), "budget-dialog-forget");
    }

    [Fact]
    public async Task TheGuardOfANewerServiceShowsOnlyItsSentence()
    {
        var state = FakeBudget.Ready();
        state["guard"]!["status"] = "from_a_newer_service";
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(state), ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "guard-other");

        BudgetLayoutTests.AssertNothingClipped(shots);
        var texts = shots[0].Texts;
        Assert.Equal(
            [BudgetViewModel.GuardHeading, BudgetViewModel.GuardUnknown],
            texts.Skip(texts.LastIndexOf(BudgetViewModel.GuardHeading)));
        Assert.DoesNotContain(shots[0].Buttons, b => b.Item1 == BudgetViewModel.ForgetLabel);
    }

    [Fact]
    public async Task AnOlderServiceWithoutTheGuardShowsNoPart()
    {
        var state = FakeBudget.Ready();
        state.Remove("guard");
        state.Remove("limit_in_use_mw");
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(state), ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "guard-older");

        BudgetLayoutTests.AssertNothingClipped(shots);
        Assert.DoesNotContain(BudgetViewModel.GuardHeading, shots[0].Texts);
        Assert.DoesNotContain(shots[0].Buttons, b => b.Item1 == BudgetViewModel.ForgetLabel);
    }
}
