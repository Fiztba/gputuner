using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words for clocks, on the Clocks page and wherever the window says what is set: "core clock",
/// "memory clock" and "voltage limit", as other tuning programs have them, and "custom curve" for
/// one that is neither. What the service and the command line call an offset, a shape or points of
/// the V/F curve is not said here (the owner, 2026-12-21); a refusal is shown in the service's own
/// sentence, as everywhere.
/// </summary>
public static class VfText
{
    /// <summary>The page's name.</summary>
    public const string Page = "Clocks";

    /// <summary>The curve's name, for a screen reader.</summary>
    public const string Name = "Voltage and frequency curve";

    public const string CoreClock = "Core clock";

    public const string VoltageLimit = "Voltage limit";

    public const string MemoryClock = "Memory clock";

    /// <summary>The voltage limit's value while there is none.</summary>
    public const string NoLimit = "No limit";

    /// <summary>A curve that is no core clock with or without a voltage limit.</summary>
    public const string Custom = "Custom curve";

    internal const string CustomInSentence = "custom curve";

    /// <summary>The page's state word while something is set and not applied.</summary>
    public const string NotAppliedYet = "Not applied yet";

    /// <summary>What the drawing's lines are.</summary>
    public const string YourCurve = "Your curve";

    public const string GpusOwn = "The GPU's own";

    public const string GpuNow = "Where the GPU is now";

    /// <summary>Beside a row's name while another value is set than this app applied: "applied: +30 MHz".</summary>
    internal static string AppliedNote(string value) => "applied: " + value;

    /// <summary>
    /// The step the curve of the control <paramref name="control"/> moves in, in kHz: the control's
    /// <c>step</c>, which the service finds from the curve; whole MHz when it gives none.
    /// </summary>
    public static long StepOf(ControlInfo? control) => control?.Step is { } step and > 0 ? step : VfShapes.StepFloorKhz;

    /// <summary>
    /// What a setting of the curve is: what it was asked as, else what its offsets are found to be on
    /// the curve of <paramref name="control"/>, on its step. Without that curve (a profile of another
    /// GPU) only an offset of every point can be told from a curve of another kind.
    /// </summary>
    private static VfShape ShapeOf(VfSetting setting, ControlInfo? control)
    {
        if (setting.Shape is { } asked) return asked.Shape();
        var offsets = setting.Offsets ?? new VfOffsets([]);
        if (control?.VfCurve?.Points is { Count: > 0 } curve) return VfShapes.ShapeOf(curve, offsets, StepOf(control));
        var points = offsets.Points ?? [];
        if (offsets.IsOwn) return VfShape.Own;
        return points.All(point => point.OffsetKhz == points[0].OffsetKhz)
            ? VfShape.Offset(points[0].OffsetKhz)
            : VfShape.Other(offsets.Changed);
    }

    /// <summary>
    /// A setting as a row of values has it: "Core clock +45 MHz", "Core clock +45 MHz, voltage limit
    /// 900 mV", "Voltage limit 900 mV", "Custom curve"; null without a setting.
    /// </summary>
    public static string? Heading(VfSetting? setting, ControlInfo? control) => setting is null ? null : ShapeOf(setting, control) switch
    {
        { Kind: VfShapeKind.Own } => CoreClock + " " + Format.SignedMegahertz(0),
        { Kind: VfShapeKind.Offset } offset => CoreClock + " " + Format.SignedMegahertz(offset.OffsetKhz),
        { Kind: VfShapeKind.Limit, OffsetKhz: 0 } limit => VoltageLimit + " " + VfShapes.MillivoltsText(limit.LimitUv),
        { Kind: VfShapeKind.Limit } both =>
            CoreClock + " " + Format.SignedMegahertz(both.OffsetKhz) + ", voltage limit " + VfShapes.MillivoltsText(both.LimitUv),
        _ => Custom,
    };

    /// <summary>The same inside a sentence: "core clock +45 MHz, voltage limit 900 mV".</summary>
    public static string? InList(VfSetting? setting, ControlInfo? control) =>
        Heading(setting, control) is { } heading ? char.ToLowerInvariant(heading[0]) + heading[1..] : null;

    /// <summary>What the curve is after an apply the service carried out: "the core clock is now +45 MHz".</summary>
    public static string? Now(VfSetting? setting, ControlInfo? control) => setting is null ? null : Sentence(ShapeOf(setting, control), "is now");

    /// <summary>What a put back left the curve at: "the core clock is the GPU's own".</summary>
    public static string? Again(VfSetting? setting, ControlInfo? control) => setting is null ? null : Sentence(ShapeOf(setting, control), "is");

    private static string Sentence(VfShape shape, string verb) => shape.Kind switch
    {
        VfShapeKind.Own => $"the core clock {verb} the GPU's own",
        VfShapeKind.Offset => $"the core clock {verb} {Format.SignedMegahertz(shape.OffsetKhz)}",
        VfShapeKind.Limit when shape.OffsetKhz == 0 => $"the voltage limit {verb} {VfShapes.MillivoltsText(shape.LimitUv)}",
        VfShapeKind.Limit => $"the core clock {verb} {Format.SignedMegahertz(shape.OffsetKhz)} with a voltage limit of {VfShapes.MillivoltsText(shape.LimitUv)}",
        _ => $"the core clock {verb} a custom curve",
    };
}
