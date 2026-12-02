using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The "Adapter budget" page. Its DataContext is the window's <see cref="BudgetViewModel"/>.
/// "Read again" only reads; Save and Clear of the rating store it as the dashboard's card
/// always did; every other button asks the service to store a number, to switch the budget, or
/// to start or cancel a measurement, or to forget the drain guard's learned limit, after the
/// questions the view model asks.
/// </summary>
public partial class BudgetView : UserControl
{
    public BudgetView() => InitializeComponent();

    private BudgetViewModel? Page => DataContext as BudgetViewModel;

    // Each call reports its own outcome on the page and does not throw.
    private async void OnReadAgain(object sender, RoutedEventArgs e)
    {
        if (Page is not { } page) return;
        // The CPU frequency cap's block is read again with the budget.
        var cap = page.CpuCap?.ReadAgainAsync() ?? Task.CompletedTask;
        await page.ReadAgainAsync();
        await cap;
    }

    private async void OnSwitch(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.SwitchAsync();
    }

    private async void OnSaveRating(object sender, RoutedEventArgs e)
    {
        if (Page?.Rating is { } rating) await rating.SaveRatingAsync();
    }

    private async void OnClearRating(object sender, RoutedEventArgs e)
    {
        if (Page?.Rating is { } rating) await rating.ClearRatingAsync();
    }

    private async void OnSaveLimit(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.SaveLimitAsync();
    }

    private async void OnUseRating(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.UseRatingAsync();
    }

    private async void OnSaveReserve(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.SaveReserveAsync();
    }

    private async void OnMeasureReserve(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.MeasureReserveAsync();
    }

    private async void OnMeasureCurve(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.MeasureCurveAsync();
    }

    private async void OnCancelMeasure(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.CancelMeasureAsync();
    }

    private async void OnForget(object sender, RoutedEventArgs e)
    {
        if (Page is { } page) await page.ForgetAsync();
    }
}
