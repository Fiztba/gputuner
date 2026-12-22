using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The profile section when something does not go through: each refusal of the service, a
/// service that does not know profiles, a list this version cannot read, an answer that never
/// comes and a connection that drops. In every case the section shows either what it showed
/// before or one complete new list, never a mix.
/// </summary>
public sealed class ProfileFailureTests
{
    private const string NoSuchProfile = "There is no profile with the id p-0000000000000000.";

    private const string NoFreeConnection =
        "The GPUTuner service is busy: every client slot of the service is taken; try again shortly. Nothing was changed.";

    private const string StillStarting =
        "The GPUTuner service is starting and still finding the hardware. Nothing was changed.";

    private const string NotPermittedToTune =
        "Not permitted: the service refused because this Windows account may not change tuning. " +
        "Only a member of this PC's Administrators group can apply or put back a value. " +
        "Nothing was changed.";

    private const string NotPermittedProfiles =
        "Not permitted: the service refused because this Windows account may not change tuning. " +
        "Only a member of this PC's Administrators group can save, keep, delete or change a profile. " +
        "Nothing was changed.";

    private static JsonNode Refusal(string code, string? message)
    {
        var refusal = FakeService.Error(code);
        if (message is not null) refusal["error"]!["message"] = message;
        return refusal;
    }

    /// <summary>The method each button of the section sends.</summary>
    private static string MethodOf(string action) => action switch
    {
        "apply" => Methods.Apply,
        "keep" => Methods.Keep,
        "delete" => Methods.DeleteProfile,
        _ => Methods.PutProfile, // save, and the box "apply when Windows starts"
    };

    /// <summary>Presses the button <paramref name="action"/> stands for.</summary>
    private static Task Press(TuningSession session, string action) => action switch
    {
        "apply" => session.ApplyProfileAsync("Cooler"),
        "keep" => session.KeepProfileAsync("Quiet"),
        "delete" => session.DeleteProfileAsync("Cooler"),
        "save" => session.SaveProfileAsync("Evening"),
        _ => session.SetAtStartAsync("Cooler", true),
    };

    /// <summary>"Quiet" is applied and on trial, so that it can be kept; "Cooler" is kept and not applied.</summary>
    private static Task<TuningSession> StartAsync(TimeSpan? callTimeout = null) =>
        TuningSession.StartAsync(
            s =>
            {
                s.Tuning.AddProfile("Quiet", 80000);
                s.Tuning.AddProfile("Cooler", 76000, "kept");
                s.Tuning.ApplyProfileElsewhere("Quiet");
            },
            callTimeout);

    [Theory]
    // Apply: the refusals of any apply, and "no such profile".
    [InlineData("apply", "out_of_range", null,
        "Not applied. 90.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit.")]
    [InlineData("apply", "not_available", null,
        "Not applied. The GPU temperature limit cannot be changed here: the driver does not report its range.")]
    [InlineData("apply", "readback_mismatch", null,
        "Not applied. The GPU temperature limit was written as 80.0 C but reads back as 87.0 C; " +
        "it was put back and nothing stays applied.")]
    [InlineData("apply", "gpu_mismatch", null,
        "Not applied. These values were made for a different GPU model and are not applied to this one.")]
    [InlineData("apply", "not_found", null, "Not applied. " + NoSuchProfile)]
    [InlineData("apply", "access_denied", null, NotPermittedToTune)]
    [InlineData("apply", "busy", null, "Not applied. " + NoFreeConnection)]
    // Keep.
    [InlineData("keep", "not_available", "no profile is applied to this GPU, so there is nothing to keep",
        "Not kept. No profile is applied to this GPU, so there is nothing to keep.")]
    [InlineData("keep", "access_denied", null, NotPermittedProfiles)]
    [InlineData("keep", "starting", null, "Not kept. " + StillStarting)]
    // Delete.
    [InlineData("delete", "not_found", null, "Not deleted. " + NoSuchProfile)]
    [InlineData("delete", "not_available", "the profile Cooler is applied; put it back before deleting it",
        "Not deleted. The profile Cooler is applied; put it back before deleting it.")]
    [InlineData("delete", "access_denied", null, NotPermittedProfiles)]
    // Save as profile.
    [InlineData("save", "invalid_params", "this GPU model already has a profile named Evening",
        "Not saved. This GPU model already has a profile named Evening.")]
    [InlineData("save", "invalid_params", "there are already 64 profiles; delete one before saving another",
        "Not saved. There are already 64 profiles; delete one before saving another.")]
    [InlineData("save", "out_of_range", null,
        "Not saved. 90.0 C is outside the 75.0 to 87.0 C this GPU allows for its temperature limit.")]
    [InlineData("save", "not_available", "profiles cannot be stored: the service has no data folder it can use",
        "Not saved. Profiles cannot be stored: the service has no data folder it can use.")]
    [InlineData("save", "access_denied", null, NotPermittedProfiles)]
    [InlineData("save", "service_not_elevated", null,
        "Not saved. Tuning needs the installed GPUTuner service: run gputuner service install " +
        "from an administrator terminal. Nothing was changed.")]
    [InlineData("save", "busy", null, "Not saved. " + NoFreeConnection)]
    // The box "Apply when Windows starts".
    [InlineData("at-start", "invalid_params", "only values that cannot make the GPU unstable may be applied at start",
        "Not changed. Only values that cannot make the GPU unstable may be applied at start.")]
    [InlineData("at-start", "not_found", null, "Not changed. " + NoSuchProfile)]
    [InlineData("at-start", "access_denied", null, NotPermittedProfiles)]
    public async Task EachRefusalIsSaidInPlainWordsUnderTheProfilesAndChangesNothingElse(
        string action, string code, string? said, string message)
    {
        await using var session = await StartAsync();
        var method = MethodOf(action);
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == method ? Refusal(code, said) : null);
        var before = await session.Section();
        var card = await session.Shot();

        await Press(session, action);

        Assert.Equal(1, session.Tuning.Count(method));
        // The line says what happened, in the caution colour, under the profiles; a name that
        // was typed stays in the box, so Save can be pressed again; everything else is as it was.
        Assert.False(before.CanSave);
        Assert.Equal(
            before with { Name = action == "save" ? "Evening" : "", CanSave = action == "save", Message = message, MessageIsError = true },
            await session.Section());
        Assert.Equal(card, await session.Shot());

        // After an answer about the request, what it could have changed is read once more: the
        // list, and the GPU where the request was an apply. "Come back later" is not about the
        // request: nothing is read.
        var answered = code is not ("busy" or "starting");
        Assert.Equal(answered ? 2 : 1, session.Tuning.Count(Methods.ListProfiles));
        Assert.Equal(answered && action == "apply" ? 3 : 2, session.Tuning.Count(Methods.GetControls));
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
        Assert.DoesNotContain("repair", message, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task AServiceThatKnowsTuningButNotProfilesShowsTheOlderServiceLineAndTheLimitStillWorks()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Respond = request =>
            Task.FromResult(request["method"]!.GetValue<string>() == Methods.ListProfiles
                ? FakeService.Error("unknown_method")
                : null));

        // The section says why it is empty, and offers nothing to press.
        Assert.Equal(
            new SectionShot(
                Shown: true,
                Note: "The installed service is older than this window. Run gputuner service install " +
                      "again from an administrator terminal.",
                NoteIsCaution: true, Rows: [], SaveShown: false, Name: "", CanName: false, CanSave: false,
                Message: "", MessageIsError: false),
            await session.Section());
        await session.SaveProfileAsync("Evening");
        Assert.Equal(0, session.Tuning.Count(Methods.PutProfile));

        // The rest of the card is as with any service that knows tuning, and works.
        var card = await session.Shot();
        Assert.True(card.CanMoveSlider);
        Assert.True(card.CanApply);
        Assert.False(card.StateNoteIsCaution);
        Assert.Equal("Nothing is applied by this app.", card.AppliedLine);
        await session.MoveSlider(80);
        await session.ApplyAsync();
        card = await session.Shot();
        Assert.StartsWith("Applied and read back: the GPU temperature limit is now 80 °C.", card.Message);
        Assert.False(card.MessageIsError);
        Assert.True(card.CanPutBack);
        await session.PutBackAsync();
        Assert.StartsWith("Put back: the GPU temperature limit is 87 °C again", (await session.Shot()).Message);

        // The service was asked about profiles once, and not again after each request.
        Assert.Equal(1, session.Tuning.Count(Methods.ListProfiles));
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task AServiceThatDoesNotKnowTuningIsNotAskedAboutProfilesAndTheCardSaysItOnce()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.Respond = request =>
                Task.FromResult(request["method"]!.GetValue<string>() == Methods.GetControls
                    ? FakeService.Error("unknown_method")
                    : null);
        });

        // The line at the top of the card stands for all of it; no second copy under it.
        Assert.Equal(TuningViewModel.OlderService, (await session.Shot()).StateNote);
        var section = await session.Section();
        Assert.False(section.Shown);
        Assert.Empty(section.Rows);
        Assert.Equal("", section.Note);
        Assert.False(section.CanSave);
        Assert.Equal(0, session.Tuning.Count(Methods.ListProfiles));
    }

    [Theory]
    [InlineData("save")]
    [InlineData("keep")]
    [InlineData("delete")]
    [InlineData("at-start")]
    public async Task ARequestAboutProfilesTheServiceDoesNotKnowTurnsTheSectionOffAndNothingElse(string action)
    {
        await using var session = await StartAsync();
        var method = MethodOf(action);
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == method ? FakeService.Error("unknown_method") : null);
        var card = await session.Shot();

        await Press(session, action);

        var section = await session.Section();
        Assert.True(section.Shown);
        Assert.Equal(TuningViewModel.OlderService, section.Note);
        Assert.True(section.NoteIsCaution);
        Assert.Empty(section.Rows);
        Assert.False(section.SaveShown);
        Assert.Equal("", section.Message);
        // What is applied, and by which profile, is still known and can still be put back. The
        // profile's name went with the list.
        var after = await session.Shot();
        Assert.Equal(
            card with { AppliedLine = card.AppliedLine.Replace("from the profile Quiet", "from a profile") },
            after);
        Assert.True(after.CanPutBack);
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task AnApplyOfAProfileTheServiceDoesNotKnowTurnsTheWholeCardOff()
    {
        await using var session = await StartAsync();
        session.Tuning.Respond = request => Task.FromResult(
            request["method"]!.GetValue<string>() == Methods.Apply ? FakeService.Error("unknown_method") : null);

        await session.ApplyProfileAsync("Cooler");

        // Without the apply method there is no tuning at all, as for the slider's own Apply.
        var card = await session.Shot();
        Assert.Equal(TuningViewModel.OlderService, card.StateNote);
        Assert.False(card.CanApply);
        Assert.False(card.CanPutBack);
        Assert.False((await session.Section()).Shown);
    }

    [Theory]
    [InlineData("name")]
    [InlineData("gpu_model")]
    [InlineData("values")]
    [InlineData("state")]
    [InlineData("can_apply_automatically")]
    [InlineData("twice")]
    public async Task AListThisVersionCannotReadIsNotShownInPart(string broken)
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.AddProfile("Cooler", 76000);
            s.Tuning.Respond = request =>
            {
                if (request["method"]!.GetValue<string>() != Methods.ListProfiles) return Task.FromResult<JsonNode?>(null);
                var list = s.Tuning.ProfilesEvent()["data"]!["profiles"]!.DeepClone().AsArray();
                // One entry of two is not what a profile has to be: without a field it cannot
                // do without, or with the id of the other.
                if (broken == "twice") list[1]!["id"] = list[0]!["id"]!.GetValue<string>();
                else list[1]!.AsObject().Remove(broken);
                return Task.FromResult<JsonNode?>(new JsonObject
                {
                    ["id"] = 0,
                    ["ok"] = true,
                    ["result"] = new JsonObject { ["profiles"] = list },
                });
            };
        });

        // Not even the entry that could be read is listed: the list is shown whole or not at all.
        Assert.Equal(
            new SectionShot(
                Shown: true,
                Note: "Profiles could not be read from the service. The service's answer about " +
                      "profiles could not be read by this version of the window.",
                NoteIsCaution: true, Rows: [], SaveShown: false, Name: "", CanName: false, CanSave: false,
                Message: "", MessageIsError: false),
            await session.Section());
        // It costs the section and nothing else.
        var card = await session.Shot();
        Assert.True(card.CanApply);
        Assert.False(card.StateNoteIsCaution);
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task ARefusalToListProfilesIsShownInTheSectionAndAStateOfANewerServiceIsStillListed()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Respond = request =>
            Task.FromResult(request["method"]!.GetValue<string>() == Methods.ListProfiles
                ? Refusal("internal", "the stored profiles could not be opened")
                : null));
        var section = await session.Section();
        Assert.Equal(
            "Profiles could not be read from the service. The stored profiles could not be opened.", section.Note);
        Assert.True(section.NoteIsCaution);
        Assert.False(section.SaveShown);

        // A state this version has never heard of does not cost the list: the profile is shown,
        // and what may be done with it is left to the service.
        await using var newer = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "validated", detail: "passed a thermal soak on 2027-01-05");
            s.Tuning.AddProfile("Cooler", 76000, "validating");
        });
        Assert.Equal(
            [
                new RowShot("Quiet", "GPU temperature limit 80 °C",
                    "In a state this version of the window does not know: passed a thermal soak on 2027-01-05."),
                new RowShot("Cooler", "GPU temperature limit 76 °C",
                    "In a state this version of the window does not know."),
            ],
            (await newer.Section()).Rows);
    }

    [Fact]
    public async Task ARequestThatIsNeverAnsweredSaysSoAndTheNextSessionShowsWhatIsStored()
    {
        await using var session = await StartAsync(callTimeout: TimeSpan.FromMilliseconds(400));
        var never = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.PutProfile) return null;
            // The service stores the profile and then never answers.
            session.Tuning.AddProfile("Evening", 87000);
            await never.Task;
            return null;
        };
        var before = await session.Section();

        await session.SaveProfileAsync("Evening");

        // Neither "saved" nor "not saved" is claimed; the list is as it was, and nothing can be
        // pressed on a connection that is being dropped.
        Assert.Equal(
            before with
            {
                Rows = before.Rows
                    .Select(row => row with { CanApply = false, CanKeep = false, CanDelete = false, CanSetAtStart = false })
                    .ToList(),
                Name = "Evening",
                CanName = false,
                CanSave = false,
                Message = "The GPUTuner service did not answer in time, so it is not known whether " +
                          "the profile was saved. Reconnecting to read what the service holds.",
                MessageIsError = true,
            },
            await session.Section());

        // The connection was dropped; the window connects again and reads what holds.
        session.Tuning.Respond = null;
        await session.AcceptAsync();
        var section = await session.Section();
        Assert.Equal("", section.Message);
        Assert.Equal(["Quiet", "Cooler", "Evening"], section.Rows.Select(row => row.Name));
        Assert.True(section.CanSave);
        never.SetResult();
    }

    [Fact]
    public async Task AConnectionThatDropsDuringARequestLeavesTheSectionAsItWas()
    {
        await using var session = await StartAsync();
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.DeleteProfile) return null;
            // The service goes away before it has done anything; no answer is ever delivered.
            await session.Connection.DisposeAsync();
            return FakeService.Error("internal");
        };
        var before = await session.Section();

        await session.DeleteProfileAsync("Cooler");

        var section = await session.Section();
        Assert.Equal(
            "The connection to the GPUTuner service was lost before it answered, so it is not known " +
            "whether the profile was deleted. The window reads what the service holds when it reconnects.",
            section.Message);
        Assert.True(section.MessageIsError);
        Assert.Equal(before.Rows.Select(row => row.Name), section.Rows.Select(row => row.Name));
        Assert.All(section.Rows, row => Assert.False(row.CanApply || row.CanKeep || row.CanDelete || row.CanSetAtStart));

        session.Tuning.Respond = null;
        await session.AcceptAsync();
        // Nothing was deleted: the new session shows the list as it was.
        Assert.Equal(before, await session.Section());
        Assert.Equal(["Quiet", "Cooler"], session.Tuning.ProfileNames());
    }

    [Fact]
    public async Task AnAnswerThatSaysNotDeletedIsNotMadeIntoASuccess()
    {
        await using var session = await StartAsync();
        session.Tuning.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.DeleteProfile
                ? new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = new JsonObject { ["deleted"] = false } }
                : null);
        var before = await session.Section();

        await session.DeleteProfileAsync("Cooler");

        Assert.Equal(
            before with
            {
                Message = "Not deleted. The service answered that it did not delete the profile Cooler.",
                MessageIsError = true,
            },
            await session.Section());
    }

    [Fact]
    public async Task ASaveWhoseAnswerCannotBeReadSaysSoAndThenShowsTheListTheServiceReports()
    {
        await using var session = await StartAsync();
        session.Tuning.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.PutProfile) return Task.FromResult<JsonNode?>(null);
            // The service did store it; its answer is not one this version can read.
            session.Tuning.AddProfile("Evening", 87000);
            return Task.FromResult<JsonNode?>(new JsonObject
            {
                ["id"] = 0,
                ["ok"] = true,
                ["result"] = new JsonObject { ["profile"] = "not a profile" },
            });
        };

        await session.SaveProfileAsync("Evening");

        var section = await session.Section();
        Assert.Equal("The service answered, but this version of the window cannot read what it did.", section.Message);
        Assert.True(section.MessageIsError);
        // The read that follows every answer shows that the profile is there.
        Assert.Equal(["Quiet", "Cooler", "Evening"], section.Rows.Select(row => row.Name));
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }
}
