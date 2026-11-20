using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The values a limit's slider may offer, in the control's own unit (milliwatts or
/// milliamperes): its minimum, its factory maximum, its ceiling when the power-ceiling override
/// raised one above that, and every multiple of its step between the minimum and the top
/// (contract, "Steps": a value the hardware itself reports is accepted whatever the grid).
/// Nothing here is a hardware value: every number comes from the service.
/// </summary>
/// <remarks>All arithmetic is in decimal, so that no pair of ends, however far apart, can overflow.</remarks>
internal readonly record struct LimitRange(long Min, long Max, long Top, long Step)
{
    /// <summary>
    /// The range of <paramref name="control"/> in <paramref name="unit"/>, or null when it gives
    /// nothing a slider could safely offer: another unit, a missing minimum, maximum or step, a
    /// step that is not positive, or a minimum above the maximum. A ceiling counts only above
    /// the maximum.
    /// </summary>
    public static LimitRange? From(ControlInfo? control, string unit)
    {
        if (control is not { Min: { } min, Max: { } max, Step: { } step }) return null;
        if (!string.Equals(control.Unit, unit, StringComparison.Ordinal)) return null;
        if (step <= 0 || min > max) return null;
        var top = control.Ceiling is { } ceiling && ceiling > max ? ceiling : max;
        return new LimitRange(min, max, top, step);
    }

    /// <summary>True when the slider runs past the factory maximum, up to a ceiling.</summary>
    public bool HasRaise => Top > Max;

    /// <summary>True when <paramref name="value"/> lies above the factory maximum.</summary>
    public bool IsAbove(long value) => value > Max;

    /// <summary>Where the coloured stretch begins, as a share of the track (0 at the minimum, 1 at the top).</summary>
    public double CautionFrom => Top == Min ? 1 : (double)(((decimal)Max - Min) / ((decimal)Top - Min));

    /// <summary>Where the coloured stretch ends, as a share of the track: the top. 1 also when there is none.</summary>
    public double CautionTo => 1;

    /// <summary>The offered value nearest to <paramref name="value"/>, never outside the range. A tie goes to the lower one.</summary>
    public long Snap(long value)
    {
        if (value <= Min) return Min;
        if (value >= Top) return Top;
        decimal at = value;
        var below = Math.Floor(at / Step) * Step;
        decimal best = Min;
        foreach (var candidate in new[] { below, below + Step, Max, Min, Top })
        {
            var inside = Math.Clamp(candidate, Min, Top);
            var distance = Math.Abs(inside - at);
            var bestDistance = Math.Abs(best - at);
            if (distance < bestDistance || (distance == bestDistance && inside < best)) best = inside;
        }

        return (long)best;
    }

    /// <summary>
    /// The offered value nearest to a slider position. A position that is not a finite number
    /// is no position at all: null, and the slider stays where it was.
    /// </summary>
    public long? SnapPosition(double position)
    {
        if (!double.IsFinite(position)) return null;
        if (position <= Min) return Min;
        if (position >= Top) return Top;
        return Snap((long)Math.Round((decimal)position, MidpointRounding.AwayFromZero));
    }
}
