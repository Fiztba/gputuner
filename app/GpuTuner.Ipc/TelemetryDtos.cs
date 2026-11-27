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
    PlatformPowerBudget? PlatformPowerBudget,
    GpuState State = GpuState.Awake,
    KeepsAwake? KeptAwakeBy = null);

/// <summary>
/// How the service treated the GPU in a pass. A sample that is not <see cref="Awake"/> has
/// no readings: the service did not ask the vendor's libraries, so that the GPU can stay
/// switched off (<see cref="PoweredDown"/>) or be switched off (<see cref="Resting"/>).
/// <see cref="Awake"/> is first, so that an older service's samples, which have no state,
/// read as awake. <see cref="Other"/>: a newer service's.
/// </summary>
public enum GpuState { Awake, Resting, PoweredDown, Other }

/// <summary>
/// The service's own work that keeps a GPU awake although nothing uses it.
/// <see cref="Other"/>: a newer service's.
/// </summary>
public enum KeepsAwake { Applied, Override, StartUpApply, Budget, Calibration, Other }

public sealed record GpuTelemetry(string Gpu, TelemetrySample? Sample);

/// <summary>Payload of the pushed <c>telemetry</c> event.</summary>
public sealed record TelemetryEvent(string Gpu, TelemetrySample Sample);
