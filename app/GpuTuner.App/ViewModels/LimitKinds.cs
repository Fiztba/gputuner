using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// One control the Tuning card knows how to show: its id, the field that carries its value in
/// a set of values (<c>power_limit_mw</c>), the unit the service gives it in, and its name in
/// the words the command line uses ("power limit"). Nothing here is a hardware value.
/// </summary>
internal sealed record LimitKind(ControlId Id, string Key, string Unit, string Name)
{
    /// <summary>The name at the head of a line: "Power limit", "GPU temperature limit".</summary>
    public string Heading => char.ToUpperInvariant(Name[0]) + Name[1..];

    /// <summary>The name inside a sentence: "the power limit".</summary>
    public string InSentence => "the " + Name;

    /// <summary>
    /// True for the limits whose factory maximum the power-ceiling override can raise: only
    /// they can have a value above it (contract, "Controls" and slice 6).
    /// </summary>
    public bool Raisable => Id is ControlId.PowerLimit or ControlId.CoreRailCurrentLimit or ControlId.InputCurrentLimit;

    /// <summary>A value of this control with its unit and no more digits than it has: "175 W", "12.434 A".</summary>
    public string Show(long? value) => Unit switch
    {
        ControlUnits.Milliwatts => Format.LimitWatts(value),
        ControlUnits.Milliamperes => Format.Amperes(value),
        _ => Format.Degrees(value),
    };
}

/// <summary>The controls the Tuning card shows, in the order the service writes them.</summary>
internal static class LimitKinds
{
    public static readonly LimitKind Temp =
        new(ControlId.GpuTempLimit, "gpu_temp_limit_mc", ControlUnits.MillidegreesC, "GPU temperature limit");

    public static readonly LimitKind Power =
        new(ControlId.PowerLimit, "power_limit_mw", ControlUnits.Milliwatts, "power limit");

    public static readonly LimitKind CoreRail =
        new(ControlId.CoreRailCurrentLimit, "core_rail_current_limit_ma", ControlUnits.Milliamperes,
            "core rail current limit");

    public static readonly LimitKind Input =
        new(ControlId.InputCurrentLimit, "input_current_limit_ma", ControlUnits.Milliamperes, "input current limit");

    public static readonly LimitKind MemoryRail =
        new(ControlId.MemoryRailCurrentLimit, "memory_rail_current_limit_ma", ControlUnits.Milliamperes,
            "memory rail current limit");

    public static readonly LimitKind Envelope =
        new(ControlId.PlatformEnvelope, "platform_envelope_mw", ControlUnits.Milliwatts, "platform power budget");

    /// <summary>The limits that get a row of their own under the temperature limit.</summary>
    public static IReadOnlyList<LimitKind> Rows { get; } = [Power, CoreRail, Input, MemoryRail, Envelope];

    /// <summary>Every control whose value the card can name, the temperature limit first.</summary>
    public static IReadOnlyList<LimitKind> All { get; } = [Temp, .. Rows];

    /// <summary>The limit with a row of its own for <paramref name="id"/>; null for any other id.</summary>
    public static LimitKind? Row(ControlId id) => Rows.FirstOrDefault(kind => kind.Id == id);

    /// <summary>The kind whose value travels in the field <paramref name="key"/>; null for a field this window does not know.</summary>
    public static LimitKind? ByKey(string key) => All.FirstOrDefault(kind => kind.Key == key);

    /// <summary>The kind of <paramref name="id"/>, the temperature limit included; null for any other id.</summary>
    public static LimitKind? Of(ControlId id) => All.FirstOrDefault(kind => kind.Id == id);

    /// <summary>"A", "A and B", "A, B and C".</summary>
    public static string Join(IReadOnlyList<string> parts) => parts.Count switch
    {
        0 => string.Empty,
        1 => parts[0],
        _ => string.Join(", ", parts.Take(parts.Count - 1)) + " and " + parts[^1],
    };
}
