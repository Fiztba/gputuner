using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>The Tests page. Its DataContext is the window's MainViewModel.</summary>
public partial class TestsView : UserControl
{
    public TestsView() => InitializeComponent();

    private TestsViewModel? Card => (DataContext as MainViewModel)?.TestsCard;

    // Each call reports its own outcome on the page and does not throw.
    private async void OnStart(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.StartAsync();
    }

    private async void OnCompare(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.CompareAsync();
    }

    private async void OnKeep(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.KeepAsync();
    }
}
