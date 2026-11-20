using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Tuning card with every kind of limit row at once, as the window really builds it, laid
/// out in memory at the window's smallest and usual widths: every row is there, the coloured
/// stretch and the factory maximum's name are shown, the longest texts wrap, and nothing is
/// clipped. No window is opened.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture saved there
/// for a look by eye.
/// </remarks>
public sealed class TuningLimitsLayoutTests
{
    /// <summary>The dashboard's width in a window at its smallest size (720) and its usual one (1100).</summary>
    private static readonly double[] Widths = [704, 1084];

    private const string LongReason =
        "the graphics driver reports no limit for the current of the video memory rail, so the window " +
        "has nothing it could offer for it on this GPU model and driver";

    private const string LongDetail =
        "the power limit of 145 W, above its factory maximum of 140 W, was set aside: it was found in " +
        "the tuning journal when the service started, so the run of the service that applied it did not " +
        "end with it put back: a crash, a freeze, a loss of power, or a service that died; it was put back " +
        "to 140 W; the profile `Raised with a long name that has to wrap` is suspect";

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
        s.Tuning.AddProfile(
            "Raised with a long name that has to wrap beside its buttons at the smallest width",
            new JsonObject { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 145000, ["input_current_limit_ma"] = 13000 },
            state: "suspect", canApplyAtStart: true,
            detail: "it was found applied with nobody watching it when the service started, and has to be applied and kept again by hand");
        s.RestartOutcome = ElevatedRestart.Declined;
    }

    [Fact]
    public async Task EveryRowAndTheLongestTextsFitAtTheSmallestAndTheUsualWidth()
    {
        await using var session = await TuningSession.StartAsync(Stage, ui: WpfHost.Ui);
        // Above the factory maximum, not elevated: the line and the way up; then the way up was declined.
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        await session.Ui.Run(() => session.Card.RestartAsAdministrator());

        var board = await session.Ui.RunAsync(async () =>
        {
            var laid = new LaidOutDashboard(session.Window, Widths[0]);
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
            // Every row, in the service's order, after the temperature limit.
            var order = new[]
            {
                "GPU temperature limit", "Power limit", "Core rail current limit",
                "Platform power budget: not available on this GPU: " + LongReason + ".",
                "Input current limit", "Memory rail current limit",
            }.Select(t => texts.IndexOf(t)).ToList();
            Assert.DoesNotContain(-1, order);
            Assert.Equal(order.OrderBy(i => i), order);

            Assert.Contains(TuningViewModel.FirstChangeIsATest, texts);
            Assert.Equal(1, texts.Count(t => t == TuningViewModel.FirstChangeIsATest));
            Assert.Contains("145 W", texts);
            Assert.Contains("Factory maximum 140 W", texts);
            Assert.Contains("Factory maximum 12.434 A", texts);
            Assert.Contains("13.05 A", texts);
            Assert.Contains(
                "Read-only: this driver reports the limit but offers no way to set it from this window, and the " +
                "service has not confirmed a write on this GPU model.",
                texts);
            Assert.Contains(LimitRowViewModel.NoUsableRange, texts);
            Assert.Contains("Applied by this app: 21.0 A", texts);
            Assert.Contains(TuningViewModel.ApplyNote, texts);
            Assert.Contains(
                "The power limit at 145 W, above its factory maximum of 140 W. " + Elevation.Needed, texts);
            Assert.Contains(
                "GPU temperature limit 80 °C, power limit 145 W (above the factory maximum of 140 W), input " +
                "current limit 13.0 A (above the factory maximum of 12.434 A)",
                texts);
            Assert.Contains(TuningViewModel.RaisedAtStartNote, texts);
            // The answer to the way up stands beside each of its buttons.
            Assert.Equal(3, texts.Count(t => t == Elevation.DeclinedText));
        }

        await session.Ui.Run(() =>
        {
            // The ways up: under Apply, beside the incident, and in the raised profile's row.
            Assert.True(board.IsVisible(board.Named("RestartForApply")));
            Assert.True(board.IsVisible(board.Named("RestartForIncident")));
            Assert.Equal("Restart as administrator", (string)board.Named("RestartForApply").Content);
            var rowButton = board.RowButton(
                "Raised with a long name that has to wrap beside its buttons at the smallest width",
                "Restart as administrator");
            Assert.True(board.IsVisible(rowButton));
            Assert.False(board.RowButton(
                "Raised with a long name that has to wrap beside its buttons at the smallest width", "Apply").IsEnabled);
            Assert.False(board.Button("Apply").IsEnabled);

            // The coloured stretch: on the power limit's slider, which may move, and on the
            // read-only input current's, which may not.
            var power = board.LimitRow("Power limit");
            Assert.True(power.OfType<Slider>().Single().IsEnabled);
            Assert.Equal(150000, power.OfType<Slider>().Single().Maximum);
            Assert.Equal(145000, power.OfType<Slider>().Single().Value);
            Assert.True(board.IsVisible(Band(power)));
            var input = board.LimitRow("Input current limit");
            Assert.False(input.OfType<Slider>().Single().IsEnabled);
            Assert.True(board.IsVisible(Band(input)));
            // The band starts where the factory maximum lies on the track.
            var slider = power.OfType<Slider>().Single();
            var band = Band(power);
            var track = slider.ActualWidth - 10; // the five-pixel ends the thumb needs
            var start = band.TransformToAncestor((Grid)band.Parent).Transform(new Point(0, 0)).X - 5;
            Assert.InRange(start - track * (105000.0 / 115000.0), -1.5, 1.5);
            Assert.InRange(start + band.ActualWidth - track, -1.5, 1.5);

            // A row without a usable range has no slider; an unavailable one has only its line.
            Assert.DoesNotContain(board.LimitRow("Memory rail current limit").OfType<Slider>(), board.IsVisible);
            Assert.DoesNotContain(board.LimitRow("Platform power budget").OfType<Slider>(), board.IsVisible);
        });
    }

    /// <summary>The coloured stretch of a row: the one border in its slider's grid.</summary>
    private static Border Band(List<FrameworkElement> row) =>
        row.OfType<Border>().Single(b => b.Parent is Grid grid && grid.Children.OfType<Slider>().Any());
}
