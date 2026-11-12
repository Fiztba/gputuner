using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The values the temperature-limit slider may offer: whole degrees C that are also whole steps
/// of the control, inside the range the service read from the machine. Nothing here is a
/// hardware value; the only constant is the 1000 between degrees and thousandths of a degree.
/// </summary>
internal readonly record struct TempLimitRange(long MinMc, long MaxMc, long StepMc)
{
    private const long MillidegreesPerDegree = 1000;

    public double MinDegrees => MinMc / (double)MillidegreesPerDegree;

    public double MaxDegrees => MaxMc / (double)MillidegreesPerDegree;

    public double StepDegrees => StepMc / (double)MillidegreesPerDegree;

    /// <summary>
    /// The range of <paramref name="control"/>, or null when it gives nothing a slider could
    /// safely offer: a different unit, a missing minimum, maximum or step, a step that is not
    /// positive, or no whole degree between the two ends. Null means "do not offer a change".
    /// </summary>
    public static TempLimitRange? From(ControlInfo? control)
    {
        if (control is not { Min: { } min, Max: { } max, Step: { } step }) return null;
        if (!string.Equals(control.Unit, ControlUnits.MillidegreesC, StringComparison.Ordinal)) return null;
        if (step <= 0 || min > max) return null;

        // Whole degrees that are whole steps: multiples of the least common multiple of both.
        var common = step / Gcd(step, MillidegreesPerDegree);
        if (common > long.MaxValue / MillidegreesPerDegree) return null;
        var stride = common * MillidegreesPerDegree;

        var lowest = Math.Ceiling((decimal)min / stride) * stride;
        var highest = Math.Floor((decimal)max / stride) * stride;
        if (lowest > highest) return null;
        return new TempLimitRange((long)lowest, (long)highest, stride);
    }

    /// <summary>The offered value nearest to <paramref name="valueMc"/>, never outside the range.</summary>
    public long Snap(long valueMc)
    {
        if (valueMc <= MinMc) return MinMc;
        if (valueMc >= MaxMc) return MaxMc;
        // In decimal throughout, so that no pair of ends, however far apart, can overflow.
        var steps = Math.Round(((decimal)valueMc - MinMc) / StepMc, MidpointRounding.AwayFromZero);
        return (long)Math.Clamp(MinMc + steps * StepMc, MinMc, MaxMc);
    }

    /// <summary>
    /// The offered value nearest to a slider position in degrees. A position that is not a
    /// number falls to the top of the range, which changes least.
    /// </summary>
    public long SnapDegrees(double degrees)
    {
        if (double.IsNaN(degrees)) return MaxMc;
        if (degrees <= MinDegrees) return MinMc;
        if (degrees >= MaxDegrees) return MaxMc;
        return Snap((long)Math.Round(degrees * MillidegreesPerDegree, MidpointRounding.AwayFromZero));
    }

    private static long Gcd(long a, long b)
    {
        while (b != 0) (a, b) = (b, a % b);
        return a;
    }
}
