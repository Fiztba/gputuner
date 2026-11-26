using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The "Beyond factory limits" page. Its DataContext is the window's
/// <see cref="OverrideViewModel"/>. "Check this request" and "Read again" only read; every
/// other button asks the service to take a firmware image, to write, keep or remove the
/// power-ceiling override, to reload the graphics driver, or to switch "allow unvalidated
/// overrides", after the questions the view model asks.
/// </summary>
public partial class OverrideView : UserControl
{
    public OverrideView() => InitializeComponent();

    private OverrideViewModel? Page => DataContext as OverrideViewModel;

    // Each call reports its own outcome on the page and does not throw.
    private void OnRestart(object sender, RoutedEventArgs e) => Page?.RestartAsAdministrator();

    private async void OnReadAgain(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.ReadAgainAsync();
    }

    private async void OnCheck(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.CheckAsync();
    }

    private async void OnWrite(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.WriteAsync();
    }

    private async void OnProof(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.RunProofAsync();
    }

    private async void OnKeep(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.KeepAsync();
    }

    private async void OnRemove(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.RemoveAsync();
    }

    private async void OnReload(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.ReloadAsync();
    }

    private async void OnGiveImage(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.GiveImageAsync();
    }

    private async void OnRemoveForeign(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.RemoveForeignAsync();
    }

    // The click has already ticked or cleared the box. The page asks the service for that,
    // and the box goes back to showing what the service has stored.
    private async void OnAllow(object sender, RoutedEventArgs e)
    {
        if (Page is { } page && sender is CheckBox box) await page.SetAllowAsync(box.IsChecked == true);
    }
}
