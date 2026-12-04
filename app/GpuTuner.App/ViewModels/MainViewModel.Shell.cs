using System.Reflection;
using GpuTuner.App.Controls;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// What the window's frame shows around the pages: the foot of the sidebar (the connection,
/// the one "Run as administrator", the version) and the three states without a connection.
/// These are the window's own words; the service's sentences are in the parts the user opens.
/// </summary>
public sealed partial class MainViewModel
{
    /// <summary>The sidebar's control that starts the window again as administrator.</summary>
    public const string RunAsAdministratorLabel = "Run as administrator";

    public const string NotRunningTitle = "The service is not running";

    public const string WaitingTitle = "Waiting for the service";

    public const string NoGpusTitle = "No GPUs found";

    public const string NoGpusText = "The service is running but reported no GPUs.";

    /// <summary>Said under the command, in the Details of the "not running" state.</summary>
    public const string NoRightsNote =
        "This window needs no administrator rights; only the service talks to the hardware.";

    private bool _isStale;

    /// <summary>True while the connection stands but no readings have arrived for a while.</summary>
    public bool IsStale
    {
        get => _isStale;
        private set
        {
            if (!Set(ref _isStale, value)) return;
            RaiseConnection();
        }
    }

    /// <summary>The connection in a word or two, for the sidebar's foot; <see cref="Status"/> says it in full.</summary>
    public string ConnectionWord =>
        _isConnected ? (_isStale ? "No new readings" : "Connected")
        : IsWaiting ? "Waiting for the service"
        : "Not connected";

    /// <summary>The look of <see cref="ConnectionWord"/>.</summary>
    public StateKind ConnectionKind =>
        _isConnected ? (_isStale ? StateKind.Attention : StateKind.Fine)
        : IsWaiting ? StateKind.Information
        : StateKind.Problem;

    private void RaiseConnection()
    {
        Raise(nameof(ConnectionWord));
        Raise(nameof(ConnectionKind));
    }

    /// <summary>Whether the window runs as an elevated administrator. Tests give their own.</summary>
    public Func<bool> IsElevated { get; set; } = () => Elevation.IsElevated;

    /// <summary>True when the sidebar shows "Run as administrator": the window does not run so.</summary>
    public bool ShowRunAsAdministrator
    {
        get
        {
            try { return !IsElevated(); }
            catch (Exception ex) when (ex is InvalidOperationException or UnauthorizedAccessException) { return true; }
        }
    }

    public string RunAsAdministratorText => RunAsAdministratorLabel;

    /// <summary>
    /// "Run as administrator" from the sidebar: the same way up as every other place, through
    /// the Limits card, which says what came of it when it did not happen
    /// (<see cref="TuningViewModel.RestartMessage"/>).
    /// </summary>
    public void RunAsAdministrator() => TuningCard.RestartAsAdministrator();

    /// <summary>The window's own version, for the sidebar's foot: "Version 1.0.0".</summary>
    public static string WindowVersion
    {
        get
        {
            var version = typeof(MainViewModel).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion
                          ?? typeof(MainViewModel).Assembly.GetName().Version?.ToString(3)
                          ?? Format.NotAvailable;
            // A build adds "+" and its source revision; people need the number.
            var plus = version.IndexOf('+', StringComparison.Ordinal);
            return "Version " + (plus > 0 ? version[..plus] : version);
        }
    }

    public string WindowVersionText => WindowVersion;

    /// <summary>The tip of the version: the service's own, while connected.</summary>
    public string VersionTip => ServiceVersion.Length > 0
        ? $"{WindowVersion} of the window; service {ServiceVersion}."
        : $"{WindowVersion} of the window.";

    public string NotRunningTitleText => NotRunningTitle;

    public string WaitingTitleText => WaitingTitle;

    public string NoGpusTitleText => NoGpusTitle;

    public string NoGpusLine => NoGpusText;

    /// <summary>The short line under the command: how often the window looks again.</summary>
    public string RetryShort => $"Checking again every {RetryInterval.TotalSeconds:0} seconds.";

    public string NoRightsNoteText => NoRightsNote;
}
