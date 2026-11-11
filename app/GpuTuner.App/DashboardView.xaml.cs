using System.Windows.Controls;

namespace GpuTuner.App;

/// <summary>Read-only dashboard. Its DataContext is the window's MainViewModel.</summary>
public partial class DashboardView : UserControl
{
    public DashboardView() => InitializeComponent();
}
