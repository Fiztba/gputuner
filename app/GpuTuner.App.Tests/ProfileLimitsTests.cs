using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Profiles that hold the limits beside the temperature limit: what "Save as profile" stores,
/// what a row says, a profile above the factory maximum, and the safeguard's incident. Against
/// the fake service with the controls of the <c>get_controls</c> example (power limit: factory
/// maximum 140 W, ceiling 150 W).
/// </summary>
public sealed class ProfileLimitsTests
{
    private const string SetAsideDetail =
        "the power limit of 180.0 W, above its factory maximum of 175.0 W, was set aside: it was found " +
        "in the tuning journal when the service started; it was put back to 175.0 W; the profile " +
        "`raised` (p-7e873e4a945bb855) is suspect and is not applied at start again until it has been " +
        "applied and kept again by hand, as an elevated administrator";

    private static Task<TuningSession> StartAsync(Action<TuningSession>? stage = null) =>
        TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            stage?.Invoke(s);
        });

    private static string Saved(TuningSession session) =>
        session.Tuning.Requests(Methods.PutProfile)[^1]["params"]!["profile"]!["values"]!.ToJsonString();

    private static JsonObject Raised() => new() { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 145000 };

    private static Task<ProfileRowViewModel> Row(TuningSession session, string name) =>
        session.Ui.Run(() => session.Card.Profiles.Single(row => row.Name == name));

    [Fact]
    public async Task SaveStoresWhatTheGpuWouldHoldAfterApply()
    {
        await using var session = await StartAsync();

        // Nothing applied, nothing moved: the temperature limit's slider, as before.
        await session.SaveProfileAsync("A");
        Assert.Equal("{\"gpu_temp_limit_mc\":87000}", Saved(session));

        // A moved slider is stored with it.
        await session.MoveLimit(ControlId.PowerLimit, 100000);
        await session.SaveProfileAsync("B");
        Assert.Equal("{\"gpu_temp_limit_mc\":87000,\"power_limit_mw\":100000}", Saved(session));
        Assert.Equal(
            "Saved the profile B: GPU temperature limit 87 °C, power limit 100 W.",
            (await session.Section()).Message);
    }

    [Fact]
    public async Task WithNothingToStoreSaveIsOffAndTheLineUnderTheBoxSaysWhy()
    {
        // The temperature limit cannot be set here; the power limit can, but nothing is applied
        // by this app and no slider was moved. Before, the button was on and did nothing.
        await using var session = await StartAsync(s => s.Tuning.Control(control =>
        {
            control["state"] = "read_only";
            control["note"] = "this driver offers no way to set it";
        }));

        var section = await session.Section();
        Assert.True(section.CanName);
        Assert.False(section.CanSave);
        Assert.Equal(TuningViewModel.NothingToSave, await session.Ui.Run(() => session.Card.SaveProfileNote));
        Assert.True(await session.Ui.Run(() => session.Card.HasSaveProfileNote));
        await session.SaveProfileAsync("Empty");
        Assert.Equal(0, session.Tuning.Count(Methods.PutProfile));

        // A moved slider is something to store: the button comes on and the line goes.
        await session.MoveLimit(ControlId.PowerLimit, 100000);
        Assert.True((await session.Section()).CanSave);
        Assert.False(await session.Ui.Run(() => session.Card.HasSaveProfileNote));
        await session.SaveProfileAsync("Lower");
        Assert.Equal("{\"power_limit_mw\":100000}", Saved(session));
    }

    [Fact]
    public async Task SaveStoresWhatIsAppliedAndTheMovedValueWins()
    {
        await using var session = await StartAsync(s => s.Tuning.ApplyElsewhere(new JsonObject
        {
            ["power_limit_mw"] = 120000,
            ["core_rail_current_limit_ma"] = 110000,
        }));

        // Applied, nothing moved: every limit this app has applied now.
        await session.SaveProfileAsync("Applied");
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":87000,\"power_limit_mw\":120000,\"core_rail_current_limit_ma\":110000}",
            Saved(session));

        // Applied and moved: the moved value takes the applied one's place.
        await session.MoveLimit(ControlId.PowerLimit, 100000);
        await session.MoveSlider(80);
        await session.SaveProfileAsync("Moved");
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":80000,\"power_limit_mw\":100000,\"core_rail_current_limit_ma\":110000}",
            Saved(session));
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task ARowSaysWhatItHoldsAndMarksAValueAboveTheFactoryMaximum()
    {
        await using var session = await StartAsync(s =>
        {
            s.Tuning.AddProfile("Raised", Raised());
            s.Tuning.AddProfile("Lower", new JsonObject { ["power_limit_mw"] = 100000, ["core_rail_current_limit_ma"] = 100000 });
            s.Tuning.AddProfile("Newer", new JsonObject { ["platform_envelope_mw"] = 300000, ["fan_target_rpm"] = 2000 });
        });

        Assert.Equal(
            "GPU temperature limit 80 °C, power limit 145 W (above the factory maximum of 140 W)",
            (await Row(session, "Raised")).ValuesText);
        Assert.Equal("Power limit 100 W, core rail current limit 100.0 A", (await Row(session, "Lower")).ValuesText);
        Assert.Equal(
            "Platform power budget 300 W and values this window does not show",
            (await Row(session, "Newer")).ValuesText);
        Assert.True(await session.Ui.Run(() => session.Card.HasRaisedProfile));
        Assert.Equal(TuningViewModel.RaisedAtStartNote, await session.Ui.Run(() => session.Card.RaisedAtStartNoteText));
    }

    [Fact]
    public async Task NotElevatedARaisedProfileIsAppliedOnceItIsKeptAndItsStartMarkIsOffWithTheReason()
    {
        await using var session = await StartAsync(s =>
        {
            s.Tuning.AddProfile("Tried", Raised(), canApplyAtStart: true);
            s.Tuning.AddProfile("Raised", Raised(), state: "kept", canApplyAtStart: true);
            s.Tuning.AddProfile("Marked", Raised(), state: "kept", applyAtStart: true, canApplyAtStart: true);
            s.Tuning.AddProfile("Lower", new JsonObject { ["power_limit_mw"] = 100000 }, canApplyAtStart: true);
        });

        var tried = await Row(session, "Tried");
        await session.Ui.Run(() =>
        {
            Assert.False(tried.CanApply);
            Assert.False(tried.CanSetAtStart);
            Assert.True(tried.CanDelete);
            Assert.True(tried.NeedsElevation);
            Assert.Equal(
                "It holds the power limit at 145 W, above its factory maximum of 140 W. Until it is kept, " +
                "applying it needs the window to run as administrator.",
                tried.ElevationText);
        });
        // Kept, these very values were applied by an administrator.
        var raised = await Row(session, "Raised");
        await session.Ui.Run(() =>
        {
            Assert.True(raised.CanApply);
            Assert.False(raised.CanSetAtStart);
            Assert.False(raised.NeedsElevation);
            Assert.Equal(
                "It holds the power limit at 145 W, above its factory maximum of 140 W. Switching it to " +
                "apply automatically needs the window to run as administrator.",
                raised.ElevationText);
        });
        // A mark that is there may still be taken away: that needs no more than tuning.
        var marked = await Row(session, "Marked");
        await session.Ui.Run(() =>
        {
            Assert.True(marked.CanApply);
            Assert.True(marked.CanSetAtStart);
        });
        var lower = await Row(session, "Lower");
        await session.Ui.Run(() =>
        {
            Assert.True(lower.CanApply);
            Assert.False(lower.NeedsElevation || lower.HasElevationText);
        });

        // Nothing is sent for the row that is off.
        await session.ApplyProfileAsync("Tried");
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task ElevatedARaisedProfileIsAppliedAndTheLineNamesEveryValue()
    {
        await using var session = await StartAsync(s =>
        {
            s.Elevated = true;
            s.Tuning.OverrideLevel = true;
            s.Tuning.AddProfile("Raised", Raised(), canApplyAtStart: true);
        });

        var raised = await Row(session, "Raised");
        await session.Ui.Run(() =>
        {
            Assert.True(raised.CanApply);
            Assert.True(raised.CanSetAtStart);
            Assert.False(raised.NeedsElevation);
        });
        await session.ApplyProfileAsync("Raised");

        Assert.Equal(
            "Applied the profile Raised and read back: the GPU temperature limit is now 80 °C and the power " +
            "limit is now 145 W. This is the first confirmed change of the GPU temperature limit and the power " +
            "limit on this GPU and driver. " + TuningViewModel.OnTrialHint,
            (await session.Section()).Message);
        Assert.Equal(145000, (await session.LimitRow(ControlId.PowerLimit)).Position);
    }

    [Fact]
    public async Task ARefusedRaisedProfileIsGivenInTheServicesWords()
    {
        await using var session = await StartAsync(s =>
        {
            s.Elevated = true; // the window thinks so, the service does not
            s.Tuning.AddProfile("Raised", Raised());
        });

        await session.ApplyProfileAsync("Raised");
        var section = await session.Section();
        Assert.True(section.MessageIsError);
        Assert.Equal(
            "Not applied. Nothing was applied: a limit above the factory maximum needs an elevated administrator.",
            section.Message);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ALimitTheSafeguardSetAsideHasItsOwnWords(bool elevated)
    {
        await using var session = await StartAsync(s =>
        {
            s.Elevated = elevated;
            s.Tuning.State(state => state["last_incident"] = new JsonObject
            {
                ["at_unix_s"] = 1795127413,
                ["kind"] = "set_aside",
                ["detail"] = SetAsideDetail,
            });
        });

        var expected =
            $"Last incident, {Format.LocalTime(1795127413)}: the safeguard set a limit above the factory " +
            "maximum aside, because it may have been causing trouble. " + Format.Sentence(SetAsideDetail) +
            (elevated
                ? " Applying its profile and keeping it again brings it back."
                : " Applying its profile and keeping it again brings it back, and that needs the window to " +
                  "run as administrator.");
        Assert.Equal(expected, (await session.Shot()).IncidentLine);
        Assert.Equal(!elevated, await session.Ui.Run(() => session.Card.ShowIncidentRestart));
    }

    [Fact]
    public void TheSetAsideIncidentIsReadFromTheWire()
    {
        var incident = System.Text.Json.JsonSerializer.Deserialize<TuningIncident>(
            "{\"at_unix_s\":1,\"kind\":\"set_aside\",\"detail\":\"x\"}", JsonOptions.Wire)!;
        Assert.Equal(TuningIncidentKind.SetAside, incident.Kind);
        Assert.StartsWith("Last incident, ", TuningViewModel.SetAsideLine(incident, elevated: false));
        // Without a detail the line still says what happened and what brings it back.
        Assert.Equal(
            $"Last incident, {Format.LocalTime(1)}: the safeguard set a limit above the factory maximum aside, " +
            "because it may have been causing trouble. Applying its profile and keeping it again brings it back.",
            TuningViewModel.SetAsideLine(incident with { Detail = "" }, elevated: true));
    }
}
