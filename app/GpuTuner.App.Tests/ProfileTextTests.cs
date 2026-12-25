using System.Text.Json;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The parts of the profile section that need no service: the sentences the card makes from a
/// profile and from the service's answers, which lists it takes as readable, and what the line
/// about what is applied says about a profile.
/// </summary>
public sealed class ProfileTextTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly PciIds Model = new(4318, 10336, 4163, 7123, 161);

    private static Profile Profile(
        string name = "Quiet", string id = "p-3f9a1c0e5b7d2a41", ProfileState state = ProfileState.Kept,
        string? detail = null, long? limitMc = 80000, bool atStart = false, PciIds? model = null) =>
        new(id, name, model ?? Model, new TuningValues { GpuTempLimitMc = limitMc }, atStart ? Automatic.Both : Automatic.None, true, state, detail,
            1762790000, 1762790401, null);

    private static TuningValues Values(string json) => JsonSerializer.Deserialize<TuningValues>(json, JsonOptions.Wire)!;

    private static TuningState Applied(TuningSource? source, string? profile, TuningStatus status = TuningStatus.Applied) =>
        new(Gpu, status, new TuningValues { GpuTempLimitMc = 80000 }, null, null, source, null) { Profile = profile };

    /// <summary>The line about what is applied, for <paramref name="state"/> and a list of profiles.</summary>
    private static string AppliedLine(TuningState state, ProfilesLoad? profiles)
    {
        var card = new TuningViewModel();
        card.ShowSession(
            new Dictionary<string, TuningLoad> { [Gpu] = TuningLoad.Loaded(null, state) },
            profiles,
            new Dictionary<string, PciIds?> { [Gpu] = Model });
        card.SetGpu(Gpu);
        return card.AppliedLine;
    }

    [Theory]
    [InlineData("start_up", "at start-up, from the profile Quiet", "From the profile Quiet at start-up")]
    [InlineData("plugged_in", "when plugged in, from the profile Quiet", "From the profile Quiet, plugged in")]
    [InlineData("on_battery", "on battery, from the profile Quiet", "From the profile Quiet, on battery")]
    [InlineData("after_update", "after an update, from the profile Quiet", "From the profile Quiet")]
    public void WhatTheServiceAppliedByItselfSaysWhen(string wire, string details, string page)
    {
        var source = JsonSerializer.Deserialize<TuningSource>($"\"{wire}\"", JsonOptions.Wire);
        var profiles = ProfilesLoad.From([Profile()]);
        var state = Applied(source, "p-3f9a1c0e5b7d2a41");
        Assert.Equal($"Applied by this app {details}: GPU temperature limit 80 °C.", AppliedLine(state, profiles));
        Assert.Equal(page, TuningViewModel.SourceLine(state, profiles, 0));
    }

    [Theory]
    [InlineData("switch_refused", "a profile was not applied automatically.")]
    [InlineData("start_apply_refused", "a profile was not applied automatically.")]
    [InlineData("suspect_at_start", "the PC may have gone down under a profile applied automatically.")]
    [InlineData("test_failed", "a test of what was applied failed.")]
    public void AnIncidentOfAnAutomaticApplyHasItsWords(string wire, string words) => Assert.Equal(
        words, TuningViewModel.IncidentWords(JsonSerializer.Deserialize<TuningIncidentKind>($"\"{wire}\"", JsonOptions.Wire)));

    [Fact]
    public void AProfilesStateIsSaidInPlainWordsWithTheServicesSentenceWhereItGaveOne()
    {
        string State(ProfileState state, string? detail = null) =>
            TuningViewModel.DescribeProfileState(Profile(state: state, detail: detail));

        Assert.Equal("Not tried yet.", State(ProfileState.Untested));
        var passed = new TestResult(TestKind.Stability, TestOutcome.Passed, "every answer was right", 0,
            null, null, "0.1.0", new TestFigures(600, 1, null, null, null, null, null, null, null));
        Assert.Equal("Not kept yet.", TuningViewModel.DescribeProfileState(
            Profile(state: ProfileState.Untested) with { Tests = new(Stability: passed) }));
        Assert.Equal("On trial: applied, and not yet kept.", State(ProfileState.OnTrial));
        Assert.Equal("Kept.", State(ProfileState.Kept));
        Assert.Equal(
            "Failed: the values were dropped while this profile was on trial.",
            State(ProfileState.Failed, "the values were dropped while this profile was on trial"));
        Assert.Equal(
            "Suspect: the last start-up with this profile did not survive two minutes.",
            State(ProfileState.Suspect, "  the last start-up with this profile did not survive two minutes.  "));
        // Without a sentence from the service neither word is left standing alone.
        Assert.Equal(
            "Failed: the machine or the driver went down, or its values were dropped, while it was on trial.",
            State(ProfileState.Failed));
        Assert.Equal("Suspect: it has to be applied and kept again by hand.", State(ProfileState.Suspect, " "));
        // A sentence the service gives for any other state is shown too.
        Assert.Equal(
            "Kept: its values were dropped once while it was kept.",
            State(ProfileState.Kept, "its values were dropped once while it was kept"));
        Assert.Equal("In a state this version of the window does not know.", State(ProfileState.Other));
    }

    [Fact]
    public void WhatAProfileSetsIsSaidAsOnTheLineAboutWhatIsApplied()
    {
        Assert.Equal("GPU temperature limit 80 °C", TuningViewModel.DescribeProfileValues(Values("{\"gpu_temp_limit_mc\":80000}")));
        Assert.Equal("GPU temperature limit 80.5 °C", TuningViewModel.DescribeProfileValues(Values("{\"gpu_temp_limit_mc\":80500}")));
        // Values of a newer service are at least mentioned, never dropped.
        Assert.Equal(
            "GPU temperature limit 80 °C and values this window does not show",
            TuningViewModel.DescribeProfileValues(Values("{\"gpu_temp_limit_mc\":80000,\"fan_speed_percent\":60}")));
        Assert.Equal(
            "Values this window does not show",
            TuningViewModel.DescribeProfileValues(Values("{\"fan_speed_percent\":60}")));
        // The memory clock is named, in MHz with its sign.
        Assert.Equal(
            "GPU temperature limit 80 °C, memory clock +250 MHz",
            TuningViewModel.DescribeProfileValues(Values("{\"gpu_temp_limit_mc\":80000,\"memory_clock_offset_khz\":250000}")));
        Assert.Equal("Memory clock +150 MHz", TuningViewModel.DescribeProfileValues(Values("{\"memory_clock_offset_khz\":150000}")));
        Assert.Equal("Memory clock -200 MHz", TuningViewModel.DescribeProfileValues(Values("{\"memory_clock_offset_khz\":-200000}")));
        Assert.Equal("Memory clock +0 MHz", TuningViewModel.DescribeProfileValues(Values("{\"memory_clock_offset_khz\":0}")));
        Assert.Equal(
            "Temperature 80 °C · Memory clock +150 MHz",
            TuningViewModel.ShortProfileValues(Values("{\"gpu_temp_limit_mc\":80000,\"memory_clock_offset_khz\":150000}")));
        Assert.Equal("Sets no value", TuningViewModel.DescribeProfileValues(new TuningValues()));
        Assert.Equal("Sets no value", TuningViewModel.DescribeProfileValues(null));
        Assert.Null(TuningViewModel.DescribeValues(new TuningValues()));
    }

    [Fact]
    public void TheResultLinesSayWhatTheServiceDidWithAProfile()
    {
        var state = Applied(TuningSource.Profile, "p-3f9a1c0e5b7d2a41");
        Assert.Equal(
            "Applied the profile Quiet and read back: the GPU temperature limit is now 80 °C.",
            TuningViewModel.ProfileAppliedMessage("Quiet", new ApplyResult(state, [])));
        Assert.Equal(
            "Applied the profile Quiet and read back: the GPU temperature limit is now 80 °C. " +
            "This is the first confirmed change on this GPU and driver.",
            TuningViewModel.ProfileAppliedMessage("Quiet", new ApplyResult(state, [ControlId.GpuTempLimit])));
        // A service that leaves parts out is not made to say more than it did.
        Assert.Equal(
            "Applied the profile Quiet and read back.",
            TuningViewModel.ProfileAppliedMessage("Quiet", new ApplyResult(null!, null!)));

        Assert.Equal(
            "Kept the profile Quiet: it is no longer on trial.",
            TuningViewModel.ProfileKeptMessage("Quiet", new KeepResult(Profile(), state)));
        Assert.Equal(
            "Kept the profile Quiet: it is no longer on trial.",
            TuningViewModel.ProfileKeptMessage("Quiet", new KeepResult(null!, null!)));

        // The name is the one the service stored, which it may have trimmed.
        Assert.Equal(
            "Saved the profile Evening: GPU temperature limit 82 °C.",
            TuningViewModel.ProfileSavedMessage(
                "  Evening ", new PutProfileResult(Profile("Evening", state: ProfileState.Untested, limitMc: 82000))));
        Assert.Equal(
            "Saved the profile Evening.",
            TuningViewModel.ProfileSavedMessage("Evening", new PutProfileResult(null!)));
        Assert.Equal("Deleted the profile Cooler.", TuningViewModel.ProfileDeletedMessage("Cooler"));
        Assert.Equal("Delete the profile \"Cooler\"?", TuningViewModel.DeleteQuestion("Cooler", atStart: false).Title);
        Assert.Empty(TuningViewModel.DeleteQuestion("Cooler", atStart: false).Lines);
        // The profile applied at the start of Windows: what deleting it costs, in one line.
        var atStart = TuningViewModel.DeleteQuestion("Quiet", atStart: true);
        Assert.Equal("Delete the profile \"Quiet\"?", atStart.Title);
        Assert.Equal(["Windows then starts without a profile."], atStart.Lines);
        Assert.Equal(("Delete", "Cancel"), (atStart.GoLabel, atStart.CancelLabel));
        Assert.False(atStart.HasDetails);
        Assert.False(atStart.IsCaution);
        // A profile the service gave no name is still spoken of.
        Assert.Equal("Delete the profile?", TuningViewModel.DeleteQuestion(" ", atStart: false).Title);
        Assert.Equal("Deleted the profile.", TuningViewModel.ProfileDeletedMessage(null));
    }

    [Fact]
    public void TheLineAboutTheBoxSaysWhatTheServiceStoredAndWhatItIsWorth()
    {
        string Line(Profile? stored, bool asked) =>
            TuningViewModel.AtStartMessage("Quiet", new PutProfileResult(stored!), asked);

        Assert.Equal(
            "The profile Quiet is applied when Windows starts from now on.",
            Line(Profile(atStart: true), asked: true));
        // Only a kept profile is applied at start: a mark on any other is stored and waits.
        foreach (var state in new[] { ProfileState.Untested, ProfileState.OnTrial, ProfileState.Failed, ProfileState.Suspect })
        {
            Assert.Equal(
                "The profile Quiet is marked to be applied when Windows starts. That happens only once it is kept.",
                Line(Profile(state: state, atStart: true), asked: true));
        }

        Assert.Equal(
            "The profile Quiet is no longer applied when Windows starts.", Line(Profile(atStart: false), asked: false));
        // What counts is what the service stored, not what was asked for.
        Assert.Equal(
            "The profile Quiet is no longer applied when Windows starts.", Line(Profile(atStart: false), asked: true));
        // An answer that names no profile: what was asked for stands in, and no state is claimed.
        Assert.Equal(
            "The profile Quiet is marked to be applied when Windows starts. That happens only once it is kept.",
            Line(null, asked: true));
        Assert.Equal("The profile Quiet is no longer applied when Windows starts.", Line(null, asked: false));
    }

    [Fact]
    public void TheLineAboutWhatIsAppliedNamesTheProfileAndSaysWhenItWasAppliedAtStartUp()
    {
        var profiles = ProfilesLoad.From([Profile(), Profile("Cooler", "p-9c2e77a0d4415b66")]);

        // By hand: as before this slice.
        Assert.Equal(
            "Applied by this app: GPU temperature limit 80 °C.", AppliedLine(Applied(TuningSource.Manual, null), profiles));
        Assert.Equal(
            "Applied by this app from the profile Quiet: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.Profile, "p-3f9a1c0e5b7d2a41"), profiles));
        Assert.Equal(
            "Applied by this app from the profile Cooler: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.Profile, "p-9c2e77a0d4415b66"), profiles));
        Assert.Equal(
            "Applied by this app at start-up, from the profile Quiet: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.StartUp, "p-3f9a1c0e5b7d2a41"), profiles));

        // A profile whose name the window does not have is still said to be one.
        Assert.Equal(
            "Applied by this app from a profile: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.Profile, "p-0000000000000000"), profiles));
        Assert.Equal(
            "Applied by this app from a profile: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.Profile, "p-3f9a1c0e5b7d2a41"), ProfilesLoad.OlderService));
        Assert.Equal(
            "Applied by this app from a profile: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.Profile, null), null));
        Assert.Equal(
            "Applied by this app at start-up, from a profile: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.StartUp, null), profiles));
        // A source of a newer service claims nothing, but a profile it names is named.
        Assert.Equal(
            "Applied by this app: GPU temperature limit 80 °C.", AppliedLine(Applied(TuningSource.Other, null), profiles));
        Assert.Equal(
            "Applied by this app from the profile Quiet: GPU temperature limit 80 °C.",
            AppliedLine(Applied(TuningSource.Other, "p-3f9a1c0e5b7d2a41"), profiles));
    }

    [Fact]
    public void AStateTheServiceDoesNotKnowIsNeitherAppliedNorNothing()
    {
        var unknown = new TuningState(Gpu, TuningStatus.Unknown, null, null, null, null,
            new TuningIncident(1762790000, TuningIncidentKind.Other, "the tuning journal cannot be read"));
        var load = TuningLoad.Loaded(null, unknown);

        Assert.True(load.IsUnknown);
        Assert.False(load.IsApplied);
        Assert.True(load.MayPutBack);       // something may be applied, so it may be put back
        Assert.Equal(
            "It is not known what this app has applied on this GPU: the tuning journal cannot be read. " +
            "Nothing more is applied here until that is settled.",
            AppliedLine(unknown, null));
        Assert.Equal(
            "It is not known what this app has applied on this GPU: the service gave no reason. " +
            "Nothing more is applied here until that is settled.",
            TuningViewModel.UnknownApplied(unknown with { LastIncident = null }));

        // Which profile a state holds: the one it names while values are, or may be, applied.
        var held = TuningLoad.Loaded(null, Applied(TuningSource.Profile, "p-1"));
        Assert.True(held.Holds("p-1"));
        Assert.False(held.Holds("p-2"));
        Assert.True(TuningLoad.Loaded(null, Applied(TuningSource.Profile, "p-1", TuningStatus.Unknown)).Holds("p-1"));
        Assert.False(TuningLoad.Loaded(null, Applied(TuningSource.Profile, "p-1", TuningStatus.None)).Holds("p-1"));
        Assert.False(TuningLoad.OlderService.Holds("p-1"));
        Assert.False(TuningLoad.Loaded(null, Applied(TuningSource.Manual, null)).IsUnknown);

        // A put back that restored nothing says "nothing was applied" only where that is known.
        Assert.Equal(
            TuningViewModel.NothingPutBackStillUnknown,
            TuningViewModel.RestoredMessage(new RevertResult(unknown, null)));
        Assert.Equal(
            TuningViewModel.NothingToPutBack,
            TuningViewModel.RestoredMessage(new RevertResult(unknown with { Status = TuningStatus.None }, null)));
    }

    [Fact]
    public void AListIsTakenWholeOrNotAtAll()
    {
        var quiet = Profile();
        var cooler = Profile("Cooler", "p-9c2e77a0d4415b66", ProfileState.Failed);
        var office = Profile("Office", "p-0000000000000001", model: new PciIds(32902, 42888, null, null, null));

        var list = ProfilesLoad.From([quiet, cooler, office]);
        Assert.Equal(ProfilesLoadKind.Loaded, list.Kind);
        Assert.Null(list.Problem);
        // A GPU's profiles are those of its model, by all of its PCI ids, in the service's order.
        Assert.Equal(["Quiet", "Cooler"], list.For(Model).Select(p => p.Name));
        Assert.Equal(["Office"], list.For(new PciIds(32902, 42888, null, null, null)).Select(p => p.Name));
        Assert.Empty(list.For(Model with { RevisionId = 162 }));
        Assert.Empty(list.For(Model with { SubsystemDeviceId = null }));
        Assert.Empty(list.For(null));          // a GPU without PCI ids has no profiles
        Assert.Same(cooler, list.Find("p-9c2e77a0d4415b66"));
        Assert.Null(list.Find("p-ffffffffffffffff"));
        Assert.Null(list.Find(null));
        Assert.Equal(ProfilesLoadKind.Loaded, ProfilesLoad.From([]).Kind);

        // Not a list anyone could show: missing, with a hole, with an entry that lacks its id,
        // name, model or values, or with one id twice.
        foreach (var bad in new IReadOnlyList<Profile>?[]
                 {
                     null,
                     [quiet, null!],
                     [quiet, cooler with { Id = null! }],
                     [quiet, cooler with { Name = null! }],
                     [quiet, cooler with { GpuModel = null! }],
                     [quiet, cooler with { Values = null! }],
                     [quiet, cooler with { Id = quiet.Id }],
                 })
        {
            var load = ProfilesLoad.From(bad);
            Assert.Equal(ProfilesLoadKind.Unreadable, load.Kind);
            Assert.Equal(TuningViewModel.UnreadableProfiles, load.Problem);
            Assert.Empty(load.Profiles);
        }
    }

    [Fact]
    public void TwoListsAreTheSameOnlyWhenTheySayTheSameInEveryField()
    {
        var list = ProfilesLoad.From([Profile(), Profile("Cooler", "p-9c2e77a0d4415b66")]);
        Assert.True(list.SameAs(ProfilesLoad.From([Profile(), Profile("Cooler", "p-9c2e77a0d4415b66")])));
        Assert.False(list.SameAs(null));
        Assert.False(list.SameAs(ProfilesLoad.From([Profile()])));
        Assert.False(list.SameAs(ProfilesLoad.From([Profile("Cooler", "p-9c2e77a0d4415b66"), Profile()])));
        Assert.False(list.SameAs(ProfilesLoad.From([Profile(state: ProfileState.Suspect), Profile("Cooler", "p-9c2e77a0d4415b66")])));
        Assert.False(list.SameAs(ProfilesLoad.From([Profile(atStart: true), Profile("Cooler", "p-9c2e77a0d4415b66")])));
        Assert.False(ProfilesLoad.From([]).SameAs(ProfilesLoad.OlderService));
        Assert.True(ProfilesLoad.OlderService.SameAs(ProfilesLoad.OlderService));
        Assert.True(ProfilesLoad.Unreadable("No.").SameAs(ProfilesLoad.Unreadable("No.")));
        Assert.False(ProfilesLoad.Unreadable("No.").SameAs(ProfilesLoad.Unreadable("Never.")));

        // Values of a newer service count: two readings of the same list are the same, and a
        // change in a value this window cannot show is still a change.
        Profile Newer(int percent) => Profile() with
        {
            Values = Values("{\"gpu_temp_limit_mc\":80000,\"fan_floor_percent\":" + percent + "}"),
        };
        Assert.True(ProfilesLoad.From([Newer(40)]).SameAs(ProfilesLoad.From([Newer(40)])));
        Assert.False(ProfilesLoad.From([Newer(40)]).SameAs(ProfilesLoad.From([Newer(45)])));
    }

    [Fact]
    public void TheSectionsNotesAndRefusalsAreAsWritten()
    {
        Assert.Equal(
            "Only kept profiles are applied when Windows starts, and one that changes a clock only " +
            "after it passed the stability test. A start that did not survive two minutes turns it off.",
            new TuningViewModel().AtStartNoteText);
        var laptop = new TuningViewModel();
        laptop.ObserveSystem(new SystemSample(0, true, true, false, false, null, 80, false));
        // A reading that cannot tell changes nothing.
        laptop.ObserveSystem(new SystemSample(0, null, null, null, null, null, null, null));
        Assert.Equal((TuningViewModel.AutomaticNote, "Applying automatically"), (laptop.AtStartNoteText, laptop.AtStartHeading));
        Assert.All(TuningViewModel.AutomaticNote.Split(". "), sentence => Assert.InRange(sentence.Length, 1, 110));
        Assert.Equal("No profile is stored for this GPU model yet.", TuningViewModel.NoProfiles);
        Assert.Equal("It is on trial until you press Keep.", TuningViewModel.OnTrialHint);

        string Refused(string prefix, ErrorCode code, string message) => TuningViewModel.RefusedMessage(
            prefix, TuningViewModel.ProfilesNotPermitted, ServiceErrorException.Create("put_profile", code, message));
        Assert.Equal("Not saved. A profile needs a name.", Refused("Not saved. ", ErrorCode.InvalidParams, "a profile needs a name"));
        Assert.Equal(TuningViewModel.ProfilesNotPermitted, Refused("Not saved. ", ErrorCode.AccessDenied, "no"));
        Assert.Equal(
            "Not deleted. " + TuningViewModel.NeedsInstalledService,
            Refused("Not deleted. ", ErrorCode.ServiceNotElevated, "no"));
        Assert.Equal(
            "Not kept. The GPUTuner service is busy: every slot is taken. Nothing was changed.",
            Refused("Not kept. ", ErrorCode.Busy, "every slot is taken"));
        // No refusal tells the user to repair anything.
        foreach (var code in Enum.GetValues<ErrorCode>())
        {
            Assert.DoesNotContain("repair", Refused("Not changed. ", code, "x"), StringComparison.OrdinalIgnoreCase);
        }

        // A card with nothing known shows no profile section and offers nothing.
        var card = new TuningViewModel();
        Assert.False(card.ShowProfiles);
        Assert.False(card.ShowProfileSave);
        Assert.False(card.HasProfiles);
        Assert.False(card.CanNameProfile);
        Assert.False(card.CanSaveProfile);
        Assert.Equal(string.Empty, card.ProfilesNote);
        Assert.Equal(string.Empty, card.ProfileMessage);
        Assert.True(card.SaveProfileAsync().IsCompletedSuccessfully);
        Assert.True(card.ApplyProfileAsync("p-1").IsCompletedSuccessfully);
        Assert.True(card.KeepProfileAsync("p-1").IsCompletedSuccessfully);
        Assert.True(card.DeleteProfileAsync("p-1").IsCompletedSuccessfully);
        Assert.True(card.SetProfileAtStartAsync("p-1", true).IsCompletedSuccessfully);
    }

    [Fact]
    public void WithoutAConnectionProfilesAreListedButNothingCanBePressed()
    {
        var card = new TuningViewModel();
        card.ShowSession(
            new Dictionary<string, TuningLoad>
            {
                [Gpu] = TuningLoad.Loaded(null, Applied(TuningSource.Profile, "p-3f9a1c0e5b7d2a41")),
            },
            ProfilesLoad.From([Profile(state: ProfileState.OnTrial), Profile("Cooler", "p-9c2e77a0d4415b66")]),
            new Dictionary<string, PciIds?> { [Gpu] = Model });
        card.SetGpu(Gpu);

        Assert.True(card.ShowProfiles);
        Assert.Equal(["Quiet", "Cooler"], card.Profiles.Select(row => row.Name));
        Assert.True(card.Profiles[0].IsApplied);
        Assert.False(card.Profiles[1].IsApplied);
        Assert.All(card.Profiles, row =>
        {
            Assert.False(row.CanApply);
            Assert.False(row.CanKeep);
            Assert.False(row.CanDelete);
            Assert.False(row.CanSetAtStart);
        });
        var asked = 0;
        card.AskDelete = _ =>
        {
            asked++;
            return Answer.Go;
        };
        Assert.True(card.DeleteProfileAsync("p-9c2e77a0d4415b66").IsCompletedSuccessfully);
        Assert.Equal(0, asked);

        // With no GPU selected there is no section at all.
        card.SetGpu(null);
        Assert.False(card.ShowProfiles);
        Assert.Empty(card.Profiles);
    }
}
