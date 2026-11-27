using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Tuning card when something does not go through: each refusal of the service, a service
/// older than the window, an answer this version cannot read, an answer that never comes and
/// a connection that drops. In every case the card shows either what it showed before or one
/// complete new answer, never a mix.
/// </summary>
public sealed class TuningCardFailureTests
{
    private static Func<JsonNode, Task<JsonNode?>> Answer(string method, Func<JsonNode?> answer) =>
        request => Task.FromResult(request["method"]!.GetValue<string>() == method ? answer() : null);

    [Theory]
    [InlineData("out_of_range", 3,
        "Not applied. 90.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit.")]
    [InlineData("not_available", 3,
        "Not applied. The GPU temperature limit cannot be changed here: the driver does not report its range.")]
    [InlineData("readback_mismatch", 3,
        "Not applied. The GPU temperature limit was written as 80.0 C but reads back as 87.0 C; " +
        "it was put back and nothing stays applied.")]
    [InlineData("gpu_mismatch", 3,
        "Not applied. These values were made for a different GPU model and are not applied to this one.")]
    [InlineData("access_denied", 3,
        "Not permitted: the service refused because this Windows account may not change tuning. " +
        "Only a member of this PC's Administrators group can apply or put back a value. " +
        "Nothing was changed.")]
    [InlineData("service_not_elevated", 3,
        "Not applied. Tuning needs the installed GPUTuner service: run gputuner service install " +
        "from an administrator terminal. Nothing was changed.")]
    [InlineData("invalid_params", 3, "Not applied. Unknown method 'set_power_limit'.")]
    [InlineData("busy", 2,
        "Not applied. The GPUTuner service is busy: every client slot of the service is taken; try again shortly. Nothing was changed.")]
    [InlineData("starting", 2,
        "Not applied. The GPUTuner service is starting and still finding the hardware. Nothing was changed.")]
    public async Task EachRefusalOfAnApplyIsSaidInPlainWordsAndChangesNothingElse(
        string code, int controlReads, string message)
    {
        await using var session = await TuningSession.StartAsync();
        session.Tuning.Respond = Answer(Methods.Apply, () => FakeService.Error(code));
        var before = await session.Shot();

        await session.MoveSlider(80);
        await session.ApplyAsync();

        // The line says what happened, in the caution colour; the slider keeps the value the
        // user chose; everything else is as it was.
        Assert.Equal(
            before with { SliderDegrees = 80, SliderText = "80 °C", Message = message, MessageIsError = true },
            await session.Shot());
        Assert.Equal(1, session.Tuning.Count(Methods.Apply));
        // Two reads came with the session, one per GPU. After an answer about the request the
        // GPU is read once more (its range or state may be why it was refused). "Come back
        // later" is not about the request: nothing is read.
        Assert.Equal(controlReads, session.Tuning.Count(Methods.GetControls));
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Theory]
    [InlineData("readback_mismatch",
        "Not put back. The GPU temperature limit was written as 80.0 C but reads back as 87.0 C; " +
        "it was put back and nothing stays applied.")]
    [InlineData("access_denied",
        "Not permitted: the service refused because this Windows account may not change tuning. " +
        "Only a member of this PC's Administrators group can apply or put back a value. " +
        "Nothing was changed.")]
    [InlineData("busy",
        "Not put back. The GPUTuner service is busy: every client slot of the service is taken; try again shortly. Nothing was changed.")]
    public async Task ARefusedPutBackIsSaidInPlainWordsAndChangesNothingElse(string code, string message)
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ApplyElsewhere(80000));
        session.Tuning.Respond = Answer(Methods.Revert, () => FakeService.Error(code));
        var before = await session.Shot();

        await session.PutBackAsync();

        Assert.Equal(before with { Message = message, MessageIsError = true }, await session.Shot());
        // Still applied, so it can be tried again.
        Assert.True((await session.Shot()).CanPutBack);
    }

    [Fact]
    public async Task ARefusalThatLeftTheControlReadOnlyShowsTheNewStateWithTheResult()
    {
        await using var session = await TuningSession.StartAsync();
        session.Tuning.Respond = Answer(Methods.Apply, () =>
        {
            // What the service does when a write does not read back: nothing stays applied
            // and the control falls to read-only, with the reason as its note.
            session.Tuning.Control(control =>
            {
                control["state"] = "read_only";
                control["note"] = "a change failed earlier in this run of the service: the GPU " +
                                  "temperature limit was written as 80.0 C but reads back as 87.0 C";
            });
            return FakeService.Error("readback_mismatch");
        });

        await session.MoveSlider(80);
        await session.ApplyAsync();

        var shot = await session.Shot();
        Assert.StartsWith("Not applied. The GPU temperature limit was written as 80.0 C", shot.Message);
        Assert.True(shot.MessageIsError);
        Assert.Equal(
            "Read-only: a change failed earlier in this run of the service: the GPU temperature " +
            "limit was written as 80.0 C but reads back as 87.0 C.",
            shot.StateNote);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.False(shot.CanPutBack);
        Assert.Equal("Nothing is applied by this app.", shot.AppliedLine);
        // No longer the user's to choose: the slider is back on the value the hardware holds.
        Assert.Equal(87, shot.SliderDegrees);
    }

    [Fact]
    public async Task AnOlderServiceShowsItsLineAndDisablesTheCardAndNothingElse()
    {
        await using var session = await TuningSession.StartAsync(s =>
            s.Tuning.Respond = Answer(Methods.GetControls, () => FakeService.Error("unknown_method")));

        var shot = await session.Shot();
        Assert.Equal(
            "The installed service is older than this window. Run gputuner service install again " +
            "from an administrator terminal.",
            shot.StateNote);
        Assert.True(shot.StateNoteIsCaution);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.False(shot.CanPutBack);
        Assert.Equal("n/a", shot.SliderText);
        Assert.Equal("", shot.AppliedLine);   // not known, so nothing is claimed
        Assert.Equal("", shot.IncidentLine);
        Assert.Equal("", shot.Message);
        // The limit itself is still shown, from the live readings the older service does send.
        Assert.Equal("Now: 87 °C", shot.CurrentText);

        // The service was asked once, not once per GPU and not for the state.
        Assert.Equal(1, session.Tuning.Count(Methods.GetControls));
        Assert.Equal(0, session.Tuning.Count(Methods.GetTuningState));

        // The rest of the window works as before.
        await session.Ui.Run(() =>
        {
            Assert.True(session.Window.IsConnected);
            Assert.False(session.Window.IsNotRunning);
            Assert.Equal(2, session.Window.Gpus.Count);
            Assert.StartsWith("Connected to service 0.1.0.", session.Window.Status);
            Assert.True(session.Window.PowerCard.CanEditRating);
            Assert.Equal("112.4 W", session.Window.Gpus[0].Power.Value);
        });

        // Pressing the buttons anyway sends nothing, and the other GPU says the same.
        await session.MoveSlider(80);
        await session.ApplyAsync();
        await session.PutBackAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(0, session.Tuning.Count(Methods.Revert));
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal(TuningViewModel.OlderService, (await session.Shot()).StateNote);
    }

    [Fact]
    public async Task AnApplyTheServiceDoesNotKnowTurnsTheCardOffAsForAnOlderService()
    {
        await using var session = await TuningSession.StartAsync();
        session.Tuning.Respond = Answer(Methods.Apply, () => FakeService.Error("unknown_method"));

        await session.MoveSlider(80);
        await session.ApplyAsync();

        var shot = await session.Shot();
        Assert.Equal(TuningViewModel.OlderService, shot.StateNote);
        Assert.True(shot.StateNoteIsCaution);
        Assert.Equal("", shot.Message);
        Assert.Equal("", shot.AppliedLine);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.False(shot.CanPutBack);
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task AnAnswerToAnApplyThatCannotBeReadSaysSoAndThenShowsWhatTheServiceReports()
    {
        await using var session = await TuningSession.StartAsync();

        // A refusal with a code this version does not know: nothing was applied.
        session.Tuning.Respond = Answer(Methods.Apply, () => FakeService.Error("some_future_code"));
        var before = await session.Shot();
        await session.MoveSlider(80);
        await session.ApplyAsync();
        Assert.Equal(
            before with
            {
                SliderDegrees = 80, SliderText = "80 °C",
                Message = "The service answered, but this version of the window cannot read what it did.",
                MessageIsError = true,
            },
            await session.Shot());

        // A success whose result this version cannot read: the service did apply it, and the
        // read that follows every answer shows that.
        session.Tuning.Respond = Answer(Methods.Apply, () =>
        {
            session.Tuning.ApplyElsewhere(80000);
            return new JsonObject
            {
                ["id"] = 0,
                ["ok"] = true,
                ["result"] = new JsonObject { ["state"] = "not a state" },
            };
        });
        await session.ApplyAsync();
        var shot = await session.Shot();
        Assert.Equal("The service answered, but this version of the window cannot read what it did.", shot.Message);
        Assert.True(shot.MessageIsError);
        Assert.Equal("Now: 80 °C", shot.CurrentText);
        Assert.StartsWith("Applied by this app: GPU temperature limit 80 °C", shot.AppliedLine);
        Assert.True(shot.CanPutBack);
        // Neither cost the connection.
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task ACallThatIsNeverAnsweredSaysSoAndTheNextSessionShowsWhatIsApplied()
    {
        await using var session = await TuningSession.StartAsync(callTimeout: TimeSpan.FromMilliseconds(400));
        var never = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.Apply) return null;
            // The service carries the request out and then never answers.
            session.Tuning.ApplyElsewhere(80000);
            await never.Task;
            return null;
        };
        var before = await session.Shot();

        await session.MoveSlider(80);
        await session.ApplyAsync();

        // Neither "applied" nor "not applied" is claimed, and nothing else on the card moved.
        Assert.Equal(
            before with
            {
                SliderDegrees = 80, SliderText = "80 °C",
                Message = "The GPUTuner service did not answer in time, so it is not known whether " +
                          "the limits were changed. Reconnecting to read what is applied.",
                MessageIsError = true,
                CanMoveSlider = false, CanApply = false, CanPutBack = false,
            },
            await session.Shot());

        // The connection was dropped; the window connects again and reads what holds.
        session.Tuning.Respond = null;
        await session.AcceptAsync();
        var shot = await session.Shot();
        Assert.Equal("", shot.Message);
        Assert.Equal("Now: 80 °C", shot.CurrentText);
        Assert.StartsWith("Applied by this app: GPU temperature limit 80 °C", shot.AppliedLine);
        Assert.Equal(80, shot.SliderDegrees);
        Assert.True(shot.CanPutBack);
        never.SetResult();
    }

    [Fact]
    public async Task AConnectionThatDropsDuringACallLeavesTheCardAsItWas()
    {
        await using var session = await TuningSession.StartAsync();
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.Apply) return null;
            // The service goes away before it has done anything; no answer is ever delivered.
            await session.Connection.DisposeAsync();
            return FakeService.Error("internal");
        };
        var before = await session.Shot();

        await session.MoveSlider(80);
        await session.ApplyAsync();

        Assert.Equal(
            before with
            {
                SliderDegrees = 80, SliderText = "80 °C",
                Message = "The connection to the GPUTuner service was lost before it answered, so it " +
                          "is not known whether the limits were changed. The window reads what is " +
                          "applied when it reconnects.",
                MessageIsError = true,
                CanMoveSlider = false, CanApply = false, CanPutBack = false,
            },
            await session.Shot());

        session.Tuning.Respond = null;
        await session.AcceptAsync();
        var shot = await session.Shot();
        Assert.Equal("", shot.Message);
        Assert.Equal("Nothing is applied by this app.", shot.AppliedLine);
        Assert.Equal("Now: 87 °C", shot.CurrentText);
        Assert.True(shot.CanApply);
    }

    [Fact]
    public async Task AnAnswerThisVersionCannotReadDisablesTheCardAndNothingElse()
    {
        await using var session = await TuningSession.StartAsync(s =>
            s.Tuning.Control(control => control["state"] = "some_future_state"));

        var shot = await session.Shot();
        Assert.Equal(
            "Tuning could not be read from the service. The service's answer about tuning could " +
            "not be read by this version of the window.",
            shot.StateNote);
        Assert.True(shot.StateNoteIsCaution);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.False(shot.CanPutBack);
        Assert.Equal("", shot.AppliedLine);
        await session.Ui.Run(() =>
        {
            Assert.True(session.Window.IsConnected);
            Assert.Equal(2, session.Window.Gpus.Count);
        });
    }

    [Fact]
    public async Task ARefusalToReadTuningOrAnAnswerAboutAnotherGpuIsShownOnTheCardOnly()
    {
        await using var session = await TuningSession.StartAsync(s =>
            s.Tuning.Respond = Answer(Methods.GetControls, () =>
            {
                var refusal = FakeService.Error("internal");
                refusal["error"]!["message"] = "the GPU did not answer";
                return refusal;
            }));

        var shot = await session.Shot();
        Assert.Equal("Tuning could not be read from the service. The GPU did not answer.", shot.StateNote);
        Assert.True(shot.StateNoteIsCaution);
        Assert.False(shot.CanApply);
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));

        // An answer that names a different GPU than the one asked about is not shown at all.
        await using var other = await TuningSession.StartAsync(s =>
            s.Tuning.Respond = Answer(Methods.GetTuningState, () =>
            {
                var answer = FakeService.Example(Methods.GetTuningState);
                answer["result"]!["state"]!["gpu"] = "pci-ffff-0000-0000";
                return answer;
            }));
        shot = await other.Shot();
        Assert.Equal(
            "Tuning could not be read from the service. The service answered about a different GPU " +
            "than the one it was asked about.",
            shot.StateNote);
        Assert.False(shot.CanApply);
        Assert.Equal("", shot.AppliedLine);
    }
}
