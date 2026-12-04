using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>The words of the CPU limits on the Limits page: few, and the service's own where it gives a reason.</summary>
public sealed partial class CpuCapViewModel
{
    public const string Heading = "Processor";

    internal const string Prefix = "Processor limits: ";

    internal const string OlderService = "Processor limits: the installed service is older than this window.";

    internal const string NoGroupsWords = "the service lists no groups of cores";

    internal const string Kept = "Processor limits are kept across restarts.";

    internal const string AppliedWords = "Processor limits applied.";

    internal const string TakenAwayWords = "Processor limits taken away.";

    internal const string NotAppliedPrefix = "Processor limits not applied: ";

    internal const string NotTakenAwayPrefix = "Processor limits not taken away: ";

    internal const string NoAnswer = "No answer about the processor limits. Reconnecting.";

    internal const string ConnectionLost = "The connection was lost before the processor limits were answered.";

    internal const string UnreadableAnswer = "the answer could not be read by this window.";

    internal const string PutBackFailed = "The processor is still limited: the power plan could not be put back.";

    internal const string ReadFailedPrefix = "Processor limits could not be read: ";

    /// <summary>The words for an incident's kind, to follow its time.</summary>
    private static string KindWords(CpuCapIncidentKind kind) => kind switch
    {
        CpuCapIncidentKind.Dropped => "dropped",
        CpuCapIncidentKind.PlanChanged => "the power plan changed",
        CpuCapIncidentKind.PutBackAtStart => "put back at start",
        CpuCapIncidentKind.ApplyFailed => "not applied",
        CpuCapIncidentKind.PutBackFailed => "not put back",
        _ => "an incident",
    };

    /// <summary>"Processor limits, 3 Dec 14:02, dropped: the service's sentence."</summary>
    internal static string IncidentWords(CpuCapIncident incident) =>
        $"Processor limits, {Format.LocalTime(incident.AtUnixS)}, {KindWords(incident.Kind)}: {Format.WithStop(incident.Detail)}";

    /// <summary>A CPU outcome joined to the GPU's line as one clause: "Applied and read back: …; processor limits applied."</summary>
    internal static string Join(string? gpuLine, string cpuLine, bool cpuDone)
    {
        if (string.IsNullOrEmpty(gpuLine)) return cpuLine;
        if (!cpuDone) return gpuLine + " " + cpuLine;
        return gpuLine.TrimEnd().TrimEnd('.') + "; " + char.ToLowerInvariant(cpuLine[0]) + cpuLine[1..];
    }
}
