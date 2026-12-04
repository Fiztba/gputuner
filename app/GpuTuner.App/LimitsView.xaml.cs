using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Limits page. Its DataContext is the window's MainViewModel. Apply and Put back ask the
/// service to change or restore the GPU's limits; Keep on the trial bar keeps the profile on
/// trial. Administrator rights are asked for in the sidebar's foot only.
/// </summary>
public partial class LimitsView : UserControl
{
    public LimitsView() => InitializeComponent();

    private TuningViewModel? TuningCard => (DataContext as MainViewModel)?.TuningCard;

    // Each call reports its own outcome on the card and does not throw for a refusal or a lost service.
    private async void OnApplyTuning(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.ApplyAsync();
    }

    private async void OnPutBackTuning(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.PutBackAsync();
    }

    private async void OnKeepTrial(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.KeepTrialAsync();
    }

    // The bar's "Give a firmware image...": the override's own chooser, question and sending.
    private async void OnGiveImage(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.GiveImageAsync();
    }
}
