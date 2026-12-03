using System.IO;
using System.Windows;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Microsoft.Win32;

namespace GpuTuner.App;

public partial class MainWindow : Window
{
    private readonly MainViewModel _viewModel;

    public MainWindow()
    {
        InitializeComponent();
        // Telemetry arrives on a pipe reader thread; every update is marshalled to the UI thread.
        _viewModel = new MainViewModel(action => Dispatcher.BeginInvoke(action));
        // Deleting a profile is asked about once, here. "No" is the default button, so that
        // Enter alone deletes nothing.
        _viewModel.TuningCard.ConfirmDelete = question => MessageBox.Show(
            this, question, "Delete profile", MessageBoxButton.YesNo, MessageBoxImage.Question,
            MessageBoxResult.No) == MessageBoxResult.Yes;
        // The first move of a limit slider above its factory maximum is asked about here.
        // Without an answer of "Yes" the slider goes back to the factory maximum.
        _viewModel.TuningCard.ConfirmAboveFactory = question => MessageBox.Show(
            this, question, "Above the factory maximum", MessageBoxButton.YesNo, MessageBoxImage.Warning,
            MessageBoxResult.No) == MessageBoxResult.Yes;
        // Everything on the "Beyond factory limits" page that writes asks here first, once per
        // question, with the caution icon. "No" is the default button, so that Enter alone
        // sends nothing.
        _viewModel.OverrideCard.Confirm = question => MessageBox.Show(
            this, question, "Beyond factory limits", MessageBoxButton.YesNo, MessageBoxImage.Warning,
            MessageBoxResult.No) == MessageBoxResult.Yes;
        // The last question before a write, a removal or the proof has three answers: now (the
        // graphics driver is reloaded), at the next restart of Windows, or "Cancel", which is
        // the default and what Enter and Esc give.
        _viewModel.OverrideCard.Choose = question => LoadChoiceWindow.Ask(this, question);
        // The firmware image file is chosen in WPF's own open-file dialog. Replacing an image
        // the service holds is asked about first, with "Cancel" as the default.
        _viewModel.OverrideCard.FileChooser = new FirmwareFileChooser(this);
        _viewModel.OverrideCard.AskToGoOn = question => BudgetQuestionWindow.Ask(this, question);
        // The budget page asks here before it switches the budget on, starts a measurement or
        // forgets the learned limit, with "Cancel" as the default.
        _viewModel.BudgetCard.Ask = question => BudgetQuestionWindow.Ask(this, question);
        // Once Windows has started the window again as administrator, this one closes.
        _viewModel.OverrideCard.Shutdown = () => Application.Current.Shutdown();
        DataContext = _viewModel;
        // Posted, not called inline: the warning is modal and must not hold up the session.
        _viewModel.HardwareIdentified += (_, key) => Dispatcher.BeginInvoke(
            () => ((App)Application.Current).OnHardwareIdentified(key, owner: this));
        Loaded += (_, _) => _viewModel.Start();
        Closed += async (_, _) => await _viewModel.DisposeAsync();
    }

    private void OnSafetyInformation(object sender, RoutedEventArgs e) =>
        ((App)Application.Current).ShowSafetyWarning(owner: this);

    private void OnExit(object sender, RoutedEventArgs e) => Close();

    private void OnDismissProblem(object sender, RoutedEventArgs e) => _viewModel.DismissProblem();

    private async void OnExportReport(object sender, RoutedEventArgs e)
    {
        try
        {
            var json = await _viewModel.GetReportJsonAsync();
            var dialog = new SaveFileDialog
            {
                Title = "Export compatibility report",
                Filter = "JSON report (*.json)|*.json|All files (*.*)|*.*",
                DefaultExt = ".json",
                AddExtension = true,
                OverwritePrompt = true,
                FileName = $"gputuner-report-{DateTime.Now:yyyyMMdd-HHmmss}.json",
            };
            // The user picks the destination; the app itself never chooses a path outside its data folder.
            if (dialog.ShowDialog(this) != true) return;
            await File.WriteAllTextAsync(dialog.FileName, json);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException
                                       or ServiceErrorException or InvalidOperationException
                                       or OperationCanceledException or System.Text.Json.JsonException
                                       or TimeoutException)
        {
            MessageBox.Show(this, "The compatibility report could not be exported.\n\n" + ex.Message,
                "Export compatibility report", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
    }
}
