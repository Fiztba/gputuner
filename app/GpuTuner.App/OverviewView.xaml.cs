using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Overview page. Its DataContext is the window's MainViewModel. It only reads; its buttons
/// show another page. The tiles and the Power card's facts are laid out by
/// <see cref="Controls.TilePanel"/>.
/// </summary>
public partial class OverviewView : UserControl
{
    public OverviewView() => InitializeComponent();

    private MainViewModel? Window => DataContext as MainViewModel;

    // The Power card's way to the page where the budget is changed.
    private void OnShowBudgetPage(object sender, RoutedEventArgs e) => Window?.ShowBudgetPage();

    // A reading leads to its past.
    private void OnShowHistory(object sender, MouseButtonEventArgs e) => Window?.ShowHistoryPage();

    // A bar's button shows the page where what it says is dealt with.
    private void OnOpenBar(object sender, RoutedEventArgs e)
    {
        if (Window is { } window && (sender as FrameworkElement)?.DataContext is AttentionBar { Page: { } page })
        {
            window.SelectedPage = page;
        }
    }
}
