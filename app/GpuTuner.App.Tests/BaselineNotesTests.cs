using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The baseline in Overview's Details: one line for its state, and one for each thing the
/// service found, in the service's words. Nothing is said twice, and the kind a finding is
/// filed under and its evidence stay out of the window (owner, 2026-12-02).
/// </summary>
public sealed class BaselineNotesTests
{
    private static readonly SystemGpu Gpu =
        System.Text.Json.JsonSerializer.Deserialize<SystemInfo>(
            FakeService.Example(Methods.GetSystem)["result"]!, JsonOptions.Wire)!.Gpus[0];

    private static ExternalModification Found(string description, ModificationKind kind = ModificationKind.Other) =>
        new(kind, description, "2 value(s): romOverride00, romOverride01");

    private static Baseline Baseline(bool trusted, params ExternalModification[] found) =>
        new(new BaselineKey(null, null, null), new Dictionary<string, BaselineValue>(), found, trusted, 1_762_790_000);

    private static GpuViewModel With(Baseline? baseline)
    {
        var gpu = new GpuViewModel(Gpu);
        gpu.ApplyBaseline(baseline);
        return gpu;
    }

    [Fact]
    public void ATrustedBaselineIsOneLine()
    {
        var gpu = With(Baseline(trusted: true));
        Assert.Equal(GpuViewModel.BaselineFactory, gpu.BaselineLine);
        Assert.Empty(gpu.BaselineFindings);
        Assert.False(gpu.HasBaselineFindings);
        Assert.False(gpu.BaselineUntrusted);
        Assert.False(gpu.HasModifications);
    }

    [Fact]
    public void ATrustedBaselinesNotesAreItsFindingsAndDoNotMakeItUntrusted()
    {
        var baseline = Baseline(trusted: true) with
        {
            Notes = [Found("the previous app left a journal"), Found("  "), Found("It proves nothing now.")],
        };
        var gpu = With(baseline);
        Assert.Equal(GpuViewModel.BaselineFactory, gpu.BaselineLine);
        Assert.Equal(["The previous app left a journal.", "It proves nothing now."], gpu.BaselineFindings);
        Assert.False(gpu.BaselineUntrusted);
        Assert.False(gpu.HasModifications);
    }

    [Fact]
    public void AnUntrustedBaselineSaysSoOnceAndGivesEachFindingInTheServicesWordsOnly()
    {
        const string own = "This app's own power-ceiling override values are in this GPU's driver key";
        var gpu = With(Baseline(trusted: false, Found(own), Found("another tool left settings", ModificationKind.OtherToolState)));

        Assert.Equal(GpuViewModel.BaselineNotFactory, gpu.BaselineLine);
        Assert.Equal([own + ".", "Another tool left settings."], gpu.BaselineFindings);
        Assert.True(gpu.BaselineUntrusted);
        Assert.True(gpu.HasModifications);

        // Neither the evidence nor the kind's name, and the state is not said again.
        var all = string.Join(" ", gpu.BaselineFindings);
        Assert.DoesNotContain("romOverride", all);
        Assert.DoesNotContain("evidence", all);
        Assert.DoesNotContain("Other modification", all);
        Assert.DoesNotContain("factory state", all);
    }

    [Fact]
    public void AnUntrustedBaselineWithoutFindingsIsStillOneLine()
    {
        var gpu = With(Baseline(trusted: false));
        Assert.Equal(GpuViewModel.BaselineNotFactory, gpu.BaselineLine);
        Assert.Empty(gpu.BaselineFindings);
    }

    [Fact]
    public void ATrustedBaselineWithModificationsSaysThatChangesWereFound()
    {
        var gpu = With(Baseline(trusted: true, Found("a value differs from its default")));
        Assert.Equal(GpuViewModel.BaselineChanged, gpu.BaselineLine);
        Assert.Equal(["A value differs from its default."], gpu.BaselineFindings);
        Assert.False(gpu.BaselineUntrusted);
        Assert.True(gpu.HasModifications);
    }

    [Fact]
    public void NoBaselineAndOneThatCouldNotBeReadAreEachOneLine()
    {
        var none = With(null);
        Assert.Equal(GpuViewModel.BaselineNone, none.BaselineLine);
        Assert.Empty(none.BaselineFindings);

        var unread = new GpuViewModel(Gpu);
        Assert.Equal(GpuViewModel.BaselineNotLoaded, unread.BaselineLine);
        unread.ApplyBaselineError("the baseline file is not valid JSON");
        Assert.Equal(GpuViewModel.BaselineNotRead, unread.BaselineLine);
        Assert.Equal(["The baseline file is not valid JSON."], unread.BaselineFindings);
        Assert.True(unread.BaselineUnreadable);
        Assert.False(unread.BaselineUntrusted);

        // Read after all: the error's line goes.
        unread.ApplyBaseline(Baseline(trusted: true));
        Assert.False(unread.BaselineUnreadable);
        Assert.Empty(unread.BaselineFindings);
    }

    [Fact]
    public void EveryLineIsShort()
    {
        foreach (var line in new[]
                 {
                     GpuViewModel.BaselineNotLoaded, GpuViewModel.BaselineNone, GpuViewModel.BaselineNotRead,
                     GpuViewModel.BaselineNotFactory, GpuViewModel.BaselineChanged, GpuViewModel.BaselineFactory,
                 })
        {
            Assert.Single(DesignRules.Sentences(line));
            Assert.InRange(line.Length, 1, 60);
        }
    }
}
