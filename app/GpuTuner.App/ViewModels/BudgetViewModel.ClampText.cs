using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the page's clamp and of its curve: the allowance and the share with their
/// arithmetic, the standing cap with the curve's draw there and what it is read as, what the
/// clamp does, the draws it steers by, the cap it holds, and the advice on the sustained limit.
/// Every figure is the state's; the only reading of the curve is the drawn line's.
/// </summary>
public sealed partial class BudgetViewModel
{
    /// <summary>Why the CPU is held to its share whether or not the GPU is busy.</summary>
    internal const string WhyHeld =
        "the CPU is held to it whether or not the GPU is busy, because the adapter is lost within seconds " +
        "of being passed.";

    /// <summary>Under the fitting sustained limit: who sets it.</summary>
    internal const string NotSetHere =
        "GPUTuner does not set that limit: the manufacturer's program does, where the machine has one. Set " +
        "there, a limit in watts holds the CPU to its share without holding back one or two fast cores.";

    /// <summary>
    /// The allowance with its arithmetic: the total draw limit in use less the reserve. Where a
    /// learned limit is in use, the line names it, with the state's own figure; otherwise (and
    /// from an older service) the limit is the user's own, else the adapter's rating.
    /// </summary>
    internal static string AllowanceLineOf(BudgetState state)
    {
        var learned = LearnedInUse(state);
        var limit = state.LimitInUseMw ?? OwnOrRating(state);
        var reserve = state.Reserve?.Mw;
        string Named(long l) => learned is null
            ? $"the total draw limit of {Format.Watts(l)}"
            : $"the limit in use of {Format.Watts(l)}, learned by the drain guard,";
        return (state.Clamp?.AllowanceMw, limit, reserve) switch
        {
            ({ } allowance, { } l, { } r) =>
                $"Allowance for the CPU and the GPUs: {Format.Watts(allowance)} ({Named(l)} less the reserve of " +
                $"{Format.Watts(r)}).",
            ({ } allowance, _, _) => $"Allowance for the CPU and the GPUs: {Format.Watts(allowance)}.",
            (null, { } l, { } r) =>
                $"Allowance for the CPU and the GPUs: none given by the service (the total draw limit is " +
                $"{Format.Watts(l)} and the reserve {Format.Watts(r)}).",
            _ => "Allowance for the CPU and the GPUs: not known until the adapter's rating and the system reserve are stored.",
        };
    }

    /// <summary>The CPU's share with its arithmetic and why the CPU is held to it; or why there is none.</summary>
    internal static IReadOnlyList<string> ShareLinesOf(BudgetState state)
    {
        var clamp = state.Clamp;
        var lines = new List<string>();
        switch (clamp?.CpuShareMw, clamp?.AllowanceMw, clamp?.GpuLimitsMw)
        {
            case ({ } share, { } allowance, { } limits):
                lines.Add(
                    $"CPU's share: {Format.Watts(share)}: the allowance of {Format.Watts(allowance)} less " +
                    $"{Format.Watts(limits)}, the highest limit the GPUs can be given.");
                break;
            case ({ } share, _, _):
                lines.Add($"CPU's share: {Format.Watts(share)} (the service did not give its arithmetic).");
                break;
            case (null, null, _):
                lines.Add("CPU's share: not known: the allowance is not known.");
                return lines;
            case (null, _, null):
                lines.Add("CPU's share: not known: the highest limit a GPU can be given is not known yet.");
                return lines;
            case (null, { } allowance, { } limits):
                lines.Add(
                    $"CPU's share: none: {Format.Watts(limits)}, the highest limit the GPUs can be given, takes the " +
                    $"whole allowance of {Format.Watts(allowance)}.");
                return lines;
        }

        lines.Add(state.Enabled ? char.ToUpperInvariant(WhyHeld[0]) + WhyHeld[1..] : "While the budget is on, " + WhyHeld);
        return lines;
    }

    /// <summary>
    /// The standing cap with the curve's draw there and what the budget reads it as; that it
    /// stands at the last rise although the share is above it; that the share cannot be met at
    /// the floor; or why there is none.
    /// </summary>
    internal static string StandingLineOf(BudgetState state)
    {
        var clamp = state.Clamp;
        var label = state.Enabled ? "Standing cap" : "Standing cap once the budget is on";
        var rising = BudgetCurve.Rising(state);
        if (clamp?.StandingCapMhz is not { } cap)
        {
            if (rising.Count == 0) return "Standing cap: none: the CPU's curve is not measured.";
            return clamp?.CpuShareMw is null
                ? "Standing cap: none: the CPU's share is not known."
                : "Standing cap: none (the service holds none).";
        }

        if (BudgetCurve.DrawAt(rising, cap) is not { } draw) return $"{label}: {cap} MHz.";
        var margin = state.CurveMarginPercent;
        var readAs = BudgetCurve.WithMargin(draw, margin);
        var text = margin > 0
            ? $"{label}: {cap} MHz, where the curve has {Format.Watts(draw)} with every core busy, read as " +
              $"{Format.Watts(readAs)} with the margin of {margin} %."
            : $"{label}: {cap} MHz, where the curve has {Format.Watts(draw)} with every core busy.";
        if (clamp.OverByMw is { } over && over > 0)
        {
            text += $" That is the floor, and the CPU's share cannot be met even there, by {Format.Watts(over)}.";
        }
        else if (state.CurveRiseEndMhz == cap && clamp.CpuShareMw is { } share && readAs < share)
        {
            text += " That is where the curve stops rising, and within the CPU's share; the cap stands all the " +
                    "same, because the machine may draw more in another state than the one the curve was measured in.";
        }

        return text;
    }

    /// <summary>What the clamp is doing, in plain words for every status, with the service's reason where it gives one.</summary>
    internal static string ClampStatusOf(ClampState? clamp)
    {
        string Reason() => string.IsNullOrWhiteSpace(clamp?.Reason) ? "The service gave no reason." : Format.Sentence(clamp.Reason);
        return clamp?.Status switch
        {
            null => "Clamp: the service did not say what it is doing.",
            ClampStatus.Off => "Clamp: off. The budget is switched off and holds nothing down.",
            ClampStatus.Unavailable =>
                "Clamp: on, but it cannot act on this machine now; the cap stays where it stands. " + Reason(),
            ClampStatus.OnBattery =>
                "Clamp: on, and doing nothing while the machine runs on battery: the cap on the processor's " +
                "frequency is a mains value.",
            ClampStatus.Idle => "Clamp: on; the first cap has not been set yet.",
            ClampStatus.Holding => "Clamp: on, holding the CPU to the cap on its frequency.",
            ClampStatus.AtFloor =>
                "Clamp: on, with the cap at its floor and the draw still over the allowance by " +
                $"{(clamp.OverByMw is { } by ? Format.Watts(by) : "an amount the service did not give")}: the " +
                "budget cannot be met by the CPU alone.",
            ClampStatus.LetGo =>
                "Clamp: on, but it has let go: a reading it needs is missing, so nothing is steered until it is " +
                "back, and the cap stays where it stands. " + Reason(),
            _ => "Clamp: in a state this window does not know. " + Reason(),
        };
    }

    /// <summary>True for a clamp status that says the budget is not doing what it is for.</summary>
    internal static bool IsCautionStatus(ClampStatus? status) =>
        status is ClampStatus.Unavailable or ClampStatus.AtFloor or ClampStatus.LetGo or ClampStatus.Other;

    /// <summary>The live lines of the clamp: the draws it steers by and the pair, the cap it holds, the draw seen at the floor.</summary>
    internal static IReadOnlyList<string> LiveLinesOf(BudgetState state)
    {
        var clamp = state.Clamp;
        var lines = new List<string>();
        if (clamp?.CpuMw is not null || clamp?.GpusMw is not null)
        {
            var together = clamp.CpuMw is { } c && clamp.GpusMw is { } g ? $", together {Format.Watts(c + g)}" : string.Empty;
            lines.Add(
                $"Draws it steers by, each an average of the latest readings: CPU package {Format.Watts(clamp.CpuMw)}, " +
                $"GPUs {Format.Watts(clamp.GpusMw)}{together}.");
        }

        switch (clamp?.CapMhz, clamp?.StandingCapMhz)
        {
            case ({ } cap, { } standing) when cap < standing:
                lines.Add(
                    $"Cap it holds: {cap} MHz on mains, trimmed below the standing cap of {standing} MHz because " +
                    "the draw went over the allowance all the same.");
                break;
            case ({ } cap, _):
                lines.Add($"Cap it holds: {cap} MHz on mains.");
                break;
            case (null, _) when state.Enabled:
                lines.Add("Cap it holds: none.");
                break;
        }

        if (state.FloorDrawSeenMw is { } seen)
        {
            lines.Add($"Highest CPU package draw seen with the cap at its floor: {Format.Watts(seen)}.");
        }

        return lines;
    }

    /// <summary>The advice on the sustained limit, and that this app does not set it.</summary>
    internal static IReadOnlyList<string> AdviceLinesOf(BudgetState state) => state.Clamp?.FittingSustainedMw switch
    {
        0 => ["Sustained CPU limit that would fit beside the GPUs' limits: none; those limits take the whole allowance."],
        { } mw =>
        [
            $"Sustained CPU limit that would fit beside the GPUs' limits: {Format.Watts(mw)} (the allowance less those limits).",
            NotSetHere,
        ],
        null when state.Enabled => [NoFittingOf(state.Clamp?.FittingNone)],
        _ => [],
    };

    /// <summary>
    /// Why no sustained limit is given, as the service says it; an older service does not, and
    /// then every case is named.
    /// </summary>
    internal static string NoFittingOf(FittingNone? why) => "Sustained CPU limit that would fit beside the GPUs' limits: " + why switch
    {
        FittingNone.NothingLeft => "none fits: nothing is left of the allowance beside those limits.",
        FittingNone.LimitNotKnown => "not known: a GPU's power limit in force could not be read.",
        FittingNone.AllowanceNotKnown => "not known: the allowance is not known.",
        _ => "none can be given: nothing is left of the allowance beside those limits, or one of them is not known.",
    };

    /// <summary>The curve in words beneath the drawing, so that nothing is said by the drawing alone.</summary>
    internal static IReadOnlyList<string> CurveWordsOf(BudgetState state)
    {
        var lines = new List<string> { StandingLineOf(state) };
        var rising = BudgetCurve.Rising(state);
        if (state.CurveRiseEndMhz is { } rise)
        {
            lines.Add($"The curve stops rising at {rise} MHz, marked with a ring: the standing cap is never above it.");
        }

        if (BudgetCurve.MarginLine(rising, state.CurveMarginPercent, state.CurveRiseEndMhz).Count > 0)
        {
            lines.Add(
                $"The quieter line is the same curve with every draw {state.CurveMarginPercent} % higher, as the " +
                "budget reads it, up to where the curve stops rising.");
        }

        if (state.Clamp?.CpuShareMw is { } share)
        {
            lines.Add($"The level line is the CPU's share, {Format.Watts(share)}; the upright line is the standing cap.");
        }

        return lines;
    }
}
