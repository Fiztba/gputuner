using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    /// <summary>Shown, and the card disabled, when the service does not know the tuning methods.</summary>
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
        if (result.Restored is not { IsEmpty: false } restored) return NothingToPutBack;
        return restored.GpuTempLimitMc is { } mc
            ? $"Put back: the GPU temperature limit is {Format.Degrees(mc)} again, as it was " +
              "before this app's first change."
            : "Put back: the values from before this app's first change are in force again.";
    }

    /// <summary>
    /// The result line after the service refused. <c>starting</c> and <c>busy</c> get the
    /// window's own sentences; every other refusal is given in the service's words.
    /// </summary>
    internal static string RefusedMessage(bool isApply, ServiceErrorException refusal)
    {
        var prefix = isApply ? "Not applied. " : "Not put back. ";
        return refusal switch
        {
            NotPermittedException => NotPermitted,
            ServiceNotElevatedException => prefix + NeedsInstalledService,
            _ when MainViewModel.RetryAfter(refusal.Code) is not null =>
                prefix + MainViewModel.WaitingMessage(refusal.Code) + " Nothing was changed.",
            _ => prefix + Format.Sentence(refusal.Message),
        };
    }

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

    /// <summary>What is applied and since when; empty when the service did not say.</summary>
    private static string DescribeApplied(TuningLoad? load)
    {
        if (load?.State is not { } state) return string.Empty;
        if (!load.IsApplied) return NothingApplied;

        var limit = state.Applied?.GpuTempLimitMc;
        var what = limit is { } mc ? "GPU temperature limit " + Format.Degrees(mc) : null;
        if (state.Applied is not { IsEmpty: false }) what = "values the service did not name";
        else if (state.Applied.HasOther)
        {
            what = what is null ? "values this window does not show" : what + " and values this window does not show";
        }

        var text = "Applied by this app: " + what;
        if (state.AppliedAtUnixS is not null) text += ", since " + Format.LocalTime(state.AppliedAtUnixS);
        text += ".";
        if (state.Before?.GpuTempLimitMc is { } before)
        {
            text += $" Put back returns the limit to {Format.Degrees(before)}, the value from before " +
                    "this app's first change.";
        }

        return text;
    }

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
