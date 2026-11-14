using System.Globalization;
using System.Text.Json;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class PowerLimitsViewModel
{
    /// <summary>What the card says for a power limit in force that no source gave.</summary>
    internal const string NotKnown = "not known";

    /// <summary>The muted line under the enforced limit.</summary>
    internal const string EnforcedNote = "The limit after every limiter is counted.";

    /// <summary>The muted line under the platform power budget.</summary>
    internal const string EnvelopeNote = "The budget for the CPU and the GPU together.";

    /// <summary>
    /// The muted line under the two values beside the GPU target. What they are has not been
    /// confirmed, and the card says so.
    /// </summary>
    internal const string TargetBoundsNote =
        "Believed to be the bounds the platform controller keeps the GPU target between; not confirmed.";

    internal const string ShowPoliciesText = "Show the power policies";

    /// <summary>The value of a policy that holds no limit of its own.</summary>
    internal const string NoLimitOfItsOwn = "none of its own";

    internal const string ReadingNow = "Reading the power limits from the service.";

    internal const string NotConnected = "Not connected to the GPUTuner service.";

    internal const string OldReading = "The values below are from an earlier reading and may be out of date.";

    internal const string ReadFailed = "The power limits could not be read. ";

    internal const string UnreadableAnswer =
        "The service's answer about the power limits could not be read by this version of the window.";

    internal const string WrongGpu = "The service answered about a different GPU than the one it was asked about.";

    internal const string NoAnswer =
        "The GPUTuner service did not answer in time, so the power limits could not be read. Reconnecting.";

    internal const string ConnectionLost =
        "The connection to the GPUTuner service was lost before it answered, so the power limits " +
        "could not be read.";

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// <summary>The line about the card as a whole, and whether it says something went wrong.</summary>
    private (string Line, bool IsCaution) DescribeStatus(bool hasReading, bool old)
    {
        if (_older) return (TuningViewModel.OlderService, true);
        if (_gpu is not { } gpu) return (string.Empty, false);
        var suffix = hasReading && old ? " " + OldReading : string.Empty;
        if (_problems.TryGetValue(gpu, out var problem)) return (problem + suffix, true);
        if (_client is null) return (hasReading ? NotConnected + suffix : NotConnected, true);
        if (_inFlight.Contains(gpu) && !hasReading) return (ReadingNow, false);
        return (string.Empty, false);
    }

    /// <summary>The power limit in force in watts, or "not known".</summary>
    internal static string LimitInForce(long? milliwatts) =>
        milliwatts is null ? NotKnown : Format.Watts(milliwatts);

    /// <summary>Where the limit in force was read, as a sentence; empty when there is no limit.</summary>
    internal static string Source(long? milliwatts, PowerLimitSource? source)
    {
        if (milliwatts is null) return string.Empty;
        return source switch
        {
            PowerLimitSource.Management => "Read from the driver's power management limit.",
            PowerLimitSource.PlatformController => "Read from the platform controller's GPU target.",
            PowerLimitSource.Policy => "Read from the total board power policy.",
            PowerLimitSource.Enforced => "Read from the limit the driver enforces.",
            null => "The service did not say where it was read.",
            _ => "Read from a source this version of the window does not know.",
        };
    }

    /// <summary>A policy's role in words.</summary>
    internal static string Role(PowerPolicyRole role) => role switch
    {
        PowerPolicyRole.TotalBoardPower => "Total board power",
        PowerPolicyRole.BoardInputCurrent => "Board input current",
        PowerPolicyRole.CoreRail => "Core rail",
        PowerPolicyRole.MemoryRail => "Memory rail",
        _ => "No role",
    };

    /// <summary>
    /// One raw value of a policy in its unit, exactly: watts and amperes with up to three
    /// decimals and at least one, so that a minimum of one milliwatt does not read as zero.
    /// A unit this window does not know is shown raw and says so.
    /// "n/a" when the value is missing.
    /// </summary>
    internal static string PolicyValue(PowerPolicyUnit unit, long? raw) => raw is not { } value
        ? Format.NotAvailable
        : unit switch
        {
            PowerPolicyUnit.Milliwatt => Format.WattsExact(value),
            PowerPolicyUnit.Milliampere => Format.Amperes(value),
            _ => value.ToString(Inv) + " (unit not known)",
        };

    private static PowerPolicyRow Row(PowerPolicyEntry policy) => new(
        policy.Index.ToString(Inv),
        Role(policy.Role),
        PolicyValue(policy.Unit, policy.MinRaw),
        PolicyValue(policy.Unit, policy.DefaultRaw),
        PolicyValue(policy.Unit, policy.MaxRaw),
        policy.CurrentRaw is null ? NoLimitOfItsOwn : PolicyValue(policy.Unit, policy.CurrentRaw));

    /// <summary>"Placeholders, meaning no limit: 0, 3, 4."; empty when there are none.</summary>
    internal static string Placeholders(IEnumerable<PowerPolicyEntry?> policies)
    {
        var indices = policies.Where(p => p is { Placeholder: true }).Select(p => p!.Index.ToString(Inv)).ToList();
        return indices.Count == 0 ? string.Empty : "Placeholders, meaning no limit: " + string.Join(", ", indices) + ".";
    }

    /// <summary>Why the reading has no platform power budget, from the GPU's capability.</summary>
    internal static string NoPlatform(IReadOnlyList<Capability> capabilities) =>
        capabilities.FirstOrDefault(c => c?.Id == CapabilityId.PlatformPowerBudget) switch
        {
            null => "The service does not say whether this GPU has a platform power budget.",
            { State: CapabilityState.Unavailable } c => "No platform power budget: " + Format.WithStop(c.Reason),
            _ => "The platform power budget was not read this time.",
        };

    /// <summary>Why the reading has no power policies, from the GPU's capability.</summary>
    internal static string NoPolicies(IReadOnlyList<Capability> capabilities) =>
        capabilities.FirstOrDefault(c => c?.Id == CapabilityId.PowerPolicies) switch
        {
            null => "The service lists no power policies for this GPU and does not say why.",
            { State: CapabilityState.Unavailable } c => "No power policies: " + Format.WithStop(c.Reason),
            _ => "The service lists no power policies for this GPU.",
        };

    /// <summary>One item that could not be read: what it is, and the service's sentence about it.</summary>
    internal static string ErrorLine(ItemError error)
    {
        var message = error.Error?.Details is { } details
                      && details.TryGetValue("message", out var text) && text.ValueKind == JsonValueKind.String
            ? text.GetString()
            : error.Error?.Kind;
        return Format.Text(error.Item) + ": " + Format.WithStop(message);
    }
}
