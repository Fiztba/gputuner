using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The power-ceiling override's five parts under the Limits page's Details. Its DataContext is
/// the window's <see cref="OverrideViewModel"/>. "Read again" only reads; every other button asks
/// the service to take a firmware image, to remove this app's raise or another program's values,
/// or to reload the graphics driver, after the questions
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
}
