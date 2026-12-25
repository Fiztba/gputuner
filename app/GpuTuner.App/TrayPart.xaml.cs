using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The card "Tray icon and shortcuts" on the Profiles page. Its DataContext is the window's
/// TrayCard. While it is on the screen it looks every two seconds at what the program in the
/// background says of itself.
/// </summary>
public partial class TrayPart : UserControl
{
    private readonly DispatcherTimer _looks;

    public TrayPart()
    {
        InitializeComponent();
        _looks = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2) };
        _looks.Tick += (_, _) => Card?.Look();
        IsVisibleChanged += (_, _) =>
        {
            _looks.IsEnabled = IsVisible;
            if (IsVisible) Card?.Look();
            else Card?.Leave();
        };
    }

    private TrayViewModel? Card => DataContext as TrayViewModel;

    private static ShortcutRowViewModel? RowOf(object sender) => (sender as FrameworkElement)?.DataContext as ShortcutRowViewModel;

    private void OnSwitched(object sender, RoutedEventArgs e)
    {
        Card?.Switch();
        // The press has turned the switch already: it shows what holds.
        OnSwitch.GetBindingExpression(ToggleButton.IsCheckedProperty)?.UpdateTarget();
    }

    private void OnBox(object sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is { } row) Card?.Wait(row);
    }

    // Every key goes to the box while it waits, but Tab, which leaves it, and Esc.
    private void OnBoxKey(object sender, KeyEventArgs e)
    {
        if (Card is not { } card || RowOf(sender) is not { IsWaiting: true } row) return;
        var key = e.Key switch
        {
            Key.System => e.SystemKey,
            Key.ImeProcessed => e.ImeProcessedKey,
            Key.DeadCharProcessed => e.DeadCharProcessedKey,
            var other => other,
        };
        var with = e.KeyboardDevice.Modifiers;
        if (key == Key.Tab && (with & ~ModifierKeys.Shift) == ModifierKeys.None) return;
        e.Handled = true;
        if (key == Key.Escape) card.Leave();
        else if (!e.IsRepeat) card.Press(row, with, key);
    }

    private void OnBoxLeft(object sender, KeyboardFocusChangedEventArgs e)
    {
        if (RowOf(sender) is { IsWaiting: true }) Card?.Leave();
    }

    private void OnClear(object sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is { } row) Card?.Clear(row);
    }
}
