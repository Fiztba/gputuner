using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// The unit of a power policy's raw values. <see cref="Other"/> is the service's own word for
/// a unit code the driver gave that it does not know, and also stands for a unit a newer
/// service names that this version does not know. A policy in <see cref="Other"/> never has a
/// role.
/// </summary>
public enum PowerPolicyUnit { Milliwatt, Milliampere, Other }

/// <summary>
/// What a power policy governs, as far as the service could work it out. <see cref="Other"/>
/// is a policy that was not identified (and stands for a role a newer service added).
/// </summary>
public enum PowerPolicyRole { TotalBoardPower, BoardInputCurrent, CoreRail, MemoryRail, Other }

/// <summary>
/// Where the power limit in force was read, in the order the service tries them:
/// <see cref="Management"/> is the driver's power management limit,
/// <see cref="PlatformController"/> the platform controller's GPU target, <see cref="Policy"/>
/// the total board power policy's own limit and <see cref="Enforced"/> the limit the driver
/// enforces, which counts every limiter. <see cref="Other"/> stands for a source a newer
/// service added.
/// </summary>
public enum PowerLimitSource { Management, PlatformController, Policy, Enforced, Other }

/// <summary>
/// One entry of the driver's power policy table, exactly as the service read it. The raw
/// values are in <see cref="Unit"/>. Every value that can be missing is null, never zero.
/// <see cref="CurrentRaw"/> is also null when the driver holds no limit of its own for the
/// policy. A <see cref="Placeholder"/> entry means "no limit" and is not a real limit. An entry
/// that comes without its index, unit, role or placeholder flag is not read at all: none of
/// them has a value that could stand for "not said".
/// </summary>
public sealed record PowerPolicyEntry(
    [property: JsonRequired] long Index,
    long PolicyType,
    [property: JsonRequired] PowerPolicyUnit Unit,
    long? MinRaw,
    long? DefaultRaw,
    long? MaxRaw,
    long? CurrentRaw,
    long? Channel,
    long? MonitorKind,
    long? MonitorId,
    [property: JsonRequired] PowerPolicyRole Role,
    [property: JsonRequired] bool Placeholder);

/// <summary>
/// The values of a laptop's platform power controller, in milliwatts: the budget it shares
/// between CPU and GPU (<see cref="EnvelopeMw"/>), what it grants the GPU now
/// (<see cref="TargetMw"/>), and the two values it holds beside the target. Those two are
/// believed to be the bounds it keeps the target between; that is not confirmed.
/// </summary>
public sealed record PlatformPowerReading(long? EnvelopeMw, long? TargetMw, long? TargetLowMw, long? TargetHighMw);

/// <summary>
/// Everything the service read about what decides one GPU's power limit. Only read; nothing
/// here is applied. <see cref="Platform"/> is null on a machine without a platform controller
/// and when it could not be read. <see cref="LimitSource"/> is null exactly when
/// <see cref="LimitMw"/> is.
/// </summary>
public sealed record PowerReading(
    IReadOnlyList<PowerPolicyEntry>? Policies,
    PlatformPowerReading? Platform,
    long? LimitMw,
    PowerLimitSource? LimitSource,
    long? EnforcedLimitMw);

public sealed record GetPowerPoliciesParams(string Gpu);

/// <summary>
/// The answer to <c>get_power_policies</c>: the reading for one GPU and one entry per piece
/// that could not be read. Something the machine does not have is not an error; the GPU's
/// capability list gives the reason for it.
/// </summary>
public sealed record GetPowerPoliciesResult(string Gpu, PowerReading? Power, IReadOnlyList<ItemError>? Errors);
