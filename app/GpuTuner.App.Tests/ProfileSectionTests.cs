using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The profile section of the Tuning card against a fake service: what it lists after loading,
/// what "Save as profile" sends and shows, how it follows a <c>profiles</c> event, and what it
/// shows for another GPU.
/// </summary>
public sealed class ProfileSectionTests
{
    private const string Limit80 = "GPU temperature limit 80 °C";

    [Fact]
    public async Task LoadingListsTheProfilesOfTheSelectedGpusModelWithWhatTheySetAndTheirState()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept", applyAtStart: true);
            s.Tuning.AddProfile("Cooler", 76000, "failed", detail: FakeTuning.DroppedOnTrial);
            s.Tuning.AddProfile("Evening", 82000);
            s.Tuning.AddProfile("Old", 79000, "suspect",
                detail: "the last start-up with this profile did not end in an orderly way");
            // A profile made for the other GPU's model is not this GPU's to list.
            s.Tuning.AddProfile("Office", 70000, otherModel: true);
            s.Tuning.AddProfile("Trial", 78000);
            s.Tuning.ApplyProfileElsewhere("Trial");
        });

        var section = await session.Section();
        Assert.True(section.Shown);
        Assert.Equal("", section.Note);
        Assert.False(section.NoteIsCaution);
        Assert.Equal(
            [
                new RowShot("Quiet", Limit80, "Kept.", AtStart: true),
                new RowShot("Cooler", "GPU temperature limit 76 °C",
                    "Failed: the values were dropped while this profile was on trial: the driver was " +
                    "reset or another program changed them.",
                    StateIsCaution: true),
                new RowShot("Evening", "GPU temperature limit 82 °C", "Not tried yet."),
                new RowShot("Old", "GPU temperature limit 79 °C",
                    "Suspect: the last start-up with this profile did not end in an orderly way.",
                    StateIsCaution: true),
                // The one that is applied now is marked; it can be kept, and not deleted.
                new RowShot("Trial", "GPU temperature limit 78 °C", "On trial: applied, and not yet kept.",
                    IsApplied: true, CanKeep: true, CanDelete: false),
            ],
            section.Rows);
        Assert.True(section.SaveShown);
        Assert.Equal("", section.Message);

        // The line about what is applied names the profile.
        var card = await session.Shot();
        Assert.Equal(
            $"Applied by this app from the profile Trial: GPU temperature limit 78 °C, since " +
            $"{Format.LocalTime(1762790401)}. Put back returns the limit to 87 °C, the value from " +
            "before this app's first change.",
            card.AppliedLine);
        Assert.Equal("Now: 78 °C", card.CurrentText);

        // The list was asked for once, and nothing was changed by looking.
        Assert.Equal(1, session.Tuning.Count(Methods.ListProfiles));
        foreach (var method in new[] { Methods.PutProfile, Methods.DeleteProfile, Methods.Keep, Methods.Apply })
        {
            Assert.Equal(0, session.Tuning.Count(method));
        }
    }

    [Fact]
    public async Task WithNoProfileStoredTheSectionSaysSoAndOffersToSaveOne()
    {
        await using var session = await TuningSession.StartAsync();

        Assert.Equal(
            new SectionShot(
                Shown: true, Note: "No profile is stored for this GPU model yet.", NoteIsCaution: false,
                Rows: [], SaveShown: true, Name: "", CanName: true, CanSave: false,
                Message: "", MessageIsError: false),
            await session.Section());
    }

    [Fact]
    public async Task SaveStoresTheSlidersValueUnderTheNameAndListsTheNewProfile()
    {
        await using var session = await TuningSession.StartAsync();
        await session.MoveSlider(82);

        await session.SaveProfileAsync("Evening");

        // put_profile with no id, for this GPU, with the slider's value and no mark.
        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile));
        Assert.Equal(
            "{\"profile\":{\"id\":null,\"name\":\"Evening\",\"gpu\":\"pci-10de-2860-0100\"," +
            "\"values\":{\"gpu_temp_limit_mc\":82000},\"automatic\":{\"mains\":false,\"battery\":false}}}",
            sent["params"]!.ToJsonString());
        Assert.Equal(
            new SectionShot(
                Shown: true, Note: "", NoteIsCaution: false,
                Rows: [new RowShot("Evening", "GPU temperature limit 82 °C", "Not tried yet.")],
                SaveShown: true, Name: "", CanName: true, CanSave: false,
                Message: "Saved the profile Evening: GPU temperature limit 82 °C.", MessageIsError: false),
            await session.Section());

        // Saving applies nothing: the slider keeps the value that is still the user's to apply.
        var card = await session.Shot();
        Assert.Equal(82, card.SliderDegrees);
        Assert.Equal("Now: 87 °C", card.CurrentText);
        Assert.Equal("Nothing is applied by this app.", card.AppliedLine);
        Assert.Equal("", card.Message);
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        // The list was read again after the answer; the GPU was not, because nothing on it changed.
        Assert.Equal(2, session.Tuning.Count(Methods.ListProfiles));
        Assert.Equal(2, session.Tuning.Count(Methods.GetControls));

        // The name is sent as it was typed: the service takes the white space off.
        await session.SaveProfileAsync("  Night  ");
        Assert.Equal("  Night  ", session.Tuning.Requests(Methods.PutProfile)[1]["params"]!["profile"]!["name"]!.GetValue<string>());
        var section = await session.Section();
        Assert.Equal(["Evening", "Night"], section.Rows.Select(row => row.Name));
        Assert.Equal("Saved the profile Night: GPU temperature limit 82 °C.", section.Message);
    }

    /// <summary>
    /// Without a name, or with blanks alone, "Save as profile" is off and a press sends nothing;
    /// the first letter switches it on, and taking the name out switches it off again.
    /// </summary>
    [Theory]
    [InlineData("")]
    [InlineData("   ")]
    public async Task WithoutANameSaveIsOffAndNothingIsSent(string name)
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000, "kept"));
        var before = await session.Section();
        Assert.True(before.CanName);
        Assert.False(before.CanSave);

        await session.SaveProfileAsync(name);

        Assert.Equal(0, session.Tuning.Count(Methods.PutProfile));
        Assert.Equal(before with { Name = name }, await session.Section());

        await session.Ui.Run(() => session.Card.ProfileName = "E");
        Assert.True((await session.Section()).CanSave);
        await session.Ui.Run(() => session.Card.ProfileName = string.Empty);
        Assert.False((await session.Section()).CanSave);
    }

    [Theory]
    [InlineData(
        "A name that goes on and on, far past what any profile may be called",
        "Not saved. The name is 67 characters long; a profile's name may have at most 64.")]
    [InlineData("quiet", "Not saved. This GPU model already has a profile named quiet.")]
    public async Task ANameTheServiceDoesNotTakeIsShownWithTheServicesSentence(string name, string message)
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000, "kept"));
        var before = await session.Section();

        await session.SaveProfileAsync(name);

        // The window sent the name as it was: the rules are the service's, and so is the sentence.
        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile));
        Assert.Equal(name, sent["params"]!["profile"]!["name"]!.GetValue<string>());
        // What was typed stays in the box, to be put right; nothing else changed.
        Assert.Equal(
            before with { Name = name, CanSave = true, Message = message, MessageIsError = true }, await session.Section());
        Assert.Equal(["Quiet"], session.Tuning.ProfileNames());
    }

    [Fact]
    public async Task SaveIsNotOfferedWhereTheSliderCannotBeMoved()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Control(control =>
        {
            control["state"] = "read_only";
            control["note"] = "this driver offers no way to set it";
        }));

        var section = await session.Section();
        Assert.True(section.SaveShown);
        Assert.False(section.CanName);
        Assert.False(section.CanSave);
        await session.SaveProfileAsync("Evening");
        Assert.Equal(0, session.Tuning.Count(Methods.PutProfile));
    }

    [Fact]
    public async Task AProfilesEventShowsTheNewListAsItIs()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000, "kept"));
        await session.SaveProfileAsync("Evening");
        Assert.Equal("Saved the profile Evening: GPU temperature limit 87 °C.", (await session.Section()).Message);
        var reads = session.Tuning.Count(Methods.ListProfiles);

        // The service's own event for that save says nothing new: the line stays.
        await session.PushProfilesEventAsync();
        // Another client (the command line, say) stores a profile and deletes one.
        session.Tuning.AddProfile("Cooler", 76000);
        session.Tuning.RemoveProfile("Quiet");
        await session.PushProfilesEventAsync();
        await session.Ui.Until(() => session.Card.Profiles.Count == 2 && session.Card.Profiles[1].Name == "Cooler",
            "the section shows the new list");

        var section = await session.Section();
        Assert.Equal(
            [
                new RowShot("Evening", "GPU temperature limit 87 °C", "Not tried yet."),
                new RowShot("Cooler", "GPU temperature limit 76 °C", "Not tried yet."),
            ],
            section.Rows);
        // The line was about the list as it was before this change.
        Assert.Equal("", section.Message);

        // A state that changes arrives the same way.
        session.Tuning.Profile("Cooler", profile =>
        {
            profile["state"] = "failed";
            profile["state_detail"] = FakeTuning.DroppedOnTrial;
        });
        await session.PushProfilesEventAsync();
        await session.Ui.Until(() => session.Card.Profiles[1].StateIsCaution, "the section shows the new state");
        Assert.StartsWith("Failed: the values were dropped", (await session.Row("Cooler")).State);

        // The last profile goes: the list is empty again, and says so.
        session.Tuning.RemoveProfile("Evening");
        session.Tuning.RemoveProfile("Cooler");
        await session.PushProfilesEventAsync();
        await session.Ui.Until(() => session.Card.Profiles.Count == 0, "the section shows the empty list");
        Assert.Equal("No profile is stored for this GPU model yet.", (await session.Section()).Note);

        // The event carries the whole list, so none of this needed a question to the service.
        await session.Settled();
        Assert.Equal(reads, session.Tuning.Count(Methods.ListProfiles));
    }

    [Fact]
    public async Task ATuningEventMovesTheMarkOfTheAppliedProfileAndBothEventsTogetherShowOnePicture()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000);
        });
        Assert.DoesNotContain(await session.Ui.Run(() => session.Card.Profiles.ToList()), row => row.IsApplied);

        // Another client applies a kept profile: only what is applied changes, so the service
        // sends a tuning event and the list stays as it is.
        session.Tuning.ApplyProfileElsewhere("Quiet");
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => session.Card.Profiles[0].IsApplied, "the applied profile is marked");
        Assert.Equal(
            [
                new RowShot("Quiet", Limit80, "Kept.", IsApplied: true, CanDelete: false),
                new RowShot("Cooler", "GPU temperature limit 76 °C", "Not tried yet."),
            ],
            (await session.Section()).Rows);
        Assert.StartsWith("Applied by this app from the profile Quiet:", (await session.Shot()).AppliedLine);

        // It applies the other one, which goes on trial: both events come, one after the other.
        session.Tuning.ApplyProfileElsewhere("Cooler");
        await session.PushTuningEventAsync();
        await session.PushProfilesEventAsync();
        await session.Ui.Until(() => session.Card.Profiles[1].CanKeep, "the profile on trial can be kept");
        Assert.Equal(
            [
                new RowShot("Quiet", Limit80, "Kept."),
                new RowShot("Cooler", "GPU temperature limit 76 °C", "On trial: applied, and not yet kept.",
                    IsApplied: true, CanKeep: true, CanDelete: false),
            ],
            (await session.Section()).Rows);

        // The driver is reset while it is on trial: the values are gone and the profile has failed.
        session.Tuning.DropApplied();
        await session.PushTuningEventAsync();
        await session.PushProfilesEventAsync();
        await session.Ui.Until(() => session.Card.Profiles[1].StateIsCaution, "the failed profile is shown");
        await session.Settled();
        Assert.Equal(
            [
                new RowShot("Quiet", Limit80, "Kept."),
                new RowShot("Cooler", "GPU temperature limit 76 °C",
                    "Failed: the values were dropped while this profile was on trial: the driver was " +
                    "reset or another program changed them.",
                    StateIsCaution: true),
            ],
            (await session.Section()).Rows);
        var card = await session.Shot();
        Assert.Equal("Nothing is applied by this app.", card.AppliedLine);
        Assert.StartsWith("Last incident,", card.IncidentLine);
    }

    [Fact]
    public async Task ARowStaysTheSameRowWhileTheListChangesAroundIt()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000);
        });
        var quiet = await session.Ui.Run(() => session.Card.Profiles[0]);

        session.Tuning.Profile("Quiet", profile => profile["name"] = "Quieter");
        session.Tuning.AddProfile("Evening", 82000);
        await session.PushProfilesEventAsync();
        await session.Ui.Until(() => session.Card.Profiles.Count == 3, "the section shows the new list");

        // The same object, so a button in it keeps the keyboard focus; only what it shows changed.
        await session.Ui.Run(() =>
        {
            Assert.Same(quiet, session.Card.Profiles[0]);
            Assert.Equal("Quieter", quiet.Name);
            Assert.Equal("Apply the profile Quieter", quiet.ApplyLabel);
            Assert.Equal("Keep the profile Quieter", quiet.KeepLabel);
            Assert.Equal("Delete the profile Quieter", quiet.DeleteLabel);
            Assert.Equal("Apply the profile Quieter when plugged in", quiet.AtStartLabel);
        });
    }

    [Fact]
    public async Task AnEventThatArrivesWhileTheSessionIsBeingReadIsFollowedUp()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            var pushed = false;
            s.Tuning.Respond = async request =>
            {
                // The window asks for the list. The answer says "none"; before it is even
                // written another client stores a profile, and the event for that is on the
                // pipe first.
                if (pushed || request["method"]!.GetValue<string>() != Methods.ListProfiles) return null;
                pushed = true;
                s.Tuning.AddProfile("Quiet", 80000, "kept");
                await FakeService.PushAsync(s.Connection, s.Tuning.ProfilesEvent());
                return new JsonObject
                {
                    ["id"] = 0,
                    ["ok"] = true,
                    ["result"] = new JsonObject { ["profiles"] = new JsonArray() },
                };
            };
        });

        await session.Ui.Until(() => session.Card.Profiles.Count == 1, "the section shows what was stored meanwhile");
        Assert.Equal([new RowShot("Quiet", Limit80, "Kept.")], (await session.Section()).Rows);
        // The card could not tell which of the two was newer, so it asked again.
        await session.Settled();
        Assert.Equal(2, session.Tuning.Count(Methods.ListProfiles));
    }

    [Fact]
    public async Task AListThatArrivesDuringACallNeverReplacesTheNewerOneReadAfterIt()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.AddProfile("Quiet", 80000, "kept"));
        session.Tuning.Respond = async request =>
        {
            // While the save is on its way, an event is pushed that still shows the list from
            // before it. Shown as it is, it would take the new profile off the list again.
            if (request["method"]!.GetValue<string>() == Methods.PutProfile)
            {
                await FakeService.PushAsync(session.Connection, session.Tuning.ProfilesEvent());
            }

            return null;
        };

        await session.SaveProfileAsync("Evening");
        await session.Settled();

        var section = await session.Section();
        Assert.Equal(["Quiet", "Evening"], section.Rows.Select(row => row.Name));
        Assert.Equal("Saved the profile Evening: GPU temperature limit 87 °C.", section.Message);
    }

    [Fact]
    public async Task SelectingAnotherGpuShowsThatGpusProfiles()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Office", 70000, otherModel: true);
        });
        var first = await session.Section();
        Assert.Equal([new RowShot("Quiet", Limit80, "Kept.")], first.Rows);

        // The second GPU of the example has a profile of its own model and no limit to set, so
        // that profile is listed but not offered for Apply, and nothing can be saved here.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        var second = await session.Section();
        Assert.Equal(
            [new RowShot("Office", "GPU temperature limit 70 °C", "Not tried yet.", CanApply: false)],
            second.Rows);
        Assert.True(second.Shown);
        Assert.False(second.CanName);
        Assert.False(second.CanSave);
        await session.ApplyProfileAsync("Office");
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));

        // Back on the first GPU the section is as it was, without asking the service again.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        Assert.Equal(first, await session.Section());
        Assert.Equal(1, session.Tuning.Count(Methods.ListProfiles));
    }
}
