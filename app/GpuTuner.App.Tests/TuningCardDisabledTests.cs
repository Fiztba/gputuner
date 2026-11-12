using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// When the Tuning card does not let itself be used: a control the service reports as
/// read-only or unavailable, one without a range the slider could offer, one the service does
/// not mark as lower-only, and any moment at which a call is running. Put back is the
/// exception: it stays possible for as long as something is applied.
/// </summary>
public sealed class TuningCardDisabledTests
{
    [Theory]
    // The service gives the reason of a read-only control as its note...
    [InlineData("read_only", "note", "this driver offers no way to set it",
        "Read-only: this driver offers no way to set it.")]
    // ...and that of an unavailable one as its reason. The card reads either from either place.
    [InlineData("read_only", "reason", "the last write to this limit did not read back",
        "Read-only: the last write to this limit did not read back.")]
    [InlineData("read_only", null, null,
        "Read-only: the service has not confirmed that this limit can be changed here.")]
    [InlineData("unavailable", "reason", "the driver does not report its range",
        "Not available on this GPU: the driver does not report its range.")]
    [InlineData("unavailable", "note", "the driver does not report its range",
        "Not available on this GPU: the driver does not report its range.")]
    [InlineData("unavailable", null, null, "Not available on this GPU.")]
    public async Task AControlThatCannotBeChangedDisablesTheSliderAndButtonsAndShowsTheReason(
        string state, string? saidIn, string? why, string note)
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Control(control =>
        {
            control["state"] = state;
            control["note"] = null;
            if (saidIn is not null) control[saidIn] = why;
        }));

        var shot = await session.Shot();
        Assert.Equal(note, shot.StateNote);
        Assert.False(shot.StateNoteIsCaution);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.False(shot.CanPutBack);
        // What the service read is still shown.
        Assert.Equal("Now: 87 °C", shot.CurrentText);
        Assert.Equal("75 °C", shot.MinimumText);
        Assert.Equal("87 °C", shot.MaximumText);
        Assert.Equal(87, shot.SliderDegrees);

        // A slider that cannot be moved does not move, and the buttons send nothing.
        Assert.Equal(87, await session.MoveSlider(80));
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task AnUnavailableControlWithoutNumbersStillShowsTheLiveReading()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Control(control =>
        {
            // What the service reports for a GPU whose backend has no such control.
            control["state"] = "unavailable";
            control["reason"] = "the backend that reads this GPU has no way to read or set it";
            control["note"] = null;
            foreach (var number in new[] { "min", "max", "step", "current", "applied" }) control[number] = null;
        }));

        var shot = await session.Shot();
        Assert.Equal(
            "Not available on this GPU: the backend that reads this GPU has no way to read or set it.",
            shot.StateNote);
        Assert.Equal("n/a", shot.SliderText);
        Assert.Equal("", shot.MinimumText);
        Assert.Equal("", shot.MaximumText);
        // The control has no value of its own, so the limit in the live readings stands in.
        Assert.Equal("Now: 87 °C", shot.CurrentText);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
    }

    [Theory]
    [InlineData("min")]
    [InlineData("max")]
    [InlineData("step")]
    [InlineData("unit")]
    public async Task AControlWithoutAUsableRangeIsNotOffered(string missing)
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Control(control =>
        {
            // The service says the control can be changed but leaves out what the slider needs.
            if (missing == "unit") control["unit"] = "kelvin";
            else control[missing] = null;
        }));

        var shot = await session.Shot();
        Assert.Equal(TuningViewModel.NoUsableRange, shot.StateNote);
        Assert.True(shot.StateNoteIsCaution);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.Equal("n/a", shot.SliderText);
        Assert.Equal("", shot.MinimumText);
        Assert.Equal("", shot.MaximumText);
        await session.MoveSlider(80);
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task ALimitTheServiceDoesNotMarkAsLowerOnlyIsNotOffered()
    {
        await using var session = await TuningSession.StartAsync(s =>
            s.Tuning.Control(control => control["reduce_only"] = false));

        // The card promises that the limit can only be lowered. It does not offer a control
        // for which the service does not promise the same.
        var shot = await session.Shot();
        Assert.Equal(
            "The service does not mark this limit as one that can only be lowered, so the window " +
            "does not offer to change it.",
            shot.StateNote);
        Assert.True(shot.StateNoteIsCaution);
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        await session.MoveSlider(80);
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task PutBackStaysPossibleWhenTheControlCanNoLongerBeChanged()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ApplyElsewhere(80000);
            s.Tuning.Control(control =>
            {
                control["state"] = "read_only";
                control["note"] = "a change failed earlier in this run of the service";
            });
        });

        var shot = await session.Shot();
        Assert.False(shot.CanMoveSlider);
        Assert.False(shot.CanApply);
        Assert.True(shot.CanPutBack);

        await session.PutBackAsync();
        Assert.Equal(1, session.Tuning.Count(Methods.Revert));
        shot = await session.Shot();
        Assert.StartsWith("Put back: the GPU temperature limit is 87 °C again", shot.Message);
        Assert.False(shot.CanPutBack);
    }

    [Fact]
    public async Task WhileACallIsRunningTheSliderAndBothButtonsAreDisabled()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ApplyElsewhere(82000));
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() == Methods.Apply) await release.Task;
            return null;
        };
        var before = await session.Shot();
        Assert.True(before.CanMoveSlider);
        Assert.True(before.CanApply);
        Assert.True(before.CanPutBack);

        await session.MoveSlider(80);
        var pending = session.ApplyAsync();
        await session.Ui.Until(() => session.Tuning.Count(Methods.Apply) == 1, "the request was sent");

        // Nothing of the unfinished call is shown; the card only waits.
        Assert.Equal(
            before with
            {
                SliderDegrees = 80, SliderText = "80 °C",
                CanMoveSlider = false, CanApply = false, CanPutBack = false,
            },
            await session.Shot());
        Assert.False(pending.IsCompleted);
        // Pressing either button again, or moving the slider, does nothing.
        await session.ApplyAsync();
        await session.PutBackAsync();
        Assert.Equal(80, await session.MoveSlider(77));
        Assert.Equal(1, session.Tuning.Count(Methods.Apply));
        Assert.Equal(0, session.Tuning.Count(Methods.Revert));

        release.SetResult();
        await pending;
        var after = await session.Shot();
        Assert.True(after.CanMoveSlider);
        Assert.True(after.CanApply);
        Assert.True(after.CanPutBack);
        Assert.Equal("Applied and read back: the GPU temperature limit is now 80 °C.", after.Message);
    }
}
