namespace GpuTuner.Ipc;

public sealed record HelloParams(uint ProtocolVersion, string? Client);

public sealed record HelloResult(uint ProtocolVersion, string ServiceVersion, string? Build);

public sealed record EmptyParams;

public sealed record GetBaselineParams(string Gpu);

public sealed record GetBaselineResult(string Gpu, Baseline? Baseline);

public sealed record GetTelemetryParams(string? Gpu);

/// <summary><see cref="System"/> is the latest system sample, or null when none was taken yet.</summary>
public sealed record GetTelemetryResult(IReadOnlyList<GpuTelemetry> Gpus, SystemSample? System = null);

public sealed record GetHistoryParams(string Gpu, long? SinceMs, long? MaxSamples);

public sealed record GetHistoryResult(
    string Gpu, long IntervalMs, IReadOnlyList<TelemetrySample> Samples, bool Truncated);

public sealed record SubscribeParams(IReadOnlyList<string>? Gpus);

public sealed record SubscribeResult(string Event, long IntervalMs);

public sealed record UnsubscribeResult(bool WasSubscribed);

public sealed record GetReportResult(CompatibilityReport Report);

public sealed record GetSystemHistoryParams(long? SinceMs, long? MaxSamples);

public sealed record GetSystemHistoryResult(
    long IntervalMs, IReadOnlyList<SystemSample> Samples, BatteryAssistStats BatteryAssist, bool Truncated);

public sealed record GetSettingsResult(MachineSettings Settings);

/// <summary><see cref="RatingMw"/> null clears the stored rating; the field is always sent.</summary>
public sealed record SetAdapterRatingParams(long? RatingMw);

public sealed record SetAdapterRatingResult(MachineSettings Settings);

public sealed record ErrorBody(ErrorCode Code, string Message);
