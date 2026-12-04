using System.Windows;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// Asks one <see cref="ViewModels.Question"/>: one or two buttons that go on, or "Cancel". "Cancel" has
/// the focus and is what Enter, Esc and the close box give. The dialog only answers; the page sends.
/// </summary>
public partial class QuestionWindow : Window
{
    private Answer _answer = Answer.Cancel;

    public QuestionWindow(ViewModels.Question question)
    {
        InitializeComponent();
        Title = question.Title;
        Question.DataContext = question;
        Question.Chosen += (_, answer) =>
        {
            _answer = answer;
            // "Cancel" is the cancel button: WPF closes the dialog for it by itself.
            if (answer != Answer.Cancel) DialogResult = true;
        };
        Loaded += (_, _) => Question.Cancel.Focus();
    }

    /// <summary>Shows <paramref name="question"/> over <paramref name="owner"/> (none: over nothing) and returns the answer.</summary>
    public static Answer Ask(Window? owner, ViewModels.Question question)
    {
        var dialog = new QuestionWindow(question);
        if (owner is not null) dialog.Owner = owner;
        else dialog.WindowStartupLocation = WindowStartupLocation.CenterScreen;
        return dialog.ShowDialog() == true ? dialog._answer : Answer.Cancel;
    }
}
