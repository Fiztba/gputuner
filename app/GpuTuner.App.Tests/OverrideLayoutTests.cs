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

    /// <summary>The longest question with two buttons that go on the page can ask: what is left of the raise, a busy GPU.</summary>
    private static Question LongestQuestion()
    {
        var busy = new TelemetrySample(
            0, false, null, null, null, null, null, null, null, null, null, 100, 100, 100, 100, null, null, null, null, null);
        Question[] all =
        [
            OverrideViewModel.RemoveQuestion(busy),
            OverrideViewModel.RemoveQuestion(busy, new OverrideState(
                "gpu", OverrideStatus.RemovedExternally, null, null, null, null, null, null, null, null)),
        ];
        return all.MaxBy(q => q.Text.Length + q.Details.Length)!;
    }

    [Fact]
    public async Task TheDialogWithItsLongestTextFitsWithoutClippingAndCancelIsTheDefault()
    {
        var question = LongestQuestion();
        Assert.Equal(
            ["Remove and reload", "Remove at restart", "Cancel"],
            new[] { question.GoLabel!, question.OtherLabel!, question.CancelLabel });
        foreach (var open in new[] { false, true })
        {
            await WpfHost.Ui.RunAsync(() => QuestionLayout.AssertFits(question, open));
        }
    }

    [Fact]
    public async Task LimitsAndProfilesOnTheirPagesShowWhatTheDashboardsTuningCardShowed()
    {
        await using var session = await OverrideSession.StartAsync(ui: WpfHost.Ui);
        var pages = await ShowAsync(session, tab: MainViewModel.LimitsPageIndex);

        await session.Ui.RunAsync(async () =>
        {
            // The two parts laid out on their own, and on their pages in the window's frame.
            var alone = new LaidOutDashboard(session.Window, LaidOutPages.Usual.Width);
            await Idle();
            alone.Layout();
            var before = LaidOutPages.TextsUnder(alone.Limits);
            var after = LaidOutPages.TextsUnder(pages.View.LimitsPage);
            Assert.NotEmpty(before);
            Assert.Contains("GPU temperature limit", after);
            Assert.Contains("Details", after);
            Assert.Equal(before, after);

            pages.Strip.SelectedIndex = MainViewModel.ProfilesPageIndex;
            await Idle();
            pages.Layout();
            Assert.Equal(LaidOutPages.TextsUnder(alone.Profiles), LaidOutPages.TextsUnder(pages.View.ProfilesPage));
        });
    }
}
