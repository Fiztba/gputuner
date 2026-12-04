using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The "Power budget" page. Its DataContext is the window's <see cref="BudgetViewModel"/>. The
/// switch and Save ask the service to switch the guard or store a number; "Measure..." asks its
/// question first. Each call reports its own outcome on the page and does not throw.
/// </summary>
public partial class BudgetView : UserControl
{
    public BudgetView() => InitializeComponent();

    private BudgetViewModel? Page => DataContext as BudgetViewModel;

    private async void OnGuard(object sender, RoutedEventArgs e)
    {
        if (Page is { } page && sender is CheckBox box) await page.SetGuardAsync(box.IsChecked == true);
    }

    private async void OnSwitchOffOlder(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.SwitchOffOlderAsync();
    }

    private void OnEditRating(object sender, RoutedEventArgs e) => Page?.Edit(BudgetRow.Rating);

    private void OnEditLimit(object sender, RoutedEventArgs e) => Page?.Edit(BudgetRow.Limit);

    private void OnEditReserve(object sender, RoutedEventArgs e) => Page?.Edit(BudgetRow.Reserve);

    private void OnCancelEdit(object sender, RoutedEventArgs e) => Page?.CancelEdit();

    private async void OnSave(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.SaveAsync();
    }

    private async void OnUseRating(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.UseRatingAsync();
    }

    private async void OnMeasure(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.MeasureAsync();
    }

    private async void OnCancelMeasure(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.CancelMeasureAsync();
    }
}
