using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The dashboard's words about a GPU that is left alone or kept awake ("The idle GPU" in the
/// contract, "What the clients are told"): in place of the readings when the newest sample is
/// not awake, and one quiet line beside them when it is awake only because of GPUTuner's own work.
/// </summary>
public sealed partial class GpuViewModel
{
    internal const string RestingText =
        "Nothing is using this GPU, so GPUTuner is not reading it: that lets Windows switch it off. " +
        "Its readings come back as soon as something uses it.";

    internal const string PoweredDownText =
        "Windows has switched this GPU off while nothing uses it. GPUTuner reads nothing from it, so " +
        "that it stays off.";

    internal const string OtherStateText =
        "The service reports a state of this GPU that this version of the window does not know.";

    /// <summary>The words shown in place of the readings for a GPU in <paramref name="state"/>; empty for an awake one.</summary>
    internal static string StateTextOf(GpuState state) => state switch
    {
        GpuState.Awake => string.Empty,
        GpuState.Resting => RestingText,
        GpuState.PoweredDown => PoweredDownText,
        _ => OtherStateText,
    };

    /// <summary>The start of the line about a GPU that nothing uses and GPUTuner keeps awake.</summary>
    internal const string KeptAwakeStart = "Nothing is using this GPU, but GPUTuner keeps it awake: ";

    /// <summary>The quiet line beside the readings: what of GPUTuner's keeps the GPU awake, and how to let it go.</summary>
    internal static string KeptAwakeTextOf(KeepsAwake? reason) => reason switch
    {
        null => string.Empty,
        KeepsAwake.Applied =>
            KeptAwakeStart + "a tuning of GPUTuner's is applied to it. Put it back (Put back, on the " +
            "Tuning card) to let the GPU sleep.",
        KeepsAwake.Override =>
            KeptAwakeStart + "a power ceiling of GPUTuner's is in its driver's settings, and GPUTuner " +
            "watches the GPU for as long as that is there.",
        KeepsAwake.StartUpApply =>
            KeptAwakeStart + "what was applied when Windows started is still being checked. That takes " +
            "a minute or two.",
        KeepsAwake.Budget =>
            KeptAwakeStart + "the adapter budget is switched on, and it steers by every GPU's draw. " +
            "Switch it off (on the Adapter budget page) to let the GPU sleep.",
        KeepsAwake.Calibration => KeptAwakeStart + "a calibration is under way.",
        _ => KeptAwakeStart + "something this version of the window does not know.",
    };

    /// <summary>What the staleness mark says of a GPU whose newest sample was not awake: it showed no readings.</summary>
    internal const string StaleLeftAloneNote =
        "No samples are arriving from the service: what is said here of this GPU is from the last one.";
}
