using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    /// <summary>The muted line under the list of profiles: the rule for "Apply when Windows starts".</summary>
    public const string AtStartNote =
        "Only kept profiles are applied when Windows starts, and one that changes a clock only " +
        "after it passed the stability test. A start that did not survive two minutes turns it off.";

    /// <summary>The same on a PC with a battery, where a profile is marked for each power source.</summary>
    public const string AutomaticNote =
        "The marked profile is applied when Windows starts, and ten seconds after the PC is plugged in or unplugged. " +
        "It replaces what is applied. Where none is marked, a profile marked for the other source is put back. " +
        "Only kept profiles are applied, and one that changes a clock only after it passed the stability test. " +
        "If the PC goes down within two minutes of it, the profile is no longer applied automatically.";

    internal const string NoProfiles = "No profile is stored for this GPU model yet.";

    /// <summary>
    /// Under the name box while "Save as profile" is off for want of anything to store: the
    /// temperature limit cannot be set here, nothing is applied by this app, no slider was moved.
    /// </summary>
    internal const string NothingToSave = "Nothing to save yet: move a slider on the Limits page first.";

    /// <summary>The Profiles page's line before the profiles have been read.</summary>
    public const string ReadingProfiles = "Reading the profiles from the service.";

    /// <summary>The line under "No profiles yet": where one comes from.</summary>
    public const string HowToSave = "Set limits on the Limits page, then save them here under a name.";

    internal const string UnreadableProfiles =
        "The service's answer about profiles could not be read by this version of the window.";

    /// <summary>The refusal of a request that changes the stored profiles, for want of rights.</summary>
    internal const string ProfilesNotPermitted =
        "Not permitted: the service refused because this Windows account may not change " +
        "tuning. Only a member of this PC's Administrators group can save, keep, delete or " +
        "change a profile. Nothing was changed.";

    /// <summary>Added to the result line when the profile that was applied is now on trial.</summary>
    internal const string OnTrialHint = "It is on trial until you press Keep.";

    /// <summary>Said when a delete was confirmed but the profile can no longer be deleted.</summary>
    internal const string ChangedWhileAsking =
        "Not deleted. The list of profiles changed while the question was open, and the " +
        "profile cannot be deleted as it is now.";

    /// <summary>"the profile Quiet"; just "the profile" when the service gave it no name.</summary>
    internal static string ProfileNamed(string? name) =>
        string.IsNullOrWhiteSpace(name) ? "the profile" : "the profile " + name;

    private static string TheProfile(string? name) => "T" + ProfileNamed(name)[1..];

    internal const string DeleteLabel = "Delete";

    /// <summary>The one short line of the question, for the profile applied at the start of Windows.</summary>
    internal const string StartsWithoutProfile = "Windows then starts without a profile.";

    /// <summary>The same on a PC with a battery.</summary>
    internal const string NotAutomaticAnyMore = "It is then no longer applied automatically.";

    /// <summary>The one question asked before a profile is deleted: its name, and what it costs at the start of Windows.</summary>
    internal static Question DeleteQuestion(string? name, bool atStart, bool hasBattery = false) => new(
        string.IsNullOrWhiteSpace(name) ? "Delete the profile?" : $"Delete the profile \"{name}\"?",
        !atStart ? [] : hasBattery ? [NotAutomaticAnyMore] : [StartsWithoutProfile],
        DeleteLabel);

    /// <summary>What a profile sets, as a line of its row.</summary>
    internal static string DescribeProfileValues(TuningValues? values) => DescribeProfileValues(values, null);

    /// <summary>
    /// What a profile sets, as a line of its row, with each value above its control's factory
    /// maximum on the selected GPU (<paramref name="controls"/>) marked as such.
    /// </summary>
    internal static string DescribeProfileValues(TuningValues? values, Func<ControlId, ControlInfo?>? controls) =>
        DescribeValues(values, controls) is { } what ? char.ToUpperInvariant(what[0]) + what[1..] : "Sets no value";

    /// <summary>
    /// What a profile sets, short, for its row on the main level: "Temperature 80 °C · Power
    /// 145 W". Values of a newer service are not named here; the full line in Details names them.
    /// The V/F curve is said as its shape on the selected GPU's curve (<paramref name="controls"/>).
    /// </summary>
    internal static string ShortProfileValues(TuningValues? values, Func<ControlId, ControlInfo?>? controls = null)
    {
        var parts = LimitValues.Known(values).Select(v => ShortName(v.Kind) + " " + v.Kind.Show(v.Value)).ToList();
        if (VfText.Heading(LimitValues.VfCurve(values), controls?.Invoke(ControlId.VfCurve)) is { } vf) parts.Add(vf);
        if (FanText.Heading(LimitValues.Fans(values)) is { } fans) parts.Add(fans);
        if (parts.Count == 0) return LimitValues.IsEmpty(values) ? "Sets no value" : "Values this window does not show";
        return string.Join(" · ", parts);
    }

    /// <summary>A limit's name in a word or two, where its unit and its row say the rest.</summary>
    private static string ShortName(LimitKind kind) => kind.Id switch
    {
        ControlId.GpuTempLimit => "Temperature",
        ControlId.PowerLimit => "Power",
        ControlId.CoreRailCurrentLimit => "Core current",
        ControlId.InputCurrentLimit => "Input current",
        ControlId.MemoryRailCurrentLimit => "Memory current",
        ControlId.PlatformEnvelope => "Platform budget",
        _ => kind.Heading,
    };

    /// <summary>
    /// The line in a profile's details when a value above its factory maximum needs the window run
    /// as administrator: to apply it by itself, and until it is kept to apply it at all.
    /// </summary>
    internal static string RaisedProfileNeedsElevation((LimitKind Kind, long Value, long? Max) raised, bool toApply) =>
        "It holds " + AboveWords(raised.Kind, raised.Value, raised.Max) + ". " + (toApply
            ? "Until it is kept, applying it needs the window to run as administrator."
            : "Switching it to apply automatically needs the window to run as administrator.");

    /// <summary>
    /// A profile's state in plain words, followed by the service's sentence about it where it
    /// gave one. A failed or suspect profile that comes without a sentence gets the window's
    /// own short reason, so that neither word stands alone.
    /// </summary>
    internal static string DescribeProfileState(Profile profile)
    {
        var (words, reason) = profile.State switch
        {
            // Its trial was put back, or its values were tested by hand.
            ProfileState.Untested when profile.Tests?.Stability?.Outcome == TestOutcome.Passed =>
                ("Not kept yet", null),
            ProfileState.Untested => ("Not tried yet", null),
            ProfileState.OnTrial => ("On trial", "applied, and not yet kept"),
            ProfileState.Kept => ("Kept", null),
            ProfileState.Failed =>
                ("Failed", "the machine or the driver went down, or its values were dropped, while it was on trial"),
            ProfileState.Suspect => ("Suspect", "it has to be applied and kept again by hand"),
            _ => ("In a state this version of the window does not know", (string?)null),
        };
        if (!string.IsNullOrWhiteSpace(profile.StateDetail)) reason = profile.StateDetail;
        return reason is null ? words + "." : words + ": " + Format.WithStop(reason);
    }

    /// <summary>The note under the "Profiles" heading, and whether it says the section cannot work.</summary>
    private static (string Note, bool IsCaution) DescribeProfiles(ProfilesLoad? profiles, bool anyListed) =>
        profiles?.Kind switch
        {
            null => (string.Empty, false),
            ProfilesLoadKind.OlderService => (OlderService, true),
            ProfilesLoadKind.Unreadable =>
                ("Profiles could not be read from the service. " + (profiles.Problem ?? UnreadableProfiles), true),
            _ => (anyListed ? string.Empty : NoProfiles, false),
        };

    /// <summary>The result line after the service applied a profile that sets the temperature limit alone.</summary>
    internal static string ProfileAppliedMessage(string? name, ApplyResult result) =>
        ProfileAppliedMessage(name, result, [LimitKinds.Temp]);

    /// <summary>
    /// The result line after the service applied a profile: each of <paramref name="sent"/>,
    /// the controls the profile sets, with the value the service read back.
    /// </summary>
    internal static string ProfileAppliedMessage(
        string? name, ApplyResult result, IReadOnlyList<LimitKind> sent, ControlInfo? curve = null) =>
        AppliedWords($"Applied {ProfileNamed(name)} and read back", result, sent, curve);

    /// <summary>The result line after the service marked the applied profile as kept.</summary>
    internal static string ProfileKeptMessage(string? name, KeepResult result) =>
        $"Kept {ProfileNamed(result?.Profile?.Name ?? name)}: it is no longer on trial.";

    /// <summary>In the row of a profile that failed with a raised core clock.</summary>
    public const string LowerText = "Lower by 30 MHz";

    internal const long LowerByKhz = 30_000;

    /// <summary>The result line after the service stored a profile with a lower core clock.</summary>
    internal static string ProfileLoweredMessage(string? name, PutProfileResult result) =>
        $"Lowered {ProfileNamed(result?.Profile?.Name ?? name)}: "
        + $"{DescribeValues(result?.Profile?.Values, null) ?? "its core clock is 30 MHz lower"}.";

    /// <summary>The result line after the service stored a new profile, in the words of what it stored.</summary>
    internal static string ProfileSavedMessage(
        string? name, PutProfileResult result, ControlInfo? curve = null)
    {
        var text = "Saved " + ProfileNamed(result?.Profile?.Name ?? name);
        return DescribeValues(result?.Profile?.Values, null, curve) is { } what ? text + ": " + what + "." : text + ".";
    }

    /// <summary>The result line after the service deleted a profile.</summary>
    internal static string ProfileDeletedMessage(string? name) => $"Deleted {ProfileNamed(name)}.";

    /// <summary>The result line for an answer to a delete that says the profile was not deleted.</summary>
    internal static string ProfileNotDeletedMessage(string? name) =>
        $"Not deleted. The service answered that it did not delete {ProfileNamed(name)}.";

    /// <summary>
    /// The result line after the service stored a change of a mark. It says what the service stored,
    /// which is what counts, and that only a kept profile is applied by itself.
    /// <paramref name="asked"/> stands in where the service's answer does not name the profile;
    /// <paramref name="when"/> says which mark, and <paramref name="of"/> reads it.
    /// </summary>
    internal static string AtStartMessage(
        string? name, PutProfileResult result, bool asked, string when = "when Windows starts", Func<Automatic, bool>? of = null)
    {
        var stored = result?.Profile;
        var profile = TheProfile(stored?.Name ?? name);
        var marked = stored?.Automatic is { } marks ? of?.Invoke(marks) ?? marks.Any : asked;
        if (!marked) return $"{profile} is no longer applied {when}.";
        return stored?.State == ProfileState.Kept
            ? $"{profile} is applied {when} from now on."
            : $"{profile} is marked to be applied {when}. That happens only once it is kept.";
    }

    /// <summary>The line for a request about a profile that the service did not answer in time.</summary>
    private static string ProfileOutcomeUnknown(string whether) =>
        "The GPUTuner service did not answer in time, so it is not known whether " + whether +
        ". Reconnecting to read what the service holds.";

    /// <summary>The line for a request about a profile whose connection was lost before the answer.</summary>
    private static string ProfileConnectionLost(string whether) =>
        "The connection to the GPUTuner service was lost before it answered, so it is not " +
        "known whether " + whether + ". The window reads what the service holds when it reconnects.";
}
