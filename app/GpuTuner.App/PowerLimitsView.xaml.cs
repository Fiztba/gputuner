using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The "Power limits" part of the Limits page's Details. Its DataContext is the window's
/// <see cref="PowerLimitsViewModel"/>. It only shows what the service read and has no button:
/// the window reads the power policies again by itself when the page is opened and after every
/// change it makes or hears of.
/// </summary>
public partial class PowerLimitsView : UserControl
{
    public PowerLimitsView() => InitializeComponent();
}
