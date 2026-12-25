using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// The History page. Its DataContext is the window's HistoryCard. This hands the pointer's place
/// and the arrow keys to it as a moment in time; a pointer that rests stays at its place while
/// time runs through under it.
/// </summary>
public partial class HistoryView : UserControl
{
    private HistoryViewModel? _card;

    public HistoryView()
    {
        InitializeComponent();
        DataContextChanged += (_, _) => Follow(DataContext as HistoryViewModel);
    }

    private void Follow(HistoryViewModel? card)
    {
        if (_card is not null) _card.PropertyChanged -= OnCardChanged;
        _card = card;
        if (card is not null) card.PropertyChanged += OnCardChanged;
    }

    private void OnCardChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(HistoryViewModel.Axis) && Pointed.IsMouseOver && !Graphs.IsKeyboardFocused)
        {
            PointAt(Mouse.GetPosition(Times).X);
        }
    }

    private void OnPointed(object sender, MouseEventArgs e) => PointAt(e.GetPosition(Times).X);

    /// <summary>The moment at that place of the graphs; beside them, none.</summary>
    internal void PointAt(double x)
    {
        if (_card?.Axis is not { } axis) return;
        var width = HistoryPiece.TimeWidth(Times.ActualWidth);
        _card.PointAt(x >= 0 && x <= width ? axis.MsAt(x / width) : null);
    }

    private void OnPointedAway(object sender, MouseEventArgs e) => _card?.PointAt(null);

    private void OnGraphsLeft(object sender, KeyboardFocusChangedEventArgs e)
    {
        if (!Pointed.IsMouseOver) _card?.PointAt(null);
    }

    private void OnGraphKey(object sender, KeyEventArgs e) => e.Handled = Press(e.Key);

    /// <summary>The arrow keys move by a hundred and twentieth of the time shown, Page Up and Page Down by ten of them.</summary>
    internal bool Press(Key key)
    {
        if (_card?.Axis is not { } axis) return false;
        switch (key)
        {
            case Key.Left: _card.Step(-1); return true;
            case Key.Right: _card.Step(1); return true;
            case Key.PageUp: _card.Step(-10); return true;
            case Key.PageDown: _card.Step(10); return true;
            case Key.Home: _card.PointAt(axis.StartMs); return true;
            case Key.End: _card.PointAt(axis.EndMs); return true;
            case Key.Escape when _card.CursorMs is not null: _card.PointAt(null); return true;
            default: return false;
        }
    }
}
