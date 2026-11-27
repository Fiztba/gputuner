using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the page's drain guard: what it is doing, the limit it learned with its proof,
/// the newest sag of the battery's voltage, the newest proof it did not learn from, and the
/// question before the learned limit is forgotten. Every figure is the state's; the page works
/// out no rule of the guard's.
/// </summary>
public sealed partial class BudgetViewModel
{
    internal const string GuardHeading = "Drain guard";

    internal const string ForgetLabel = "Forget what was learned";

    internal const string Watching =
        "Watching the battery while the machine runs on mains. If the battery has to help, the total draw " +
        "limit is lowered and kept.";

    internal const string GuardOff =
        "Off with the budget: the guard watches the battery only while the budget is on.";

    internal const string GuardUnknown = "The drain guard is in a state this window does not know.";

    internal const string NothingLearned =
        "Learned limit: none. Nothing was learned: the guard has had no proof that the battery helps near the limit.";

    /// <summary>The quiet sentence under the newest sag.</summary>
    internal const string SagTeaches =
        "A single sag teaches the guard nothing; a second within ten minutes, or the charge falling, does.";

    /// <summary>Why a proof at a low draw was not learned from.</summary>
    internal const string WhyNotLearned =
        "A battery that discharges on mains at a low draw is a weak charger or the firmware's own doing, not " +
        "the limit, so nothing was learned from it.";

    /// <summary>A proof in words, to follow "proof: ".</summary>
    internal static string ProofWords(GuardProof proof) => proof switch
    {
        GuardProof.Discharging => "the battery was discharging on mains",
        GuardProof.ChargeFell => "the battery's voltage sagged under load and its charge fell",
        GuardProof.SecondSag => "the battery's voltage sagged under load twice within ten minutes",
        _ => "a proof this window does not know",
    };

    /// <summary>A voltage in millivolts as volts with three decimals.</summary>
    internal static string VoltsOf(long millivolts) => Format.Scaled(millivolts, 1000.0, "0.000", "V");

    /// <summary>The user's own total draw limit, else the adapter's rating: the limit without what was learned.</summary>
    private static long? OwnOrRating(BudgetState state) => state.TotalDrawLimitMw ?? state.AdapterRatingMw;

    /// <summary>
    /// The limit in use, as the state says it, when it is not the user's own limit or the
    /// rating: a learned limit lower than either. Null otherwise, and from an older service.
    /// </summary>
    internal static long? LearnedInUse(BudgetState state) =>
        state.Guard?.Learned is not null && state.LimitInUseMw is { } inUse && inUse != OwnOrRating(state)
            ? inUse
            : null;

    /// <summary>
    /// What a settling guard does, until the moment the state gives: it reads <c>watching</c> on
    /// the wire, with the settling's end beside it.
    /// </summary>
    internal static string SettlingOf(long untilUnixS) =>
        "Settling: the machine came onto mains, or a limit was learned or forgotten. For a minute the guard " +
        $"gathers the battery's resting voltage and judges nothing, until {LocalSeconds(untilUnixS)}.";

    /// <summary>A moment as the local time of day to the second: the settling lasts a minute only.</summary>
    private static string LocalSeconds(long unixSeconds)
    {
        try
        {
            return DateTimeOffset.FromUnixTimeSeconds(unixSeconds).ToLocalTime()
                .ToString("HH:mm:ss", System.Globalization.CultureInfo.InvariantCulture);
        }
        catch (ArgumentOutOfRangeException)
        {
            return Format.NotAvailable;
        }
    }

    /// <summary>The newest setting aside for the battery, in one sentence.</summary>
    internal static string BatteryAsideOf(BatteryAside aside)
    {
        var one = aside.Gpus.Count == 1;
        var gpus = string.Join(", ", aside.Gpus);
        var whose = one
            ? $"the limit above its factory maximum on the GPU {gpus}"
            : $"the limits above their factory maximum on the GPUs {gpus}";
        var how = aside.PutBack
            ? one ? "It was put back." : "They were put back."
            : "Putting it back has failed so far and is tried again every time the service samples, so " +
              (one ? "it" : "they") + " may still be in place.";
        return $"On {Format.LocalTime(aside.AtUnixS)}, the drain guard had proof that the battery helps on mains while the " +
               $"CPU's cap was at its floor already, so the safeguard set {whose} aside. {how}";
    }

    /// <summary>What the guard is doing, in a sentence for every status.</summary>
    internal static string GuardStatusOf(BudgetState state)
    {
        var guard = state.Guard;
        return guard?.Status switch
        {
            GuardStatus.Off => GuardOff,
            GuardStatus.Watching when guard.SettlingUntilUnixS is { } until => SettlingOf(until),
            GuardStatus.Watching => Watching,
            GuardStatus.NotWatching =>
                "Not watching the battery now. " +
                (string.IsNullOrWhiteSpace(guard.Reason) ? "The service gave no reason." : Format.Sentence(guard.Reason)),
            GuardStatus.Trimming => TrimmingSentence(state),
            _ => GuardUnknown,
        };
    }

    private static string TrimmingSentence(BudgetState state)
    {
        var held = state.Clamp?.CapMhz ?? state.Guard?.LastSag?.TrimmedToMhz;
        var standing = state.Clamp?.StandingCapMhz;
        var cap = (held, standing) switch
        {
            ({ } h, { } s) when h < s => $"holds every core to {h} MHz, below the standing cap of {s} MHz",
            ({ } h, _) => $"holds every core to {h} MHz",
            _ => "holds the cap below the standing cap",
        };
        return $"Trimming: the battery's voltage sagged under load, so the guard {cap}. That lasts until the " +
               "battery's voltage has been back for a minute; then the standing cap is put back.";
    }

    /// <summary>True for a guard status that asks for the user's eye.</summary>
    internal static bool IsGuardCaution(GuardStatus? status) => status is GuardStatus.Trimming or GuardStatus.Other;

    /// <summary>The learned limit: its figure, when, at what draw, by which proof, and what it does while it stands.</summary>
    internal static IReadOnlyList<string> LearnedLinesOf(BudgetState state)
    {
        if (state.Guard?.Learned is not { } learned) return [NothingLearned];
        var lines = new List<string>
        {
            $"Learned limit: {Format.Watts(learned.Mw)}, learned {Format.LocalTime(learned.AtUnixS)}, when the CPU " +
            $"and the GPUs drew {Format.Watts(learned.DrawMw)} together.",
            $"Proof: {ProofWords(learned.Proof)}.",
        };

        var own = state.TotalDrawLimitMw;
        var rating = state.AdapterRatingMw;
        var which = own is { } o
            ? $"your own total draw limit of {Format.Watts(o)}"
            : rating is { } r ? $"the adapter's rating of {Format.Watts(r)}" : null;
        if (LearnedInUse(state) is { } inUse)
        {
            lines.Add(which is null
                ? $"While it stands, the limit in use is {Format.Watts(inUse)}."
                : $"While it stands, {which} does not count: the limit in use is {Format.Watts(inUse)}, the learned one.");
        }
        else if (which is not null && state.LimitInUseMw is not null)
        {
            lines.Add($"It does not lower the limit now: {which} is no higher, and that is the limit in use.");
        }

        return lines;
    }

    /// <summary>
    /// What saving another adapter rating does to a learned limit, said under the rating's box
    /// while one stands; empty when nothing is learned.
    /// </summary>
    internal static string RatingForgetsOf(BudgetState state) => state.Guard?.Learned is { } learned
        ? $"Saving another rating, or clearing it, forgets the limit of {Format.Watts(learned.Mw)} the drain guard " +
          "learned: it was learned for the adapter before."
        : string.Empty;

    /// <summary>
    /// The switch-on question's paragraph on a learned limit in use; null when the limit in use
    /// is the user's own or the rating.
    /// </summary>
    internal static string? SwitchOnLearnedOf(BudgetState state) =>
        LearnedInUse(state) is { } inUse && state.Guard?.Learned is { } learned
            ? $"The total draw limit in use is {Format.Watts(inUse)}, which the drain guard learned " +
              $"{Format.LocalTime(learned.AtUnixS)} because {ProofWords(learned.Proof)}. The figures above are " +
              "worked from it. \"Forget what was learned\" on this page puts your own limit, or the adapter's " +
              "rating, back."
            : null;

    /// <summary>The newest sag: when, by how much under what resting value, at what draw, what was lowered, whether it ended.</summary>
    internal static IReadOnlyList<string> SagLinesOf(Sag sag) =>
    [
        $"Newest sag: {Format.LocalTime(sag.AtUnixS)}, {VoltsOf(sag.FallMv)} under its resting value of " +
        $"{VoltsOf(sag.RestingMv)}, with the CPU and the GPUs drawing {Format.Watts(sag.DrawMw)} together.",
        (sag.TrimmedToMhz is { } mhz
            ? $"The guard lowered the cap to {mhz} MHz for it. "
            : "Nothing was lowered for it. ") +
        (sag.EndedAtUnixS is { } ended
            ? $"It ended {Format.LocalTime(ended)}."
            : "It has not ended yet."),
    ];

    /// <summary>The newest proof not learned from: when, at what draw, and why it was not.</summary>
    internal static IReadOnlyList<string> NotLearnedLinesOf(NotLearned proof) =>
    [
        $"Newest proof not learned from: {Format.LocalTime(proof.AtUnixS)}, with the CPU and the GPUs drawing " +
        $"{Format.Watts(proof.DrawMw)} together: {ProofWords(proof.Proof)}.",
        WhyNotLearned,
    ];

    /// <summary>
    /// The limit in use once the learned one is forgotten: the user's own limit, else the
    /// rating, and never above the rating. Null when neither is stored.
    /// </summary>
    private static long? AfterForgetting(BudgetState state) => (state.TotalDrawLimitMw, state.AdapterRatingMw) switch
    {
        ({ } own, { } rating) => Math.Min(own, rating),
        ({ } own, null) => own,
        (null, { } rating) => rating,
        _ => null,
    };

    /// <summary>
    /// The question before the learned limit is forgotten, in the state's figures: which limit
    /// goes, which is in use afterwards, that it is higher and the CPU will be allowed more, and
    /// that the guard learns it again if the battery helps again.
    /// </summary>
    internal static BudgetQuestion ForgetQuestion(BudgetState state)
    {
        var learned = state.Guard?.Learned;
        var paragraphs = new List<string>
        {
            learned is null
                ? "The limit the drain guard learned is forgotten."
                : $"The limit the drain guard learned is forgotten: {Format.Watts(learned.Mw)}, learned " +
                  $"{Format.LocalTime(learned.AtUnixS)}, when the CPU and the GPUs drew " +
                  $"{Format.Watts(learned.DrawMw)} together and {ProofWords(learned.Proof)}.",
        };

        var after = AfterForgetting(state);
        var which = state.TotalDrawLimitMw is { } own && after == own
            ? $"your own total draw limit of {Format.Watts(own)}"
            : after is { } a ? $"the adapter's rating of {Format.Watts(a)}" : null;
        if (which is null)
        {
            paragraphs.Add(
                "Afterwards no limit is in use until the adapter's rating is stored, and the budget cannot be switched on without one.");
        }
        else if (learned is not null && after > learned.Mw)
        {
            paragraphs.Add(
                $"Afterwards the limit in use is {which}. That is a higher limit than the learned one: the CPU will be " +
                "allowed more, and while the budget is on its standing cap rises with it.");
        }
        else
        {
            paragraphs.Add(
                $"Afterwards the limit in use is {which}. That is no higher than the learned one, so the CPU is allowed " +
                "no more than now.");
        }

        paragraphs.Add(
            "If the battery has to help again near the limit, the guard learns a limit again and keeps it.");
        return new BudgetQuestion("Forget what was learned", string.Join("\n\n", paragraphs), "Forget");
    }

    /// <summary>What forgetting came to, from the state afterwards.</summary>
    private static string ForgottenOf(BudgetState state)
    {
        if (state.Guard?.Learned is not null) return "The service answered, but a learned limit still stands.";
        return state.LimitInUseMw is { } inUse
            ? $"Forgotten: the limit in use is {Format.Watts(inUse)}."
            : "Forgotten.";
    }

    /// <summary>The dashboard's line, with the learned limit added while one stands.</summary>
    internal static string WithLearned(string line, BudgetState state) =>
        state.Guard?.Learned is { } learned
            ? line.TrimEnd('.') + $"; limit learned: {Format.Watts(learned.Mw)}."
            : line;
}
