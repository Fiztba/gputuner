using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// Matches the service's tagged form exactly: "ac" always carries <c>adapter_power_mw</c>
/// (possibly null), "battery" always carries <c>charge_percent</c>, "unknown" carries neither.
/// </summary>
public sealed class PowerSourceConverter : JsonConverter<PowerSource>
{
    private const string KindName = "kind";
    private const string AdapterName = "adapter_power_mw";
    private const string ChargeName = "charge_percent";

    public override PowerSource Read(
        ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
    {
        using var document = JsonDocument.ParseValue(ref reader);
        var root = document.RootElement;
        if (root.ValueKind != JsonValueKind.Object || !root.TryGetProperty(KindName, out var kindElement))
        {
            throw new JsonException("power_source needs a 'kind'.");
        }

        var kind = kindElement.Deserialize<PowerSourceKind>(options);
        return new PowerSource(kind)
        {
            AdapterPowerMw = kind == PowerSourceKind.Ac ? ReadOptional(root, AdapterName) : null,
            ChargePercent = kind == PowerSourceKind.Battery ? ReadOptional(root, ChargeName) : null,
        };
    }

    public override void Write(Utf8JsonWriter writer, PowerSource value, JsonSerializerOptions options)
    {
        writer.WriteStartObject();
        writer.WritePropertyName(KindName);
        JsonSerializer.Serialize(writer, value.Kind, options);
        switch (value.Kind)
        {
            case PowerSourceKind.Ac:
                WriteOptional(writer, AdapterName, value.AdapterPowerMw);
                break;
            case PowerSourceKind.Battery:
                WriteOptional(writer, ChargeName, value.ChargePercent);
                break;
        }

        writer.WriteEndObject();
    }

    private static long? ReadOptional(JsonElement root, string name) =>
        root.TryGetProperty(name, out var element) && element.ValueKind != JsonValueKind.Null
            ? element.GetInt64()
            : null;

    private static void WriteOptional(Utf8JsonWriter writer, string name, long? value)
    {
        if (value is { } number)
        {
            writer.WriteNumber(name, number);
        }
        else
        {
            writer.WriteNull(name);
        }
    }
}
