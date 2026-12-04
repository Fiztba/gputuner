using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The inside of <see cref="QuestionWindow"/>: a <see cref="Question"/> and its buttons. It says
/// which was pressed through <see cref="Chosen"/>; it sends nothing itself.
/// </summary>
public partial class QuestionView : UserControl
{
    public QuestionView() => InitializeComponent();

    /// <summary>Raised with the answer when one of the buttons is pressed.</summary>
    public event EventHandler<Answer>? Chosen;

    public Button Cancel => CancelButton;

    private void OnGo(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, Answer.Go);

    private void OnOther(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, Answer.Other);

    private void OnCancel(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, Answer.Cancel);
}
