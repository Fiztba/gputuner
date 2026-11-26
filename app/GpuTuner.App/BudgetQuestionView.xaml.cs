using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The inside of <see cref="BudgetQuestionWindow"/>: a <see cref="BudgetQuestion"/> and its two
/// buttons. It says which was pressed through <see cref="Chosen"/>; it sends nothing itself.
/// </summary>
public partial class BudgetQuestionView : UserControl
{
    public BudgetQuestionView() => InitializeComponent();

    /// <summary>Raised with true for the button that goes on, false for "Cancel".</summary>
    public event EventHandler<bool>? Chosen;

    public Button Cancel => CancelButton;

    private void OnGo(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, true);

    private void OnCancel(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, false);
}
