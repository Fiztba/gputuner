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
        "The temperature limit can only be lowered from the machine's own value, never raised.";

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
        "The GPUTuner service did not answer in time, so it is not known whether the limits " +
        "were changed. Reconnecting to read what is applied.";

    internal const string ConnectionLost =
        "The connection to the GPUTuner service was lost before it answered, so it is not " +
        "known whether the limits were changed. The window reads what is applied when it " +
        "reconnects.";

    internal const string ThenSilent =
        "The service then stopped answering; reconnecting to read what is applied.";

    internal const string UnreadableAnswer =
        "The service's answer about tuning could not be read by this version of the window.";

    internal const string WrongGpuAnswer =
        "The service answered about a different GPU than the one it was asked about.";

    internal const string UnreadableResult =
        "The service answered, but this version of the window cannot read what it did.";

    /// <summary>The result line after an apply of the temperature limit alone that the service carried out.</summary>
    internal static string AppliedMessage(ApplyResult result) => AppliedMessage(result, [LimitKinds.Temp]);

    /// <summary>
    /// The result line after an apply the service carried out: every control that was sent,
    /// with the value the service read back; which of them were confirmed for the first time;
    /// and what stays applied from before.
    /// </summary>
    internal static string AppliedMessage(
        ApplyResult result, IReadOnlyList<LimitKind> sent, ControlInfo? curve = null) =>
        AppliedWords("Applied and read back", result, sent, curve);

    /// <summary>
    /// The result line after a put back the service carried out. <paramref name="curve"/> is the
    /// GPU's control <c>vf_curve</c>, whose curve and step say the shape of the offsets put back.
    /// </summary>
    internal static string RestoredMessage(RevertResult result, ControlInfo? curve = null)
    {
        if (result.Restored is not { } restored || LimitValues.IsEmpty(restored))
        {
            // "Nothing was applied" is not for the window to say while the service does not know.
            return result.State is { Status: TuningStatus.Unknown } ? NothingPutBackStillUnknown : NothingToPutBack;
        }

        var known = LimitValues.Known(restored);
        var parts = known.Select(v => $"{v.Kind.InSentence} is {v.Kind.Show(v.Value)}").ToList();
        var vf = VfText.Again(LimitValues.VfCurve(restored), curve);
        if (vf is not null) parts.Add(vf);
        // The fans are handed back to the driver by every put back: said as what was written.
        if (FanText.Again(LimitValues.Fans(restored)) is { } fans) parts.Add(fans);
        if (parts.Count == 0) return "Put back: the values from before this app's first change are in force again.";
        var what = LimitKinds.Join(parts);
        // One thing put back is "as it was"; the fans alone are "as they were".
        return parts.Count == 1 && (known.Count == 1 || vf is not null)
            ? $"Put back: {what} again, as it was before this app's first change."
            : $"Put back: {what} again, as they were before this app's first change.";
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
    /// <paramref name="notPermitted"/> is the sentence for an account that may not tune; null
    /// gives that refusal in the service's words too, for a request beyond factory limits,
    /// where the service says what it needs.
    /// </summary>
    internal static string RefusedMessage(string prefix, string? notPermitted, ServiceErrorException refusal) =>
        refusal switch
        {
            NotPermittedException when notPermitted is not null => notPermitted,
            ServiceNotElevatedException => prefix + NeedsInstalledService,
            _ when MainViewModel.RetryAfter(refusal.Code) is not null =>
                prefix + MainViewModel.WaitingMessage(refusal.Code, refusal.Message) + " Nothing was changed.",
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
        var before = LimitValues.Known(state.Before);
        if (before is [{ Kind: var only, Value: var value }] && only == LimitKinds.Temp)
        {
            text += $" Put back returns the limit to {Format.Degrees(value)}, the value from before " +
                    "this app's first change.";
        }
        else if (before.Count == 1)
        {
            text += $" Put back returns {before[0].Kind.InSentence} to {before[0].Kind.Show(before[0].Value)}, " +
                    "the value from before this app's first change.";
        }
        else if (before.Count > 1)
        {
            text += " Put back returns " +
                    LimitKinds.Join(before.Select(v => $"{v.Kind.InSentence} to {v.Kind.Show(v.Value)}").ToList()) +
                    ", the values from before this app's first change.";
        }

        return text;
    }

    /// <summary>
    /// What a set of values sets, as it is said inside a sentence; null when it names nothing.
    /// Values of a newer service that this window cannot show are at least mentioned.
    /// </summary>
    internal static string? DescribeValues(TuningValues? values) => DescribeValues(values, null);

    /// <summary>
    /// The same, with every value above its control's factory maximum marked as such, as the
    /// selected GPU's <paramref name="controls"/> give that maximum: "power limit 145 W (above
    /// the factory maximum of 140 W)".
    /// </summary>
    /// <remarks>
    /// The V/F curve is said as its shape: a shape as itself, points as the shape they make on
    /// the curve of the control <paramref name="curve"/>, else on the curve the controls give;
    /// without either, as an offset or as changed points.
    /// </remarks>
    internal static string? DescribeValues(
        TuningValues? values, Func<ControlId, ControlInfo?>? controls, ControlInfo? curve = null)
    {
        curve ??= controls?.Invoke(ControlId.VfCurve);
        if (LimitValues.IsEmpty(values)) return null;
        var parts = LimitValues.Known(values).Select(v =>
        {
            var text = v.Kind.Name + " " + v.Kind.Show(v.Value);
            if (!v.Kind.Raisable || controls is null) return text;
            return controls(v.Kind.Id)?.Max is { } max
                ? v.Value > max ? text + $" (above the factory maximum of {v.Kind.Show(max)})" : text
                : text + " (its factory maximum is not known here)";
        }).ToList();
        // The V/F curve as its shape, told from the GPU's curve where the controls give it.
        if (VfText.InList(LimitValues.VfCurve(values), curve) is { } vf) parts.Add(vf);
        // The fans are written last, as the service writes them.
        if (FanText.InList(LimitValues.Fans(values)) is { } fans) parts.Add(fans);
        var known = parts.Count == 0 ? null : string.Join(", ", parts);
        if (!LimitValues.HasUnknown(values)) return known;
        return known is null ? "values this window does not show" : known + " and values this window does not show";
    }

    /// <summary>
    /// Where the applied values came from: nothing for values named by hand; otherwise the
    /// profile, by its name where the list has it, and whether the service applied it by
    /// itself when it started.
    /// </summary>
    private static string DescribeSource(TuningState state, ProfilesLoad? profiles)
    {
        var itself = state.Source switch
        {
            TuningSource.StartUp => " at start-up,",
            TuningSource.PluggedIn => " when plugged in,",
            TuningSource.OnBattery => " on battery,",
            TuningSource.AfterUpdate => " after an update,",
            _ => string.Empty,
        };
        if (itself.Length == 0 && state.Source != TuningSource.Profile && state.Profile is null) return string.Empty;
        var profile = profiles?.Find(state.Profile) is { } known ? ProfileNamed(known.Name) : "a profile";
        return itself + " from " + profile;
    }

    /// <summary>
    /// The line for a state the service does not know. Its reason is the detail of the newest
    /// incident; a service that gives none is said to have given none.
    /// </summary>
    internal static string UnknownApplied(TuningState state) =>
        "It is not known what this app has applied on this GPU: " +
        Format.WithStop(state.LastIncident?.Detail) +
        " Nothing more is applied here until that is settled.";

    private string DescribeIncident(TuningIncident? incident)
    {
        if (incident is null) return string.Empty;
        if (incident.Kind == TuningIncidentKind.SetAside) return SetAsideLine(incident, Elevated());
        var detail = !string.IsNullOrWhiteSpace(incident.Detail) ? Format.WithStop(incident.Detail)
            : incident.Kind == TuningIncidentKind.Dropped
                ? "what this app had applied was dropped: the driver was reset or another program changed it."
                : "the service recorded an incident without a description.";
        return $"Last incident, {Format.LocalTime(incident.AtUnixS)}: {detail}";
    }
}
