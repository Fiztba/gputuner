using System.Text.Json.Nodes;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The buttons of a profile's row against a fake service: Apply, Keep, Delete and the box
/// "Apply when Windows starts": what each sends, what the card shows afterwards, and when each
/// may be pressed at all.
/// </summary>
public sealed class ProfileActionTests
{
    private const string Limit80 = "GPU temperature limit 80 °C";

    private static string AppliedFrom(string profile, string degrees = "80 °C") =>
        $"Applied by this app from the profile {profile}: GPU temperature limit {degrees}, since " +
        $"{Format.LocalTime(1762790401)}. Put back returns the limit to 87 °C, the value from before " +
        "this app's first change.";

    [Fact]
    public async Task ApplySendsTheProfilesIdAndShowsWhatTheServiceAnswered()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000));
        var id = session.Tuning.Stored("Quiet")!["id"]!.GetValue<string>();
        await session.MoveSlider(84); // a choice the user has not applied

        await session.ApplyProfileAsync("Quiet");

        // The apply method with the profile's id and no values.
        var sent = Assert.Single(session.Tuning.Requests(Methods.Apply));
        Assert.Equal(
            "{\"gpu\":\"pci-10de-2860-0100\",\"profile\":\"" + id + "\"}", sent["params"]!.ToJsonString());

        var section = await session.Section();
        Assert.Equal(
            "Applied the profile Quiet and read back: the GPU temperature limit is now 80 °C. " +
            "This is the first confirmed change on this GPU and driver. " +
            "It is on trial until you press Keep.",
            section.Message);
        Assert.False(section.MessageIsError);
        Assert.Equal(
            [
                new RowShot("Quiet", Limit80, "On trial: applied, and not yet kept.",
                    IsApplied: true, CanKeep: true, CanDelete: false),
            ],
            section.Rows);

        // The rest of the card shows the same change, and its own result line stays empty.
        var card = await session.Shot();
        Assert.Equal("Now: 80 °C", card.CurrentText);
        Assert.Equal(80, card.SliderDegrees); // the slider rests on what is applied now
        Assert.Equal(AppliedFrom("Quiet"), card.AppliedLine);
        Assert.Equal("", card.StateNote); // the control is confirmed
        Assert.Equal("", card.Message);
        Assert.True(card.CanPutBack);
        // One read of the GPU and one of the list after the answer.
        Assert.Equal(3, session.Tuning.Count(Methods.GetControls));
        Assert.Equal(2, session.Tuning.Count(Methods.ListProfiles));
    }

    [Fact]
    public async Task ApplyingAKeptProfileLeavesItKept()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Trial", 78000);
            s.Tuning.ApplyProfileElsewhere("Trial");
        });

        await session.ApplyProfileAsync("Quiet");

        var section = await session.Section();
        // Not the first change any more, and nothing to keep: it is kept already.
        Assert.Equal(
            "Applied the profile Quiet and read back: the GPU temperature limit is now 80 °C.", section.Message);
        Assert.Equal(
            [
                new RowShot("Quiet", Limit80, "Kept.", IsApplied: true, CanDelete: false),
                // The profile that made way was on trial and is untested again.
                new RowShot("Trial", "GPU temperature limit 78 °C", "Not tried yet."),
            ],
            section.Rows);
        Assert.Equal(AppliedFrom("Quiet"), (await session.Shot()).AppliedLine);
    }

    [Fact]
    public async Task KeepMarksTheAppliedProfileAsKept()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000);
            s.Tuning.AddProfile("Cooler", 76000);
            s.Tuning.ApplyProfileElsewhere("Quiet");
        });
        // Keep is offered for the profile that is applied and on trial, and for no other.
        Assert.True((await session.Row("Quiet")).CanKeep);
        Assert.False((await session.Row("Cooler")).CanKeep);
        await session.KeepProfileAsync("Cooler");
        Assert.Equal(0, session.Tuning.Count(Methods.Keep));

        await session.KeepProfileAsync("Quiet");

        var sent = Assert.Single(session.Tuning.Requests(Methods.Keep));
        Assert.Equal("{\"gpu\":\"pci-10de-2860-0100\"}", sent["params"]!.ToJsonString());
        var section = await session.Section();
        Assert.Equal("Kept the profile Quiet: it is no longer on trial.", section.Message);
        Assert.False(section.MessageIsError);
        Assert.Equal(
            new RowShot("Quiet", Limit80, "Kept.", IsApplied: true, CanDelete: false), section.Rows[0]);
        // Keeping writes nothing to hardware, so the GPU was not read again; the list was.
        Assert.Equal(2, session.Tuning.Count(Methods.GetControls));
        Assert.Equal(2, session.Tuning.Count(Methods.ListProfiles));
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));

        // Kept: there is nothing left to keep.
        await session.KeepProfileAsync("Quiet");
        Assert.Single(session.Tuning.Requests(Methods.Keep));
    }

    [Fact]
    public async Task DeleteAsksOnceAndThenDeletes()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000, "failed", detail: FakeTuning.DroppedOnTrial);
        });
        var id = session.Tuning.Stored("Cooler")!["id"]!.GetValue<string>();

        // Answered with no: nothing is sent and nothing changes.
        session.AnswerYes = false;
        var before = await session.Section();
        await session.DeleteProfileAsync("Cooler");
        Assert.Equal(["Delete the profile \"Cooler\"?"], session.Questions);
        var question = Assert.Single(session.DeleteQuestions);
        Assert.Empty(question.Lines);
        Assert.Equal(("Delete", "Cancel"), (question.GoLabel, question.CancelLabel));
        Assert.Null(question.OtherLabel);
        Assert.False(question.HasDetails);
        Assert.False(question.IsCaution);
        Assert.Equal(0, session.Tuning.Count(Methods.DeleteProfile));
        Assert.Equal(before, await session.Section());

        session.AnswerYes = true;
        await session.DeleteProfileAsync("Cooler");

        // Asked once more, for this press, and then sent with the profile's id.
        Assert.Equal(["Delete the profile \"Cooler\"?", "Delete the profile \"Cooler\"?"], session.Questions);
        var sent = Assert.Single(session.Tuning.Requests(Methods.DeleteProfile));
        Assert.Equal("{\"id\":\"" + id + "\"}", sent["params"]!.ToJsonString());
        var section = await session.Section();
        Assert.Equal([new RowShot("Quiet", Limit80, "Kept.")], section.Rows);
        Assert.Equal("Deleted the profile Cooler.", section.Message);
        Assert.False(section.MessageIsError);
        Assert.Equal(["Quiet"], session.Tuning.ProfileNames());
    }

    [Fact]
    public async Task ADeleteQuestionThatCannotBeShownOrThrowsIsACancel()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Cooler", 76000, "failed", detail: FakeTuning.DroppedOnTrial));
        var before = await session.Section();

        await session.Ui.Run(() => session.Card.AskDelete = null);
        await session.DeleteProfileAsync("Cooler");
        await session.Ui.Run(() => session.Card.AskDelete = _ => throw new InvalidOperationException("no window to show it over"));
        await session.DeleteProfileAsync("Cooler");

        Assert.Equal(0, session.Tuning.Count(Methods.DeleteProfile));
        Assert.Equal(before, await session.Section());
    }

    [Fact]
    public async Task DeleteIsNotOfferedWhileTheProfileIsApplied()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.ApplyProfileElsewhere("Quiet");
        });

        Assert.False((await session.Row("Quiet")).CanDelete);
        await session.DeleteProfileAsync("Quiet");
        // Not even the question is asked.
        Assert.Empty(session.Questions);
        Assert.Equal(0, session.Tuning.Count(Methods.DeleteProfile));

        // Put back, and it can be deleted.
        await session.PutBackAsync();
        Assert.True((await session.Row("Quiet")).CanDelete);
        Assert.False((await session.Row("Quiet")).IsApplied);
    }

    [Fact]
    public async Task AConfirmedDeleteIsNotSentWhenTheProfileWasAppliedWhileTheQuestionStoodOpen()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000, "kept"));
        // While the question is open another client applies the profile, and the card has
        // shown that by the time the user says yes.
        await session.Ui.RunAsync(async () =>
        {
            session.Card.AskDelete = _ =>
            {
                session.Tuning.ApplyProfileElsewhere("Quiet");
                session.Card.OnTuningEvent(new TuningState(FakeTuning.Gpu, TuningStatus.Applied, null, null, null, null, null));
                return ViewModels.Answer.Go;
            };
            await session.Card.DeleteProfileAsync(session.Card.Profiles[0].Id);
        });

        Assert.Equal(0, session.Tuning.Count(Methods.DeleteProfile));
        var section = await session.Section();
        Assert.Equal(
            "Not deleted. The list of profiles changed while the question was open, and the " +
            "profile cannot be deleted as it is now.",
            section.Message);
        Assert.True(section.MessageIsError);
        Assert.True(section.Rows[0].IsApplied);
        Assert.Equal(["Quiet"], session.Tuning.ProfileNames());
    }

    [Fact]
    public async Task PutBackAndAnApplyByHandTakeAProfileOffTrial()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000));
        await session.ApplyProfileAsync("Quiet");
        Assert.True((await session.Row("Quiet")).IsApplied);

        // Put back: nothing is applied, and the profile is untested again.
        await session.PutBackAsync();
        Assert.Equal(new RowShot("Quiet", Limit80, "Not tried yet."), await session.Row("Quiet"));
        var card = await session.Shot();
        Assert.Equal("Nothing is applied by this app.", card.AppliedLine);
        Assert.StartsWith("Put back: the GPU temperature limit is 87 °C again", card.Message);
        // The latest result is the slider's; the line under the profiles has made way for it.
        Assert.Equal("", (await session.Section()).Message);

        // Applied again, and then the slider's own Apply on top of it: the values are now the
        // user's own, no profile is marked, and the list shows that with the same result.
        await session.ApplyProfileAsync("Quiet");
        Assert.Equal("", (await session.Shot()).Message);
        await session.MoveSlider(82);
        await session.ApplyAsync();
        Assert.Equal(new RowShot("Quiet", Limit80, "Not tried yet."), await session.Row("Quiet"));
        card = await session.Shot();
        Assert.Equal("Applied and read back: the GPU temperature limit is now 82 °C.", card.Message);
        Assert.StartsWith("Applied by this app: GPU temperature limit 82 °C", card.AppliedLine);
    }

    [Fact]
    public async Task TickingTheBoxAsksTheServiceAndShowsWhatItStored()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000, "kept", applyAtStart: true);
            s.Tuning.AddProfile("Evening", 82000);
        });
        var id = session.Tuning.Stored("Quiet")!["id"]!.GetValue<string>();

        await session.SetAtStartAsync("Quiet", true);

        // put_profile with the profile's id and everything else as it was read.
        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile));
        Assert.Equal(
            "{\"profile\":{\"id\":\"" + id + "\",\"name\":\"Quiet\",\"gpu\":\"pci-10de-2860-0100\"," +
            "\"values\":{\"gpu_temp_limit_mc\":80000},\"automatic\":{\"mains\":true,\"battery\":false}}}",
            sent["params"]!.ToJsonString());
        var section = await session.Section();
        Assert.Equal("The profile Quiet is applied when plugged in from now on.", section.Message);
        Assert.False(section.MessageIsError);
        Assert.Equal(
            [
                // Still kept: the mark is no change of its values.
                new RowShot("Quiet", Limit80, "Kept.", AtStart: true),
                // At most one profile per GPU model has the mark; the service took the other's.
                new RowShot("Cooler", "GPU temperature limit 76 °C", "Kept."),
                new RowShot("Evening", "GPU temperature limit 82 °C", "Not tried yet."),
            ],
            section.Rows);

        // A mark on a profile that is not kept is stored, and the line says what it is worth.
        await session.SetAtStartAsync("Evening", true);
        section = await session.Section();
        Assert.Equal(
            "The profile Evening is marked to be applied when plugged in. That happens only " +
            "once it is kept.",
            section.Message);
        Assert.Equal([false, false, true], section.Rows.Select(row => row.AtStart));

        await session.SetAtStartAsync("Evening", false);
        section = await session.Section();
        Assert.Equal("The profile Evening is no longer applied when plugged in.", section.Message);
        Assert.Equal([false, false, false], section.Rows.Select(row => row.AtStart));

        // A box that already shows what is asked for sends nothing.
        await session.SetAtStartAsync("Evening", false);
        Assert.Equal(3, session.Tuning.Count(Methods.PutProfile));
        // None of it applied anything or touched the GPU.
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(2, session.Tuning.Count(Methods.GetControls));
    }

    [Fact]
    public async Task EachPowerSourceHasItsSwitchAndItsProfile()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Fast", 84000, "kept", applyAtStart: true);
        });
        (bool, bool)[] Marks() => session.Card.Profiles.Select(row => (row.ApplyAtStart, row.ApplyOnBattery)).ToArray();
        await session.Ui.Run(() =>
        {
            Assert.True(session.Card.HasBattery);
            Assert.Equal([(false, false), (true, true)], Marks());
            var quiet = session.Card.Profiles[0];
            Assert.Equal(("Apply the profile Quiet when plugged in", "Apply the profile Quiet on battery"), (quiet.AtStartLabel, quiet.OnBatteryLabel));
        });

        // The battery's mark goes from the other one, and the other one keeps the mains'.
        await session.SetOnBatteryAsync("Quiet", true);
        await session.Ui.Run(() =>
        {
            Assert.Equal([(false, true), (true, false)], Marks());
            Assert.Equal("The profile Quiet is applied on battery from now on.", session.Card.ProfileMessage);
        });
        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile))["params"]!["profile"]!["automatic"]!;
        Assert.Equal("{\"mains\":false,\"battery\":true}", sent.ToJsonString());
        await session.SetOnBatteryAsync("Quiet", false);
        await session.Ui.Run(() =>
        {
            Assert.Equal([(false, false), (true, false)], Marks());
            Assert.Equal("The profile Quiet is no longer applied on battery.", session.Card.ProfileMessage);
        });
    }

    [Fact]
    public async Task APcWithoutABatteryHasOneSwitchThatMarksForBoth()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000, "kept"));
        await session.WithoutBattery();
        await session.Ui.Run(() =>
        {
            var quiet = session.Card.Profiles[0];
            Assert.Equal((false, "Apply the profile Quiet when Windows starts"), (quiet.HasBattery, quiet.AtStartLabel));
            Assert.Equal(("Start with Windows", "Starting with Windows"), (session.Card.FirstSwitchHeading, session.Card.AtStartHeading));
            Assert.Equal(ViewModels.TuningViewModel.AtStartNote, session.Card.AtStartNoteText);
        });
        await session.SetAtStartAsync("Quiet", true);
        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile))["params"]!["profile"]!["automatic"]!;
        Assert.Equal("{\"mains\":true,\"battery\":true}", sent.ToJsonString());
        await session.Ui.Run(() =>
        {
            Assert.True(session.Card.Profiles[0].ApplyAtStart);
            Assert.Equal("The profile Quiet is applied when Windows starts from now on.", session.Card.ProfileMessage);
        });
    }

    [Fact]
    public async Task TheBoxIsOffWhereTheServiceSaysTheProfileCannotBeAppliedAtStart()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            // It also changes the memory clock offset, a clock, so the service does not allow
            // it at start.
            s.Tuning.AddProfile("Fast", 85000, "kept");
            s.Tuning.Profile("Fast", profile =>
            {
                profile["values"]!["memory_clock_offset_khz"] = 250000;
                profile["can_apply_automatically"] = false;
            });
        });

        var fast = await session.Row("Fast");
        Assert.False(fast.CanSetAtStart);
        Assert.False(fast.AtStart);
        Assert.Equal("GPU temperature limit 85 °C, memory clock +250 MHz", fast.Values);
        Assert.True((await session.Row("Quiet")).CanSetAtStart);

        // Clicking the box anyway sends nothing.
        await session.SetAtStartAsync("Fast", true);
        Assert.Equal(0, session.Tuning.Count(Methods.PutProfile));
        Assert.False((await session.Row("Fast")).AtStart);
    }

    [Fact]
    public async Task ValuesThisWindowDoesNotKnowGoBackUnchangedSoTheProfileStaysKept()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            // A value of a newer service that this window cannot show, in a profile the
            // service does allow at start.
            s.Tuning.Profile("Quiet", profile => profile["values"]!["fan_floor_percent"] = 40);
        });

        await session.SetAtStartAsync("Quiet", true);

        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile));
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":80000,\"fan_floor_percent\":40}",
            sent["params"]!["profile"]!["values"]!.ToJsonString());
        // The service saw the same values, so the profile is still kept, not untested again.
        Assert.Equal(
            new RowShot("Quiet", "GPU temperature limit 80 °C and values this window does not show", "Kept.",
                AtStart: true),
            await session.Row("Quiet"));
        Assert.Equal("kept", session.Tuning.Stored("Quiet")!["state"]!.GetValue<string>());
    }

    [Fact]
    public async Task WhileACallRunsNoButtonOfTheCardCanBePressed()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000);
            s.Tuning.AddProfile("Cooler", 76000, "kept");
            s.Tuning.ApplyProfileElsewhere("Quiet");
        });
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() == Methods.Keep) await release.Task;
            return null;
        };
        var before = await session.Section();
        var cardBefore = await session.Shot();
        Assert.True(before.Rows[0].CanKeep);
        Assert.True(before.Rows[1].CanApply && before.Rows[1].CanDelete && before.Rows[1].CanSetAtStart);

        var pending = session.KeepProfileAsync("Quiet");
        await session.Ui.Until(() => session.Tuning.Count(Methods.Keep) == 1, "the request was sent");

        // Nothing of the unfinished call is shown; every button and box of the card only waits.
        var during = await session.Section();
        Assert.Equal(
            before with
            {
                Rows = before.Rows
                    .Select(row => row with { CanApply = false, CanKeep = false, CanDelete = false, CanSetAtStart = false })
                    .ToList(),
                CanSave = false,
            },
            during);
        // The name box stays usable: a name being typed is not interrupted.
        Assert.True(during.CanName);
        Assert.Equal(
            cardBefore with { CanMoveSlider = false, CanApply = false, CanPutBack = false }, await session.Shot());
        Assert.False(pending.IsCompleted);

        // Pressing anything meanwhile does nothing.
        await session.ApplyProfileAsync("Cooler");
        await session.DeleteProfileAsync("Cooler");
        await session.SetAtStartAsync("Cooler", true);
        await session.SaveProfileAsync("Evening");
        await session.ApplyAsync();
        await session.PutBackAsync();
        Assert.Empty(session.Questions);
        Assert.Equal(1, session.Tuning.Count(Methods.Keep));
        foreach (var method in new[] { Methods.Apply, Methods.Revert, Methods.PutProfile, Methods.DeleteProfile })
        {
            Assert.Equal(0, session.Tuning.Count(method));
        }

        release.SetResult();
        await pending;
        var after = await session.Section();
        Assert.Equal("Kept the profile Quiet: it is no longer on trial.", after.Message);
        Assert.True(after.Rows[1].CanApply && after.Rows[1].CanDelete && after.Rows[1].CanSetAtStart);
        Assert.True(after.CanSave);
        Assert.True((await session.Shot()).CanPutBack);
    }

    [Fact]
    public async Task AProfileIsOfferedForApplyOnlyWhereTheSliderWouldBeAllowedToSetItsLimit()
    {
        // The service does not mark the limit as one that can only be lowered: the window
        // offers no way to change it, by slider or by profile (hard rule 6).
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.Control(control => control["reduce_only"] = false);
        });

        var row = await session.Row("Quiet");
        Assert.False(row.CanApply);
        // What only changes the stored list is still offered.
        Assert.True(row.CanDelete);
        Assert.True(row.CanSetAtStart);
        await session.ApplyProfileAsync("Quiet");
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }
}
