namespace GpuTuner.Ipc;

public sealed record FanSample(long Index, long? SpeedRpm, long? DutyPercent);

public sealed record LimiterStatus(IReadOnlyList<LimiterReason> Reasons, long? RawMask);

public sealed record PlatformPowerBudget(long? EnvelopeMw, long? TargetMw);

/// <summary>One sample. A null sensor means "not reported", never zero.</summary>
public sealed record TelemetrySample(
    long TimestampMs,
    bool Late,
    long? PowerMw,
    long? PowerLimitMw,
    long? TempLimitMc,
    long? CoreTempMc,
    long? HotspotTempMc,
    long? MemoryTempMc,
    long? CoreClockKhz,
    long? MemoryClockKhz,
    long? CoreVoltageUv,
    long? GpuUtilPercent,
    long? MemoryUtilPercent,
    long? EncoderUtilPercent,
    long? DecoderUtilPercent,
    long? MemoryUsedBytes,
    long? MemoryTotalBytes,
    IReadOnlyList<FanSample>? Fans,
    LimiterStatus? Limiter,
    PlatformPowerBudget? PlatformPowerBudget);

public sealed record GpuTelemetry(string Gpu, TelemetrySample? Sample);

/// <summary>Payload of the pushed <c>telemetry</c> event.</summary>
public sealed record TelemetryEvent(string Gpu, TelemetrySample Sample);
