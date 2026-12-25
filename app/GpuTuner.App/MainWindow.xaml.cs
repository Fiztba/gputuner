using System.Windows;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

public partial class MainWindow : Window
{
    private readonly MainViewModel _viewModel;

    public MainWindow()
    {
        InitializeComponent();
        // Telemetry arrives on a pipe reader thread; every update is marshalled to the UI thread.
        _viewModel = new MainViewModel(action => Dispatcher.BeginInvoke(action));
        // Every question before a write is shown in the window's one dialog, in the theme, with
        // "More details" closed and "Cancel" as the default and what Enter and Esc give:
        // deleting a profile, applying above the factory maximum, the raise, everything in the
        // override's parts under the Limits page's Details, and the reserve's measurement.
        Func<Question, Answer> ask = question => QuestionWindow.Ask(this, question);
        _viewModel.TuningCard.AskDelete = ask;
        _viewModel.TuningCard.AskAbove = ask;
        _viewModel.TuningCard.AskRaise = ask;
        _viewModel.OverrideCard.Ask = ask;
        _viewModel.BudgetCard.Ask = ask;
        // The firmware image file is chosen in WPF's own open-file dialog.
        _viewModel.OverrideCard.FileChooser = new FirmwareFileChooser(this);
        if (Application.Current is App app)
        {
            RememberRange(_viewModel.HistoryCard, app.Settings, () => app.Settings.Save());
            _viewModel.StartAgain = app.GivingWay(_viewModel.StartAgain);
        }

        DataContext = _viewModel;
        // Posted, not called inline: the warning is modal and must not hold up the session.
        _viewModel.HardwareIdentified += (_, key) => Dispatcher.BeginInvoke(
            () => ((App)Application.Current).OnHardwareIdentified(key, owner: this));
        Loaded += (_, _) =>
        {
            _viewModel.NoteProgram();
            _viewModel.Start();
        };
        // An update may have replaced the program while the window was in the background.
        Activated += (_, _) => _viewModel.CheckReplaced();
        Closed += async (_, _) => await _viewModel.DisposeAsync();
    }

    /// <summary>The History page begins with the range chosen last, and each choice is kept for the next time.</summary>
    internal static void RememberRange(HistoryViewModel card, UserSettings settings, Action save)
    {
        card.Remember(HistoryRanges.Of(settings.HistoryMinutes));
        card.RangeChosen = range =>
        {
            settings.HistoryMinutes = HistoryRanges.Minutes(range);
            save();
        };
    }

    /// <summary>The window's frame: the sidebar and the page.</summary>
    internal PagesView Shell => Frame;
}
