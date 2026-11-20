using System.Windows.Controls;

namespace GpuTuner.App;

/// <summary>
/// The strip under the menu, with its two pages: the dashboard, as it always was, and
/// "Beyond factory limits". Its DataContext is the window's MainViewModel. Shown while the
/// window is connected.
/// </summary>
public partial class PagesView : UserControl
{
    public PagesView() => InitializeComponent();

    /// <summary>The strip itself.</summary>
    internal TabControl Strip => Pages;

    internal DashboardView DashboardPage => Dashboard;

    internal OverrideView OverrideViewPage => OverridePage;
}
