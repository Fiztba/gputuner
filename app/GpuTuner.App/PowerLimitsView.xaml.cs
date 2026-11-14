using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The Power limits card. Its DataContext is the window's <see cref="PowerLimitsViewModel"/>.
/// It only reads: its one button asks the service to read the selected GPU's power limits
/// again, and its toggle shows or hides the table of power policies.
/// </summary>
public partial class PowerLimitsView : UserControl
{
    public PowerLimitsView() => InitializeComponent();

    // The read reports its own outcome on the card and does not throw.
    private async void OnReadAgain(object sender, RoutedEventArgs e)
    {
        if (DataContext is PowerLimitsViewModel card) await card.ReadAgainAsync();
    }
}
