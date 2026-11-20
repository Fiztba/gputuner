using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// One capability entry. <see cref="Reason"/> is present only when unavailable. An id this
/// version does not know reads as <see cref="CapabilityId.Other"/> and keeps its wire name in
/// <see cref="WireId"/>, so that a newer service's list costs nothing but that entry's meaning.
/// </summary>
[JsonConverter(typeof(CapabilityConverter))]
public sealed record Capability(CapabilityId Id, CapabilityState State)
{
    private readonly string? _otherId;

    public string? Reason { get; init; }

    /// <summary>
    /// The id as the wire has it. For a known id that is its snake_case name; for
    /// <see cref="CapabilityId.Other"/>, the name the service sent, written back unchanged.
    /// </summary>
    public string WireId
    {
        get => _otherId ?? CapabilityConverter.WireName(Id);
        init => _otherId = Id == CapabilityId.Other ? value : null;
    }

    /// <summary>True when the value can be read (available or read-only).</summary>
    public bool IsReadable => State is CapabilityState.Available or CapabilityState.ReadOnly;
}

/// <summary>
/// Reads and writes a <see cref="Capability"/>: <c>id</c> and <c>state</c> are required,
/// <c>reason</c> is optional and left off the wire when it is null. The state stays strict
/// (guessing one would be worse than refusing the message); the id does not, see
/// <see cref="Capability"/>. Fields a newer service adds are skipped.
/// </summary>
public sealed class CapabilityConverter : JsonConverter<Capability>
{
    private static readonly Dictionary<string, CapabilityId> ByName = Enum.GetValues<CapabilityId>()
        .Where(id => id != CapabilityId.Other)
        .ToDictionary(id => JsonNamingPolicy.SnakeCaseLower.ConvertName(id.ToString()), StringComparer.Ordinal);

    /// <summary>The snake_case wire name of a known id.</summary>
    internal static string WireName(CapabilityId id) => JsonNamingPolicy.SnakeCaseLower.ConvertName(id.ToString());

    public override Capability Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
    {
        if (reader.TokenType != JsonTokenType.StartObject) throw new JsonException("A capability is not an object.");
        string? id = null;
        CapabilityState? state = null;
        string? reason = null;
        while (reader.Read() && reader.TokenType != JsonTokenType.EndObject)
        {
            if (reader.TokenType != JsonTokenType.PropertyName) throw new JsonException("A capability is malformed.");
            var name = reader.GetString();
            reader.Read();
            switch (name)
            {
                case "id":
                    if (reader.TokenType != JsonTokenType.String) throw new JsonException("A capability's id is not a string.");
                    id = reader.GetString();
                    break;
                case "state":
                    state = JsonSerializer.Deserialize<CapabilityState>(ref reader, options);
                    break;
                case "reason":
                    reason = reader.TokenType == JsonTokenType.Null ? null
                        : reader.TokenType == JsonTokenType.String ? reader.GetString()
                        : throw new JsonException("A capability's reason is not a string.");
                    break;
                default:
                    reader.Skip();
                    break;
            }
        }

        if (id is null || state is not { } known) throw new JsonException("A capability has no id or no state.");
        var capability = ByName.TryGetValue(id, out var value)
            ? new Capability(value, known)
            : new Capability(CapabilityId.Other, known) { WireId = id };
        return capability with { Reason = reason };
    }

    public override void Write(Utf8JsonWriter writer, Capability value, JsonSerializerOptions options)
    {
        writer.WriteStartObject();
        writer.WriteString("id", value.WireId);
        writer.WritePropertyName("state");
        JsonSerializer.Serialize(writer, value.State, options);
        if (value.Reason is not null) writer.WriteString("reason", value.Reason);
        writer.WriteEndObject();
    }
}
