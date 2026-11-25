using System.Windows;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// Asks one <see cref="LoadQuestion"/>: go on and reload the graphics driver now, go on and
/// leave it to the next restart of Windows, or cancel. "Cancel" has the focus and is what
/// Enter, Esc and the close box give. The dialog only answers; the page sends.
/// </summary>
public partial class LoadChoiceWindow : Window
{
    private LoadChoice _answer = LoadChoice.Cancel;

    public LoadChoiceWindow(LoadQuestion question)
    {
        InitializeComponent();
        Title = question.Title;
        Choice.DataContext = question;
        Choice.Chosen += (_, answer) =>
        {
            _answer = answer;
            // "Cancel" is the cancel button: WPF closes the dialog for it by itself.
            if (answer != LoadChoice.Cancel) DialogResult = true;
        };
        Loaded += (_, _) => Choice.Cancel.Focus();
    }

    /// <summary>Shows <paramref name="question"/> over <paramref name="owner"/> and returns the answer.</summary>
    public static LoadChoice Ask(Window owner, LoadQuestion question)
    {
        var dialog = new LoadChoiceWindow(question) { Owner = owner };
        return dialog.ShowDialog() == true ? dialog._answer : LoadChoice.Cancel;
    }
}
