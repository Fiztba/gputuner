using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The dashboard. Its DataContext is the window's MainViewModel. It reads, except for four
/// buttons: Save and Clear store the adapter rating in the service's settings, and Apply and
/// Put back ask the service to change or restore the GPU temperature limit.
/// </summary>
public partial class DashboardView : UserControl
{
    public DashboardView() => InitializeComponent();

    private PowerViewModel? PowerCard => (DataContext as MainViewModel)?.PowerCard;

    private TuningViewModel? TuningCard => (DataContext as MainViewModel)?.TuningCard;

    // Each call reports its own outcome on the card and does not throw for a refusal or a lost service.
    private async void OnSaveRating(object sender, RoutedEventArgs e)
    {
        if (PowerCard is { } card) await card.SaveRatingAsync();
    }

    private async void OnClearRating(object sender, RoutedEventArgs e)
    {
        if (PowerCard is { } card) await card.ClearRatingAsync();
    }

    private async void OnApplyTuning(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.ApplyAsync();
    }

    private async void OnPutBackTuning(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.PutBackAsync();
    }
}
