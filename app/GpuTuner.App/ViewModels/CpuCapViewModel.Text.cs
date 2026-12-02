using System.Globalization;
using System.Text.RegularExpressions;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the budget page's block "CPU frequency cap": whether a cap is in force, at how
/// many megahertz and who set it, the power plan it is written in and what clearing it puts
/// back, the newest incident, and the classes Windows has no setting for. Every figure is the
/// state's; the block works out nothing the service did not say, but which of GPUTuner's own
/// parts holds the cap, from the budget's state on the same page.
/// </summary>
public sealed partial class CpuCapViewModel
{
    internal const string Heading = "CPU frequency cap";

    /// <summary>The block's one line for the many machines that never have a cap.</summary>
    internal const string NoCap = "No CPU cap is set.";

    internal const string NoCapPlanUnread =
        "No CPU cap is set by GPUTuner. The power plan's own values could not be read.";

    internal const string OlderService =
        "The CPU frequency cap is not shown: the installed GPUTuner service is older than this window and does not give it.";

    internal const string NotConnected =
        "The CPU frequency cap is not known: there is no connection to the GPUTuner service.";

    internal const string ReadingNow = "Reading the CPU frequency cap.";

    internal const string ReadFailed = "The CPU frequency cap could not be read: ";

    internal const string UnreadableAnswer = "the service's answer could not be read by this version of the window.";

    internal const string NoAnswer =
        "The CPU frequency cap could not be read: the GPUTuner service did not answer in time.";

    internal const string ConnectionLost =
        "The CPU frequency cap could not be read: the connection to the GPUTuner service was lost.";

    internal const string OldState = "What follows is from an earlier reading and may be out of date.";

    /// <summary>After the one line, when it was read on an earlier connection or a later read failed.</summary>
    internal const string OldQuiet = "That is from an earlier reading and may be out of date.";

    internal const string UnknownStatus = "The CPU frequency cap is in a state this window does not know.";

    internal const string BudgetHolds = "The adapter budget holds it.";

    internal const string MeasurementHolds = "The measurement under way set it, and takes it away when it ends.";

    internal const string ByHand = "The adapter budget is off, so it was set by hand, with gputuner cpu-cap set.";

    internal const string PlanUnread = "The power plan's own values could not be read.";

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    private static readonly Regex PlanId = new(
        "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}",
        RegexOptions.CultureInvariant);

    /// <summary>
    /// A power plan by its id: the name Windows gives its own plans (their ids are the same on
    /// every Windows), with the id beside it; another plan by its id alone.
    /// </summary>
    internal static string PlanName(string id) => id.Trim().ToLowerInvariant() switch
    {
        "381b4222-f694-41f0-9685-ff5bb260df2e" => $"Balanced ({id})",
        "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c" => $"High performance ({id})",
        "a1841308-3541-4fab-bc81-f71556f20b4a" => $"Power saver ({id})",
        "e9a42b02-d5df-448d-aa00-03f14749eb61" => $"Ultimate Performance ({id})",
        _ => id,
    };

    /// <summary>A cap in megahertz as Windows holds it: 0 is "no cap".</summary>
    private static string Mhz(long mhz) => mhz == 0 ? "no cap" : mhz.ToString(Inv) + " MHz";

    /// <summary>The classes the state's values are for: every one but those Windows has no setting for.</summary>
    private static List<(int Class, long Mhz)> Present(IReadOnlyList<long> caps, IReadOnlyList<long>? absent) =>
        caps.Select((mhz, i) => (Class: i, Mhz: mhz)).Where(c => absent?.Contains(c.Class) != true).ToList();

    /// <summary>
    /// What a plan holds on mains, one value per efficiency class, in one phrase: alike on every
    /// class ("3000 MHz on every efficiency class", "no cap on any efficiency class"), else each
    /// class with its own. The classes Windows has no setting for are left out here; they have a
    /// sentence of their own.
    /// </summary>
    internal static string ClassesOf(IReadOnlyList<long> caps, IReadOnlyList<long>? absent)
    {
        var there = Present(caps, absent);
        if (there.Count == 0) return Format.NotAvailable;
        var some = absent is { Count: > 0 } ? " Windows has the setting for" : string.Empty;
        if (there.All(c => c.Mhz == there[0].Mhz))
        {
            return there[0].Mhz == 0 ? $"no cap on any efficiency class{some}" : $"{Mhz(there[0].Mhz)} on every efficiency class{some}";
        }

        return string.Join(", ", there.Select((c, i) => (i == 0 ? "efficiency class " : "class ") + $"{c.Class}: {Mhz(c.Mhz)}"));
    }

    /// <summary>True when the plan holds a cap on any class Windows has the setting for.</summary>
    internal static bool PlanHoldsACap(CpuCapState state) =>
        state.MainsMhz is { } mains && Present(mains, state.AbsentClasses).Any(c => c.Mhz != 0);

    /// <summary>The sentence on the classes Windows has no setting for; null when there are none.</summary>
    internal static string? AbsentOf(IReadOnlyList<long>? absent)
    {
        if (absent is not { Count: > 0 }) return null;
        var sorted = absent.Order().Select(c => c.ToString(Inv)).ToList();
        return sorted.Count == 1
            ? $"Windows here has no \"Maximum processor frequency\" setting for efficiency class {sorted[0]}, so no cap is written for that class."
            : $"Windows here has no \"Maximum processor frequency\" setting for efficiency classes {string.Join(", ", sorted.Take(sorted.Count - 1))} " +
              $"and {sorted[^1]}, so no cap is written for those classes.";
    }

    /// <summary>
    /// Who holds a cap GPUTuner applied, from the budget's state on the same page: a measurement
    /// under way, the budget's clamp, or else a request by hand. Null when the budget's state is
    /// not known: the cap's state does not say who asked for it. For the budget the rule is the
    /// service's, not a comparison of figures (two events that arrive one after the other would
    /// make that say "by hand" for a moment): while the budget is on it owns the cap, a cap by
    /// hand is refused, and the budget is not switched on over a cap set by hand. A measurement
    /// holds the cap once it has set one; a cap set by hand while it runs ends it.
    /// </summary>
    internal static string? WhoOf(BudgetState? budget)
    {
        if (budget is null) return null;
        if (budget.Calibration is { CapMhz: not null }) return MeasurementHolds;
        if (budget.Enabled) return BudgetHolds;
        return ByHand;
    }

    /// <summary>The sentence of the cap's state: in force or not, at how much, and who set it.</summary>
    internal static string SummaryOf(CpuCapState state, BudgetState? budget)
    {
        var putBackFailed = state.LastIncident?.Kind == CpuCapIncidentKind.PutBackFailed;
        var held = state.MainsMhz is { } mains ? ClassesOf(mains, state.AbsentClasses) : Format.NotAvailable;
        switch (state.Status)
        {
            case CpuCapStatus.Applied when state.AppliedMhz is { } applied:
                var since = state.AppliedAtUnixS is { } at ? $" on {Format.LocalTime(at)}" : string.Empty;
                var line = $"A CPU cap of {applied.ToString(Inv)} MHz is in force while the machine runs on mains, set by GPUTuner{since}.";
                return WhoOf(budget) is { } who ? line + " " + who : line;
            case CpuCapStatus.Applied:
                return "GPUTuner has a CPU cap applied, but the service did not say at how many megahertz.";
            case CpuCapStatus.Other:
                return UnknownStatus;
        }

        var first = state.Status == CpuCapStatus.Unavailable
            ? "GPUTuner cannot set a CPU cap on this machine: " + Format.WithStop(state.Reason)
            : null;
        string? plan = null;
        if (PlanHoldsACap(state))
        {
            plan = putBackFailed
                ? $"The power plan still holds a CPU cap: {held} on mains."
                : $"The power plan holds a CPU cap that GPUTuner did not set: {held} on mains. Windows' power plan settings, or another program, set it.";
        }

        return (first, plan) switch
        {
            ({ } f, { } p) => f + " " + p,
            ({ } f, null) => f,
            (null, { } p) => p,
            _ => state.MainsMhz is null ? NoCapPlanUnread : NoCap,
        };
    }

    /// <summary>
    /// The power plan's lines while a cap is held or applied: which plan, what it holds on
    /// mains, and what clearing puts back; and the classes Windows has no setting for.
    /// </summary>
    internal static IReadOnlyList<string> DetailsOf(CpuCapState state)
    {
        var lines = new List<string>();
        var capped = state.Status == CpuCapStatus.Applied || PlanHoldsACap(state);
        if (capped || state.Status == CpuCapStatus.Other)
        {
            var plan = string.IsNullOrWhiteSpace(state.Plan) ? null : PlanName(state.Plan);
            lines.Add((plan, state.MainsMhz) switch
            {
                ({ } p, { } mains) => $"It is written in the active power plan, {p}, which holds {ClassesOf(mains, state.AbsentClasses)} on mains.",
                ({ } p, null) => $"The active power plan is {p}. {PlanUnread}",
                _ => "The active power plan could not be read.",
            });
        }

        if (state.Status == CpuCapStatus.Applied && state.BeforeMhz is { } before)
        {
            lines.Add($"Clearing it puts back what the plan held before GPUTuner's first change: {ClassesOf(before, state.AbsentClasses)}.");
        }

        if (AbsentOf(state.AbsentClasses) is { } absent) lines.Add(absent);
        return lines;
    }

    /// <summary>The words for an incident's kind, to follow its time.</summary>
    private static string KindWords(CpuCapIncidentKind kind) => kind switch
    {
        CpuCapIncidentKind.Dropped => "the cap was dropped",
        CpuCapIncidentKind.PlanChanged => "the power plan changed",
        CpuCapIncidentKind.PutBackAtStart => "put back at start",
        CpuCapIncidentKind.ApplyFailed => "a cap could not be set",
        CpuCapIncidentKind.PutBackFailed => "putting the cap back failed",
        _ => "an incident this window does not know",
    };

    /// <summary>
    /// The newest incident's lines. <c>put_back_failed</c> says that the CPU is still capped,
    /// in which plan, the service's sentence, and how to put it back; every other kind is one
    /// line, its time, its kind and the service's sentence, as the command line gives them.
    /// </summary>
    internal static IReadOnlyList<string> IncidentLinesOf(CpuCapState state)
    {
        if (state.LastIncident is not { } incident) return [];
        var when = Format.LocalTime(incident.AtUnixS);
        if (incident.Kind != CpuCapIncidentKind.PutBackFailed)
        {
            return [$"Newest incident, {when}, {KindWords(incident.Kind)}: {Format.WithStop(incident.Detail)}"];
        }

        // The plan the cap could not be put back in is the one the service's sentence names; it
        // may be a plan that was left, not the active one.
        var named = incident.Detail is { } detail && PlanId.Match(detail) is { Success: true } match ? match.Value : state.Plan;
        var inPlan = string.IsNullOrWhiteSpace(named) ? string.Empty : $" in the power plan {PlanName(named)}";
        var first = state.Status == CpuCapStatus.Applied
            ? $"Putting the cap back{inPlan} failed on {when}: the CPU stays capped until it is put back."
            : $"The CPU is still capped although GPUTuner no longer holds the cap: putting it back{inPlan} failed on {when}.";
        var to = state.Status == CpuCapStatus.Applied && state.BeforeMhz is { } before
            ? $" back to what it held before ({ClassesOf(before, state.AbsentClasses)})"
            : " back to what it was (0 is no cap)";
        return
        [
            first,
            Format.Sentence(incident.Detail),
            "To put it back: run gputuner cpu-cap clear in a terminal, or in Windows' power plan settings set " +
            $"\"Maximum processor frequency\" for \"Plugged in\"{to}.",
        ];
    }

    /// <summary>True when the block has nothing to say but its one line: no cap anywhere, no incident.</summary>
    internal static bool IsQuiet(CpuCapState state) =>
        state.LastIncident is null && state.Status is (CpuCapStatus.None or CpuCapStatus.Unavailable) && !PlanHoldsACap(state);
}
