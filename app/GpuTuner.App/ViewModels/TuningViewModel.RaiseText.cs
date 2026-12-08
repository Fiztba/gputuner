using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words the Limits page says about a raise above the factory maximum (docs/ARCHITECTURE.md,
/// "Raising above factory, on the Limits page"): the one line beside Apply, the one line under the
/// page's title, the bar when something stands in the way, the one question, and the line under
/// the buttons for each step of the sequence. Numbers come from the service.
/// </summary>
public sealed partial class TuningViewModel
{
    /// <summary>Beside Apply while a moved slider stands above the maximum in force and a raise can begin.</summary>
    public const string RaiseReloadsNote = "Above the factory maximum: applying reloads the graphics driver.";

    // The question.

    internal const string RaiseTitle = "Raise the factory maximum?";

    internal const string RaiseGoLabel = "Raise and reload";

    internal const string ReloadWords =
        "The graphics driver reloads: the screen may go black for a few seconds, and a running game may close.";

    internal const string FirstTimeWords =
        "The first time takes about a minute: the change is checked on this GPU first, with two more reloads.";

    /// <summary>"The power limit goes to 250 W, above its factory maximum of 175 W."</summary>
    internal static string GoesToWords(LimitKind kind, long value, long factory)
    {
        var words = $"{kind.InSentence} goes to {kind.Show(value)}, above its factory maximum of {kind.Show(factory)}.";
        return char.ToUpperInvariant(words[0]) + words[1..];
    }

    /// <summary>
    /// A soft limit in the question's few words. The service's sentence, which has the numbers
    /// and can run to two hundred characters, is under "More details". A soft limit this window
    /// does not know never comes here: the sequence stops before the question.
    /// </summary>
    internal static string SoftLimitWords(OverrideWarningId id) => id switch
    {
        OverrideWarningId.AdapterRating => "This may be more than the power adapter can supply.",
        OverrideWarningId.FarAboveFactory => "The power maximum goes above 1.5 times its factory maximum.",
        OverrideWarningId.CurrentBeyondProportion => "A current maximum rises by more than the power maximum does.",
        _ => "The service warns of something else.",
    };

    /// <summary>
    /// The question before a raise: each moved limit, the reload, the first-time proof when it is
    /// needed, and each kind of soft limit the plan passes, once, in a few words. Under "More
    /// details": every soft limit in the service's sentence, the safety warning, what is written,
    /// how it is taken back, and what to do if the screen or Windows does not come back.
    /// </summary>
    internal static Question RaiseQuestion(
        IReadOnlyList<(LimitKind Kind, long Value, long Factory)> moved, bool proof,
        IReadOnlyList<OverrideWarning> warnings, OverridePlan plan, TelemetrySample? sample)
    {
        var lines = moved.Select(m => GoesToWords(m.Kind, m.Value, m.Factory)).ToList();
        lines.Add(ReloadWords);
        if (proof) lines.Add(FirstTimeWords);
        lines.AddRange(warnings.Select(w => w.Id).Distinct().Select(SoftLimitWords));
        var values = OverrideViewModel.ValuesOf(plan);
        var said = string.Join("\n", warnings.Select(w => Format.Sentence(w.Text)));
        var details = (said.Length > 0 ? said + "\n\n" : string.Empty) +
                      SafetyWarningWords + "\n\n" +
                      "Each maximum goes to its slider's end; the limits go where you moved them. Written to " +
                      "the driver's settings:" +
                      (values.Length > 0 ? "\n" + values : " what the service plans.") + "\n\n" +
                      OverrideViewModel.RestartsWith(sample) + "\n\n" +
                      "The raise starts on trial; Keep keeps it. \"Remove the raise...\" under Details takes it back.\n\n" +
                      OverrideViewModel.ScreenNotBack + " " + OverrideViewModel.WindowsNotBack;
        return new Question(RaiseTitle, lines, RaiseGoLabel) { Details = details, IsCaution = true };
    }

    // The line under the buttons while the sequence runs.

    internal const string CheckingRaiseLine = "Checking the raise...";

    internal const string AllowingLine = "Allowing the raise on this machine...";

    internal static string ProvingLine(int reload) =>
        $"Checking that the change works here (reload {reload} of 3)...";

    internal const string RaisingWithProofLine = "Raising the maximum (reload 3 of 3)...";

    internal const string RaisingLine = "Raising the maximum...";

    internal const string ApplyingLine = "Applying...";

    /// <summary>The line of a stop that left no words of its own.</summary>
    internal const string NotRaised = "The maximum was not raised.";

    internal const string RaiseDeclined = "Nothing was changed: you chose not to raise the maximum.";

    internal const string RaiseNotAsked = "Nothing was changed: the question could not be asked.";

    internal const string ChangedWhileAsked =
        "Nothing was changed: the connection, the GPU or its state changed while the question was open.";

    internal const string OtherWarningStop =
        "Not raised: the service names a soft limit this version of the window cannot acknowledge.";

    internal const string PlanChangedStop =
        "Not raised: after the check the service named a soft limit that was not asked about. Apply again to see it.";

    internal const string NotAppliedAfterRaise =
        "The maximum is raised, on trial, but the limits could not be applied: the limits were not read again in time. " +
        "Apply again.";

    /// <summary>A plan's blockers, in the service's words, as the line that stops the sequence.</summary>
    internal static string BlockedLine(IEnumerable<PlanBlocker> blockers) =>
        "Not raised: " + string.Join(" ", blockers.Select(b => Format.WithStop(b.Text)));

    // The line under the title while a raise is in force.

    /// <summary>
    /// "Maximums raised to 262 W, 283.0 A and 18.7 A.": the trial bar's title while the raise is on
    /// trial, the line under the page's title once it is kept; empty without values.
    /// </summary>
    internal static string RaisedWords(OverrideState state)
    {
        var parts = new List<string>();
        foreach (var role in new[] { PowerPolicyRole.TotalBoardPower, PowerPolicyRole.CoreRail, PowerPolicyRole.BoardInputCurrent })
        {
            var value = (state.Own?.Values ?? []).FirstOrDefault(v => v?.Touches is { Field: MapFieldKind.Maximum } t && t.Role == role);
            if (value?.Touches is not { } touched) continue;
            parts.Add(touched.Unit == PowerPolicyUnit.Milliwatt ? Format.LimitWatts(value.Value) : Format.Amperes(value.Value));
        }

        if (parts.Count == 0) return string.Empty;
        var lead = parts.Count == 1 ? "Maximum raised to " : "Maximums raised to ";
        return lead + LimitKinds.Join(parts) + ".";
    }

    // The bar while something stands in the way of a raise.

    internal const string ForeignTitle = "Another program's values are in the way";

    internal const string ForeignMessage =
        "GPUTuner raises nothing while they are in the driver's settings. Details, The raise, can remove them.";

    internal const string StateTitle = "The raise cannot start now";

    /// <summary>What stands in the way, for each state a raise cannot start from, as a user reads it.</summary>
    internal static string StateMessage(OverrideState state) => state.Status switch
    {
        OverrideStatus.OnTrial or OverrideStatus.Kept when state.Own?.Proof == true =>
            "An earlier check is still in the driver's settings. Details, The raise, can remove it.",
        OverrideStatus.Written =>
            "GPUTuner's values are written but not yet loaded by the graphics driver. Details, The raise, can reload or remove them.",
        OverrideStatus.RemovalPending =>
            "The driver still holds values that were removed, until it loads again. Details, The raise, can reload it.",
        OverrideStatus.RemovedExternally =>
            "Something else removed GPUTuner's values from the driver's settings. Details, The raise, says what to do.",
        OverrideStatus.Unknown =>
            "The service does not know what the driver holds on this GPU. Details, The raise, says more.",
        OverrideStatus.OnTrial or OverrideStatus.Kept =>
            "A raise is already in force. Details, The raise, can remove it.",
        _ => "The override is in a state this version of GPUTuner does not know. Details, The raise, says more.",
    };

    internal const string ReloadUnderWayMessage =
        "A reload of the graphics driver is under way. Details, The raise, says what came of it.";

    internal const string ImageTitle = "The factory values are needed first";

    internal const string ImageMessage =
        "The driver does not hand over this GPU's firmware image. Give it as a file to raise the maximum.";

    /// <summary>The trial bar's message while Keep is possible; while it waits, the bar says when it will be.</summary>
    internal const string RaiseTrialMessage = "Keep them once the GPU has run well.";
}
