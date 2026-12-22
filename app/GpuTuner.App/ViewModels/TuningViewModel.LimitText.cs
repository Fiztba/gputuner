using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    /// <summary>
    /// What the safety warning says about a limit above its factory value, in its own words
    /// (SafetyWarningWindow.xaml).
    /// </summary>
    internal const string SafetyWarningWords =
        "Raising power or current limits above factory values can overheat or permanently " +
        "damage your hardware, and may void its warranty.";

    /// <summary>
    /// The muted line beside Apply. The service keeps what this app applied to a limit that an
    /// apply does not name (gt-engine, tuning/apply.rs: the journal entry's values are overlaid).
    /// </summary>
    public const string ApplyNote =
        "Apply sends the limits you moved. Whatever this app applied before to the others stays " +
        "applied; Put back returns all of them to what was there before this app's first change.";

    /// <summary>The line under the buttons after the service refused a request of the card for want of rights.</summary>
    internal const string NotPermittedNeedsElevation =
        "The service did not permit it. Going beyond factory limits needs the window to run as " +
        "administrator; reading, and tuning within factory limits, do not.";

    /// <summary>The rule under the profiles for a profile that holds a limit above the factory maximum.</summary>
    public const string RaisedAtStartNote =
        "A profile with a limit above the factory maximum is applied automatically only once it is kept and has " +
        "passed the stability test. Marking it so needs the window to run as administrator.";

    /// <summary>"the power limit at 145 W, above its factory maximum of 140 W".</summary>
    internal static string AboveWords(LimitKind kind, long value, long? max) =>
        max is { } known
            ? $"{kind.InSentence} at {kind.Show(value)}, above its factory maximum of {kind.Show(known)}"
            : $"{kind.InSentence} at {kind.Show(value)}, whose factory maximum is not known here";

    internal const string AboveTitle = "Apply above the factory maximum?";

    internal const string AboveGoLabel = "Apply";

    /// <summary>
    /// The one question Apply asks before it sends limits above their factory maximum, within the
    /// maximum in force: a line for each such limit, and how it is undone. The safety sentence is
    /// under "More details".
    /// </summary>
    internal static Question AboveQuestion(IReadOnlyList<(LimitKind Kind, long Value, long Factory)> above) => new(
        AboveTitle,
        [
            .. above.Select(a => GoesToWords(a.Kind, a.Value, a.Factory)),
            above.Count == 1 ? "Put back returns it at once." : "Put back returns them at once.",
        ],
        AboveGoLabel)
    {
        Details = SafetyWarningWords,
        IsCaution = true,
    };

    /// <summary>The line under the buttons while a moved slider stands above its factory maximum.</summary>
    internal static string AboveNeedsElevation(LimitKind kind, long value, long max)
    {
        var words = AboveWords(kind, value, max);
        return char.ToUpperInvariant(words[0]) + words[1..] + ". " + Elevation.Needed;
    }

    /// <summary>
    /// The incident line for a limit the safeguard set aside: what happened and when, the
    /// service's detail, and what brings it back. <paramref name="elevated"/> says whether the
    /// window already runs as administrator, which that needs.
    /// </summary>
    internal static string SetAsideLine(TuningIncident incident, bool elevated)
    {
        var text = $"Last incident, {Format.LocalTime(incident.AtUnixS)}: the safeguard set a limit above " +
                   "the factory maximum aside, because it may have been causing trouble.";
        if (!string.IsNullOrWhiteSpace(incident.Detail)) text += " " + Format.Sentence(incident.Detail);
        return text + (elevated
            ? " Applying its profile and keeping it again brings it back."
            : " Applying its profile and keeping it again brings it back, and that needs the window " +
              "to run as administrator.");
    }

    /// <summary>
    /// What the service applied of <paramref name="sent"/>, as the answer gives it; then which
    /// of them were confirmed for the first time. <paramref name="lead"/> is the start of the
    /// line ("Applied and read back"). What stays applied from before is not said here: each
    /// limit's row shows what is applied on it (the owner's item 5: the outcome is one line).
    /// </summary>
    private static string AppliedWords(
        string lead, ApplyResult? result, IReadOnlyList<LimitKind> sent, ControlInfo? curve = null)
    {
        var applied = LimitValues.Known(result?.State?.Applied);
        var named = applied.Where(v => sent.Contains(v.Kind)).ToList();
        var parts = named.Select(v => $"{v.Kind.InSentence} is now {v.Kind.Show(v.Value)}").ToList();
        // The V/F curve, when it was sent, as the shape the service says is applied.
        if (sent.Contains(LimitKinds.VfCurve) && VfText.Now(LimitValues.VfCurve(result?.State?.Applied), curve) is { } vf) parts.Add(vf);
        // The fans, when they were sent, in the words of the setting the service says is applied.
        if (sent.Contains(LimitKinds.Fans) && FanText.Now(LimitValues.Fans(result?.State?.Applied)) is { } fans) parts.Add(fans);
        var text = parts.Count > 0 ? lead + ": " + LimitKinds.Join(parts) + "." : lead + ".";

        var confirmed = sent.Where(kind => (result?.FirstConfirmed ?? []).Contains(kind.Id)).ToList();
        if (confirmed.Count == 1 && sent.Count == 1)
        {
            text += " " + FirstConfirmed;
        }
        else if (confirmed.Count > 0)
        {
            text += " This is the first confirmed change of " +
                    LimitKinds.Join(confirmed.Select(kind => kind.InSentence).ToList()) + " on this GPU and driver.";
        }

        return text;
    }

    /// <summary>The kinds a set of values names, the ones this window knows, in the order the service writes them.</summary>
    internal static IReadOnlyList<LimitKind> KindsOf(TuningValues? values) =>
        [
            .. LimitValues.Known(values).Select(v => v.Kind),
            .. LimitValues.VfCurve(values) is null ? [] : new[] { LimitKinds.VfCurve },
            .. LimitValues.Fans(values) is null ? [] : new[] { LimitKinds.Fans },
        ];
}
