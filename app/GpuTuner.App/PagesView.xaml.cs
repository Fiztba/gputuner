using System.ComponentModel;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The strip under the menu, with its three pages: the dashboard, "Beyond factory limits" and
/// "Adapter budget". Its DataContext is the window's MainViewModel. Shown while the window is
/// connected. The page shown and the window's <see cref="MainViewModel.SelectedPage"/> follow
/// each other, so that the dashboard's Power card can lead to the budget's page.
/// </summary>
public partial class PagesView : UserControl
{
    private MainViewModel? _window;

    public PagesView()
    {
        InitializeComponent();
        DataContextChanged += (_, _) => Follow(DataContext as MainViewModel);
        Follow(DataContext as MainViewModel);
    }

    /// <summary>The strip itself.</summary>
    internal TabControl Strip => Pages;

    internal DashboardView DashboardPage => Dashboard;

    internal OverrideView OverrideViewPage => OverridePage;

    internal BudgetView BudgetViewPage => BudgetPage;

    private void Follow(MainViewModel? window)
    {
        if (ReferenceEquals(_window, window)) return;
        if (_window is not null) _window.PropertyChanged -= OnWindowChanged;
        _window = window;
        if (window is null) return;
        window.PropertyChanged += OnWindowChanged;
        window.SelectedPage = Pages.SelectedIndex;
    }

    private void OnWindowChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(MainViewModel.SelectedPage)) return;
        if (_window is { } window && window.SelectedPage != Pages.SelectedIndex
            && window.SelectedPage >= 0 && window.SelectedPage < Pages.Items.Count)
        {
            Pages.SelectedIndex = window.SelectedPage;
        }
    }

    private void OnPageChosen(object sender, SelectionChangedEventArgs e)
    {
        // Only the strip's own choice: a list on a page raises the same event as it bubbles.
        if (!ReferenceEquals(e.OriginalSource, Pages) || _window is null) return;
        _window.SelectedPage = Pages.SelectedIndex;
    }
}
