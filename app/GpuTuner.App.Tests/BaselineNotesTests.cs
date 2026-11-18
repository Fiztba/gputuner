using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A baseline's notes: findings that are shown and that never make the baseline untrusted.
/// </summary>
public sealed class BaselineNotesTests
{
    private const string Trusted =
        "Baseline trusted: no external modifications were detected when it was recorded.";

    private static ExternalModification Note(string description) =>
        new(ModificationKind.OtherToolState, description, "a file");

    [Fact]
    public void ATrustedBaselineWithoutNotesSaysOnlyThatItIsTrusted()
    {
        Assert.Equal(Trusted, GpuViewModel.TrustedSummary(null));
        Assert.Equal(Trusted, GpuViewModel.TrustedSummary([]));
        Assert.Equal(Trusted, GpuViewModel.TrustedSummary([Note("  ")]));
    }

    [Fact]
    public void NotesAreAddedInTheServicesWordsAndEachEndsWithAStop()
    {
        var summary = GpuViewModel.TrustedSummary(
            [Note("The previous app left a journal"), Note("It proves nothing now.")]);
        Assert.Equal(
            Trusted + " Noted: The previous app left a journal. It proves nothing now.", summary);
    }
}
