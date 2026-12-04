using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the page about a reload of the graphics driver: what a reload does, the line
/// while one is under way, and one line for each way it can end (the questions are in
/// OverrideViewModel.Questions.cs). The meaning is the contract's ("Without a restart of
/// Windows") and the command line's (ceiling/reload/text.rs), in sentences that fit a window.
/// </summary>
public sealed partial class OverrideViewModel
{
    internal const string ReloadLabel = "Reload the graphics driver now...";


    /// <summary>The line while a reload of the window's own is under way.</summary>
    internal const string ReloadingLine =
        "The graphics driver is being reloaded: the display adapter is restarted, and the screen " +
        "may go black for a moment. The window reconnects to the service by itself and says here " +
        "what came of it.";

    internal const string NothingToReload =
        "Nothing had to be reloaded: the driver holds none of GPUTuner's values.";

    internal const string ProofDone =
        "The proof is done: it passed, and once it was removed the driver reports the factory " +
        "value again.";

    /// <summary>
    /// The GPU's utilisation in the latest reading, when it is not idle or cannot be told; null when
    /// idle. A GPU that the service leaves alone (resting, or switched off by Windows) is idle by
    /// Windows' own counters: its sample has no readings because nothing uses it.
    /// </summary>
    internal static string? BusyLine(TelemetrySample? sample)
    {
        if (sample is null) return "How busy the GPU is could not be told: no reading of it has arrived.";
        if (sample.State is GpuState.Resting or GpuState.PoweredDown) return null;
        if (sample.GpuUtilPercent is null) return "How busy the GPU is could not be told: the latest reading does not say.";
        var parts = new List<string>();
        foreach (var (what, percent) in new[]
                 {
                     ("graphics", sample.GpuUtilPercent), ("video encoder", sample.EncoderUtilPercent),
                     ("video decoder", sample.DecoderUtilPercent),
                 })
        {
            if (percent is > 0) parts.Add($"{what} {percent.Value.ToString(CultureInfo.InvariantCulture)} %");
        }

        return parts.Count == 0
            ? null
            : $"The GPU is not idle in the latest reading: {string.Join(", ", parts)}. A program is using it.";
    }


    /// <summary>One line per value of <paramref name="plan"/>, each indented.</summary>
    internal static string ValuesOf(OverridePlan plan) =>
        string.Join("\n", (plan.Values ?? []).Where(v => v is not null).Select(v => "  " + ValueLine(v)));

    /// <summary>The state's line while a reload that the service began is still under way.</summary>
    internal static string ReloadUnderWayText(long begunAtUnixS) =>
        $"A reload of the graphics driver began {Format.LocalTime(begunAtUnixS)} and is under way: the " +
        "display adapter is being restarted. What came of it shows here once the driver has loaded again.";

    /// <summary>How a reload ended, by name.</summary>
    internal enum Ending { ProofPassed, InForce, Removed, Ineffective, Unexpected, ReloadFailed, StillWaiting, Other }

    /// <summary>How the state <paramref name="state"/>, which no longer says a reload is under way, ended it.</summary>
    internal static Ending EndingOf(OverrideState state) => state.Status switch
    {
        OverrideStatus.OnTrial when state.Own?.Proof == true => Ending.ProofPassed,
        OverrideStatus.OnTrial or OverrideStatus.Kept => Ending.InForce,
        OverrideStatus.None => Ending.Removed,
        OverrideStatus.Ineffective => Ending.Ineffective,
        OverrideStatus.Unexpected => Ending.Unexpected,
        OverrideStatus.ReloadFailed => Ending.ReloadFailed,
        OverrideStatus.Written or OverrideStatus.RemovalPending => Ending.StillWaiting,
        _ => Ending.Other,
    };

    /// <summary>Whether a reload begun at <paramref name="begun"/> ended where it was meant to.</summary>
    internal static bool AsMeant(OverrideStatus begun, Ending ending) =>
        (begun, ending) is (OverrideStatus.Written, Ending.InForce or Ending.ProofPassed)
            or (OverrideStatus.RemovalPending, Ending.Removed);

    /// <summary>The one line that says what came of a reload.</summary>
    internal static string EndingLine(OverrideState state) => EndingOf(state) switch
    {
        Ending.ProofPassed =>
            "What came of the reload: the proof passed. The driver loaded the value and reported exactly " +
            "the planned change, and nothing else moved.",
        Ending.InForce when state.Status == OverrideStatus.Kept =>
            "What came of the reload: the override is in force, and kept.",
        Ending.InForce =>
            "What came of the reload: the override is in force, on trial. The driver loaded the values " +
            "and reported exactly the planned change, and nothing else moved.",
        Ending.Removed when state.ForeignRemoved?.AfterLoad is { AtFactory: false } after =>
            "What came of the reload: the driver loaded again without the values another program wrote. " +
            "Whether it reports the factory values could not be checked: " + Format.WithStop(after.Text),
        Ending.Removed when state.ForeignRemoved is not null =>
            "What came of the reload: the values another program wrote are removed, and the driver reports " +
            "the factory values of the firmware image again.",
        Ending.Removed =>
            "What came of the reload: the override is removed, and the driver reports the factory values again.",
        Ending.Ineffective =>
            "What came of the reload: closed as ineffective. The maximum the values set did not move, so " +
            "the override does not work on this machine; the service deleted the values.",
        Ending.Unexpected =>
            "What came of the reload: closed as unexpected. The driver reported a change that was not " +
            "planned; the service deleted the values and reloaded the driver once more.",
        Ending.ReloadFailed =>
            "What came of the reload: closed as reload failed. The display adapter did not come back as it " +
            "should; the service deleted the values and restarted the adapter once more. If the screen or " +
            "the GPU is still not as it was, restart Windows.",
        Ending.StillWaiting when state.Status == OverrideStatus.RemovalPending =>
            "What came of the reload: still waiting. The driver loaded again but still reports the values " +
            "that were deleted, so the removal is still pending.",
        Ending.StillWaiting =>
            "What came of the reload: still waiting. The driver loaded again but reports the factory " +
            "values, so the override is written and not in force.",
        _ => "What came of the reload: the override is now " + ShortStatus(state.Status) + ".",
    };

    /// <summary>Windows' answer that it cannot restart the adapter now, with the state that stays.</summary>
    internal static string WindowsRestartLine(OverrideState state) =>
        "Windows answered that it cannot restart the display adapter now: this machine needs a restart " +
        "of Windows for the driver to load again. Nothing else was done, and the override stays " +
        ShortStatus(state.Status) + ".";

    internal const string OtherAnswer =
        "The service answered the reload in a way this version of the window does not know. What holds " +
        "now is shown above.";

    /// <summary>Ninety seconds without an end, and what was seen last.</summary>
    internal static string TimedOutLine(string why) =>
        $"No end of the reload within 90 seconds: {why}. The service goes on by itself; Read again shows " +
        "what holds.";

    /// <summary>What the wait saw last, when the state still says the reload is under way.</summary>
    internal static string UnderWayWhy(long begunAtUnixS) =>
        $"the state still says that the reload begun {Format.LocalTime(begunAtUnixS)} is under way";

    internal const string NotReadSinceWhy = "the window has not read the override's state since the reload began";

    internal const string LostWhy = "the connection to the service was lost, as it is once the display adapter is back";

    internal const string SilentWhy = "the service did not answer a read in time";

    /// <summary>A step after a reload whose connection was lost, and no new one answered it within ten seconds.</summary>
    internal static string LostStep(string what) =>
        "The connection to the GPUTuner service was lost before it answered, and no new connection " +
        $"answered within 10 seconds, so it is not known whether {what}. Read again shows what holds.";

    /// <summary>A step that never reached the service within ten seconds.</summary>
    internal const string UndeliveredStep =
        "The request did not reach the GPUTuner service within 10 seconds, so it changed nothing. Read " +
        "again shows what holds.";

    /// <summary>A status in a few words.</summary>
    internal static string ShortStatus(OverrideStatus status) => status switch
    {
        OverrideStatus.None => "not there",
        OverrideStatus.Written => "written, and not loaded by the driver",
        OverrideStatus.RemovalPending => "removal pending",
        OverrideStatus.OnTrial => "in force, on trial",
        OverrideStatus.Kept => "in force, kept",
        OverrideStatus.Ineffective => "closed as ineffective",
        OverrideStatus.Unexpected => "closed as unexpected",
        OverrideStatus.RemovedAtStart => "removed at start",
        OverrideStatus.IdentityChanged => "closed because the GPU's identity changed",
        OverrideStatus.RemovedInSafeMode => "removed in Safe Mode",
        OverrideStatus.RemovedExternally => "removed by something else",
        OverrideStatus.ReloadFailed => "closed as reload failed",
        OverrideStatus.Unknown => "not known",
        _ => "in a state this version of the window does not know",
    };

    /// <summary>What a step of the proof's chain came to, in a few words.</summary>
    internal static string ShortEnding(OverrideState state) => EndingOf(state) switch
    {
        Ending.ProofPassed => "the proof passed",
        Ending.InForce => "the override is in force",
        Ending.Removed => "the driver reports the factory value again",
        _ => ShortStatus(state.Status),
    };

    /// <summary>What takes the proof's value away from where <paramref name="state"/> stands.</summary>
    internal static string TakeAwayLine(OverrideState? state) => state?.Status switch
    {
        OverrideStatus.None => "Nothing of GPUTuner's is left to take away.",
        OverrideStatus.Written or OverrideStatus.OnTrial or OverrideStatus.Kept =>
            RemoveLabel + " under Details, The raise, takes the value away.",
        OverrideStatus.RemovalPending =>
            "The value is deleted; the driver lets go of it when it loads again: " + ReloadLabel +
            " under Details, The raise, or a restart of Windows.",
        OverrideStatus.Ineffective or OverrideStatus.Unexpected or OverrideStatus.RemovedAtStart
            or OverrideStatus.IdentityChanged or OverrideStatus.RemovedInSafeMode or OverrideStatus.ReloadFailed =>
            "The service has already deleted the value; where the driver still reports it, a restart of " +
            "Windows brings the factory value back.",
        _ => "What is in the driver's settings is under Details, The raise; " + RemoveLabel + " there takes GPUTuner's values away.",
    };

    /// <summary>Where the proof's chain stopped, the state it stopped at, and what takes the value away.</summary>
    internal static string StoppedLine(int step, OverrideState? state) =>
        $"The proof stopped at step {step.ToString(CultureInfo.InvariantCulture)}: that step did not end as " +
        "it should. The override is now " + (state is null ? "not known" : ShortStatus(state.Status)) + ". " +
        TakeAwayLine(state);
}
