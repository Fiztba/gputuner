using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// snake_case string enums. A string this version does not know (a newer service added a value)
/// reads as the enum's catch-all member, <c>Other</c> or else <c>Unknown</c>, instead of failing
/// the whole message. Enums with no catch-all member stay strict, as do non-string tokens:
/// guessing a capability state or error code would be worse than refusing the message.
/// </summary>
public sealed class TolerantEnumConverterFactory : JsonConverterFactory
{
    public override bool CanConvert(Type typeToConvert) => typeToConvert.IsEnum;

    public override JsonConverter CreateConverter(Type typeToConvert, JsonSerializerOptions options) =>
        (JsonConverter)Activator.CreateInstance(
            typeof(TolerantEnumConverter<>).MakeGenericType(typeToConvert))!;
}

internal sealed class TolerantEnumConverter<T> : JsonConverter<T> where T : struct, Enum
{
    private readonly Dictionary<string, T> _byName = new(StringComparer.Ordinal);
    private readonly Dictionary<T, string> _byValue = [];
    private readonly T? _fallback;

    public TolerantEnumConverter()
    {
        foreach (var value in Enum.GetValues<T>())
        {
            var wire = JsonNamingPolicy.SnakeCaseLower.ConvertName(value.ToString());
            _byName[wire] = value;
            _byValue[value] = wire;
        }

        if (Enum.TryParse<T>("Other", out var other)) _fallback = other;
        else if (Enum.TryParse<T>("Unknown", out var unknown)) _fallback = unknown;
    }

    public override T Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
    {
        if (reader.TokenType != JsonTokenType.String)
        {
            throw new JsonException($"Expected a string for {typeof(T).Name}.");
        }

        var text = reader.GetString();
        if (text is not null && _byName.TryGetValue(text, out var value)) return value;
        return _fallback ?? throw new JsonException($"Unknown {typeof(T).Name} value '{text}'.");
    }

    public override void Write(Utf8JsonWriter writer, T value, JsonSerializerOptions options)
    {
        if (!_byValue.TryGetValue(value, out var wire))
        {
            throw new JsonException($"Undefined {typeof(T).Name} value.");
        }

        writer.WriteStringValue(wire);
    }
}
