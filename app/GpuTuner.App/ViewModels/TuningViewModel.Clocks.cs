using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The clocks of the selected GPU, for the Clocks page (<see cref="ClocksViewModel"/>): the V/F
/// curve, and the memory clock's row, which is one of <see cref="Limits"/> and stands on
/// that page instead of the Limits page. The curve's offsets are one more value of the GPU's
/// tuning, as the fans' setting is: the page's pending offsets go out with Apply in the same
/// apply as every other page's (<see cref="Sending"/>, <see cref="VfSending"/>), Put back, the
/// trial, Keep and the profiles are the card's own, and the page rests again wherever the
/// sliders do.
/// </summary>
public sealed partial class TuningViewModel
{
    private ClocksViewModel? _clocks;

    /// <summary>The Clocks page's own part.</summary>
    public ClocksViewModel Clocks => _clocks ??= new ClocksViewModel(OnLimitMoved);

    /// <summary>True while the selected GPU has a Clocks page.</summary>
    public bool HasClocks => Clocks.IsShown;

    /// <summary>What Apply sends of the curve: what is set on the page; null while the curve was not changed.</summary>
    private VfSetting? VfSending() => Clocks.Moved ? Clocks.Pending : null;

    /// <summary>
    /// The selected GPU's control <c>vf_curve</c> as the service last listed it: its curve and its
    /// step say the shape of a set of offsets. Null without one.
    /// </summary>
    private ControlInfo? CurveControl() =>
        Selected() is { Kind: TuningLoadKind.Loaded } load ? load.VfCurve : null;

    /// <summary>Shows the selected GPU's clocks, whole. Makes no call.</summary>
    private void RenderClocks(TuningLoad? load)
    {
        var control = load?.Kind == TuningLoadKind.Loaded ? load.VfCurve : null;
        var shownBefore = Clocks.IsShown;
        Clocks.Show(control, load, MemClock, HasTrial);
        Clocks.Observe(_gpu is { } gpu && _samples.TryGetValue(gpu, out var sample) ? sample : null);
        if (shownBefore != Clocks.IsShown) Raise(nameof(HasClocks));
    }
}
