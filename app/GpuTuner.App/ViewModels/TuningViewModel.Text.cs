using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    /// <summary>
    /// Shown when the installed service does not know what the card needs. Without the tuning
    /// methods the whole card is off; without the profile methods only the profile section
    /// shows this line, and the temperature limit keeps working.
    /// </summary>
    public const string OlderService =
        "The installed service is older than this window. Run gputuner service install again " +
        "from an administrator terminal.";

    /// <summary>The muted line under the slider (hard rule 6).</summary>
    public const string ReduceOnlyNote =
        "The limit can only be lowered from the machine's own value, never raised.";

    /// <summary>The note on an unverified control when the service sends none of its own.</summary>
    internal const string FirstChangeIsATest =
        "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
        "read back and can be put back.";

    internal const string FirstConfirmed = "This is the first confirmed change on this GPU and driver.";

    internal const string NothingApplied = "Nothing is applied by this app.";

    internal const string NothingToPutBack = "Nothing was applied by this app, so nothing was changed.";

    internal const string NothingPutBackStillUnknown =
        "The service put nothing back, and it still does not know what this app has applied.";

    internal const string NoControl = "The service lists no temperature limit that can be set on this GPU.";

    internal const string NoUsableRange =
        "The service reported no range for this limit that the window can offer in whole " +
        "degrees, so it cannot be changed here.";

    internal const string NotReduceOnly =
        "The service does not mark this limit as one that can only be lowered, so the window " +
        "does not offer to change it.";

    internal const string NotPermitted =
        "Not permitted: the service refused because this Windows account may not change " +
        "tuning. Only a member of this PC's Administrators group can apply or put back a " +
        "value. Nothing was changed.";

    internal const string NeedsInstalledService =
        "Tuning needs the installed GPUTuner service: run gputuner service install from an " +
        "administrator terminal. Nothing was changed.";

    internal const string OutcomeUnknown =
        "The GPUTuner service did not answer in time, so it is not known whether the limit " +
        "was changed. Reconnecting to read what is applied.";

    internal const string ConnectionLost =
        "The connection to the GPUTuner service was lost before it answered, so it is not " +
        "known whether the limit was changed. The window reads what is applied when it " +
        "reconnects.";

    internal const string ThenSilent =
        "The service then stopped answering; reconnecting to read what is applied.";

    internal const string UnreadableAnswer =
        "The service's answer about tuning could not be read by this version of the window.";

    internal const string WrongGpuAnswer =
        "The service answered about a different GPU than the one it was asked about.";

    internal const string UnreadableResult =
        "The service answered, but this version of the window cannot read what it did.";

    /// <summary>The result line after an apply the service carried out.</summary>
    internal static string AppliedMessage(ApplyResult result)
    {
        var text = result.State?.Applied?.GpuTempLimitMc is { } mc
            ? $"Applied and read back: the GPU temperature limit is now {Format.Degrees(mc)}."
            : "Applied and read back.";
        return (result.FirstConfirmed ?? []).Contains(ControlId.GpuTempLimit)
            ? text + " " + FirstConfirmed
            : text;
    }

    /// <summary>The result line after a put back the service carried out.</summary>
    internal static string RestoredMessage(RevertResult result)
    {
        if (result.Restored is not { IsEmpty: false } restored)
        {
            // "Nothing was applied" is not for the window to say while the service does not know.
            return result.State is { Status: TuningStatus.Unknown } ? NothingPutBackStillUnknown : NothingToPutBack;
        }

        return restored.GpuTempLimitMc is { } mc
            ? $"Put back: the GPU temperature limit is {Format.Degrees(mc)} again, as it was " +
              "before this app's first change."
            : "Put back: the values from before this app's first change are in force again.";
    }

    /// <summary>
    /// The result line after the service refused an Apply or a Put back. <c>starting</c> and
    /// <c>busy</c> get the window's own sentences; every other refusal is given in the
    /// service's words.
    /// </summary>
    internal static string RefusedMessage(bool isApply, ServiceErrorException refusal) =>
        RefusedMessage(isApply ? "Not applied. " : "Not put back. ", NotPermitted, refusal);

    /// <summary>
    /// The result line after the service refused any request of the card.
    /// <paramref name="prefix"/> says what did not happen ("Not saved. ");
    /// <paramref name="notPermitted"/> is the sentence for an account that may not tune.
    /// </summary>
    internal static string RefusedMessage(string prefix, string notPermitted, ServiceErrorException refusal) =>
        refusal switch
        {
            NotPermittedException => notPermitted,
            ServiceNotElevatedException => prefix + NeedsInstalledService,
            _ when MainViewModel.RetryAfter(refusal.Code) is not null =>
                prefix + MainViewModel.WaitingMessage(refusal.Code) + " Nothing was changed.",
            _ => prefix + Format.Sentence(refusal.Message),
        };

    /// <summary>The note under the heading, and whether it says that the card cannot work.</summary>
    private static (string Note, bool IsCaution) DescribeState(TuningLoad? load, ControlInfo? control, bool hasRange)
    {
        if (load is null) return (string.Empty, false);
        if (load.Kind == TuningLoadKind.OlderService) return (OlderService, true);
        if (load.Kind == TuningLoadKind.Unreadable)
        {
            return ("Tuning could not be read from the service. " + (load.Problem ?? UnreadableAnswer), true);
        }

        if (control is null) return (NoControl, false);
        var note = string.IsNullOrWhiteSpace(control.Note) ? null : Format.Sentence(control.Note);
        // The service gives the reason of an unavailable control as its reason and that of a
        // read-only one as its note. Either is taken from wherever it is.
        var why = !string.IsNullOrWhiteSpace(control.Reason) ? Format.WithStop(control.Reason)
            : !string.IsNullOrWhiteSpace(control.Note) ? Format.WithStop(control.Note)
            : null;
        return control.State switch
        {
            CapabilityState.Unavailable =>
                (why is null ? "Not available on this GPU." : "Not available on this GPU: " + why, false),
            CapabilityState.ReadOnly =>
                ("Read-only: " + (why ?? "the service has not confirmed that this limit can be changed here."),
                    false),
            _ when !control.ReduceOnly => (NotReduceOnly, true),
            _ when !hasRange => (NoUsableRange, true),
            CapabilityState.Unverified => (note ?? FirstChangeIsATest, false),
            _ => (note ?? string.Empty, false),
        };
    }

    /// <summary>
    /// What is applied, where it came from and since when; that nothing is; or that the service
    /// does not know, with its reason. Empty when the service did not say.
    /// <paramref name="profiles"/> gives the name of the profile the state names.
    /// </summary>
    private static string DescribeApplied(TuningLoad? load, ProfilesLoad? profiles)
    {
        if (load?.State is not { } state) return string.Empty;
        if (load.IsUnknown) return UnknownApplied(state);
        if (!load.IsApplied) return NothingApplied;

        var what = DescribeValues(state.Applied) ?? "values the service did not name";
        var text = "Applied by this app" + DescribeSource(state, profiles) + ": " + what;
        if (state.AppliedAtUnixS is not null) text += ", since " + Format.LocalTime(state.AppliedAtUnixS);
        text += ".";
        if (state.Before?.GpuTempLimitMc is { } before)
        {
            text += $" Put back returns the limit to {Format.Degrees(before)}, the value from before " +
                    "this app's first change.";
        }

        return text;
    }

    /// <summary>
    /// What a set of values sets, as it is said inside a sentence; null when it names nothing.
    /// Values of a newer service that this window cannot show are at least mentioned.
    /// </summary>
    internal static string? DescribeValues(TuningValues? values)
    {
        if (values is not { IsEmpty: false }) return null;
        var limit = values.GpuTempLimitMc is { } mc ? "GPU temperature limit " + Format.Degrees(mc) : null;
        if (!values.HasOther) return limit;
        return limit is null ? "values this window does not show" : limit + " and values this window does not show";
    }

    /// <summary>
    /// Where the applied values came from: nothing for values named by hand; otherwise the
    /// profile, by its name where the list has it, and whether the service applied it by
    /// itself when it started.
    /// </summary>
    private static string DescribeSource(TuningState state, ProfilesLoad? profiles)
    {
        var atStart = state.Source == TuningSource.StartUp;
        if (!atStart && state.Source != TuningSource.Profile && state.Profile is null) return string.Empty;
        var profile = profiles?.Find(state.Profile) is { } known ? ProfileNamed(known.Name) : "a profile";
        return atStart ? " at start-up, from " + profile : " from " + profile;
    }

    /// <summary>
    /// The line for a state the service does not know. Its reason is the detail of the newest
    /// incident; a service that gives none is said to have given none.
    /// </summary>
    internal static string UnknownApplied(TuningState state) =>
        "It is not known what this app has applied on this GPU: " +
        Format.WithStop(state.LastIncident?.Detail) +
        " Nothing more is applied here until that is settled.";

    private static string DescribeIncident(TuningIncident? incident)
    {
        if (incident is null) return string.Empty;
        var detail = !string.IsNullOrWhiteSpace(incident.Detail) ? Format.WithStop(incident.Detail)
            : incident.Kind == TuningIncidentKind.Dropped
                ? "what this app had applied was dropped: the driver was reset or another program changed it."
                : "the service recorded an incident without a description.";
        return $"Last incident, {Format.LocalTime(incident.AtUnixS)}: {detail}";
    }
}
