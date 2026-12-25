using System.Windows;

namespace GpuTuner.App;

public partial class App : Application
{
    public UserSettings Settings { get; private set; } = new();

    /// <summary>Null while the service has not identified the hardware.</summary>
    public string? CurrentHardwareKey { get; private set; }

    protected override async void OnStartup(StartupEventArgs e)
    {
        // The last line of defence: an exception on the UI thread that nothing caught costs
        // what was being done, not the window and every line the user was reading.
        DispatcherUnhandledException += OnUnhandledException;
        base.OnStartup(e);
        // One window: a second start brings the open one to the front.
        _single = new SingleWindow(Elevation.IsElevated, () => Dispatcher.BeginInvoke(BringToFront));
        if (!_single.Begin())
        {
            End();
            return;
        }

        // The palette the system calls for, before any window (the warning too) is made; every
        // window's title bar follows it from here on (Themes/Theme.cs).
        Themes.Theme.Apply(Resources, Themes.Theme.FromSystem());
        Themes.Theme.HookTitleBars();
        Settings = UserSettings.Load();
        // An elevated window judges its own program and folder once, here; the dashboard shows
        // the standing line when they are not protected.
        _ = Elevation.ElevatedFromUnprotectedPlace;
        CurrentHardwareKey = await HardwareKey.TryQueryAsync();

        if (!Settings.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, CurrentHardwareKey))
        {
            ShowSafetyWarning(owner: null);
        }

        var main = new MainWindow();
        MainWindow = main;
        Themes.Theme.Follow(main);
        // Not ShutdownMode.OnMainWindowClose: closing the window ends the program through End.
        main.Closed += (_, _) => End();
        main.Show();
    }

    private SingleWindow? _single;

    /// <summary>
    /// Shows what the user last saw of this program: the question that is open, or the window.
    /// </summary>
    private void BringToFront()
    {
        if (Windows.OfType<Window>().LastOrDefault(window => window.IsVisible) is not { } last) return;
        if (MainWindow is { WindowState: WindowState.Minimized } main) SystemCommands.RestoreWindow(main);
        last.Activate();
    }

    /// <summary>
    /// <paramref name="start"/>, which starts this program again in place of this window: the new
    /// one would find this one, and give way to it.
    /// </summary>
    internal Func<bool> GivingWay(Func<bool> start) => () =>
    {
        var started = false;
        _single?.Release();
        try
        {
            return started = start();
        }
        finally
        {
            if (!started) _single?.Begin();
        }
    };

    private bool _ending;

    /// <summary>
    /// Ends the program, in every case. The libraries of this program lie in its one file and
    /// are read from there when they are first used. In a window whose file an update has
    /// replaced they cannot be read any more, and WPF needs one of them to shut down: without
    /// this its error would be caught as any other, and the program would go on without a
    /// window (seen 2026-12-21). There is nothing left to do in it, so the process then ends
    /// without WPF.
    /// </summary>
    public void End()
    {
        _ending = true;
        try
        {
            Shutdown();
        }
        // Deliberately broad: whatever keeps WPF from shutting down, the program ends.
        catch (Exception)
        {
            Environment.Exit(0);
        }
    }

    /// <summary>
    /// An exception on the UI thread that nothing caught. It is marked handled and said in one
    /// bar at the top of the main window's page (<see cref="ViewModels.MainViewModel.ReportProblem"/>);
    /// before the main window is there, in a message box. The window goes on.
    /// </summary>
    private void OnUnhandledException(object sender, System.Windows.Threading.DispatcherUnhandledExceptionEventArgs e)
    {
        e.Handled = true;
        // While the program ends there is no window to say it in, and nothing goes on.
        if (_ending) Environment.Exit(0);
        try
        {
            if (MainWindow?.DataContext is ViewModels.MainViewModel window)
            {
                window.ReportProblem(e.Exception);
                return;
            }

            MessageBox.Show(
                ViewModels.MainViewModel.WindowProblemText + " (Details: " + e.Exception.Message.Trim().TrimEnd('.') + ".)",
                "GPUTuner", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        // Deliberately broad: saying it went wrong must not itself end the window.
        catch (Exception)
        {
        }
    }

    /// <summary>
    /// Called each time the service identifies the hardware. The startup check cannot tell
    /// which hardware this is when the service is absent, so the warning is re-evaluated here
    /// and shown if it was never acknowledged for this hardware.
    /// </summary>
    public void OnHardwareIdentified(string hardwareKey, Window? owner)
    {
        var changed = !string.Equals(CurrentHardwareKey, hardwareKey, StringComparison.Ordinal);
        var seenWhileUnknown = CurrentHardwareKey is null && _shownThisRun;
        CurrentHardwareKey = hardwareKey;
        // Same key as last time, or the warning was already read this run before the hardware
        // was known: do not show it twice.
        if (!changed || seenWhileUnknown || _showingWarning) return;
        if (Settings.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, hardwareKey)) return;
        ShowSafetyWarning(owner);
    }

    private bool _showingWarning;
    private bool _shownThisRun;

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

        bool? result;
        _showingWarning = true;
        _shownThisRun = true;
        try { result = dialog.ShowDialog(); }
        finally { _showingWarning = false; }
        if (result != true) return;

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
