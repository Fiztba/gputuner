using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the "Adapter budget" page: the state at the top, the numbers, the questions
/// before switching on and before measuring, and what each call came to. Every figure is the
/// service's; nothing here judges one. The clamp's and the curve's lines are in
/// BudgetViewModel.ClampText.cs.
/// </summary>
public sealed partial class BudgetViewModel
{
    internal const string Title = "Adapter budget";

    internal const string Purpose =
        "The adapter budget keeps the whole machine within what its power adapter gives, so that the " +
        "battery does not drain while it is plugged in. While it is on, the CPU is held at all times to a " +
        "cap on its frequency that leaves room for the GPUs at their highest limits.";

    internal const string OlderService =
        "The installed service is older than this window and has no adapter budget. Run gputuner " +
        "service install again from an administrator terminal.";

    internal const string NotConnected = "Not connected to the GPUTuner service.";

    internal const string ReadingNow = "Reading the adapter budget from the service.";

    internal const string OldState = "What is shown was read earlier and may have changed since.";

    internal const string ReadFailed = "The adapter budget could not be read: ";

    internal const string NoAnswer = "The GPUTuner service did not answer in time. Reconnecting.";

    internal const string ConnectionLost = "The connection to the GPUTuner service was lost.";

    internal const string UnreadableAnswer = "the service's answer could not be read by this version.";

    internal const string SwitchOnLabel = "Switch on...";

    internal const string SwitchOffLabel = "Switch off";

    internal const string MeasureLabel = "Measure...";

    internal const string CancelMeasureLabel = "Cancel the measurement";

    internal const string NeedsHeading = "Before it can be switched on, it needs:";

    internal const string NeedsRating =
        "The adapter's rating: enter the watts printed on the adapter's label, under \"The numbers\" below.";

    internal const string NeedsReserve =
        "A system reserve: measure it on battery with \"Measure...\" beside it, or enter it in its box.";

    internal const string NeedsCurve = "The CPU's curve: measure it on mains with \"Measure...\" beside it.";

    internal const string NeedsMeter =
        "A reading of the CPU package's draw, which this machine does not give: the budget cannot be used here.";

    /// <summary>The standing note under the total draw limit.</summary>
    internal const string LimitNote =
        "The rating is the adapter's own figure, and a laptop may let its battery help before the adapter " +
        "reaches it. To tell, watch the battery's line on the dashboard while the CPU and the GPU are both " +
        "busy: if its charge falls, or it says discharging, while the adapter is plugged in, lower the " +
        "limit here until it no longer does. Some laptops do not report the discharge itself; a charge " +
        "that drops from full, or a battery voltage that drops within seconds, under load is the same sign.";

    internal const string LimitInputError =
        "Enter the limit in watts, with \".\" as the decimal point (for example 280 or 262.5): at most the " +
        "adapter's rating, and above the system reserve.";

    internal const string ReserveInputError =
        "Enter the reserve in watts, from 2 to 150, with \".\" as the decimal point (for example 31 or 27.5).";

    internal const string UseRatingLabel = "Use the rating";

    internal const string NoCurve =
        "No curve is measured yet, so there is nothing to draw. The curve is what the CPU package draws " +
        "with every core busy at a row of caps on its frequency; the budget finds its cap from it.";

    internal const string GpuUncounted =
        "A GPU's draw could not be read while the reserve was measured, so it is counted in, and the " +
        "reserve is higher than it really is.";

    internal const string LeaveUnplugged = "Leave the power adapter unplugged until the measurement ends.";

    internal const string LeavePluggedIn =
        "Leave the power adapter plugged in and the GPU idle until the measurement ends.";

    internal const string PlugInAgain = "The measurement of the reserve has ended: plug the power adapter in again.";

    internal const string Declined = "Nothing was sent.";

    /// <summary>After "Not switched on: " and the like, when the question could not be asked at all.</summary>
    internal const string CouldNotAsk = "the window could not ask its question, so nothing was sent.";

    /// <summary>After "Not switched on: ", when the state changed what the question said while it was open.</summary>
    internal const string ChangedWhileAsked =
        "the figures the question named changed while it was open. Look at them again. Nothing was sent.";

    /// <summary>After "Not switched on: ", when the budget could no longer be switched on once the question was answered.</summary>
    internal const string SwitchChangedWhileAsked =
        "the budget changed while the question was open, and it cannot be switched on as it is now. Nothing was sent.";

    /// <summary>After "Not started: ", when a measurement could no longer be started once the question was answered.</summary>
    internal const string MeasureChangedWhileAsked =
        "the budget changed while the question was open, and a measurement cannot be started now. Nothing was sent.";

    internal const string NotPermitted =
        "Not permitted: the service refused because this Windows account may not change the budget. Only " +
        "a member of this PC's Administrators group can. Nothing was changed.";

    internal const string ServiceNeedsAdministrator =
        "The budget's numbers are stored for the whole machine. To change them, the GPUTuner service has to " +
        "be installed: run gputuner service install from an administrator terminal.";

    internal const string UnreadableResult =
        "The service answered in a way this version cannot read. What holds now is shown above.";

    internal const string CardOlder = "Adapter budget: the installed service does not have it.";

    internal const string CardUnknown = "Adapter budget: not read yet.";

    internal const string CardPageLabel = "Adapter budget page";

    internal const string CardUnread =
        "Adapter budget: not known; its numbers could not be read, and the service reads them again by itself.";

    /// <summary>What a line of the numbers says while the numbers' file cannot be read.</summary>
    internal static string UnreadLine(string what) => $"{what}: not known while the budget's numbers cannot be read.";

    /// <summary>
    /// The sentence at the top while the service cannot read the budget's numbers' file, with the
    /// service's reason, in place of "Off": the numbers exist, are not lost, and are read again by
    /// the service by itself.
    /// </summary>
    internal static string UnreadSentence(string why) =>
        $"Not known: {Format.WithStop(why).TrimEnd('.')}. The numbers stored in the file are not lost: the service " +
        "reads the file again by itself every few seconds and shows them here once it can. Until then nothing " +
        "can be switched, entered or measured, so do not enter or measure them again.";

    /// <summary>The words for one step of a calibration.</summary>
    internal static string StepWords(CalibrationStep step) => step switch
    {
        CalibrationStep.CpuMinimum => "the CPU's curve",
        CalibrationStep.Reserve => "the system reserve",
        _ => "a step this window does not know",
    };

    internal static string PhaseWords(CalibrationPhase phase) => phase switch
    {
        CalibrationPhase.Idle => "with the machine idle",
        CalibrationPhase.Loaded => "with every core busy",
        _ => "in a phase this window does not know",
    };

    /// <summary>What is still missing before the budget can be switched on, each with what to do.</summary>
    internal static IReadOnlyList<string> MissingOf(BudgetState state, bool noMeter)
    {
        var missing = new List<string>();
        if (state.AdapterRatingMw is null) missing.Add(NeedsRating);
        if (state.Reserve is null) missing.Add(NeedsReserve);
        if (BudgetCurve.Rising(state).Count == 0) missing.Add(NeedsCurve);
        if (noMeter) missing.Add(NeedsMeter);
        return missing;
    }

    /// <summary>The cap the budget holds or would hold: the one held, else the standing one.</summary>
    private static long? CapOf(BudgetState state) => state.Clamp?.CapMhz ?? state.Clamp?.StandingCapMhz;

    /// <summary>The state in a sentence, at the top of the page.</summary>
    internal static string StateSentence(BudgetState state, bool missing)
    {
        if (state.Enabled)
        {
            return CapOf(state) is { } cap
                ? $"On. Every core is held to {cap} MHz while the machine runs on mains."
                : "On. No cap is held yet.";
        }

        if (missing) return "Off.";
        if (state.Clamp?.StandingCapMhz is not { } would)
        {
            return "Off. Everything it needs is stored; the service works out its cap when it is switched on.";
        }

        var floor = state.Clamp.OverByMw is { } over
            ? $" Even there the CPU's share cannot be met, by {Format.Watts(over)}."
            : string.Empty;
        return $"Off. Switched on, it holds every core to {would} MHz on mains, whether one core is busy or all of them." + floor;
    }

    /// <summary>The dashboard's one line of the budget.</summary>
    internal static string CardSentence(BudgetState state, bool missing)
    {
        if (state.Enabled)
        {
            return CapOf(state) is { } cap
                ? $"Adapter budget: on, every core held to {cap} MHz on mains."
                : "Adapter budget: on, no cap held yet.";
        }

        if (missing) return "Adapter budget: off; it still needs numbers that are missing.";
        return state.Clamp?.StandingCapMhz is { } would
            ? $"Adapter budget: off; switched on, it would hold every core to {would} MHz."
            : "Adapter budget: off; everything it needs is stored.";
    }

    /// <summary>
    /// The question before switching on, in this machine's figures from the state: the cap that
    /// will stand, that no core runs above it, what that costs, and the limit in watts that
    /// would not cost it.
    /// </summary>
    internal static BudgetQuestion SwitchOnQuestion(BudgetState state)
    {
        var clamp = state.Clamp;
        var paragraphs = new List<string>();
        if (clamp?.StandingCapMhz is { } cap)
        {
            paragraphs.Add(
                $"While the budget is on and the machine runs on mains, the service holds the CPU at all times " +
                $"to a cap of {cap} MHz on its frequency. No core runs above {cap} MHz, whether one core is busy " +
                "or all of them.");
            if (clamp.CpuShareMw is { } share && clamp.AllowanceMw is { } allowance && clamp.GpuLimitsMw is { } limits)
            {
                paragraphs.Add(
                    $"That keeps the CPU within its share of {Format.Watts(share)}: the {Format.Watts(allowance)} " +
                    $"the adapter leaves for the CPU and the GPUs, less {Format.Watts(limits)}, the highest limit " +
                    "the GPUs can be given.");
            }

            paragraphs.Add(
                $"What it costs: work that leans on one or two fast cores, as most games do, loses the speed " +
                $"those cores would have above {cap} MHz, although it would not have drawn much.");
        }
        else
        {
            paragraphs.Add(
                "While the budget is on and the machine runs on mains, the service holds the CPU at all times " +
                "to a cap on its frequency, which it works out when it is switched on. No core runs above that " +
                "cap, whether one core is busy or all of them.");
            paragraphs.Add(
                "What it costs: work that leans on one or two fast cores, as most games do, loses the speed " +
                "those cores would have above the cap, although it would not have drawn much.");
        }

        if (SwitchOnLearnedOf(state) is { } learnedInUse) paragraphs.Add(learnedInUse);

        paragraphs.Add(clamp?.FittingSustainedMw is { } fitting and > 0
            ? "A limit in watts does not cost that. Where the manufacturer's program of this machine lets you " +
              $"set the CPU's sustained power limit, {Format.Watts(fitting)} there holds the CPU to its share " +
              "without holding back single cores. GPUTuner does not set that limit."
            : "A limit in watts does not cost that. Where the manufacturer's program of this machine lets you " +
              "set the CPU's sustained power limit, a limit there holds the CPU down without holding back single " +
              "cores. GPUTuner does not set that limit.");
        paragraphs.Add("The budget stays on until it is switched off here or on the command line.");
        return new BudgetQuestion("Switch the adapter budget on", string.Join("\n\n", paragraphs), "Switch on");
    }

    /// <summary>The question before a measurement: what it does, how long it takes at most, and what to do first.</summary>
    internal static BudgetQuestion MeasureQuestion(CalibrationStep step) => step == CalibrationStep.Reserve
        ? new BudgetQuestion(
            "Measure the system reserve",
            "What it does: on battery, the battery's discharge is the whole machine's draw. The service reads " +
            "it and takes away what the CPU package and the GPUs draw, first with the machine idle and then " +
            "with every core busy. The higher of the two figures is stored as the reserve: what everything " +
            "draws that is neither the CPU package nor a GPU.\n\n" +
            "How long: about a minute and a half.\n\n" +
            "Now: unplug the power adapter, then press Measure. The battery needs enough charge; the service " +
            "refuses to start otherwise and says why. Set the screen as you use it, and leave the machine alone " +
            "until the measurement ends.\n\n" +
            "Afterwards: plug the power adapter in again, when the page says the measurement has ended.",
            "Measure")
        : new BudgetQuestion(
            "Measure the CPU's curve",
            "What it does: on mains, the service first sets the cap on the processor's frequency to its floor. " +
            "Then it keeps every core busy and raises the cap step by step, reading what the CPU package draws " +
            "at each cap, until the cap no longer holds the CPU down or the CPU and the GPUs together come near " +
            "what the adapter gives. Then the load is stopped and the cap taken away again. The draws at each " +
            "cap are the curve; the first of them is the CPU minimum.\n\n" +
            "How long: at most about three minutes. The machine is slow while it runs, and the fans rise.\n\n" +
            "First:\n" +
            "• Plug the power adapter in, and leave it in.\n" +
            "• Close every game and every program that uses the GPU: the measurement is refused while the " +
            "GPU is busy.\n" +
            "• Put the machine in the state in which it draws the most: its highest performance mode in " +
            "the manufacturer's program, and any external cooler or dock that lets it draw more attached. A " +
            "curve measured while the machine holds the CPU down says too little about the days when it does " +
            "not.\n" +
            "• Clear a cap on the processor's frequency that was set by hand (gputuner cpu-cap clear).",
            "Measure");

    /// <summary>
    /// The line of the total draw limit: the user's own or the rating, and beside it the limit
    /// in use where a learned one is lower, as the state says it.
    /// </summary>
    internal static string LimitLineOf(BudgetState state)
    {
        var line = OwnLimitLineOf(state);
        return LearnedInUse(state) is { } inUse
            ? line.TrimEnd('.') + $"; in use: {Format.Watts(inUse)}, learned."
            : line;
    }

    private static string OwnLimitLineOf(BudgetState state) => (state.TotalDrawLimitMw, state.AdapterRatingMw) switch
    {
        ({ } own, { } rating) =>
            $"Total draw limit: {Format.Watts(own)}, set by hand (the adapter's rating is {Format.Watts(rating)}).",
        ({ } own, null) => $"Total draw limit: {Format.Watts(own)}, set by hand (no adapter rating is stored).",
        (null, { } rating) => $"Total draw limit: {Format.Watts(rating)}, the adapter's rating (no lower limit is set).",
        _ => "Total draw limit: not known until the adapter's rating is stored.",
    };

    /// <summary>The line of the system reserve: its figure, where it came from and when.</summary>
    internal static string ReserveLineOf(Reserve? reserve) => reserve switch
    {
        null => "System reserve: not stored. Measure it on battery, or enter it.",
        { Origin: ReserveOrigin.Entered } =>
            $"System reserve: {Format.Watts(reserve.Mw)}, entered by hand {Format.LocalTime(reserve.AtUnixS)}.",
        { Origin: ReserveOrigin.Measured } =>
            $"System reserve: {Format.Watts(reserve.Mw)}, measured {Format.LocalTime(reserve.AtUnixS)}.",
        _ => $"System reserve: {Format.Watts(reserve.Mw)}, stored {Format.LocalTime(reserve.AtUnixS)}.",
    };

    /// <summary>The idle and loaded figures of a measured reserve, and whether a GPU went uncounted.</summary>
    internal static IReadOnlyList<string> ReserveDetailOf(Reserve? reserve)
    {
        if (reserve is null) return [];
        var lines = new List<string>();
        if (reserve is { IdleMw: { } idle, LoadedMw: { } loaded })
        {
            lines.Add(reserve.Origin == ReserveOrigin.Entered
                ? $"The measurement before it found {Format.Watts(idle)} with the machine idle and " +
                  $"{Format.Watts(loaded)} with every core busy."
                : $"{Format.Watts(idle)} with the machine idle and {Format.Watts(loaded)} with every core busy; " +
                  "the higher of the two is used.");
        }

        if (reserve.GpuUncounted) lines.Add(GpuUncounted);
        return lines;
    }

    /// <summary>The line of the CPU's curve: how many points, over which caps, and when it was measured.</summary>
    internal static string CurveLineOf(BudgetState state)
    {
        var rising = BudgetCurve.Rising(state);
        if (rising.Count == 0) return "CPU's curve: not measured. Measure it on mains.";
        var first = rising[0];
        // The points carry no time of their own; the calibration stores its first point as the
        // CPU minimum, so the CPU minimum's time is the curve's where the two agree on the cap.
        var when = state.CpuMinimum is { } minimum && minimum.CapMhz == first.CapMhz
            ? "measured " + Format.LocalTime(minimum.AtUnixS)
            : "when it was measured is not given";
        var span = rising.Count == 1
            ? $"1 point, at {first.CapMhz} MHz"
            : $"{rising.Count} points from {first.CapMhz} to {rising[^1].CapMhz} MHz";
        return $"CPU's curve: {span}, {when}; its first point is the CPU minimum.";
    }

    /// <summary>The line of a calibration under way, with the time left at most at <paramref name="nowUnixS"/>.</summary>
    internal static string RunLineOf(CalibrationRun run, long nowUnixS)
    {
        var left = run.EndsAtUnixS - nowUnixS;
        var time = left > 0 ? $"at most {left} s left" : "its end time has passed";
        return $"Measuring {StepWords(run.Step)}, {PhaseWords(run.Phase)}: {time}.";
    }

    /// <summary>One point of the curve as it came, with the cap that followed it.</summary>
    internal static string PointLineOf(CurvePoint point, long? nextMhz) => nextMhz is { } next && next != point.CapMhz
        ? $"{point.CapMhz} MHz: {Format.Watts(point.Mw)}; the next point is at {next} MHz."
        : $"{point.CapMhz} MHz: {Format.Watts(point.Mw)}.";

    /// <summary>How the newest calibration ended.</summary>
    internal static string OutcomeLineOf(CalibrationOutcome outcome) =>
        $"Newest measurement: {StepWords(outcome.Step)}, ended {Format.LocalTime(outcome.AtUnixS)}; " +
        (outcome.Stored ? "its figure was stored." : "nothing was stored.");

    /// <summary>A refusal of the service's after a prefix ("Not saved: "), in its own sentence.</summary>
    internal static string Refused(string prefix, ServiceErrorException ex) => ex switch
    {
        NotPermittedException => NotPermitted,
        ServiceNotElevatedException => ServiceNeedsAdministrator,
        _ => prefix + Format.Sentence(ex.Message),
    };

    internal static string Unanswered(string what) =>
        $"The GPUTuner service did not answer in time, so it is not known whether {what}. Reconnecting to read what holds.";

    internal static string LostBefore(string what) =>
        $"The connection to the GPUTuner service was lost before it answered, so it is not known whether {what}.";
}
