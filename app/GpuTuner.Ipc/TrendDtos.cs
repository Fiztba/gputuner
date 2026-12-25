namespace GpuTuner.Ipc;

/// <summary>How far back <c>get_trend</c> looks, and with it how long a point is.</summary>
public enum TrendSpan
{
    /// <summary>A point a second, over the last thirty minutes.</summary>
    Recent,

    /// <summary>A point for every ten seconds, over the last four hours.</summary>
    Long,
}

/// <summary>What holds a GPU back, in the words for people; the order is the one they are shown in.</summary>
public enum HeldBy
{
    Temperature, PowerSupply, Power, BoardLimit, Voltage, LockedClocks,

    /// <summary>Anything else, and whatever a newer service lists that this version does not know.</summary>
    Other,
}

/// <summary>Asks for the points that begin after <c>SinceMs</c>; all of them when it is null.</summary>
public sealed record GetTrendParams(string Gpu, TrendSpan Span, long? SinceMs);

/// <summary>One reading, point by point; null where a point does not have it.</summary>
public sealed record TrendColumn(IReadOnlyList<long?> Avg, IReadOnlyList<long?> Max);

/// <summary>In how many samples of each point one thing held the GPU back.</summary>
public sealed record TrendHeld(HeldBy By, IReadOnlyList<long> Samples);

/// <summary>
/// A GPU's readings as points, oldest first, every list with one entry for each. A stretch in
/// which the GPU gave nothing has no point. <c>UntilMs</c> is the stamp of the newest sample.
/// </summary>
public sealed record GetTrendResult(
    string Gpu,
    long StepMs,
    long? UntilMs,
    IReadOnlyList<long> FromMs,
    TrendColumn CoreTempMc,
    TrendColumn PowerMw,
    TrendColumn CoreClockKhz,
    TrendColumn GpuUtilPercent,
    TrendColumn FanRpm,
    TrendColumn FanPercent,
    IReadOnlyList<long?> TempLimitMc,
    IReadOnlyList<long?> PowerLimitMw,
    IReadOnlyList<long> Used,
    IReadOnlyList<TrendHeld> HeldBy);
