using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Tuning card against a fake service: what it shows after loading, after Apply and Put
/// back, when the service pushes a <c>tuning</c> event, and when another GPU is selected.
/// </summary>
public sealed class TuningCardTests
{
    private const string FirstChangeNote =
        "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
        "read back and can be put back.";

    private static string AppliedSince(string degrees, string before) =>
        $"Applied by this app: GPU temperature limit {degrees}, since {Format.LocalTime(1762790401)}. " +
        $"Put back returns the limit to {before}, the value from before this app's first change.";

    /// <summary>What the card shows for the examples in schemas/ with nothing applied.</summary>
    private static readonly CardShot Loaded = new(
        SliderMinimum: 75, SliderMaximum: 87, SliderStep: 1, SliderDegrees: 87, SliderText: "87 °C",
        MinimumText: "75 °C", MaximumText: "87 °C", CurrentText: "Now: 87 °C", AppliedText: "",
        StateNote: FirstChangeNote, StateNoteIsCaution: false,
        AppliedLine: "Nothing is applied by this app.", IncidentLine: "",
        Message: "", MessageIsError: false, CanMoveSlider: true, CanApply: true, CanPutBack: false);

    [Fact]
    public async Task LoadingShowsTheControlItsStateAndWhatIsApplied()
    {
        await using var session = await TuningSession.StartAsync();

        Assert.Equal(Loaded, await session.Shot());
        // One read per GPU, and both parts of it.
        Assert.Equal(2, session.Tuning.Count(Methods.GetControls));
        Assert.Equal(2, session.Tuning.Count(Methods.GetTuningState));
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(0, session.Tuning.Count(Methods.Revert));
    }

    [Fact]
    public async Task LoadingShowsTheLastIncidentAndWhatSomeoneElseApplied()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ApplyElsewhere(80000);
            s.Tuning.State(state => state["last_incident"] =
                FakeService.Example(Methods.GetTuningState)["result"]!["state"]!["last_incident"]!.DeepClone());
        });

        var shot = await session.Shot();
        Assert.Equal("Now: 80 °C", shot.CurrentText);
        Assert.Equal("", shot.AppliedText); // the same as the current value, so not said twice
        Assert.Equal(80, shot.SliderDegrees);
        Assert.Equal(AppliedSince("80 °C", "87 °C"), shot.AppliedLine);
        Assert.Equal(
            $"Last incident, {Format.LocalTime(1762790000)}: the GPU temperature limit reads 87.0 C " +
            "where 80.0 C was applied: the driver was reset or another program changed it.",
            shot.IncidentLine);
        Assert.Equal("", shot.StateNote); // confirmed: no note
        Assert.True(shot.CanPutBack);
        Assert.True(shot.CanApply);
    }

    [Fact]
    public async Task TheSliderMovesInWholeDegreesInsideTheRange()
    {
        await using var session = await TuningSession.StartAsync();

        Assert.Equal(80, await session.MoveSlider(80.4));
        Assert.Equal("80 °C", (await session.Shot()).SliderText);
        Assert.Equal(81, await session.MoveSlider(80.5));
        Assert.Equal(75, await session.MoveSlider(20));
        Assert.Equal("75 °C", (await session.Shot()).SliderText);
        // Never above the machine's own value, whatever is asked for.
        Assert.Equal(87, await session.MoveSlider(120));
        Assert.Equal(87, await session.MoveSlider(double.NaN));
        // Moving the slider asks the service nothing.
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task ApplySendsTheSlidersValueAndShowsWhatTheServiceAnswered()
    {
        await using var session = await TuningSession.StartAsync();

        await session.MoveSlider(80);
        await session.ApplyAsync();

        var sent = Assert.Single(session.Tuning.Requests(Methods.Apply));
        Assert.Equal(
            "{\"gpu\":\"pci-10de-2860-0100\",\"values\":{\"gpu_temp_limit_mc\":80000}}",
            sent["params"]!.ToJsonString());
        Assert.Equal(
            Loaded with
            {
                SliderDegrees = 80,
                SliderText = "80 °C",
                CurrentText = "Now: 80 °C",
                StateNote = "",
                AppliedLine = AppliedSince("80 °C", "87 °C"),
                Message = "Applied and read back: the GPU temperature limit is now 80 °C. " +
                          "This is the first confirmed change on this GPU and driver.",
                CanPutBack = true,
            },
            await session.Shot());
        // The card read the GPU again after the answer, once.
        Assert.Equal(3, session.Tuning.Count(Methods.GetControls));

        // A second change is no longer the first, and Put back still goes to the first value.
        await session.MoveSlider(78);
        await session.ApplyAsync();
        var shot = await session.Shot();
        Assert.Equal("Applied and read back: the GPU temperature limit is now 78 °C.", shot.Message);
        Assert.False(shot.MessageIsError);
        Assert.Equal(AppliedSince("78 °C", "87 °C"), shot.AppliedLine);
        Assert.Equal("Now: 78 °C", shot.CurrentText);
    }

    [Fact]
    public async Task PutBackRevertsAndShowsWhatWasRestored()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ApplyElsewhere(80000));

        await session.PutBackAsync();

        var sent = Assert.Single(session.Tuning.Requests(Methods.Revert));
        Assert.Equal("{\"gpu\":\"pci-10de-2860-0100\"}", sent["params"]!.ToJsonString());
        Assert.Equal(
            Loaded with
            {
                StateNote = "", // the control stays confirmed
                Message = "Put back: the GPU temperature limit is 87 °C again, as it was before " +
                          "this app's first change.",
            },
            await session.Shot());

        // With nothing applied the button is off, and pressing it anyway sends nothing.
        await session.PutBackAsync();
        Assert.Single(session.Tuning.Requests(Methods.Revert));
    }

    [Fact]
    public async Task APutBackThatFoundNothingAppliedSaysSo()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ApplyElsewhere(80000));
        // Between the click and the call something else put the value back already.
        session.Tuning.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() == Methods.Revert) session.Tuning.DropApplied();
            return Task.FromResult<JsonNode?>(null);
        };

        await session.PutBackAsync();

        var shot = await session.Shot();
        Assert.Equal("Nothing was applied by this app, so nothing was changed.", shot.Message);
        Assert.False(shot.MessageIsError);
        Assert.Equal("Nothing is applied by this app.", shot.AppliedLine);
        Assert.Equal("Now: 87 °C", shot.CurrentText);
        Assert.False(shot.CanPutBack);
    }

    [Fact]
    public async Task ATuningEventMakesTheCardShowTheNewState()
    {
        await using var session = await TuningSession.StartAsync();
        await session.MoveSlider(82); // a choice the user has not applied yet

        // Another client applies 80 degrees; the service tells every subscriber.
        session.Tuning.ApplyElsewhere(80000);
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => session.Card.CanPutBack, "the card shows what was applied");

        var shot = await session.Shot();
        Assert.Equal("Now: 80 °C", shot.CurrentText);
        Assert.Equal(AppliedSince("80 °C", "87 °C"), shot.AppliedLine);
        Assert.Equal("", shot.StateNote);
        Assert.Equal(82, shot.SliderDegrees); // the user's own choice is left where it was
        Assert.Equal("", shot.Message);

        // The driver is reset: the service finds the value gone and says so.
        session.Tuning.DropApplied();
        await session.PushTuningEventAsync();
        // Waited for by what the card says: Put back is also off for the moment a read is in flight.
        await session.Ui.Until(
            () => session.Card.AppliedLine == "Nothing is applied by this app.",
            "the card shows that nothing is applied");

        shot = await session.Shot();
        Assert.Equal("Now: 87 °C", shot.CurrentText);
        Assert.Equal("Nothing is applied by this app.", shot.AppliedLine);
        Assert.StartsWith($"Last incident, {Format.LocalTime(1762790000)}: the GPU temperature limit reads", shot.IncidentLine);
        Assert.EndsWith("the driver was reset or another program changed it.", shot.IncidentLine);
        await session.Settled();
        // Each event cost one read of that GPU and nothing else.
        Assert.Equal(4, session.Tuning.Count(Methods.GetControls));
        Assert.Equal(4, session.Tuning.Count(Methods.GetTuningState));
    }

    [Fact]
    public async Task AResultLineThatNoLongerHoldsIsClearedWhenTheStateChanges()
    {
        await using var session = await TuningSession.StartAsync();
        await session.MoveSlider(80);
        await session.ApplyAsync();
        Assert.StartsWith("Applied and read back", (await session.Shot()).Message);

        // The service's own event for that apply changes nothing, so the line stays.
        await session.PushTuningEventAsync();
        await session.Ui.Until(
            () => session.Tuning.Count(Methods.GetControls) == 4 && session.Card.Reading.IsCompleted,
            "the card has read the GPU again");
        Assert.StartsWith("Applied and read back", (await session.Shot()).Message);

        // The value is dropped: "applied and read back" would now mislead.
        session.Tuning.DropApplied();
        await session.PushTuningEventAsync();
        // Waited for by what the card says: Put back is also off for the moment a read is in flight.
        await session.Ui.Until(
            () => session.Card.AppliedLine == "Nothing is applied by this app.",
            "the card shows that nothing is applied");
        var shot = await session.Shot();
        Assert.Equal("", shot.Message);
        Assert.Equal(87, shot.SliderDegrees); // nothing chosen and nothing applied: back on the current value
    }

    [Fact]
    public async Task AChangeInTheLiveReadingMakesTheCardReadTheGpuAgain()
    {
        await using var session = await TuningSession.StartAsync();

        // Another program lowers the limit. Nothing of this app is applied, so no tuning
        // event comes; the live readings are the only sign.
        session.Tuning.Control(control => control["current"] = 83000);
        var sample = FakeService.EventExample(Protocol.TelemetryEvent);
        sample["data"]!["sample"]!["temp_limit_mc"] = 83000;
        await FakeService.PushAsync(session.Connection, sample);
        await session.Ui.Until(() => session.Card.CurrentText == "Now: 83 °C", "the card shows the new value");

        var shot = await session.Shot();
        Assert.Equal(83, shot.SliderDegrees);
        Assert.Equal("Nothing is applied by this app.", shot.AppliedLine);
        await session.Settled();
        Assert.Equal(3, session.Tuning.Count(Methods.GetControls));

        // The same limit in a later reading is not a change: nothing more is asked.
        var later = sample.DeepClone();
        later["data"]!["sample"]!["power_mw"] = 50000;
        await FakeService.PushAsync(session.Connection, later);
        await session.Ui.Until(
            () => session.Window.Gpus[0].Power.Value == "50.0 W", "the later reading has been shown");
        await session.Settled();
        Assert.Equal(3, session.Tuning.Count(Methods.GetControls));
    }

    [Fact]
    public async Task AnEventThatArrivesWhileTheSessionIsBeingReadIsFollowedUp()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            var pushed = false;
            s.Tuning.Respond = async request =>
            {
                // The window has read the first GPU's controls and now asks for its state. The
                // answer says "nothing applied"; before it is even written another client
                // applies 80 degrees, and the event for that is on the pipe first.
                if (pushed || request["method"]!.GetValue<string>() != Methods.GetTuningState) return null;
                pushed = true;
                var nothing = FakeService.Example(Methods.Revert)["result"]!["state"]!.DeepClone();
                s.Tuning.ApplyElsewhere(80000);
                await FakeService.PushAsync(s.Connection, s.Tuning.Event());
                return new JsonObject
                {
                    ["id"] = 0,
                    ["ok"] = true,
                    ["result"] = new JsonObject { ["state"] = nothing },
                };
            };
        });

        await session.Ui.Until(() => session.Card.CanPutBack, "the card shows what was applied meanwhile");
        var shot = await session.Shot();
        Assert.Equal("Now: 80 °C", shot.CurrentText);
        Assert.Equal(AppliedSince("80 °C", "87 °C"), shot.AppliedLine);
    }

    [Fact]
    public async Task SelectingAnotherGpuShowsThatGpusTuning()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ApplyElsewhere(80000));
        var first = await session.Shot();
        Assert.True(first.CanPutBack);

        // The second GPU of the example has no control that can be set.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        var second = await session.Shot();
        Assert.Equal("The service lists no temperature limit that can be set on this GPU.", second.StateNote);
        Assert.False(second.StateNoteIsCaution);
        Assert.Equal("Nothing is applied by this app.", second.AppliedLine);
        Assert.Equal("n/a", second.SliderText);
        Assert.Equal("Now: n/a", second.CurrentText); // this GPU's readings carry no limit either
        Assert.Equal("", second.MinimumText);
        Assert.False(second.CanMoveSlider);
        Assert.False(second.CanApply);
        Assert.False(second.CanPutBack);

        // Pressing the buttons anyway sends nothing.
        await session.ApplyAsync();
        await session.PutBackAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(0, session.Tuning.Count(Methods.Revert));

        // Back on the first GPU the card is as it was, without asking the service again.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        Assert.Equal(first, await session.Shot());
        Assert.Equal(2, session.Tuning.Count(Methods.GetControls));
    }

    [Fact]
    public async Task TheResultLineBelongsToTheGpuItWasAbout()
    {
        await using var session = await TuningSession.StartAsync();
        await session.MoveSlider(80);
        await session.ApplyAsync();
        Assert.StartsWith("Applied and read back", (await session.Shot()).Message);

        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal("", (await session.Shot()).Message);
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        var back = await session.Shot();
        Assert.Equal("", back.Message);
        Assert.Equal(AppliedSince("80 °C", "87 °C"), back.AppliedLine);
    }
}
