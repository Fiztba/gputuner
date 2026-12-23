using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Clocks page. Its DataContext is the window's MainViewModel. Apply, Put back and Keep are the
/// Tuning card's, as on the Limits and Fans pages.
/// </summary>
public partial class ClocksView : UserControl
{
    public ClocksView() => InitializeComponent();

    private TuningViewModel? TuningCard => (DataContext as MainViewModel)?.TuningCard;

    // The page asks before anything starts.
    private void OnAutoTune(object sender, RoutedEventArgs e) => (DataContext as MainViewModel)?.AutoTuneCard.Open();

    // Each call reports its own outcome on the card and does not throw for a refusal or a lost service.
    private async void OnApply(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.ApplyAsync();
    }

    private async void OnPutBack(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.PutBackAsync();
    }

    private async void OnKeepTrial(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.KeepTrialAsync();
    }
}
