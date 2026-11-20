using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class LimitRowViewModel
{
    /// <summary>The note under a limit that is available but has no range the window can offer.</summary>
    internal const string NoUsableRange =
        "The service reported no range for this limit that the window can offer, so it cannot " +
        "be changed here.";

    /// <summary>The note of a read-only limit when the service gives no reason.</summary>
    internal const string ReadOnlyWithoutReason =
        "the service has not confirmed that this limit can be changed here.";

    /// <summary>
    /// The one line of a control that is not available: "Memory rail current limit: not
    /// available on this GPU: the graphics driver reports no limit ...".
    /// </summary>
    internal static string UnavailableLine(LimitKind kind, ControlInfo? control)
    {
        var why = Why(control);
        return why is null
            ? kind.Heading + ": not available on this GPU."
            : kind.Heading + ": not available on this GPU: " + why;
    }

    /// <summary>
    /// The note under the row, and the note that the first change is a test (the card's, said
    /// once). An unavailable control's reason is its one line, not a note.
    /// </summary>
    private static (string Note, string? TestNote) DescribeNote(ControlInfo control, bool hasRange) =>
        control.State switch
        {
            CapabilityState.Unavailable => (string.Empty, null),
            CapabilityState.ReadOnly => ("Read-only: " + (Why(control) ?? ReadOnlyWithoutReason), null),
            _ when !hasRange => (NoUsableRange, null),
            CapabilityState.Unverified => (string.Empty, ServiceNote(control) ?? TuningViewModel.FirstChangeIsATest),
            _ => (ServiceNote(control) ?? string.Empty, null),
        };

    /// <summary>The service's own note, as a sentence; null when it gave none.</summary>
    private static string? ServiceNote(ControlInfo control) =>
        string.IsNullOrWhiteSpace(control.Note) ? null : Format.Sentence(control.Note);

    /// <summary>
    /// The service gives the reason of an unavailable control as its reason and that of a
    /// read-only one as its note. Either is taken from wherever it is; null when there is none.
    /// </summary>
    private static string? Why(ControlInfo? control) =>
        !string.IsNullOrWhiteSpace(control?.Reason) ? Format.WithStop(control.Reason)
        : !string.IsNullOrWhiteSpace(control?.Note) ? Format.WithStop(control.Note)
        : null;
}
