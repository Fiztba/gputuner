using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The questions of the override's parts under the Limits page's Details, each short, with "More
/// details" (docs/ARCHITECTURE.md, "The questions (owner, 2026-12-04)"): the removal, the lone
/// reload, another program's values, the switch, and replacing the firmware image. Figures are
/// the state's own; value names, sizes and hashes are only under "More details".
/// </summary>
public sealed partial class OverrideViewModel
{
    // The removal.

    internal const string RemoveTitle = "Remove the raise?";

    internal const string PartlyRemoveTitle = "Remove what is left of the raise?";

    internal const string RemoveNowLabel = "Remove and reload";

    internal const string RemoveLaterLabel = "Remove at restart";

    internal const string BackToFactoryLine = "The maximums go back to factory; a limit above it is put back first.";

    internal const string ReloadNowLine = "Reloading now blacks the screen for a few seconds, and a running game may close.";

    internal const string LeftAloneLine = "Values another program changed are left alone.";

    internal const string DriverKeeps =
        "The driver keeps the raised maximums until it loads again: at once with a reload, or at the next restart of Windows.";

    // The lone reload.

    internal const string ReloadTitle = "Reload the graphics driver?";

    internal const string ReloadGoLabel = "Reload";

    internal const string LoadsLine = "It loads the values that were written.";

    internal const string LetsGoLine = "It lets go of the values that were removed.";

    internal const string ScreenBlackLine = "The screen may go black for a few seconds, and a running game may close.";

    internal const string LoadCheck =
        "The service then checks what the driver reports. If it is not exactly the planned change, the service removes the values by itself.";

    internal const string RemovalCheck = "The service then checks that the driver reports the factory values again.";

    internal const string TakeBack = "A reload cannot be undone. \"Remove the raise...\" under Details deletes the values.";

    // Said in the details of every question that reloads.

    internal const string ReloadRestarts = "A reload restarts the display adapter, so that the driver loads again.";

    internal const string ScreenNotBack =
        "If the screen stays black: wait 30 seconds. The service then removes the values and restarts the adapter by itself. " +
        "If it is still black, restart Windows.";

    internal const string WindowsNotBack =
        "If Windows does not start: start it in Safe Mode, where the service removes the values by itself. Without the " +
        "service: gputuner override remove --offline, from an administrator terminal.";

    // Another program's values.

    internal const string ForeignTitle = "Remove another program's values?";

    internal const string RemoveGoLabel = "Remove";

    internal const string SavedFirstLine = "They are saved to a file first.";

    internal const string DriverKeepsThemLine = "The driver keeps them until it reloads or Windows restarts.";

    internal const string ForeignAfterwards =
        "Afterwards \"Reload the graphics driver now...\" is offered beside a restart of Windows; with GPUTuner's own " +
        "values beside them, only a restart. GPUTuner writes no override until then.";

    // The switch.

    internal const string AllowTitle = "Allow raises that are not validated?";

    internal const string AllowGoLabel = "Allow";

    internal const string NoValidationLine = "No validation exists yet; without this no maximum can be raised.";

    internal const string WholeMachineLine = "It holds for the whole machine until it is switched off.";

    internal const string ValidationWouldBe =
        "Validation would be a thermal soak that shows a raised maximum is safe on this machine.";

    /// <summary>The question before the switch is set by hand.</summary>
    internal static readonly Question AllowQuestion = new(AllowTitle, [NoValidationLine, WholeMachineLine], AllowGoLabel)
    {
        Details = ValidationWouldBe,
        IsCaution = true,
    };

    // The firmware image.

    internal const string ReplaceTitle = "Replace the firmware image?";

    internal const string ReplaceGoLabel = "Replace";

    internal const string RefusedLine = "A file that is not this GPU's firmware is refused, and the held one stays.";

    /// <summary>What a reload does, with how busy the GPU is when it is not idle.</summary>
    internal static string RestartsWith(TelemetrySample? sample) =>
        BusyLine(sample) is { } busy ? ReloadRestarts + " " + busy : ReloadRestarts;

    /// <summary>
    /// The one question before this app's values are removed: reload now, leave it to the next
    /// restart of Windows, or cancel. After another program changed part of the raise, what is
    /// left of it.
    /// </summary>
    internal static Question RemoveQuestion(TelemetrySample? sample, OverrideState? state = null)
    {
        var partly = state?.Status == OverrideStatus.RemovedExternally;
        List<string> lines = [BackToFactoryLine, ReloadNowLine];
        if (partly) lines.Add(LeftAloneLine);
        return new Question(partly ? PartlyRemoveTitle : RemoveTitle, lines, RemoveNowLabel)
        {
            OtherLabel = RemoveLaterLabel,
            Details = Question.Paragraphs(DriverKeeps, RestartsWith(sample), ScreenNotBack),
            IsCaution = true,
        };
    }

    /// <summary>The one question before the lone reload: what it is for here, and what it costs.</summary>
    internal static Question ReloadQuestion(OverrideState state, TelemetrySample? sample)
    {
        var removal = state.Status == OverrideStatus.RemovalPending;
        return new Question(ReloadTitle, [removal ? LetsGoLine : LoadsLine, ScreenBlackLine], ReloadGoLabel)
        {
            Details = Question.Paragraphs(
                removal ? RemovalCheck : LoadCheck, RestartsWith(sample), removal ? null : TakeBack,
                ScreenNotBack + " " + WindowsNotBack),
            IsCaution = true,
        };
    }

    /// <summary>The one question before another program's values are removed; their names are under "More details".</summary>
    internal static Question ForeignQuestion(IEnumerable<KeyValue> foreign) =>
        new(ForeignTitle, [SavedFirstLine, DriverKeepsThemLine], RemoveGoLabel)
        {
            Details = Question.Paragraphs("Values: " + string.Join(", ", foreign.Select(v => v.Name)) + ".", ForeignAfterwards),
        };

    /// <summary>The question before an image the service holds is replaced, in the state's own figures.</summary>
    internal static Question ReplaceQuestion(FirmwareImageInfo held, string name, long bytes) => new(
        ReplaceTitle,
        [$"The service holds one for this GPU, taken {Format.LocalDate(held.TakenAtUnixS)}.", RefusedLine],
        ReplaceGoLabel)
    {
        Details = Question.Paragraphs(
            $"Held: {Bytes(held.Bytes)}, SHA-256 {(string.IsNullOrEmpty(held.Sha256) ? "not given" : held.Sha256)}.",
            $"New: {name}, {Bytes(bytes)}."),
    };
}
