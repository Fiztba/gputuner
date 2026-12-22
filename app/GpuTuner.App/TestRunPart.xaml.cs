using System.Windows;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>A test under way in its card on the Tests page. Its DataContext is the <see cref="TestsViewModel"/>.</summary>
public partial class TestRunPart : UserControl
{
    public TestRunPart() => InitializeComponent();

    // The call reports its own outcome on the page and does not throw.
    private async void OnStop(object sender, RoutedEventArgs e)
    {
        if (DataContext is TestsViewModel tests) await tests.StopAsync();
    }
}
