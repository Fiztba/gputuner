using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class AutoTuneViewModel
{
    public const string Name = "Auto-tune";
    public const string FasterText = "Faster";
    public const string QuieterText = "Quieter";
    public const string MemoryText = "Memory";
    public const string StartText = "Start";
    public const string LengthNote = "About 40 minutes at full power.";
    public const string QuieterLengthNote = "About 50 minutes at full power.";
    public const string SaveNote = "The screen may go black for a moment. Save your work and close games first.";
    public const string OnBatteryNote = "Plug in the power adapter first.";
    public const string OtherGpuNote = "Another GPU is being tuned.";
    public const string TestNote = "A test is running.";
    public const string DoubtMessage = "This one may fail as well.";
    public const string NothingApplied = "Nothing from the search is applied.";
    public const string NothingChanged = "Nothing was changed.";

    internal const string ReadFailedPrefix = "The auto-tuner could not be read: ";
    internal const string NotStoppedPrefix = "Not stopped. ";
    internal const string NotDiscardedPrefix = "Not discarded. ";
    internal const string NoAnswer = "The service did not answer.";

    /// <summary>"+90 MHz", as the core clock's row has it.</summary>
    internal static string OffsetText(long khz) => string.Create(CultureInfo.InvariantCulture, $"{khz / 1000:+0;-0;+0} MHz");

    /// <summary>"About 31 min left".</summary>
    internal static string TimeLeftText(long seconds) => string.Create(
        CultureInfo.InvariantCulture, $"About {(Math.Max(1, seconds) + 59) / 60} min left");

    private static string DoingOf(SearchRun run) => run.Stage switch
    {
        SearchStage.Settling => "Warming up",
        SearchStage.Climbing => "Trying " + ValueOf(run.Goal, run.OffsetKhz),
        SearchStage.Proving => "Testing " + ValueOf(run),
        SearchStage.Fitting or SearchStage.Comparing => "Comparing " + ValueOf(run),
        SearchStage.Recovering => "Waiting for the graphics driver",
        _ => "Tuning",
    };

    /// <summary>"+90 MHz", or "+90 MHz at 131 W" where the search has set a power limit with it.</summary>
    private static string ValueOf(SearchRun run) =>
        ValueOf(run.Goal, run.OffsetKhz) + (run.PowerLimitMw is { } limit ? " at " + Whole(limit, "W") : string.Empty);

    /// <summary>"+90 MHz" of the core clock, or "memory +400 MHz".</summary>
    private static string ValueOf(SearchGoal goal, long khz) => (goal == SearchGoal.Memory ? "memory " : string.Empty) + OffsetText(khz);

    private static string EndedTitleOf(SearchResult ended) => ended.Outcome switch
    {
        SearchOutcome.Nothing when ended.Goal == SearchGoal.Quieter => "No quieter setting found on this GPU",
        SearchOutcome.Nothing when ended.Goal == SearchGoal.Memory => "No faster memory setting found on this GPU",
        SearchOutcome.Nothing => "No faster setting held on this GPU",
        SearchOutcome.OwnErrors => TestsViewModel.OwnSettingsFailedTitle,
        _ => "The auto-tuner did not finish",
    };

    private static string Whole(long? thousandths, string unit) => Format.Scaled(thousandths, 1000.0, "0", unit);
}
