using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>Read-only dashboard. Its DataContext is the window's MainViewModel.</summary>
public partial class DashboardView : UserControl
{
    public DashboardView() => InitializeComponent();

    private PowerViewModel? PowerCard => (DataContext as MainViewModel)?.PowerCard;

    // Each call reports its own outcome on the card and does not throw for a refusal or a lost service.
    private async void OnSaveRating(object sender, RoutedEventArgs e)
    {
        if (PowerCard is { } card) await card.SaveRatingAsync();
    }

    private async void OnClearRating(object sender, RoutedEventArgs e)
    {
        if (PowerCard is { } card) await card.ClearRatingAsync();
    }
}
