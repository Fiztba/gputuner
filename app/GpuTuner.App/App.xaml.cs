using System.Windows;

namespace GpuTuner.App;

public partial class App : Application
{
    public UserSettings Settings { get; private set; } = new();

    /// <summary>Null while the service has not identified the hardware.</summary>
    public string? CurrentHardwareKey { get; private set; }

    protected override async void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        Settings = UserSettings.Load();
        CurrentHardwareKey = await HardwareKey.TryQueryAsync();

        if (!Settings.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, CurrentHardwareKey))
        {
            ShowSafetyWarning(owner: null);
        }

        var main = new MainWindow();
        MainWindow = main;
        ShutdownMode = ShutdownMode.OnMainWindowClose;
        main.Show();
    }

    /// <summary>
    /// Shows the warning. Ticking "Don't show this again" records the acknowledgement for this
    /// warning version and hardware; closing it any other way changes nothing.
    /// </summary>
    public void ShowSafetyWarning(Window? owner)
    {
        var acknowledged =
            Settings.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, CurrentHardwareKey);
        var dialog = new SafetyWarningWindow(dontShowAgain: acknowledged);
        if (owner is not null) dialog.Owner = owner;

        if (dialog.ShowDialog() != true) return;

        if (dialog.DontShowAgain)
        {
            Settings.AcknowledgeWarning(
                UserSettings.CurrentWarningVersion, CurrentHardwareKey ?? HardwareKey.Unknown);
        }
        else
        {
            Settings.AcknowledgedWarningVersion = 0;
            Settings.AcknowledgedHardwareKey = null;
        }
        Settings.Save();
    }
}
