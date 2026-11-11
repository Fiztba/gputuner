using System.Windows;

namespace GpuTuner.App;

/// <summary>The "Before you start" warning. It informs; it does not gate the service or CLI.</summary>
public partial class SafetyWarningWindow : Window
{
    public SafetyWarningWindow(bool dontShowAgain = false)
    {
        InitializeComponent();
        DontShowAgainBox.IsChecked = dontShowAgain;
    }

    /// <summary>State of the checkbox; meaningful when the dialog result is true.</summary>
    public bool DontShowAgain => DontShowAgainBox.IsChecked == true;

    private void OnUnderstood(object sender, RoutedEventArgs e) => DialogResult = true;
}
