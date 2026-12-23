using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Overlay page. Its DataContext is the window's OverlayCard. While the page is on the screen
/// it looks every two seconds at what the overlay says of itself.
/// </summary>
public partial class OverlayView : UserControl
{
    private readonly DispatcherTimer _looks;

    public OverlayView()
    {
        InitializeComponent();
        _looks = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2) };
        _looks.Tick += (_, _) => Card?.Look();
        IsVisibleChanged += (_, _) =>
        {
            _looks.IsEnabled = IsVisible;
            if (IsVisible) Card?.Look();
        };
    }

    private OverlayViewModel? Card => DataContext as OverlayViewModel;

    private void OnSwitched(object sender, RoutedEventArgs e)
    {
        Card?.Switch();
        // The press has turned the switch already: it shows what holds.
        OnSwitch.GetBindingExpression(System.Windows.Controls.Primitives.ToggleButton.IsCheckedProperty)?.UpdateTarget();
    }
}
