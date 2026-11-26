using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// One reading of the machine's mains and battery state. A null reading means "not reported":
/// show it as "n/a", never as zero or false. <see cref="BatteryRateMw"/> is signed, negative
/// while discharging.
/// </summary>
public sealed record SystemSample(
    long TimestampMs,
    bool? OnAc,
    bool? BatteryPresent,
    bool? Charging,
    bool? Discharging,
    long? BatteryRateMw,
    long? BatteryPercent,
    bool? BatteryAssist,
    long? CpuPackagePowerMw = null,
    long? BatteryVoltageMv = null);

/// <summary>
/// How much of a run of system samples was spent in battery assist. <see cref="Samples"/> counts
/// only samples whose state was known.
/// </summary>
public sealed record BatteryAssistStats(long Samples, long AssistSamples)
{
    /// <summary>
    /// Share of the known samples that were in battery assist (0 to 1), or null when no sample
    /// had a known state.
    /// </summary>
    [JsonIgnore]
    public double? AssistShare => Samples > 0 ? (double)AssistSamples / Samples : null;
}

/// <summary>Machine-wide settings stored by the service. Null means "not entered".</summary>
public sealed record MachineSettings(long? AdapterRatingMw, bool AllowUnvalidatedOverrides = false);

/// <summary>Payload of the pushed <c>system_telemetry</c> event.</summary>
public sealed record SystemTelemetryEvent(SystemSample Sample);
