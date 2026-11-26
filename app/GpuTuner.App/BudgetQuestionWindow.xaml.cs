using System.Windows;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// Asks one <see cref="BudgetQuestion"/> of the budget page or the override page: go on, or cancel. "Cancel" has the
/// focus and is what Enter, Esc and the close box give. The dialog only answers; the page sends.
/// </summary>
public partial class BudgetQuestionWindow : Window
{
    public BudgetQuestionWindow(BudgetQuestion question)
    {
        InitializeComponent();
        Title = question.Title;
        Question.DataContext = question;
        Question.Chosen += (_, goOn) =>
        {
            // "Cancel" is the cancel button: WPF closes the dialog for it by itself.
            if (goOn) DialogResult = true;
        };
        Loaded += (_, _) => Question.Cancel.Focus();
    }

    /// <summary>Shows <paramref name="question"/> over <paramref name="owner"/>; true only for the button that goes on.</summary>
    public static bool Ask(Window owner, BudgetQuestion question)
    {
        var dialog = new BudgetQuestionWindow(question) { Owner = owner };
        return dialog.ShowDialog() == true;
    }
}
