namespace GpuTuner.App.ViewModels;

/// <summary>
/// How far a raisable limit's slider reaches above its factory maximum (docs/ARCHITECTURE.md,
/// "Raising above factory, on the Limits page", rule 1): 1.5 times the factory maximum, the last
/// value below the service's first soft limit. For the power limit that is the highest whole watt
/// whose double is at most three times the factory maximum (262 W for 175 W). For the core rail's
/// and the input current it is the factory maximum scaled as the power's is, rounded up to a whole
/// milliampere and then up to the next 0.1 A, which is the most the service takes without its
/// proportion warning (283.0 A for 189 A, 18.7 A for 12.434 A). Exact integer arithmetic on
/// milliwatts and milliamperes, in 128 bits, so that no factory value can overflow it.
/// </summary>
internal static class RaiseEnds
{
    /// <summary>The step a current end is rounded up to: 0.1 A.</summary>
    public const long CurrentStepMa = 100;

    /// <summary>
    /// The power slider's end in milliwatts, a whole number of watts; null when the factory maximum
    /// is missing, not positive, or so small that no whole watt above it lies within 1.5 times it.
    /// </summary>
    public static long? PowerEndMw(long? factoryMaxMw)
    {
        if (factoryMaxMw is not { } factory || factory <= 0) return null;
        // The highest whole watt w with 2 * 1000 * w <= 3 * factory.
        var watts = (Int128)3 * factory / 2000;
        var end = watts * 1000;
        if (end <= factory || end > long.MaxValue) return null;
        return (long)end;
    }

    /// <summary>
    /// A current slider's end in milliamperes: ceil(factory * power end / power factory), then up
    /// to the next 0.1 A; null when any of the three is missing or not positive, or the end would
    /// not lie above the factory maximum.
    /// </summary>
    public static long? CurrentEndMa(long? factoryMaxMa, long? powerEndMw, long? powerFactoryMw)
    {
        if (factoryMaxMa is not { } factory || factory <= 0) return null;
        if (powerEndMw is not { } powerEnd || powerEnd <= 0) return null;
        if (powerFactoryMw is not { } powerFactory || powerFactory <= 0) return null;
        var product = (Int128)factory * powerEnd;
        var scaled = (product + powerFactory - 1) / powerFactory;
        var end = (scaled + CurrentStepMa - 1) / CurrentStepMa * CurrentStepMa;
        if (end <= factory || end > long.MaxValue) return null;
        return (long)end;
    }
}
