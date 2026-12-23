using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Profiles page. Its DataContext is the window's MainViewModel; the section is the Tuning
/// card's. The buttons ask the service to store, apply, keep or delete a profile, or to mark
/// one as applied when Windows starts. Administrator rights are asked for in the sidebar's foot
/// only.
/// </summary>
public partial class ProfilesView : UserControl
{
    public ProfilesView() => InitializeComponent();

    private TuningViewModel? TuningCard => (DataContext as MainViewModel)?.TuningCard;

    /// <summary>The profile whose row a button or box belongs to.</summary>
    private static ProfileRowViewModel? RowOf(object sender) =>
        (sender as FrameworkElement)?.DataContext as ProfileRowViewModel;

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

    private async void OnLowerProfile(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card && RowOf(sender) is { } row) await card.LowerProfileAsync(row.Id);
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

    private async void OnProfileOnBattery(object sender, RoutedEventArgs e)
    {
        if (TuningCard is { } card && sender is CheckBox box && RowOf(sender) is { } row)
        {
            await card.SetProfileOnBatteryAsync(row.Id, box.IsChecked == true);
        }
    }
}
