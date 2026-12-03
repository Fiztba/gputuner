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

/// <summary>
/// The settings as stored after the change. An answer without them (<c>{}</c>, or
/// <c>"settings": null</c>) fails its request as one this version cannot read: what was stored
/// is then not known.
/// </summary>
public sealed record SetAdapterRatingResult(MachineSettings Settings) : IRequiredMembers
{
    string? IRequiredMembers.Missing => Settings is null ? "settings" : null;
}

/// <summary>
/// A result that is no answer without some of its members: <see cref="ServiceClient.CallAsync"/>
/// fails its request, as for a reply without <c>ok</c> or <c>result</c>, when one is missing.
/// </summary>
internal interface IRequiredMembers
{
    /// <summary>The wire name of the first required member that is missing or null; null when none is.</summary>
    string? Missing { get; }
}

public sealed record ErrorBody(ErrorCode Code, string Message);
