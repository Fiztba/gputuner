using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The Clocks page's words and the V/F curve in words: its labels, and a setting as the service's
/// command line says its shape ("offset +45 MHz", "offset +45 MHz, voltage limit 900 mV", "changed
/// at 12 points"), in a profile's text and in the line after an apply or a put back. A shape is
/// said as itself. Points are told from the curve they are for and its step; without it a voltage
/// limit cannot be told from another curve, and the points are said as an offset or as changed
/// points.
/// </summary>
public static class VfText
{
    /// <summary>The page's name.</summary>
    public const string Page = "Clocks";

    /// <summary>The curve's name at the head of a profile's value.</summary>
    public const string Name = "V/F curve";

    /// <summary>The two modes: the curve made from two sliders, and the points themselves.</summary>
    public const string ShapeMode = "Shape";

    public const string PointsMode = "Points";

    /// <summary>The sliders' labels.</summary>
    public const string Offset = "Offset";

    public const string VoltageLimit = "Voltage limit";

    /// <summary>The voltage limit's value at its right end: no limit.</summary>
    public const string NoLimit = "None";

    /// <summary>
    /// The step the curve of the control <paramref name="control"/> moves in, in kHz: the control's
    /// <c>step</c>, which the service finds from the curve; whole MHz when it gives none.
    /// </summary>
    public static long StepOf(ControlInfo? control) => control?.Step is { } step and > 0 ? step : VfShapes.StepFloorKhz;

    /// <summary>
    /// A setting's shape in a few words, after "V/F curve": "the GPU's own", "offset +45 MHz",
    /// "offset +45 MHz, voltage limit 900 mV", "changed at 12 points". A setting with a shape (asked
    /// so, or applied from one) is said as that shape, whatever its points are; points alone are
    /// said as the shape they make on the curve of <paramref name="control"/>, on its step.
    /// </summary>
    public static string Short(VfSetting setting, ControlInfo? control) =>
        setting.Shape is { } shape ? shape.Shape().Text() : Short(setting.Offsets ?? new VfOffsets([]), control);

    /// <summary>Offsets' shape in a few words, on the curve of <paramref name="control"/> where it gives one.</summary>
    public static string Short(VfOffsets offsets, ControlInfo? control)
    {
        if (control?.VfCurve?.Points is { Count: > 0 } curve) return VfShapes.ShapeOf(curve, offsets, StepOf(control)).Text();
        var points = offsets.Points ?? [];
        if (offsets.IsOwn) return VfShape.Own.Text();
        return points.All(point => point.OffsetKhz == points[0].OffsetKhz)
            ? VfShape.Offset(points[0].OffsetKhz).Text()
            : VfShape.Other(offsets.Changed).Text();
    }

    /// <summary>A profile's value, and the curve inside a list of values: "V/F curve offset +45 MHz"; null without a setting.</summary>
    public static string? Heading(VfSetting? setting, ControlInfo? control) =>
        setting is null ? null : Name + " " + Short(setting, control);

    /// <summary>What the curve is after an apply the service carried out: "the V/F curve is now offset +45 MHz".</summary>
    public static string? Now(VfSetting? setting, ControlInfo? control) =>
        setting is null ? null : "the V/F curve is now " + Short(setting, control);

    /// <summary>What a put back left the curve at: "the V/F curve is the GPU's own".</summary>
    public static string? Again(VfSetting? setting, ControlInfo? control) =>
        setting is null ? null : "the V/F curve is " + Short(setting, control);

    /// <summary>A point's values: its voltage, its frequency without offset and its offset: "900 mV, 2250 MHz, +15 MHz".</summary>
    public static string Point(long? voltageUv, long? frequencyKhz, long offsetKhz) =>
        (voltageUv is { } uv ? VfShapes.MillivoltsText(uv) : Format.NotAvailable) + ", "
        + (frequencyKhz is { } khz ? VfShapes.FrequencyText(khz) : Format.NotAvailable) + ", "
        + VfShapes.OffsetText(offsetKhz);
}
