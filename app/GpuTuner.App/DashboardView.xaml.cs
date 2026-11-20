using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The dashboard. Its DataContext is the window's MainViewModel. It reads, except for its
/// buttons: Save and Clear store the adapter rating in the service's settings; Apply and Put
/// back ask the service to change or restore the GPU's limits; the profile buttons ask it to
/// store, apply, keep or delete a profile, or to mark one as applied when Windows starts; and
/// "Restart as administrator" asks Windows to start the window again with those rights.
/// </summary>
public partial class DashboardView : UserControl
{
    public DashboardView() => InitializeComponent();

    private PowerViewModel? PowerCard => (DataContext as MainViewModel)?.PowerCard;

    private TuningViewModel? TuningCard => (DataContext as MainViewModel)?.TuningCard;

    /// <summary>The profile whose row a button or box belongs to.</summary>
    private static ProfileRowViewModel? RowOf(object sender) =>
        (sender as FrameworkElement)?.DataContext as ProfileRowViewModel;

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

    // Windows asks the user; the card closes this window once the new one has started, and
    // otherwise says why it did not.
    private void OnRestartElevated(object sender, RoutedEventArgs e) => TuningCard?.RestartAsAdministrator();

    private async void OnSaveProfile(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card) await card.SaveProfileAsync();
    }

    private async void OnApplyProfile(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card && RowOf(sender) is { } row) await card.ApplyProfileAsync(row.Id);
    }

    private async void OnKeepProfile(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card && RowOf(sender) is { } row) await card.KeepProfileAsync(row.Id);
    }

    // The card asks "Delete the profile ...?" once before it sends anything.
    private async void OnDeleteProfile(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card && RowOf(sender) is { } row) await card.DeleteProfileAsync(row.Id);
    }

    // The click has already ticked or cleared the box. The card asks the service for that, and
    // the box goes back to showing what the service has stored.
    private async void OnProfileAtStart(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card && sender is CheckBox box && RowOf(sender) is { } row)
        {
            await card.SetProfileAtStartAsync(row.Id, box.IsChecked == true);
        }
    }
}
