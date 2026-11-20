using System.IO;
using System.Text.Json;

namespace GpuTuner.App;

/// <summary>
/// Per-Windows-user window settings, stored in %LocalAppData%/GPUTuner2/settings.json.
/// Only the window reads or writes this file; the service never depends on it.
/// </summary>
public sealed class UserSettings
{
    /// <summary>
    /// Bump when a release adds a setting that can exceed factory limits. 2: the "Beyond factory
    /// limits" page, which raises power and current ceilings above the factory values.
    /// </summary>
    public const int CurrentWarningVersion = 2;

    private static readonly JsonSerializerOptions Options = new()
    {
        WriteIndented = true,
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
    };

    /// <summary>Warning version acknowledged with "Don't show this again"; 0 when never.</summary>
    public int AcknowledgedWarningVersion { get; set; }

    /// <summary>Hardware key the acknowledgement was given for.</summary>
    public string? AcknowledgedHardwareKey { get; set; }

    public static string DefaultPath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "GPUTuner2", "settings.json");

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

    /// <summary>Loads settings; a missing or unreadable file yields defaults.</summary>
    public static UserSettings Load(string? path = null)
    {
        try
        {
            var file = path ?? DefaultPath;
            if (!File.Exists(file)) return new UserSettings();
            return JsonSerializer.Deserialize<UserSettings>(File.ReadAllText(file), Options)
                ?? new UserSettings();
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException)
        {
            return new UserSettings();
        }
    }

    /// <summary>Writes through a temporary file so a crash cannot leave a half-written file.</summary>
    public bool Save(string? path = null)
    {
        try
        {
            var file = path ?? DefaultPath;
            Directory.CreateDirectory(Path.GetDirectoryName(file)!);
            var temp = file + ".tmp";
            File.WriteAllText(temp, JsonSerializer.Serialize(this, Options));
            File.Move(temp, file, overwrite: true);
            return true;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            return false;
        }
    }
}
