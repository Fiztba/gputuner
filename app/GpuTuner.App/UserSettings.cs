using System.IO;
using System.Text.Json;

namespace GpuTuner.App;

/// <summary>
/// Per-Windows-user window settings, stored in %LocalAppData%/GPUTuner2/settings.json.
/// Only the window reads or writes this file; the service never depends on it.
/// </summary>
/// <remarks>
/// <para>
/// <b>An elevated window does not trust this file.</b> Any program of the same user can write
/// it, make it any size, or turn the folder into a junction that sends a write somewhere
/// else, and a window that runs as administrator would then be writing with administrator
/// rights where that program chose. So a window that runs as administrator
/// (<see cref="ForWindow"/> with <c>elevated</c> true) neither reads nor writes it: it starts
/// from the defaults, so it never takes "the warning was acknowledged" from the file and
/// always shows the warning, and <see cref="Save"/> writes nothing for it.
/// </para>
/// <para>
/// A window that is not elevated reads at most <see cref="MaxBytes"/> (a larger file counts as
/// unreadable, like a corrupt one, and no failure of reading or parsing escapes), and writes as
/// before, except that it refuses a settings folder or file that is a junction or link: it then
/// keeps its settings in memory for that run and says nothing.
/// </para>
/// </remarks>
public sealed class UserSettings
{
    /// <summary>
    /// Bump when a release adds a setting that can exceed factory limits. 2: raising power and
    /// current ceilings above the factory values (a page of its own then, on Limits now).
    /// </summary>
    public const int CurrentWarningVersion = 2;

    /// <summary>The largest settings file that is read: 64 KiB. A larger one counts as unreadable.</summary>
    public const int MaxBytes = 64 * 1024;

    private static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
    };

    /// <summary>Set for a window that runs as administrator: nothing is ever written.</summary>
    private bool _neverWrite;

    /// <summary>Set once a write was refused for a junction or link: the rest of this run keeps the settings in memory.</summary>
    private bool _inMemoryOnly;

    /// <summary>Warning version acknowledged with "Don't show this again"; 0 when never.</summary>
    public int AcknowledgedWarningVersion { get; set; }

    /// <summary>Hardware key the acknowledgement was given for.</summary>
    public string? AcknowledgedHardwareKey { get; set; }

    public static string DefaultPath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "GPUTuner2", "settings.json");

    /// <summary>True when <see cref="Save"/> writes nothing for the rest of this run.</summary>
    internal bool KeptInMemory => _neverWrite || _inMemoryOnly;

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
    /// The settings of this window. Elevated: the defaults, never read from the file and never
    /// written (see the remarks of this class). Otherwise <see cref="Load"/>. Never throws.
    /// </summary>
    public static UserSettings ForWindow(bool elevated, string? path = null) =>
        elevated ? new UserSettings { _neverWrite = true } : Load(path);

    /// <summary>
    /// Loads settings; a missing, unreadable, corrupt or too large (over <see cref="MaxBytes"/>)
    /// file yields defaults. Never throws: the window's start-up is <c>async void</c>, where
    /// an exception would end the window.
    /// </summary>
    public static UserSettings Load(string? path = null)
    {
        try
        {
            var file = path ?? DefaultPath;
            if (!File.Exists(file)) return new UserSettings();
            using var stream = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.Read);
            if (stream.Length > MaxBytes) return new UserSettings();
            // Read to one byte past the cap whatever the length said, for a file that grows meanwhile.
            var buffer = new byte[MaxBytes + 1];
            var total = 0;
            int read;
            while (total < buffer.Length && (read = stream.Read(buffer, total, buffer.Length - total)) > 0)
            {
                total += read;
            }

            if (total > MaxBytes) return new UserSettings();
            return JsonSerializer.Deserialize<UserSettings>(buffer.AsSpan(0, total), Options)
                ?? new UserSettings();
        }
        // Deliberately broad: whatever the file holds or does, the window starts with defaults.
        catch (Exception)
        {
            return new UserSettings();
        }
    }

    /// <summary>
    /// Writes through a temporary file so a crash cannot leave a half-written file. Writes
    /// nothing for a window that runs as administrator, nor once a junction or link was found
    /// where the folder, the file or the temporary file belongs (the settings then stay in
    /// memory for this run). Returns whether the file was written. Never throws.
    /// </summary>
    public bool Save(string? path = null)
    {
        if (KeptInMemory) return false;
        try
        {
            var file = path ?? DefaultPath;
            var folder = Path.GetDirectoryName(file)!;
            if (IsLink(folder)) return KeepInMemory();
            Directory.CreateDirectory(folder);
            var temp = file + ".tmp";
            if (IsLink(folder) || IsLink(file) || IsLink(temp)) return KeepInMemory();
            File.Delete(temp);
            using (var stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                JsonSerializer.Serialize(stream, this, Options);
            }

            File.Move(temp, file, overwrite: true);
            return true;
        }
        // Deliberately broad: a failed save is not the user's problem and must not end the window.
        catch (Exception)
        {
            return false;
        }
    }

    private bool KeepInMemory()
    {
        _inMemoryOnly = true;
        return false;
    }

    /// <summary>
    /// True when something is at <paramref name="path"/> and it is a junction, a symbolic link
    /// or another reparse point. <see cref="File.GetAttributes"/> reports the entry itself, not
    /// what it points at. https://learn.microsoft.com/en-us/dotnet/api/system.io.fileattributes
    /// </summary>
    private static bool IsLink(string path)
    {
        try
        {
            return File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint);
        }
        catch (Exception ex) when (ex is FileNotFoundException or DirectoryNotFoundException)
        {
            return false;
        }
    }
}
