using System.IO;
using System.Text.Json;

namespace GpuTuner.App;

/// <summary>
/// Per-Windows-user window settings, stored in %LocalAppData%/GPUTuner2/settings.json.
/// Only the window reads or writes this file; the service never depends on it.
/// </summary>
/// <remarks>
/// Any program of the same user can write this file, make it any size, or turn the folder into a
/// junction that sends a write somewhere else. So it is read and written with the user's ordinary
/// rights, also by a window that runs as administrator (<see cref="UserFile"/>). At most
/// <see cref="MaxBytes"/> are read (a larger file counts as unreadable, like a corrupt one, and no
/// failure of reading or parsing escapes). A settings folder or file that is a junction or link is
/// refused: the window then keeps its settings in memory for that run and says nothing.
/// </remarks>
public sealed class UserSettings
{
    /// <summary>
    /// Bump when a release adds a setting that can exceed factory limits. 2: raising power and
    /// current ceilings above the factory values (a page of its own then, on Limits now).
    /// </summary>
    public const int CurrentWarningVersion = 2;

    /// <summary>The largest settings file that is read: 64 KiB. A larger one counts as unreadable.</summary>
    public const int MaxBytes = UserFile.MaxBytes;

    private static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
    };

    /// <summary>Set once a write was refused for a junction or link: the rest of this run keeps the settings in memory.</summary>
    private bool _inMemoryOnly;

    /// <summary>Warning version acknowledged with "Don't show this again"; 0 when never.</summary>
    public int AcknowledgedWarningVersion { get; set; }

    /// <summary>Hardware key the acknowledgement was given for.</summary>
    public string? AcknowledgedHardwareKey { get; set; }

    /// <summary>The time the History page shows, in minutes: what was chosen last.</summary>
    public int HistoryMinutes { get; set; } = 30;

    public static string DefaultPath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "GPUTuner2", "settings.json");

    /// <summary>True when <see cref="Save"/> writes nothing for the rest of this run.</summary>
    internal bool KeptInMemory => _inMemoryOnly;

    /// <summary>
    /// True when the warning may be skipped. A null <paramref name="hardwareKey"/> means the
    /// hardware could not be identified (service not running), so only the version is compared.
    /// </summary>
    public bool IsWarningAcknowledged(int warningVersion, string? hardwareKey) =>
        AcknowledgedWarningVersion == warningVersion
        && AcknowledgedHardwareKey is not null
        && (hardwareKey is null
            || string.Equals(AcknowledgedHardwareKey, hardwareKey, StringComparison.Ordinal));

    public void AcknowledgeWarning(int warningVersion, string hardwareKey)
    {
        AcknowledgedWarningVersion = warningVersion;
        AcknowledgedHardwareKey = hardwareKey;
    }

    /// <summary>
    /// Loads settings; a missing, unreadable, corrupt or too large (over <see cref="MaxBytes"/>)
    /// file yields defaults. Never throws: the window's start-up is <c>async void</c>, where
    /// an exception would end the window.
    /// </summary>
    public static UserSettings Load(string? path = null)
    {
        if (UserFile.Read(path ?? DefaultPath) is not { } text) return new UserSettings();
        try
        {
            return JsonSerializer.Deserialize<UserSettings>(text, Options) ?? new UserSettings();
        }
        // Deliberately broad: whatever the file holds, the window starts with defaults.
        catch (Exception)
        {
            return new UserSettings();
        }
    }

    /// <summary>
    /// Writes through a temporary file so a crash cannot leave a half-written file. Writes
    /// nothing once a junction or link was found where the folder, the file or the temporary file
    /// belongs (the settings then stay in memory for this run). Returns whether the file was
    /// written. Never throws.
    /// </summary>
    public bool Save(string? path = null)
    {
        if (KeptInMemory) return false;
        var outcome = UserFile.Write(path ?? DefaultPath, stream => JsonSerializer.Serialize(stream, this, Options));
        // A failed save is not the user's problem; a link where the file belongs ends the saving.
        if (outcome == UserFile.Outcome.Link) _inMemoryOnly = true;
        return outcome == UserFile.Outcome.Written;
    }
}
