using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// The five ways a GPU's fans can be set, as the service names them. <see cref="Other"/> stands
/// for a mode of a newer service, or for a setting that lacks what its mode needs: the window
/// shows neither as one of the five and sends neither by itself.
/// </summary>
public enum FanMode { Automatic, Fixed, Max, Curve, Target, Other }

/// <summary>One point of a fan curve: a temperature in thousandths of a degree C, and a speed in percent.</summary>
public sealed record FanPoint(long TempMc, long Percent);

/// <summary>
/// One setting for all of a GPU's fans (the field <c>fans</c> of a set of values):
/// <c>{"mode":"automatic"}</c>, <c>{"mode":"fixed","percent":60}</c>, <c>{"mode":"max"}</c>,
/// <c>{"mode":"curve","points":[...]}</c> or <c>{"mode":"target","temp_mc":70000,"floor_percent":30}</c>.
/// </summary>
/// <remarks>
/// A setting of a newer service is held as it came: <see cref="Mode"/> keeps the wire name and
/// <see cref="Other"/> every field this version does not know, so that a profile that holds one
/// is sent back unchanged; <see cref="Kind"/> reads it as <see cref="FanMode.Other"/>. Nothing
/// here judges the values: the service refuses what breaks its rules, in its own sentence.
/// </remarks>
public sealed record FanSetting
{
    public const string AutomaticName = "automatic";
    public const string FixedName = "fixed";
    public const string MaxName = "max";
    public const string CurveName = "curve";
    public const string TargetName = "target";

    /// <summary>The mode's name on the wire, as it came; null when the service sent none.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? Mode { get; init; }

    /// <summary>The speed of <c>fixed</c>, in percent.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? Percent { get; init; }

    /// <summary>The points of <c>curve</c>, temperatures rising.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<FanPoint>? Points { get; init; }

    /// <summary>The temperature <c>target</c> holds, in thousandths of a degree C.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? TempMc { get; init; }

    /// <summary>The lowest speed of <c>target</c>, in percent; null for the card's minimum.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? FloorPercent { get; init; }

    /// <summary>Fields of a newer service that this version does not know, kept as they came.</summary>
    [JsonExtensionData]
    public Dictionary<string, JsonElement>? Other { get; init; }

    /// <summary>
    /// The mode, when this version knows it and the setting has what that mode needs (a speed,
    /// points, a temperature); <see cref="FanMode.Other"/> otherwise.
    /// </summary>
    [JsonIgnore]
    public FanMode Kind => Mode switch
    {
        AutomaticName => FanMode.Automatic,
        MaxName => FanMode.Max,
        FixedName when Percent is not null => FanMode.Fixed,
        CurveName when Points is { Count: > 0 } points && points.All(p => p is not null) => FanMode.Curve,
        TargetName when TempMc is not null => FanMode.Target,
        _ => FanMode.Other,
    };

    public static FanSetting Automatic() => new() { Mode = AutomaticName };

    public static FanSetting Fixed(long percent) => new() { Mode = FixedName, Percent = percent };

    public static FanSetting Max() => new() { Mode = MaxName };

    public static FanSetting Curve(IEnumerable<FanPoint> points) => new() { Mode = CurveName, Points = points.ToList() };

    public static FanSetting Target(long tempMc, long? floorPercent) =>
        new() { Mode = TargetName, TempMc = tempMc, FloorPercent = floorPercent };

    /// <summary>The setting as it goes out on the wire.</summary>
    public string Wire() => JsonSerializer.Serialize(this, JsonOptions.Wire);

    /// <summary>Two settings are equal when they go out on the wire the same, points and unknown fields included.</summary>
    public bool Equals(FanSetting? other) =>
        other is not null && string.Equals(Wire(), other.Wire(), StringComparison.Ordinal);

    public override int GetHashCode() => StringComparer.Ordinal.GetHashCode(Wire());
}

/// <summary>
/// One fan as the service reads it: its index, who controls it (<c>"driver"</c>, <c>"manual"</c>,
/// or a policy the service does not know, kept as it came), and the speed it is driven to.
/// </summary>
public sealed record FanNow(long Index, JsonElement? Policy, long? TargetPercent);

/// <summary>
/// The fans' part of the control <c>fans</c>: the setting they hold now (null when they hold no
/// single one), the setting of this app's that is applied, each fan, the speed the service last
/// commanded while it runs a setting, whether its guard holds the fans at maximum now, and the
/// service's sentence when the fans could not be handed back to the driver yet.
/// </summary>
public sealed record FansInfo(
    FanSetting? Setting,
    FanSetting? Applied,
    IReadOnlyList<FanNow>? Fans,
    long? CommandedPercent,
    bool GuardHolds,
    long GuardTimes,
    long? GuardLastAtUnixS,
    string? NotGivenBack)
{
    /// <summary>The fans' part as it goes out on the wire.</summary>
    public string Wire() => JsonSerializer.Serialize(this, JsonOptions.Wire);
}
