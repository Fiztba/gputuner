using System.IO;
using System.Text.Json;

namespace GpuTuner.App;

/// <summary>The shortcut of one profile (<c>settings::ProfileKeys</c> in <c>crates/gt-overlay</c>).</summary>
/// <param name="Profile">The profile's id.</param>
/// <param name="Keys">The keys, as <see cref="ShortcutKeys"/> writes them.</param>
public sealed record TrayShortcut(string Profile, string Keys);

/// <summary>
/// The user's choices for the icon in the notification area and the profiles' shortcuts:
/// tray.json, under the same rules as <see cref="OverlaySettings"/>. The window writes it, the
/// program in the background reads it once a second.
/// </summary>
public sealed record TraySettings
{
    public const string FileName = "tray.json";

    /// <summary>Whether there is an icon, and with it the shortcuts.</summary>
    public bool Enabled { get; init; }

    /// <summary>The profiles that have a shortcut.</summary>
    public IReadOnlyList<TrayShortcut> Shortcuts { get; init; } = [];

    /// <summary>The shortcut that puts back whatever is applied; null for none.</summary>
    public string? NotTuned { get; init; }

    /// <summary>The choices in <paramref name="folder"/>; the first ones when there are none or they cannot be read.</summary>
    public static TraySettings Load(string folder)
    {
        var read = UserFile.Read(Path.Combine(folder, FileName)) is { } text ? OverlaySettings.Parse<TraySettings>(text) : null;
        if (read is null) return new();
        // Whatever the file says, a shortcut has a profile and keys.
        return read with { Shortcuts = [.. (read.Shortcuts ?? []).Where(s => s is { Profile: not null, Keys: not null })] };
    }

    /// <summary>Whether they were written.</summary>
    public bool Save(string folder) =>
        UserFile.Write(Path.Combine(folder, FileName), stream => JsonSerializer.Serialize(stream, this, OverlaySettings.Options))
        == UserFile.Outcome.Written;
}

/// <summary>What the program says of the icon and the shortcuts: tray-state.json, which it writes and the window reads.</summary>
public sealed record TrayState
{
    public const string FileName = "tray-state.json";

    /// <summary>The keys another program holds.</summary>
    public IReadOnlyList<string>? Taken { get; init; }

    public static TrayState Load(string folder) =>
        UserFile.Read(Path.Combine(folder, FileName)) is { } text && OverlaySettings.Parse<TrayState>(text) is { } read
            ? read
            : new();
}
