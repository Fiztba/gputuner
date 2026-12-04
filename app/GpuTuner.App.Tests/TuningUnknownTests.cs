using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Tuning card when the service says where applied values came from, or that it does not
/// know what is applied: values applied at start-up, and the status <c>unknown</c>, which is
/// not "nothing applied" and under which nothing more can be applied.
/// </summary>
public sealed class TuningUnknownTests
{
    private const string JournalUnreadable = "the tuning journal cannot be read: it is not valid JSON";

    /// <summary>What the service reports while it cannot read its journal.</summary>
    private static void Unknown(FakeTuning tuning, string? reason = JournalUnreadable) => tuning.State(state =>
    {
        state["status"] = "unknown";
        state["last_incident"] = reason is null
            ? null
            : new JsonObject { ["at_unix_s"] = 1762790000, ["kind"] = "journal_unreadable", ["detail"] = reason };
    });

    [Fact]
    public async Task ValuesTheServiceAppliedAtStartUpAreSaidSoWithTheirProfile()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept", applyAtStart: true);
            s.Tuning.ApplyProfileElsewhere("Quiet", atStartUp: true);
        });

        var card = await session.Shot();
        Assert.Equal(
            $"Applied by this app at start-up, from the profile Quiet: GPU temperature limit 80 °C, " +
            $"since {Format.LocalTime(1762790401)}. Put back returns the limit to 87 °C, the value " +
            "from before this app's first change.",
            card.AppliedLine);
        Assert.True(card.CanPutBack);
        Assert.Equal(
            new RowShot("Quiet", "GPU temperature limit 80 °C", "Kept.", IsApplied: true, AtStart: true,
                CanDelete: false),
            await session.Row("Quiet"));
    }

    [Fact]
    public async Task WhileTheServiceDoesNotKnowWhatIsAppliedItsReasonIsShownAndNothingCanBeApplied()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000);
            Unknown(s.Tuning);
        });

        var card = await session.Shot();
        // Not "nothing is applied": the service's own reason, in the caution colour.
        Assert.Equal(
            "It is not known what this app has applied on this GPU: the tuning journal cannot be " +
            "read: it is not valid JSON. Nothing more is applied here until that is settled.",
            card.AppliedLine);
        Assert.True(await session.Ui.Run(() => session.Card.AppliedLineIsCaution));
        // The reason is the last incident; it is not said a second time under it.
        Assert.Equal("", card.IncidentLine);
        // Apply is off for the slider and for every profile. The slider itself can still be
        // moved, to choose a value to save, and Put back stays possible.
        Assert.False(card.CanApply);
        Assert.True(card.CanMoveSlider);
        Assert.True(card.CanPutBack);
        var section = await session.Section();
        Assert.Equal(
            [
                new RowShot("Quiet", "GPU temperature limit 80 °C", "Kept.", CanApply: false),
                new RowShot("Cooler", "GPU temperature limit 76 °C", "Not tried yet.", CanApply: false),
            ],
            section.Rows);
        // Saving stays possible once a name is typed.
        Assert.False(section.CanSave);
        await session.Ui.Run(() => session.Card.ProfileName = "Evening");
        Assert.True((await session.Section()).CanSave);
        await session.Ui.Run(() => session.Card.ProfileName = string.Empty);

        // Pressing Apply anyway, here or there, sends nothing.
        await session.MoveSlider(80);
        await session.ApplyAsync();
        await session.ApplyProfileAsync("Quiet");
        await session.KeepProfileAsync("Quiet");
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(0, session.Tuning.Count(Methods.Keep));

        // What does not apply anything still works.
        await session.SaveProfileAsync("Evening");
        Assert.Equal("Saved the profile Evening: GPU temperature limit 80 °C.", (await session.Section()).Message);
        await session.SetAtStartAsync("Quiet", true);
        Assert.True((await session.Row("Quiet")).AtStart);
        await session.DeleteProfileAsync("Cooler");
        Assert.Equal(["Quiet", "Evening"], session.Tuning.ProfileNames());
        Assert.False(await session.Ui.Run(() => session.Card.CanApply));
    }

    [Fact]
    public async Task PutBackIsSentWhileTheStateIsUnknownAndItsAnswerIsNotMadeIntoNothingApplied()
    {
        await using var session = await TuningSession.StartAsync(s => Unknown(s.Tuning));

        await session.PutBackAsync();

        // The fake has nothing to put back and still does not know: the line must not say
        // "nothing was applied".
        Assert.Equal(1, session.Tuning.Count(Methods.Revert));
        var card = await session.Shot();
        Assert.Equal(
            "The service put nothing back, and it still does not know what this app has applied.", card.Message);
        Assert.StartsWith("It is not known what this app has applied on this GPU:", card.AppliedLine);
        Assert.False(card.CanApply);
        Assert.True(card.CanPutBack);

        // A refusal is given in the service's words, like any other.
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == Methods.Revert ? FakeService.Error("not_available") : null);
        await session.PutBackAsync();
        card = await session.Shot();
        Assert.StartsWith("Not put back. The GPU temperature limit cannot be changed here", card.Message);
        Assert.True(card.MessageIsError);
    }

    [Fact]
    public async Task AnUnknownStateThatNamesAProfileKeepsThatProfileFromBeingDeleted()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            var quiet = s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000);
            Unknown(s.Tuning, "the GPU could not be looked at when the service started");
            // The journal entry is known; whether its values are still on the GPU is not.
            s.Tuning.State(state => state["profile"] = quiet);
        });

        var section = await session.Section();
        // Its values may still be there, so it is not offered for deletion; but it is not
        // marked as applied either, and there is nothing to keep.
        Assert.Equal(
            new RowShot("Quiet", "GPU temperature limit 80 °C", "Kept.", CanApply: false, CanDelete: false),
            section.Rows[0]);
        Assert.Equal(
            new RowShot("Cooler", "GPU temperature limit 76 °C", "Not tried yet.", CanApply: false),
            section.Rows[1]);
        Assert.Equal(
            "It is not known what this app has applied on this GPU: the GPU could not be looked at " +
            "when the service started. Nothing more is applied here until that is settled.",
            (await session.Shot()).AppliedLine);
    }

    [Fact]
    public async Task AnUnknownStateWithoutAReasonSaysThatNoneWasGivenAndGoesAwayWithTheNextEvent()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            Unknown(s.Tuning, reason: null);
        });
        Assert.Equal(
            "It is not known what this app has applied on this GPU: the service gave no reason. " +
            "Nothing more is applied here until that is settled.",
            (await session.Shot()).AppliedLine);

        // The service sorts it out (an administrator removed the journal): nothing is applied.
        session.Tuning.State(state => state["status"] = "none");
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => session.Card.CanApply, "Apply is offered again");

        var card = await session.Shot();
        Assert.Equal("Nothing is applied by this app.", card.AppliedLine);
        Assert.False(await session.Ui.Run(() => session.Card.AppliedLineIsCaution));
        Assert.False(card.CanPutBack);
        Assert.True((await session.Row("Quiet")).CanApply);
    }
}
