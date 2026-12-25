using System.IO;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.App;

/// <summary>What the overlay shows. The same words as <c>view::Layout</c> in <c>crates/gt-overlay</c>.</summary>
public enum OverlayLayout { Minimal, Standard, Tuning }

/// <summary>Where it stands (<c>settings::Corner</c>).</summary>
public enum OverlayCorner { TopLeft, TopRight, BottomLeft, BottomRight }

/// <summary>How large it is (<c>settings::Size</c>).</summary>
public enum OverlaySize { Small, Medium, Large }

/// <summary>The keys that show and hide it (<c>settings::Shortcut</c>).</summary>
public enum OverlayShortcut { CtrlShiftF9, CtrlShiftF10, CtrlShiftF11, CtrlShiftInsert, None }

/// <summary>
/// The user's choices for the overlay: overlay.json beside the window's own settings. The window
/// writes it, and the icon's menu its switch; the overlay reads it once a second, so nothing has
/// to be sent to it.
/// </summary>
public sealed record OverlaySettings
{
    public const string FileName = "overlay.json";

    internal static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        // A file of the user's own, which may be read: "Ctrl+Shift+1" as it is, not with \u002B in it.
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        Converters = { new JsonStringEnumConverter(JsonNamingPolicy.SnakeCaseLower) },
    };

    public bool Enabled { get; init; }

    public OverlayLayout Layout { get; init; } = OverlayLayout.Standard;

    public OverlayCorner Corner { get; init; } = OverlayCorner.TopLeft;

    public OverlaySize Size { get; init; } = OverlaySize.Medium;

    public OverlayShortcut Shortcut { get; init; } = OverlayShortcut.CtrlShiftF10;

    /// <summary>The choices in <paramref name="folder"/>; the first ones when there are none or they cannot be read.</summary>
    public static OverlaySettings Load(string folder) => TryLoad(folder) ?? new();

    /// <summary>The same, but null when there are none or they cannot be read.</summary>
    public static OverlaySettings? TryLoad(string folder) =>
        UserFile.Read(Path.Combine(folder, FileName)) is { } text ? Parse<OverlaySettings>(text) : null;

    /// <summary>Whether they were written.</summary>
    public bool Save(string folder) =>
        UserFile.Write(Path.Combine(folder, FileName), stream => JsonSerializer.Serialize(stream, this, Options))
        == UserFile.Outcome.Written;

    internal static T? Parse<T>(byte[] text)
        where T : class
    {
        try
        {
            return JsonSerializer.Deserialize<T>(text, Options);
        }
        catch (JsonException)
        {
            return null;
        }
    }
}

/// <summary>What the overlay says of itself: overlay-state.json, which it writes and the window reads.</summary>
public sealed record OverlayState
{
    public const string FileName = "overlay-state.json";

    /// <summary>Another program holds the shortcut.</summary>
    public bool ShortcutTaken { get; init; }

    /// <summary>The file name of the game that last had a screen to itself, where no overlay is seen.</summary>
    public string? Exclusive { get; init; }

    /// <summary>Why there are no frame times, as the service says it.</summary>
    public string? NoFrames { get; init; }

    public static OverlayState Load(string folder) =>
        UserFile.Read(Path.Combine(folder, FileName)) is { } text && OverlaySettings.Parse<OverlayState>(text) is { } read
            ? read
            : new();
}
