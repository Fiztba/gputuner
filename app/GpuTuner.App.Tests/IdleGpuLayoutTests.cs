using System.Windows;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The selected GPU's part of the dashboard as the window really builds it, with a GPU that is
/// resting, one that Windows has switched off and one that GPUTuner keeps awake: the dashboard's
/// own XAML with real controls, bound to a view model that is connected to the fake service,
/// laid out in memory at the window's smallest and usual widths. No window is opened.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class IdleGpuLayoutTests
{
    /// <summary>The dashboard's width in a window at its smallest size (720) and its usual one (1100).</summary>
    private static readonly double[] Widths = LaidOutPages.PageWidths;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    [Theory]
    [InlineData("resting", null)]
    [InlineData("powered_down", null)]
    [InlineData("awake", "applied")]
    [InlineData("awake", "budget")]
    public async Task TheWordsStandInPlaceOfTheReadingsOrBesideThemAndNothingIsClipped(string state, string? reason)
    {
        await using var session = await TuningSession.StartAsync(
            s => IdleGpuTests.FirstSample(s, state, reason), ui: WpfHost.Ui);

        var (words, leftAlone) = state switch
        {
            "resting" => (GpuViewModel.RestingText, true),
            "powered_down" => (GpuViewModel.PoweredDownText, true),
            _ => (GpuViewModel.KeptAwakeTextOf(reason == "budget" ? KeepsAwake.Budget : KeepsAwake.Applied), false),
        };

        // The page's own words, taken at once: the fake sends no more readings, and after three
        // seconds without one the window says so instead (a full run of the suite can take that
        // long to lay the page out).
        var (word, why, power) = await session.Ui.Run(() =>
        {
            var overview = session.Window.Overview;
            return (overview.StateWord, overview.StateReason, overview.Power.Value);
        });

        var board = await session.Ui.RunAsync(async () =>
        {
            var laidOut = new LaidOutDashboard(session.Window, Widths[0], height: 5000, card: "GpuPanel");
            await Idle();
            laidOut.Layout();
            return laidOut;
        });
        foreach (var width in Widths)
        {
            var (texts, problems, tilesShown, panelShown) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    board.SaveCard(folder, $"idle-{state}{(reason is null ? string.Empty : "-" + reason)}-{width:0}", 900);                }

                var tiles = board.Find("TileList");
                var panel = board.Find("LeftAloneText");
                return (board.ShownTexts(), board.Problems(), board.IsVisible(tiles), board.IsVisible(panel));
            });

            // In "All readings" the words come once, first, in place of the readings or above them.
            Assert.True(texts.Count > 0, "nothing is shown");
            Assert.Equal(words, texts[0]);
            Assert.Single(texts, t => t == words);
            Assert.Equal(!leftAlone, tilesShown);
            Assert.Equal(leftAlone, panelShown);
            if (leftAlone)
            {
                // No reading, and so no number from before, is shown.
                Assert.DoesNotContain("Power", texts);
                Assert.DoesNotContain("Core temperature", texts);
                Assert.DoesNotContain(Format.NotAvailable, texts);
            }
            else
            {
                // The readings follow the line.
                Assert.Equal("Power", texts[1]);
                Assert.Equal("112.4 W", texts[2]);
            }

            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }

        // On the page itself: the state word and, for a GPU left alone, its reason; the tiles
        // only while it is awake, with whole watts.
        var grid = await session.Ui.Run(() => board.IsVisible(board.Find("TileGrid")));
        if (leftAlone)
        {
            Assert.Equal(state == "resting" ? OverviewViewModel.Resting : OverviewViewModel.SwitchedOff, word);
        }
        else
        {
            // Awake: what this app has applied decides (OverviewStateTests pins which).
            Assert.Contains(word, new[] { OverviewViewModel.NotTuned, OverviewViewModel.LimitsApplied });
        }

        Assert.Equal(state switch
        {
            "resting" => OverviewViewModel.RestingReason,
            "powered_down" => OverviewViewModel.SwitchedOffReason,
            _ => string.Empty,
        }, why);
        Assert.Equal(!leftAlone, grid);
        if (!leftAlone) Assert.Equal("112 W", power);
    }
}
