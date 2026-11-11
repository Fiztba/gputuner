namespace GpuTuner.Ipc;

public sealed record PowerLimits(long? MinPowerMw, long? DefaultPowerMw, long? MaxPowerMw, long? CurrentPowerMw);

public sealed record ThermalLimits(long? MinTempMc, long? DefaultTempMc, long? MaxTempMc, long? CurrentTempMc);

public sealed record ClockOffsetRange(ClockDomain Domain, long? MinOffsetKhz, long? MaxOffsetKhz, long? CurrentOffsetKhz);

public sealed record FanRange(long Index, long? MinPercent, long? MaxPercent, long? MinRpm, long? MaxRpm);

public sealed record VoltageRailInfo(
    long Index,
    string? Name,
    long? CurrentVoltageUv,
    long? MinVoltageUv,
    long? MaxVoltageUv,
    long? MinOffsetUv,
    long? MaxOffsetUv,
    long? CurrentOffsetUv);

/// <summary>Ranges the hardware reports. Read-only information; nothing here is applied.</summary>
public sealed record GpuLimits(
    PowerLimits? Power,
    ThermalLimits? Thermal,
    IReadOnlyList<ClockOffsetRange>? ClockOffsets,
    IReadOnlyList<FanRange>? Fans,
    IReadOnlyList<VoltageRailInfo>? VoltageRails);
