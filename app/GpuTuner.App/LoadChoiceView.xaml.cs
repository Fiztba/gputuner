using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The inside of <see cref="LoadChoiceWindow"/>: a <see cref="LoadQuestion"/> and its three
/// buttons. It says which was pressed through <see cref="Chosen"/>; it sends nothing itself.
/// </summary>
public partial class LoadChoiceView : UserControl
{
    public LoadChoiceView() => InitializeComponent();

    /// <summary>Raised with the answer when one of the three buttons is pressed.</summary>
    public event EventHandler<LoadChoice>? Chosen;

    public Button Cancel => CancelButton;

    private void OnNow(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, LoadChoice.Now);

    private void OnAtRestart(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, LoadChoice.AtRestart);

    private void OnCancel(object sender, RoutedEventArgs e) => Chosen?.Invoke(this, LoadChoice.Cancel);
}
