using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Fans page. Its DataContext is the window's MainViewModel. Apply, Put back and Keep are the
/// Tuning card's, as on the Limits page; the curve's two small buttons go to the curve.
/// </summary>
public partial class FansView : UserControl
{
    public FansView() => InitializeComponent();

    private TuningViewModel? TuningCard => (DataContext as MainViewModel)?.TuningCard;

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

    private void OnAddPoint(object sender, RoutedEventArgs e) => TuningCard?.Fans.Curve.Add();

    private void OnRemovePoint(object sender, RoutedEventArgs e) => TuningCard?.Fans.Curve.Remove();
}
