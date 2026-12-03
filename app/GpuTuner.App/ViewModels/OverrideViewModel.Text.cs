using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the "Beyond factory limits" page. The meaning is the contract's ("In force",
/// "At start", "If the machine does not come back") and the command line's (ceiling/text.rs);
/// numbers come from the service.
/// </summary>
public sealed partial class OverrideViewModel
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    internal const string Title = "Beyond factory limits";

    internal const string SelectionNote =
        "This page is about the GPU selected on the dashboard. To see another GPU, select it there.";

    internal const string AdminLine =
        "Everything on this page can be read. Changing anything here needs the window to run as " +
        "administrator.";

    internal const string AdminRefusedLine =
        "The service refused a change on this page because the window does not run as " +
        "administrator. Changing anything here needs the window to run as administrator.";

    internal const string OlderService =
        "The installed service is older than this window, so this page cannot be shown. Run " +
        "gputuner service install again from an administrator terminal.";

    internal const string ForeignOlderService =
        "The installed service is older than this window and cannot remove another program's " +
        "values. Run gputuner service install again from an administrator terminal.";

    internal const string NotConnected = "Not connected to the GPUTuner service.";

    internal const string ReadingNow = "Reading the override's state from the service.";

    internal const string OldState = "What is shown is from an earlier reading and may be out of date.";

    internal const string ReadFailed = "The override's state could not be read. ";

    internal const string UnreadableAnswer =
        "The service's answer about the override could not be read by this version of the window.";

    internal const string WrongGpu = "The service answered about a different GPU than the one it was asked about.";

    internal const string NoAnswer =
        "The GPUTuner service did not answer in time, so the override's state could not be read. Reconnecting.";

    internal const string ConnectionLost =
        "The connection to the GPUTuner service was lost before it answered, so the override's " +
        "state could not be read.";

    internal const string NoGpu = "No GPU is selected.";

    // State.

    internal const string UnconfirmedNote =
        "Not confirmed by the driver: a value in the GPU's driver settings covers that field, so " +
        "the driver could not be seen to report the factory value; only the firmware image vouches for it.";

    internal const string NoImage = "No firmware image has been given to the service for this GPU.";

    internal const string KeyEmpty = "There are no override values in the driver's settings for this GPU.";

    internal const string ForeignNote =
        "Another program's values are in the driver's settings. GPUTuner writes nothing while " +
        "they are there. Where that program has its own way of going back to the factory values, " +
        "that way is the better one.";

    internal const string RemoveForeignLabel = "Remove the other program's values...";

    // Raise a ceiling.

    internal const string RaiseNote =
        "Each ceiling is optional; leave a box empty to keep its factory maximum. Checking a " +
        "request writes nothing.";

    internal const string NoInputs =
        "Without a map of the factory values no ceiling can be raised on this GPU.";

    internal const string CheckLabel = "Check this request";

    internal const string WriteLabel = "Write to the driver's settings...";

    internal const string ProofLabel = "Run the proof...";

    internal const string ProofSuggested =
        "No proof has passed on this GPU yet. Run the proof first: it raises nothing, and shows " +
        "that the driver takes this app's values.";

    internal const string OtherWarning =
        "The plan carries a warning this version of the window cannot acknowledge, so it cannot " +
        "be written from here.";

    internal const string Declined = "Nothing was written: you chose not to go on.";

    /// <summary>Every question was answered, and the state they were about had changed meanwhile.</summary>
    internal const string ChangedWhileAskedWrite =
        "Nothing was written: the connection to the GPUTuner service, the GPU shown or the plan changed " +
        "while the questions were open. Check the request again.";

    internal const string ChangedWhileAskedRemove =
        "Nothing was removed: the connection to the GPUTuner service, the GPU shown or the override's " +
        "state changed while the question was open.";

    internal const string ChangedWhileAskedForeign =
        "Nothing was removed: the connection to the GPUTuner service, the GPU shown or the values in the " +
        "driver's settings changed while the question was open.";

    internal const string ChangedWhileAskedAllow =
        "Not changed: the connection to the GPUTuner service changed while the question was open.";

    internal const string PlanChanged =
        "The plan changed since it was checked: the service named a warning that was not " +
        "confirmed. The new plan is shown above. Nothing was written.";

    // Keep and remove.

    internal const string KeepLabel = "Keep";

    /// <summary>
    /// Inside the two minutes after a reload whose check passed at once: when Keep becomes
    /// available, as the time of day here (the service names the seconds left; the page adds them
    /// to when it got the state).
    /// </summary>
    internal static string KeepAvailableText(DateTimeOffset at) =>
        "Keep becomes available at " +
        at.ToLocalTime().ToString("HH:mm:ss", System.Globalization.CultureInfo.InvariantCulture) +
        ", once the two minutes after the reload of the graphics driver are over.";

    internal const string RemoveLabel = "Remove...";

    // Allow unvalidated overrides.

    internal const string AllowLabel = "Allow ceilings that have not been validated (this machine)";

    internal const string AllowOnText =
        "On: a power ceiling may be raised on this machine although no validation of it exists " +
        "yet. Switching it off leaves an override already written alone.";

    internal const string AllowOffText =
        "Off: no power ceiling can be raised on this machine while it is off. The proof needs no switch.";

    internal const string AllowUnknownText =
        "Whether this is on is not known: the machine settings could not be read.";

    internal const string AllowQuestion =
        "Allow power ceilings that have not been validated on this machine?\n\n" +
        "Validation, a thermal soak that shows a ceiling is safe on this machine, does not " +
        "exist yet. Without this switch no ceiling can be raised here; with it, a ceiling may " +
        "be raised although nothing has validated it. It is a setting of the machine, not of a " +
        "user, and it stays on until it is switched off.";

    // Outcomes.

    internal const string NotPermittedPrefix = "Needs administrator: ";

    internal const string UnreadableResult =
        "The service answered, but this version of the window cannot read what it did.";

    internal const string WhatHoldsNow = "What holds now is shown above.";

    internal const string ThenSilent = "The service then stopped answering; reconnecting to read what holds.";

    /// <summary>The words for a value in a policy's unit, exactly; a unit this window does not know is shown raw.</summary>
    internal static string InUnit(PowerPolicyUnit unit, long value) => unit switch
    {
        PowerPolicyUnit.Milliwatt => Format.WattsExact(value),
        PowerPolicyUnit.Milliampere => Format.Amperes(value),
        _ => value.ToString(Inv) + " (unit not known)",
    };

    /// <summary>A policy's role in words, inside a sentence.</summary>
    internal static string RoleWords(PowerPolicyRole role, long index) => role switch
    {
        PowerPolicyRole.TotalBoardPower => "total board power",
        PowerPolicyRole.BoardInputCurrent => "board input current",
        PowerPolicyRole.CoreRail => "core rail",
        PowerPolicyRole.MemoryRail => "memory rail",
        _ => "policy " + index.ToString(Inv),
    };

    internal static string FieldWords(MapFieldKind field) => field switch
    {
        MapFieldKind.Minimum => "minimum",
        MapFieldKind.Default => "default",
        MapFieldKind.Maximum => "maximum",
        _ => "a field this window does not know",
    };

    /// <summary>"total board power maximum": the field a value replaces.</summary>
    internal static string TouchedWords(TouchedField touched) =>
        RoleWords(touched.Role, touched.Policy) + " " + FieldWords(touched.Field);

    private static string Capital(string text) =>
        text.Length == 0 ? text : char.ToUpperInvariant(text[0]) + text[1..];

    /// <summary>
    /// What this app has done about the override on this GPU, in one or two sentences, for
    /// every status: <see cref="OverrideStatus.Other"/> included.
    /// </summary>
    internal static string StatusText(OverrideState state)
    {
        var proof = state.Own?.Proof == true;
        var reloading = state.ReloadBegunAtUnixS is not null;
        return state.Status switch
        {
            OverrideStatus.None => "GPUTuner has written no override on this GPU.",
            // While a reload is under way its own line says so; nothing is advised.
            OverrideStatus.Written when reloading =>
                "Written: GPUTuner's values are in the driver's settings exactly as it wrote them, and the " +
                "graphics driver is being reloaded to load them.",
            OverrideStatus.RemovalPending when reloading && state.ForeignRemoved is not null =>
                "Removal pending: GPUTuner has deleted another program's values, and the graphics driver is " +
                "being reloaded to let go of what it loaded from them.",
            OverrideStatus.RemovalPending when reloading =>
                "Removal pending: GPUTuner has deleted its values, and the graphics driver is being reloaded " +
                "to let go of them.",
            OverrideStatus.Written when state.Own is { RestartNeeded: false } =>
                "Written: GPUTuner's values are in the driver's settings, and Windows has been " +
                "restarted since. The service checks what the driver reports a few minutes after it " +
                "started, and removes the values by itself if that is not exactly the planned change.",
            OverrideStatus.Written =>
                "Written: GPUTuner's values are in the driver's settings exactly as it wrote them, " +
                "but nothing has changed for the GPU yet: the driver reads them only when it loads. " +
                "The driver has to load again for them to take effect: reload it now with " +
                "\"Reload the graphics driver now...\" on this page, or restart Windows.",
            OverrideStatus.RemovalPending when state.ForeignRemoved is not null =>
                "Removal pending: GPUTuner has deleted values another program wrote, but the driver keeps " +
                "what it loaded from them until it loads again, and GPUTuner writes no override before " +
                "that. Reload it now with \"Reload the graphics driver now...\" on this page, or restart Windows.",
            OverrideStatus.RemovalPending =>
                "Removal pending: GPUTuner has deleted its values, but the driver keeps the maximum " +
                "it loaded until it loads again. To be back at the factory values, reload it now with " +
                "\"Reload the graphics driver now...\" on this page, or restart Windows.",
            OverrideStatus.OnTrial when proof =>
                "The proof passed: once the driver had loaded it, it reported exactly the planned " +
                "change and no other. The proof raises nothing and cannot be kept; it has done its " +
                "work. Remove takes it back: the driver lets go of it when it loads again, at once " +
                "with a reload or at the next restart of Windows.",
            OverrideStatus.OnTrial =>
                "On trial: the check after the driver loaded passed, the driver reports exactly the " +
                "raised maximum and no other change. The service holds the power limit at the factory " +
                "maximum until a higher limit is applied on the dashboard. Keep it once you are " +
                "satisfied with it, or remove it.",
            OverrideStatus.Kept =>
                "Kept: the raised ceiling passed its check and was kept after its trial. The service " +
                "holds the power limit at the factory maximum unless a higher limit is applied on the dashboard.",
            OverrideStatus.Ineffective =>
                "Ineffective: the service removed GPUTuner's values, because after the driver loaded " +
                "them the maximum they set did not move. The override does not work on this machine.",
            OverrideStatus.Unexpected =>
                "Unexpected: the service removed GPUTuner's values, because after the driver loaded " +
                "them it reported a change that was not planned. A restart of Windows brings the " +
                "factory values back.",
            OverrideStatus.RemovedAtStart =>
                "Removed at start: the service removed GPUTuner's values when it started, because the " +
                "first run of Windows under them did not end in an orderly way, or the GPU was missing " +
                "or reported a problem. A restart of Windows brings the factory values back.",
            OverrideStatus.IdentityChanged =>
                "Identity changed: the service removed GPUTuner's values, because the GPU or its " +
                "firmware version is no longer the one they were written for. A restart of Windows " +
                "brings the factory values back.",
            OverrideStatus.RemovedInSafeMode =>
                "Removed in Safe Mode: Windows was started in Safe Mode, where the NVIDIA driver is not " +
                "loaded, and the service removed GPUTuner's values there without being asked. The next " +
                "normal start of Windows is at the factory values.",
            OverrideStatus.RemovedExternally when (state.KeyValues ?? []).Any(v => v is { Own: true }) =>
                "Partly removed by something else: some of the values GPUTuner wrote are gone from the " +
                "driver's settings, or somebody else changed them; the rest are still there exactly as " +
                "GPUTuner wrote them. Remove deletes those, and leaves alone what somebody else changed.",
            OverrideStatus.RemovedExternally =>
                "Removed by something else: the values GPUTuner wrote are gone from the driver's " +
                "settings, or somebody else changed them. The service does not write them again by itself.",
            OverrideStatus.ReloadFailed =>
                "Reload failed: the service restarted the display adapter to load or to unload " +
                "GPUTuner's values, and the adapter did not come back as it should. The service deleted " +
                "its values and restarted the adapter once more. If the screen or the GPU is still not " +
                "as it was, restart Windows.",
            OverrideStatus.Unknown =>
                "Not known: the service cannot read its override journal, so it does not know what " +
                "GPUTuner has written. Nothing is written until that is sorted out.",
            _ => "The service reports a state of the override that this version of the window does not know.",
        };
    }

    /// <summary>True for a status that says something went wrong or needs the user.</summary>
    internal static bool IsCautionStatus(OverrideStatus status) => status is
        OverrideStatus.Ineffective or OverrideStatus.Unexpected or OverrideStatus.RemovedAtStart
        or OverrideStatus.IdentityChanged or OverrideStatus.RemovedInSafeMode
        or OverrideStatus.RemovedExternally or OverrideStatus.ReloadFailed
        or OverrideStatus.Unknown or OverrideStatus.Other
        or OverrideStatus.Written or OverrideStatus.RemovalPending;

    /// <summary>One value written or to be written: "romOverride00: total board power maximum, factory 140.0 W, new 230.0 W."</summary>
    internal static string ValueLine(PlannedValue value) => value.Touches is { } touched
        ? $"{value.Name}: {TouchedWords(touched)}, factory {InUnit(touched.Unit, touched.Factory)}, " +
          $"new {InUnit(touched.Unit, value.Value)}."
        : $"{value.Name}: a field the service did not name, new value {value.Value.ToString(Inv)}.";

    /// <summary>What this app wrote, while there is something of its own.</summary>
    internal static IReadOnlyList<string> WrittenLinesOf(OwnOverride? own)
    {
        if (own is null) return [];
        var kind = own.Proof ? "the proof, which raises nothing" : "raised ceilings";
        var lines = new List<string> { $"What GPUTuner wrote, {Format.LocalTime(own.WrittenAtUnixS)}: {kind}." };
        lines.AddRange((own.Values ?? []).Where(v => v is not null).Select(v => "  " + ValueLine(v)));
        return lines;
    }

    /// <summary>The check after the driver loaded and the proof's record, each with the service's text.</summary>
    internal static IReadOnlyList<string> AfterLinesOf(OverrideState state)
    {
        var lines = new List<string>();
        if (state.ForeignRemoved is { } foreign)
        {
            var names = (foreign.Names ?? []).Where(n => n is not null).ToList();
            lines.Add($"Values another program wrote, removed {Format.LocalTime(foreign.RemovedAtUnixS)}: " +
                      (names.Count == 0 ? "none named." : string.Join(", ", names) + "."));
            if (foreign.AfterLoad is { } after)
            {
                lines.Add("  " + (after.AtFactory
                    ? "The driver has loaded again since, and reports the factory values."
                    : "The driver has loaded again since; whether it reports the factory values could not be checked.") +
                    (string.IsNullOrWhiteSpace(after.Text) ? string.Empty : " " + Format.Sentence(after.Text)));
            }
        }

        if (state.Check is { } check)
        {
            lines.Add($"Check after the driver loaded the values, {Format.LocalTime(check.AtUnixS)}: " +
                      (check.Passed ? "passed." : "failed."));
            if (!string.IsNullOrWhiteSpace(check.Text)) lines.Add("  " + Format.Sentence(check.Text));
        }

        if (state.Proof is { } proof)
        {
            lines.Add($"Proof on this GPU model, firmware version and driver, {Format.LocalTime(proof.AtUnixS)}: " +
                      (proof.Passed
                          ? "passed."
                          : "failed. The override is unavailable on this machine, and nothing was ever raised here."));
            if (!string.IsNullOrWhiteSpace(proof.Text)) lines.Add("  " + Format.Sentence(proof.Text));
        }

        return lines;
    }

    internal static string ImageText(FirmwareImageInfo? image) => image is null
        ? NoImage
        : $"Firmware image: {image.Bytes.ToString(Inv)} bytes, SHA-256 {image.Sha256}, taken " +
          $"{Format.LocalTime(image.TakenAtUnixS)}, " +
          (image.Stored ? "kept in the service's data folder." : "held in memory only, not stored.");

    private static readonly PowerPolicyRole[] Roles =
    [
        PowerPolicyRole.TotalBoardPower, PowerPolicyRole.BoardInputCurrent, PowerPolicyRole.CoreRail,
        PowerPolicyRole.MemoryRail,
    ];

    private static string FieldValue(string name, PowerPolicyUnit unit, MapField? field) => field is null
        ? name + " n/a"
        : name + " " + InUnit(unit, field.Factory) + (field.Confirmed ? string.Empty : " (not confirmed by the driver)");

    /// <summary>
    /// The factory values of each policy with a role, in the policy's unit, and a count of the
    /// policies without one. Returns whether any value is not confirmed by the driver.
    /// </summary>
    internal static (IReadOnlyList<string> Rows, bool Unconfirmed) FactoryRowsOf(PowerMap map)
    {
        var rows = new List<string>();
        var unconfirmed = false;
        var policies = (map.Policies ?? []).Where(p => p is not null).ToList();
        foreach (var role in Roles)
        {
            if (policies.FirstOrDefault(p => p.Role == role) is not { } policy) continue;
            unconfirmed |= policy.Min is { Confirmed: false } || policy.Default is { Confirmed: false }
                           || policy.Max is { Confirmed: false };
            rows.Add($"{Capital(RoleWords(role, policy.Index))}: " +
                     $"{FieldValue("minimum", policy.Unit, policy.Min)}, " +
                     $"{FieldValue("default", policy.Unit, policy.Default)}, " +
                     $"{FieldValue("maximum", policy.Unit, policy.Max)}.");
        }

        var without = policies.Count(p => !Roles.Contains(p.Role));
        if (without == 1) rows.Add("1 more policy, without a role.");
        else if (without > 1) rows.Add($"{without.ToString(Inv)} more policies, without a role.");
        return (rows, unconfirmed);
    }

    /// <summary>One value in the driver's settings: name, whose it is, what it changes, and its bytes.</summary>
    internal static string KeyLine(KeyValue value, bool hasMap)
    {
        var whose = value.Own ? "GPUTuner's" : "another program's";
        string what;
        if (value.Record is not { } record)
        {
            what = "in a form this version does not decode";
        }
        else if (value.Touches is { } touched)
        {
            what = $"sets the {TouchedWords(touched)} to {InUnit(touched.Unit, record.Value)} " +
                   $"(factory {InUnit(touched.Unit, touched.Factory)})";
        }
        else
        {
            what = hasMap
                ? "touches nothing this app knows"
                : "what it touches is not known without a map";
        }

        return $"{value.Name}, {whose}: {what}. Bytes {value.DataHex}.";
    }

    /// <summary>Whether the values in the key are in effect, in words; empty when there is nothing to say.</summary>
    internal static string EffectText(PowerMap? map, bool hasValues)
    {
        if (!hasValues) return string.Empty;
        if (map is null) return "Whether they are in effect cannot be told without a map.";
        return map.KeyEffect switch
        {
            KeyEffect.NoValues => string.Empty,
            KeyEffect.InEffect => "They are in effect: the driver reports what the firmware image holds with every value applied.",
            KeyEffect.NotInEffect =>
                "They are not in effect: the driver reports the factory values, because it has not " +
                "loaded them since they were written, or it passes them over.",
            KeyEffect.UnversionedOnly =>
                "Only the values that name no firmware version are in effect: the driver passes over those that name one.",
            KeyEffect.Undecided => "Whether they are in effect cannot be told: they change nothing the driver reports.",
            _ => "The service says something about whether they are in effect that this version does not know.",
        };
    }

    /// <summary>What kind of plan is shown.</summary>
    internal static string PlanHeading(OverridePlan plan) => plan.Proof
        ? "Plan: the proof, which raises nothing. It lowers the total board power maximum by 1 W."
        : "Plan: raised ceilings.";

    /// <summary>The line under a plan that says whether it can be written now.</summary>
    internal static string PlanVerdict(OverridePlan plan)
    {
        var blockers = (plan.Blockers ?? []).Where(b => b is not null).ToList();
        if (blockers.Count == 0) return "Nothing stands in the way of writing it.";
        if (blockers.All(b => b.Id == PlanBlockerId.UnacknowledgedWarning))
        {
            return "Only the warnings stand in the way: each is asked about before anything is written.";
        }

        return "It cannot be written now: see what stands in the way.";
    }

    /// <summary>The question asked for one warning: the service's sentence, then whether to go on.</summary>
    internal static string WarningQuestion(OverrideWarning warning) =>
        "Warning: " + Format.Sentence(warning.Text) + "\n\nGo on in spite of this?";

    /// <summary>What to do if Windows does not come back, from the contract's "If the machine does not come back".</summary>
    internal const string IfNotBack =
        "If Windows does not come back after the restart: start it in Safe Mode (Windows offers " +
        "it by itself after starts that failed). The NVIDIA driver is not loaded there, and the " +
        "GPUTuner service removes the values by itself. Where the service does not run, " +
        "gputuner override remove --offline from an administrator terminal deletes them.";

    /// <summary>The one question before another program's values are removed; it names them.</summary>
    internal static string ForeignQuestion(IEnumerable<KeyValue> foreign) =>
        "Remove the values another program wrote: " + string.Join(", ", foreign.Select(v => v.Name)) + "?\n\n" +
        "They are saved first to a file in the service's data folder. The driver keeps what it loaded " +
        "from them until it loads again, and GPUTuner writes no override before that: afterwards this " +
        "page offers \"Reload the graphics driver now...\" beside a restart of Windows, unless an " +
        "override of GPUTuner's is in the driver's settings beside them; then Windows has to be restarted.";

    /// <summary>The line after a write the service carried out.</summary>
    internal static string WrittenMessage(OverrideState? state) => state switch
    {
        { Status: OverrideStatus.Written, Own.Proof: true } =>
            "The proof was written. Nothing changes for the GPU until the driver loads again: " +
            "reload it with \"Reload the graphics driver now...\", or restart Windows; the service " +
            "then checks it.",
        { Status: OverrideStatus.Written } =>
            "Written to the driver's settings. Nothing changes for the GPU until the driver loads " +
            "again: reload it with \"Reload the graphics driver now...\", or restart Windows.",
        _ => "The service answered. " + WhatHoldsNow,
    };

    internal static string KeptMessage(OverrideState? state) => state?.Status switch
    {
        OverrideStatus.Kept => "Kept: GPUTuner's override stays in place, and it is no longer on trial.",
        OverrideStatus.OnTrial => "The override is still on trial: the service did not keep it.",
        _ => "The override was not kept. " + WhatHoldsNow,
    };

    /// <summary>What a removal came to, the values left alone, and the pending restart.</summary>
    internal static string RemovedMessage(OverrideState? state, IReadOnlyList<KeyValue> left)
    {
        var text = state?.Status switch
        {
            OverrideStatus.None or OverrideStatus.RemovalPending or OverrideStatus.RemovedExternally =>
                "Done: every value that was still as GPUTuner wrote it was deleted.",
            OverrideStatus.Written => "GPUTuner's override is still written: the service deleted none of its values.",
            OverrideStatus.OnTrial or OverrideStatus.Kept =>
                "GPUTuner's override is still in force: the service deleted none of its values.",
            OverrideStatus.Unknown => "What the removal did is not known: the override journal cannot be read.",
            _ => "Nothing was left to delete. " + WhatHoldsNow,
        };
        if (left.Count > 0)
        {
            text += " Left alone, because somebody else changed them after GPUTuner wrote them: " +
                    string.Join(", ", left.Select(v => v.Name)) + ".";
        }

        if (state?.Status == OverrideStatus.RemovalPending)
        {
            text += " The driver keeps the values it loaded until it loads again: reload it with " +
                    "\"Reload the graphics driver now...\", or restart Windows, to be back at the " +
                    "factory values.";
        }

        return text;
    }

    internal static string ForeignRemovedMessage(RemoveForeignOverrideResult result)
    {
        var removed = (result.Removed ?? []).Where(v => v is not null).ToList();
        if (removed.Count == 0)
        {
            return "Nothing was removed: the driver's settings hold no value that GPUTuner did not write.";
        }

        var count = removed.Count == 1 ? "1 value" : removed.Count.ToString(Inv) + " values";
        var text = $"Removed {count} that GPUTuner did not write: {string.Join(", ", removed.Select(v => v.Name))}. ";
        text += result.SavedAs is { Length: > 0 } file
            ? $"They were saved first, to {file} in the service's data folder. "
            : "The service's answer names no file they were saved to. ";
        return text + result switch
        {
            { LoadNeeded: true, State.Status: OverrideStatus.RemovalPending } =>
                "The driver keeps what it loaded from them until it loads again, and GPUTuner writes no " +
                "override before that: reload it now with \"Reload the graphics driver now...\" on this " +
                "page, or restart Windows.",
            { LoadNeeded: false } =>
                "The driver reports the factory values of the firmware image, so it holds nothing of them: " +
                "no reload and no restart is needed.",
            // An override of GPUTuner's beside them, or an older service that does not say.
            _ => "Restart Windows now: the driver keeps what it loaded until then, and GPUTuner " +
                 "writes no override before that.",
        };
    }

    internal static string AllowOutcome(bool asked, MachineSettings? settings) => settings switch
    {
        null => "The service answered without its settings. " + WhatHoldsNow,
        { AllowUnvalidatedOverrides: var now } when now == asked =>
            now ? "Switched on for this machine." : "Switched off for this machine.",
        { AllowUnvalidatedOverrides: var now } =>
            $"The service was asked to switch it {(asked ? "on" : "off")}, but its settings say it is {(now ? "on" : "off")}.",
    };

    /// <summary>
    /// The line after a refusal. <c>not_permitted</c> is said as "needs administrator";
    /// <c>starting</c> and <c>busy</c> get the window's own sentences; every other refusal is
    /// given in the service's words.
    /// </summary>
    internal static string Refused(string prefix, ServiceErrorException refusal) => refusal switch
    {
        NotPermittedException => NotPermittedPrefix + Format.Sentence(refusal.Message),
        ServiceNotElevatedException =>
            prefix + "This needs the installed GPUTuner service: run gputuner service install from an " +
            "administrator terminal. Nothing was changed.",
        OlderServiceException =>
            prefix + "The installed service is older than this window and cannot do this. Run gputuner " +
            "service install again from an administrator terminal.",
        _ when MainViewModel.RetryAfter(refusal.Code) is not null =>
            prefix + MainViewModel.WaitingMessage(refusal.Code, refusal.Message) + " Nothing was changed.",
        _ => prefix + Format.Sentence(refusal.Message),
    };

    /// <summary>What is said when a call that may change something goes unanswered.</summary>
    internal static string Unanswered(string what) =>
        $"The GPUTuner service did not answer in time, so it is not known whether {what}. " +
        "Reconnecting to read what holds.";

    /// <summary>What is said when the connection ends before a call that may change something is answered.</summary>
    internal static string LostBefore(string what) =>
        $"The connection to the GPUTuner service was lost before it answered, so it is not known " +
        $"whether {what}. The window reads what holds when it reconnects.";
}
