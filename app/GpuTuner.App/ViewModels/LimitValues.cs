using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The values of a <see cref="TuningValues"/> by the name of their field on the wire. The type
/// names only the temperature limit and the fans; the limits the service added since travel in its
/// <see cref="TuningValues.Other"/>. Reading and building both go through the wire form, so
/// that this stays right whether a field is a property of the type or not: a value is never
/// lost between the two, and never written twice.
/// </summary>
internal static class LimitValues
{
    /// <summary>Every field of <paramref name="values"/> that holds a value, in the order of the wire.</summary>
    public static IReadOnlyList<KeyValuePair<string, JsonElement>> Fields(TuningValues? values)
    {
        if (values is null) return [];
        var wire = JsonSerializer.SerializeToElement(values, JsonOptions.Wire);
        if (wire.ValueKind != JsonValueKind.Object) return [];
        return wire.EnumerateObject()
            .Where(field => field.Value.ValueKind != JsonValueKind.Null)
            .Select(field => new KeyValuePair<string, JsonElement>(field.Name, field.Value.Clone()))
            .ToList();
    }

    /// <summary>The value of <paramref name="kind"/> in <paramref name="values"/>; null when it names none.</summary>
    public static long? Get(TuningValues? values, LimitKind kind)
    {
        foreach (var (key, value) in Fields(values))
        {
            if (key == kind.Key && value.ValueKind == JsonValueKind.Number && value.TryGetInt64(out var number))
            {
                return number;
            }
        }

        return null;
    }

    /// <summary>
    /// Every value of a control this window knows, in the order the service writes them. A
    /// field of a known name whose value is not a whole number is not one of them.
    /// </summary>
    public static IReadOnlyList<(LimitKind Kind, long Value)> Known(TuningValues? values)
    {
        var fields = Fields(values);
        var known = new List<(LimitKind, long)>();
        foreach (var kind in LimitKinds.All)
        {
            foreach (var (key, value) in fields)
            {
                if (key == kind.Key && value.ValueKind == JsonValueKind.Number && value.TryGetInt64(out var number))
                {
                    known.Add((kind, number));
                    break;
                }
            }
        }

        return known;
    }

    /// <summary>
    /// The fan setting of <paramref name="values"/> when it is one of the five modes this window
    /// knows; null when the values name none, or one of a newer service's.
    /// </summary>
    public static FanSetting? Fans(TuningValues? values) =>
        values?.Fans is { Kind: not FanMode.Other } fans ? fans : null;

    /// <summary>
    /// The V/F curve's setting in <paramref name="values"/>: points, a shape, or (in what is
    /// applied) the points written with their shape; null when they name neither.
    /// </summary>
    public static VfSetting? VfCurve(TuningValues? values) =>
        values?.VfCurve is { } setting && (setting.Points is not null || setting.Shape is not null) ? setting : null;

    /// <summary>True when <paramref name="values"/> names something this window cannot show.</summary>
    public static bool HasUnknown(TuningValues? values)
    {
        var known = Known(values).Select(entry => entry.Kind.Key).ToHashSet(StringComparer.Ordinal);
        if (Fans(values) is not null) known.Add(LimitKinds.Fans.Key);
        if (VfCurve(values) is not null) known.Add(LimitKinds.VfCurve.Key);
        return Fields(values).Any(field => !known.Contains(field.Key));
    }

    /// <summary>The names of the controls <paramref name="values"/> names, as the wire has them.</summary>
    public static HashSet<string> Keys(TuningValues? values) =>
        Fields(values).Select(field => field.Key).ToHashSet(StringComparer.Ordinal);

    /// <summary>
    /// True when <paramref name="values"/> change the core's or the memory's clock: such a profile
    /// is started with Windows only after a stability test (<c>ControlId::safe_for_start_up</c>).
    /// </summary>
    public static bool ChangesClocks(TuningValues? values) =>
        Keys(values) is var keys && (keys.Contains(LimitKinds.VfCurve.Key) || keys.Contains(LimitKinds.MemClockOffset.Key));

    /// <summary>True when no value is named at all.</summary>
    public static bool IsEmpty(TuningValues? values) => Fields(values).Count == 0;

    /// <summary>
    /// A set of values that names exactly <paramref name="entries"/> (a later entry of the same
    /// control wins) and, when they are given, the fan setting <paramref name="fans"/> and the
    /// V/F curve's setting <paramref name="vfCurve"/> (its points or a shape).
    /// </summary>
    public static TuningValues Make(
        IEnumerable<(LimitKind Kind, long Value)> entries, FanSetting? fans = null, VfSetting? vfCurve = null)
    {
        var wire = new JsonObject();
        foreach (var (kind, value) in entries) wire[kind.Key] = value;
        if (fans is not null) wire[LimitKinds.Fans.Key] = JsonSerializer.SerializeToNode(fans, JsonOptions.Wire);
        if (vfCurve is not null) wire[LimitKinds.VfCurve.Key] = JsonSerializer.SerializeToNode(vfCurve, JsonOptions.Wire);
        return wire.Deserialize<TuningValues>(JsonOptions.Wire) ?? new TuningValues();
    }
}
