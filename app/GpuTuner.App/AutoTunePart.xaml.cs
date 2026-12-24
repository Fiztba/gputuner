using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>The auto-tuner's part of the Clocks page. Its DataContext is the <see cref="AutoTuneViewModel"/>.</summary>
public partial class AutoTunePart : UserControl
{
    public AutoTunePart() => InitializeComponent();

    private AutoTuneViewModel? Card => DataContext as AutoTuneViewModel;

    // Each call reports its own outcome on the page and does not throw for a refusal or a lost service.
    private async void OnStart(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.StartAsync();
    }

    private void OnCancel(object sender, RoutedEventArgs e) => Card?.Close();

    private async void OnStop(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.StopAsync();
    }

    private async void OnKeep(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.KeepAsync();
    }

    private async void OnPutBack(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.PutBackAsync();
    }

    private async void OnTryLower(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.TryLowerAsync();
    }

    private async void OnDiscard(object sender, RoutedEventArgs e)
    {
        if (Card is { } card) await card.DiscardAsync();
    }
}
