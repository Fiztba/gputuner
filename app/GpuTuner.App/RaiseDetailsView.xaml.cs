using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The power-ceiling override's five parts under the Limits page's Details. Its DataContext is
/// the window's <see cref="OverrideViewModel"/>. "Read again" only reads; every other button asks
/// the service to take a firmware image, to remove this app's raise or another program's values,
/// to reload the graphics driver, or to switch "allow unvalidated overrides", after the questions
/// the view model asks. A raise itself is begun by Apply on the page's main level.
/// </summary>
public partial class RaiseDetailsView : UserControl
{
    public RaiseDetailsView() => InitializeComponent();

    private OverrideViewModel? Override => DataContext as OverrideViewModel;

    // Each call reports its own outcome in its part and does not throw.
    private async void OnReadAgain(object sender, RoutedEventArgs e)
    {
        if (Override is { } card) await card.ReadAgainAsync();
    }

    private async void OnRemove(object sender, RoutedEventArgs e)
    {
        if (Override is { } card) await card.RemoveAsync();
    }

    private async void OnReload(object sender, RoutedEventArgs e)
    {
        if (Override is { } card) await card.ReloadAsync();
    }

    private async void OnGiveImage(object sender, RoutedEventArgs e)
    {
        if (Override is { } card) await card.GiveImageAsync();
    }

    private async void OnRemoveForeign(object sender, RoutedEventArgs e)
    {
        if (Override is { } card) await card.RemoveForeignAsync();
    }

    // The click has already ticked or cleared the box. The service is asked for that, and the
    // box goes back to showing what the service has stored.
    private async void OnAllow(object sender, RoutedEventArgs e)
    {
        if (Override is { } card && sender is CheckBox box) await card.SetAllowAsync(box.IsChecked == true);
    }
}
