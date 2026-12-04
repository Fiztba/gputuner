using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Limits and Profiles pages with every kind of limit at once, as the window really builds
/// them, laid out in memory at the window's smallest and usual widths with their Details open:
/// the limits that can be changed are rows on the main level, the others are lines in Details
/// with their reasons, the coloured stretch and the factory maximum's name are shown, the
/// longest texts wrap, nothing is clipped, and no page offers a way up of its own. No window is
/// opened.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture saved there
/// for a look by eye.
/// </remarks>
public sealed class TuningLimitsLayoutTests
{
    /// <summary>The page's width in a window at its smallest size (720) and its usual one (1100).</summary>
    private static readonly double[] Widths = LaidOutPages.PageWidths;

    private const string LongReason =
        "the graphics driver reports no limit for the current of the video memory rail, so the window " +
        "has nothing it could offer for it on this GPU model and driver";

    private const string LongDetail =
        "the power limit of 145 W, above its factory maximum of 140 W, was set aside: it was found in " +
        "the tuning journal when the service started, so the run of the service that applied it did not " +
        "end with it put back: a crash, a freeze, a loss of power, or a service that died; it was put back " +
        "to 140 W; the profile `Raised with a long name that has to wrap` is suspect";

    private const string LongName = "Raised with a long name that has to wrap beside its buttons at the smallest width";

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static void Stage(TuningSession s)
    {
        s.Tuning.ServeLimits();
        // The temperature limit is confirmed, so the note that a first change is a test is the
        // limits' own, said once.
        s.Tuning.Control(c => { c["state"] = "available"; c["note"] = null; });
        s.Tuning.LimitControl("platform_envelope", c => c["reason"] = LongReason);
        s.Tuning.AddControl(new JsonObject
        {
            ["id"] = "input_current_limit", ["state"] = "read_only", ["unit"] = "milliamperes",
            ["min"] = 1000, ["max"] = 12434, ["step"] = 100, ["current"] = 12434, ["applied"] = null,
            ["reduce_only"] = false, ["ceiling"] = 13050,
            ["note"] = "this driver reports the limit but offers no way to set it from this window, " +
                       "and the service has not confirmed a write on this GPU model",
        });
        s.Tuning.AddControl(new JsonObject
        {
            ["id"] = "memory_rail_current_limit", ["state"] = "available", ["unit"] = "milliamperes",
            ["min"] = 1000, ["max"] = 30000, ["step"] = null, ["current"] = 20000, ["applied"] = 21000,
            ["reduce_only"] = false, ["note"] = null, ["ceiling"] = null,
        });
        s.Tuning.State(state => state["last_incident"] = new JsonObject
        {
            ["at_unix_s"] = 1795127413, ["kind"] = "set_aside", ["detail"] = LongDetail,
        });
        s.Now = 1795127413 + 3 * 86400;
        s.Tuning.AddProfile(
            LongName,
            new JsonObject { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 145000, ["input_current_limit_ma"] = 13000 },
            state: "suspect", canApplyAtStart: true,
            detail: "it was found applied with nobody watching it when the service started, and has to be applied and kept again by hand");
    }

    [Fact]
    public async Task EveryRowAndTheLongestTextsFitAtTheSmallestAndTheUsualWidth()
    {
        await using var session = await TuningSession.StartAsync(Stage, ui: WpfHost.Ui);
        // Above the factory maximum, not elevated: a few words beside Apply.
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));

        var board = await session.Ui.RunAsync(async () =>
        {
            var laid = new LaidOutDashboard(session.Window, Widths[0], height: 3200, pageDetails: true);
            await Idle();
            laid.Layout();
            return laid;
        });

        foreach (var width in Widths)
        {
            var (texts, problems) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    board.Save(folder, $"tuning-limits-{width:0}");
                }

                return (board.ShownTexts(), board.Problems());
            });

            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
            // The rows on the main level, in the service's order after the temperature limit,
            // then the lines in Details for the limits that cannot be changed here.
            var order = new[]
            {
                "GPU temperature limit", "Power limit", "Core rail current limit", "Details",
                "Platform power budget: not available on this GPU: " + LongReason + ".",
                "Input current limit: 12.434 A. Read-only: this driver reports the limit but offers no way to set it " +
                "from this window, and the service has not confirmed a write on this GPU model. 145 W needs about 12.9 A.",
                "Memory rail current limit: 20.0 A. " + LimitRowViewModel.NoUsableRange,
            }.Select(t => texts.IndexOf(t)).ToList();
            Assert.True(!order.Contains(-1), "Shown: " + string.Join(" | ", texts));
            Assert.Equal(order.OrderBy(i => i), order);

            Assert.Equal(1, texts.Count(t => t == TuningViewModel.FirstChangeShort));
            Assert.Contains("145 W", texts);
            Assert.Contains("Factory maximum 140 W", texts);
            Assert.Contains(TuningViewModel.AboveNeedsRights, texts);
            Assert.Contains("Last incident, 3 days ago: the safeguard set a raised limit aside.", texts);
            Assert.Contains(TuningViewModel.ApplyNote, texts);
            Assert.Contains(
                "GPU temperature limit 80 °C, power limit 145 W (above the factory maximum of 140 W), input " +
                "current limit 13.0 A (above the factory maximum of 12.434 A)",
                texts);
            Assert.Contains("Temperature 80 °C · Power 145 W · Input current 13.0 A", texts);
            Assert.Contains("Needs administrator rights", texts);
            Assert.Contains("Suspect", texts);
            Assert.Contains(TuningViewModel.RaisedAtStartNote, texts);
        }

        await session.Ui.Run(() =>
        {
            // No way up on either page: the sidebar's foot asks for administrator rights.
            Assert.Null(board.Limits.FindName("RestartForApply"));
            Assert.Null(board.Limits.FindName("RestartForIncident"));
            Assert.DoesNotContain(
                board.LimitRow("Power limit").OfType<Button>(), b => (b.Content as string) == "Restart as administrator");
            Assert.False(board.RowButton(LongName, "Apply").IsEnabled);
            Assert.False(board.Button("Apply").IsEnabled);

            // The coloured stretch on the power limit's slider, which may move.
            var power = board.LimitRow("Power limit");
            var slider = power.OfType<Slider>().Single();
            Assert.True(slider.IsEnabled);
            Assert.Equal(150000, slider.Maximum);
            Assert.Equal(145000, slider.Value);
            var band = Band(power);
            Assert.True(board.IsVisible(band));
            // The band starts where the factory maximum lies on the track. The track's ends lie
            // half the thumb's width in from the slider's: ten pixels.
            var thumb = ((System.Windows.Controls.Primitives.Track)slider.Template.FindName("PART_Track", slider)).Thumb;
            Assert.Equal(20, thumb.ActualWidth);
            var track = slider.ActualWidth - thumb.ActualWidth;
            var start = band.TransformToAncestor((Grid)band.Parent).Transform(new Point(0, 0)).X - thumb.ActualWidth / 2;
            Assert.InRange(start - track * (105000.0 / 115000.0), -1.5, 1.5);
            Assert.InRange(start + band.ActualWidth - track, -1.5, 1.5);

            // A limit that cannot be changed has no row on the main level, so no slider.
            Assert.DoesNotContain(board.LimitRow("Memory rail current limit").OfType<Slider>(), board.IsVisible);
            Assert.DoesNotContain(board.LimitRow("Input current limit").OfType<Slider>(), board.IsVisible);
            Assert.DoesNotContain(board.LimitRow("Platform power budget").OfType<Slider>(), board.IsVisible);
        });
    }

    /// <summary>The coloured stretch of a row: the one border in its slider's grid.</summary>
    private static Border Band(List<FrameworkElement> row) =>
        row.OfType<Border>().Single(b => b.Parent is Grid grid && grid.Children.OfType<Slider>().Any());
}
