namespace GpuTuner.Ipc;

public sealed record HelloParams(uint ProtocolVersion, string? Client);

public sealed record HelloResult(uint ProtocolVersion, string ServiceVersion, string? Build);

public sealed record EmptyParams;

public sealed record GetBaselineParams(string Gpu);

public sealed record GetBaselineResult(string Gpu, Baseline? Baseline);

public sealed record GetTelemetryParams(string? Gpu);

public sealed record GetTelemetryResult(IReadOnlyList<GpuTelemetry> Gpus);

public sealed record GetHistoryParams(string Gpu, long? SinceMs, long? MaxSamples);

public sealed record GetHistoryResult(
    string Gpu, long IntervalMs, IReadOnlyList<TelemetrySample> Samples, bool Truncated);

public sealed record SubscribeParams(IReadOnlyList<string>? Gpus);

public sealed record SubscribeResult(string Event, long IntervalMs);

public sealed record UnsubscribeResult(bool WasSubscribed);

public sealed record GetReportResult(CompatibilityReport Report);

public sealed record ErrorBody(ErrorCode Code, string Message);
