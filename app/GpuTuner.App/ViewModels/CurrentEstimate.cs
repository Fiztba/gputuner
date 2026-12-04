using System.Globalization;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The input current a power limit comes to, by the proportion the contract already uses for
/// the current ceilings' soft limit (docs/ARCHITECTURE.md, "Decided by the owner while trying
/// the first slice", item 4): the factory input current maximum times the chosen power over the
/// factory power maximum. It is an estimate: the proportion is the firmware's own pair of
/// maxima, and the real draw depends on the input voltage, which nothing reads. Every number
/// comes from the service; nothing here is a hardware value.
/// </summary>
/// <remarks>
/// The arithmetic is in decimal and the comparison in whole milliamperes and milliwatts
/// (<see cref="Int128"/>), so that no pair of values can overflow and the attention look never
/// follows the rounded text.
/// </remarks>
internal static class CurrentEstimate
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// <summary>
    /// The input current, in milliamperes and unrounded, that <paramref name="powerMw"/> comes
    /// to; null when a factory maximum is missing or not above zero, or the power is not known.
    /// </summary>
    public static decimal? NeededMa(long? powerMw, long? factoryPowerMw, long? factoryInputMa)
    {
        if (powerMw is not { } power || factoryPowerMw is not { } powerMax || factoryInputMa is not { } inputMax) return null;
        if (powerMax <= 0 || inputMax <= 0 || power < 0) return null;
        return (decimal)inputMax * power / powerMax;
    }

    /// <summary>
    /// True when <paramref name="chosenMa"/> lies below what <paramref name="powerMw"/> comes
    /// to, compared exactly: chosen x factory power &lt; factory current x power.
    /// </summary>
    public static bool IsShort(long chosenMa, long powerMw, long factoryPowerMw, long factoryInputMa) =>
        factoryPowerMw > 0 && (Int128)chosenMa * factoryPowerMw < (Int128)factoryInputMa * powerMw;

    /// <summary>The figure in amperes, to the nearest tenth: 17762.857 mA is "17.8 A".</summary>
    public static string Amperes(decimal neededMa) =>
        Math.Round(neededMa / 1000m, 1, MidpointRounding.AwayFromZero).ToString("0.0", Inv) + " A";

    /// <summary>The words on the input current row: "250 W needs about 17.8 A".</summary>
    public static string Text(long powerMw, decimal neededMa) =>
        LimitKinds.Power.Show(powerMw) + " needs about " + Amperes(neededMa);

    /// <summary>
    /// The one sentence in Details that names the figure as an estimate, with the firmware's
    /// pair of maxima it is worked out from.
    /// </summary>
    public static string Explanation(long factoryPowerMw, long factoryInputMa) =>
        "The current shown for a power limit is an estimate, worked out from the firmware's own pair of " +
        $"maxima ({LimitKinds.Power.Show(factoryPowerMw)} and {LimitKinds.Input.Show(factoryInputMa)}); " +
        "the real draw depends on the input voltage, which is not read.";
}
