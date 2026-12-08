using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// A fan setting in words: in a profile's text and a row's caption ("fixed 60 %", "target
/// 70 °C"), and in the line after an apply or a put back ("the fans are now fixed at 60 %").
/// A setting of a mode this window does not know has no words here (null): where it is part of
/// a set of values it is one of the "values this window does not show".
/// </summary>
public static class FanText
{
    /// <summary>The page's name, and the fans' name at the head of a profile's value.</summary>
    public const string Name = "Fans";

    /// <summary>The guard's one line by the speed, while it holds the fans at maximum.</summary>
    public const string GuardLine = "At maximum: the GPU is near its temperature limit.";

    /// <summary>The name of the small button that adds a point to the curve.</summary>
    public const string AddPoint = "Add point";

    /// <summary>The name of the small button that takes the selected point off the curve.</summary>
    public const string RemovePoint = "Remove point";

    /// <summary>The label of the target's lowest speed.</summary>
    public const string LowestSpeed = "Lowest speed";

    /// <summary>The five modes' names, in the order the page offers them.</summary>
    public static readonly IReadOnlyList<(FanMode Mode, string Label)> Modes =
    [
        (FanMode.Automatic, "Automatic"),
        (FanMode.Fixed, "Fixed"),
        (FanMode.Max, "Max"),
        (FanMode.Curve, "Curve"),
        (FanMode.Target, "Target"),
    ];

    /// <summary>
    /// The setting in a few words, after "Fans" or "fans": "automatic", "fixed 60 %",
    /// "maximum", "curve, 4 points", "target 70 °C"; null for a mode this window does not know.
    /// </summary>
    public static string? Short(FanSetting? setting) => setting?.Kind switch
    {
        FanMode.Automatic => "automatic",
        FanMode.Fixed => "fixed " + Format.Percent(setting.Percent),
        FanMode.Max => "maximum",
        FanMode.Curve => "curve, " + Points(setting.Points!.Count),
        FanMode.Target => "target " + Degrees(setting.TempMc),
        _ => null,
    };

    /// <summary>A profile's value: "Fans fixed 60 %"; null for a mode this window does not know.</summary>
    public static string? Heading(FanSetting? setting) => Short(setting) is { } words ? Name + " " + words : null;

    /// <summary>Inside a sentence: "fans fixed 60 %"; null for a mode this window does not know.</summary>
    public static string? InList(FanSetting? setting) => Short(setting) is { } words ? "fans " + words : null;

    /// <summary>
    /// What the fans do after an apply the service carried out: "the fans are now fixed at
    /// 60 %"; null for a mode this window does not know.
    /// </summary>
    public static string? Now(FanSetting? setting) => setting?.Kind switch
    {
        FanMode.Automatic => "the fans are now automatic",
        FanMode.Fixed => "the fans are now fixed at " + Format.Percent(setting.Percent),
        FanMode.Max => "the fans are now at maximum",
        FanMode.Curve => "the fans now follow a curve of " + Points(setting.Points!.Count),
        FanMode.Target => "the fans now hold a target of " + Degrees(setting.TempMc),
        _ => null,
    };

    /// <summary>What a put back left the fans at: "the fans are automatic"; null for a mode this window does not know.</summary>
    public static string? Again(FanSetting? setting) => Short(setting) is { } words ? "the fans are " + words : null;

    /// <summary>A whole temperature in degrees: "70 °C".</summary>
    public static string Degrees(long? millidegrees) =>
        millidegrees is { } mc ? Math.Round(mc / 1000.0, MidpointRounding.AwayFromZero).ToString(System.Globalization.CultureInfo.InvariantCulture) + " °C"
        : Format.NotAvailable;

    private static string Points(int count) => count == 1 ? "1 point" : count + " points";
}
