using System.Windows.Controls;

namespace GpuTuner.App;

/// <summary>
/// One limit under the temperature limit on the Tuning card: its name, its slider with the
/// coloured stretch above the factory maximum, and its values. Its DataContext is a
/// <see cref="ViewModels.LimitRowViewModel"/>. It changes nothing: the slider's position goes
/// to the row, and only Apply on the card sends anything.
/// </summary>
public partial class LimitRowView : UserControl
{
    public LimitRowView() => InitializeComponent();
}
