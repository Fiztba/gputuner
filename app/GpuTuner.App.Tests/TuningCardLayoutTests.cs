using System.Text.Json.Nodes;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Tuning card as the window really builds it: the dashboard's own XAML with real
/// controls, bound to a view model that is connected to the fake service, laid out in memory.
/// It checks what the view-model tests cannot: that the slider control and the card agree, that
/// each state shows exactly its texts, and that nothing is clipped at the window's smallest and
/// usual widths. No window is opened.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class TuningCardLayoutTests
{
    /// <summary>The dashboard's width in a window at its smallest size (720) and its usual one (1100).</summary>
    private static readonly double[] Widths = [704, 1084];

    private const string FirstChangeNote =
        "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
        "read back and can be put back.";

    private const string ReduceOnlyNote =
        "The limit can only be lowered from the machine's own value, never raised.";

    private const string ReadbackRefusal =
        "Not applied. The GPU temperature limit was written as 80.0 C but reads back as 87.0 C; " +
        "it was put back and nothing stays applied.";

    private static string IncidentLine =>
        $"Last incident, {Format.LocalTime(1762790000)}: the GPU temperature limit reads 87.0 C " +
        "where 80.0 C was applied: the driver was reset or another program changed it.";

    private static string AppliedLine =>
        $"Applied by this app: GPU temperature limit 80 °C, since {Format.LocalTime(1762790401)}. " +
        "Put back returns the limit to 87 °C, the value from before this app's first change.";

    /// <summary>Lets bindings and layout that the dispatcher has queued run to their end.</summary>
    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static Task<LaidOutDashboard> ShowAsync(TuningSession session, double width) =>
        session.Ui.RunAsync(async () =>
        {
            var board = new LaidOutDashboard(session.Window, width);
            await Idle();
            board.Layout();
            return board;
        });

    private static void AddIncident(FakeTuning tuning) => tuning.State(state => state["last_incident"] =
        FakeService.Example(Methods.GetTuningState)["result"]!["state"]!["last_incident"]!.DeepClone());

    [Fact]
    public async Task TheSliderControlShowsTheCardsRangeAndGivesBackOnlyWhatTheUserMoves()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        var board = await ShowAsync(session, Widths[1]);

        await session.Ui.Run(() =>
        {
            Assert.Equal(75, board.Slider.Minimum);
            Assert.Equal(87, board.Slider.Maximum);
            Assert.Equal(87, board.Slider.Value);
            Assert.Equal(1, board.Slider.TickFrequency);
            Assert.Equal(1, board.Slider.SmallChange);
            Assert.Equal(1, board.Slider.LargeChange);
            Assert.True(board.Slider.IsEnabled);
            Assert.True(board.Button("Apply").IsEnabled);
            Assert.False(board.Button("Put back").IsEnabled);
        });

        // Binding the control did not count as the user moving it: the slider still follows
        // what the service reports.
        session.Tuning.ApplyElsewhere(80000);
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => board.Slider.Value == 80, "the slider follows what was applied");
        await session.Ui.Run(() => Assert.True(board.Button("Put back").IsEnabled));

        // The user moves the slider between two degrees: the card takes the nearest whole
        // degree, shows it, and the control settles on it.
        await session.Ui.RunAsync(async () =>
        {
            board.Slider.Value = 78.4;
            await Idle();
            Assert.Equal(78, session.Card.SliderDegrees);
            Assert.Equal(78, board.Slider.Value);
            board.Layout();
            Assert.Contains("78 °C", board.ShownTexts());
        });

        // A GPU with nothing to set: the control is off and has no range to show.
        await session.Ui.RunAsync(async () =>
        {
            session.Window.SelectedGpu = session.Window.Gpus[1];
            await Idle();
            Assert.False(board.Slider.IsEnabled);
            Assert.Equal(0, board.Slider.Minimum);
            Assert.Equal(1, board.Slider.Maximum);
            Assert.False(board.Button("Apply").IsEnabled);
            Assert.False(board.Button("Put back").IsEnabled);

            // Back on the first GPU the range returns, and the slider rests on what is applied:
            // the range coming and going did not move it, and the unapplied choice went with
            // the selection.
            session.Window.SelectedGpu = session.Window.Gpus[0];
            await Idle();
            Assert.True(board.Slider.IsEnabled);
            Assert.Equal(75, board.Slider.Minimum);
            Assert.Equal(87, board.Slider.Maximum);
            Assert.Equal(80, board.Slider.Value);
            Assert.Equal(80, session.Card.SliderDegrees);
            Assert.True(board.Button("Apply").IsEnabled);
            Assert.True(board.Button("Put back").IsEnabled);
        });
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(0, session.Tuning.Count(Methods.Revert));
    }

    [Theory]
    [InlineData("first-change")]
    [InlineData("applied-then-refused")]
    [InlineData("changed-behind-the-app")]
    [InlineData("read-only")]
    [InlineData("older-service")]
    public async Task EachStateShowsItsTextsAndNothingIsClipped(string state)
    {
        await using var session = await TuningSession.StartAsync(
            s =>
            {
                switch (state)
                {
                    case "applied-then-refused":
                        s.Tuning.ApplyElsewhere(80000);
                        AddIncident(s.Tuning);
                        break;
                    case "changed-behind-the-app":
                        // Applied, then something else raised the value again and the service
                        // has not yet made its next check.
                        s.Tuning.ApplyElsewhere(80000);
                        s.Tuning.Control(control => control["current"] = 87000);
                        break;
                    case "read-only":
                        s.Tuning.Control(control =>
                        {
                            control["state"] = "read_only";
                            control["note"] = "this driver offers no way to set it";
                        });
                        break;
                    case "older-service":
                        s.Tuning.Respond = request => Task.FromResult<JsonNode?>(
                            request["method"]!.GetValue<string>() == Methods.GetControls
                                ? FakeService.Error("unknown_method")
                                : null);
                        break;
                }
            },
            ui: WpfHost.Ui);

        if (state == "applied-then-refused")
        {
            session.Tuning.Respond = request => Task.FromResult<JsonNode?>(
                request["method"]!.GetValue<string>() == Methods.Apply
                    ? FakeService.Error("readback_mismatch")
                    : null);
            await session.MoveSlider(77);
            await session.ApplyAsync();
        }

        // Under the temperature limit, the profile section of a service that has none stored
        // yet (ProfileLayoutTests has the section with profiles in it).
        string[] noProfiles =
        [
            "Profiles", "No profile is stored for this GPU model yet.",
            "Save the slider's value as a profile named",
        ];
        List<string> expected = state switch
        {
            "first-change" =>
            [
                "Tuning", FirstChangeNote, "GPU temperature limit", "75 °C", "87 °C", "87 °C", "Now: 87 °C",
                ReduceOnlyNote, "Nothing is applied by this app.", .. noProfiles,
            ],
            "applied-then-refused" =>
            [
                "Tuning", "GPU temperature limit", "75 °C", "87 °C", "77 °C", "Now: 80 °C",
                ReduceOnlyNote, ReadbackRefusal, AppliedLine, IncidentLine, .. noProfiles,
            ],
            "changed-behind-the-app" =>
            [
                "Tuning", "GPU temperature limit", "75 °C", "87 °C", "80 °C", "Now: 87 °C",
                "Applied by this app: 80 °C", ReduceOnlyNote, AppliedLine, .. noProfiles,
            ],
            "read-only" =>
            [
                "Tuning", "Read-only: this driver offers no way to set it.",
                "GPU temperature limit", "75 °C", "87 °C", "87 °C", "Now: 87 °C",
                ReduceOnlyNote, "Nothing is applied by this app.", .. noProfiles,
            ],
            // A service that does not know tuning at all: the one line at the top stands for
            // the whole card, and no profile section is shown under it.
            _ =>
            [
                "Tuning",
                "The installed service is older than this window. Run gputuner service install again " +
                "from an administrator terminal.",
                "GPU temperature limit", "n/a", "Now: 87 °C", ReduceOnlyNote,
            ],
        };

        var board = await ShowAsync(session, Widths[0]);
        foreach (var width in Widths)
        {
            var (texts, problems) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    board.Save(folder, $"tuning-{state}-{width:0}");
                }

                return (board.ShownTexts(), board.Problems());
            });

            Assert.Equal(expected, texts);
            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }

        // The buttons follow the state: nothing to press on a card that cannot work.
        var canChange = state is "first-change" or "applied-then-refused" or "changed-behind-the-app";
        var applied = state is "applied-then-refused" or "changed-behind-the-app";
        await session.Ui.Run(() =>
        {
            Assert.Equal(canChange, board.Slider.IsEnabled);
            Assert.Equal(canChange, board.Button("Apply").IsEnabled);
            Assert.Equal(applied, board.Button("Put back").IsEnabled);
        });
    }
}
