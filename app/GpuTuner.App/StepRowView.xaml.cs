using System.ComponentModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App;

/// <summary>
/// One value of the Clocks page. Its DataContext is a <see cref="StepRowViewModel"/>. What is typed
/// into the box is taken as it is typed, as far as it is a value that can be set, so that the curve
/// follows and Apply can be pressed at once; the box itself is left alone until the typing is over
/// (Enter, or the box is left). Escape goes back to the value from before.
/// </summary>
public partial class StepRowView : UserControl
{
    /// <summary>The value from before the typing began; null while the box shows the row's value.</summary>
    private string? _typedOver;

    /// <summary>The row's value as the typing last left it: another one came from somewhere else.</summary>
    private string _taken = string.Empty;

    /// <summary>True while this view writes into the box, or the row changes because of what was typed.</summary>
    private bool _busy;

    public StepRowView()
    {
        InitializeComponent();
        DataContextChanged += (_, e) =>
        {
            if (e.OldValue is StepRowViewModel old) old.PropertyChanged -= OnRowChanged;
            if (e.NewValue is StepRowViewModel row) row.PropertyChanged += OnRowChanged;
            _typedOver = null;
            ShowValue();
        };
    }

    private StepRowViewModel? Row => DataContext as StepRowViewModel;

    private void OnReset(object sender, RoutedEventArgs e) => Row?.Reset();

    private void OnDown(object sender, RoutedEventArgs e) => Row?.Step(-1);

    private void OnUp(object sender, RoutedEventArgs e) => Row?.Step(1);

    // ---- The box ----------------------------------------------------------------------------------

    private void OnRowChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (_busy || Row is not { } row) return;
        // The slider, a button or the service changed it meanwhile: that counts, not what was typed.
        if (_typedOver is not null && row.ValueText == _taken) return;
        _typedOver = null;
        ShowValue();
    }

    private void ShowValue()
    {
        var text = Row?.ValueText ?? string.Empty;
        if (ValueBox.Text == text) return;
        _busy = true;
        ValueBox.Text = text;
        _busy = false;
    }

    private void OnTyped(object sender, TextChangedEventArgs e)
    {
        if (_busy || Row is not { } row) return;
        _typedOver ??= row.ValueText;
        Take(row, ValueBox.Text, whileTyping: true);
    }

    private void Take(StepRowViewModel row, string text, bool whileTyping)
    {
        _busy = true;
        // The value that is there already is none to take: one off the step would come to a step.
        if (text != row.ValueText) row.Type(text, whileTyping);
        _busy = false;
        _taken = row.ValueText;
    }

    /// <summary>The typing is over: what stands there is taken, and the box shows what became of it.</summary>
    internal void Commit()
    {
        if (_typedOver is null || Row is not { } row) return;
        Take(row, ValueBox.Text, whileTyping: false);
        _typedOver = null;
        ShowValue();
    }

    /// <summary>The value from before the typing again.</summary>
    internal void Cancel()
    {
        if (_typedOver is not { } before || Row is not { } row) return;
        Take(row, before, whileTyping: false);
        _typedOver = null;
        ShowValue();
    }

    private void OnBoxKey(object sender, KeyEventArgs e)
    {
        switch (e.Key)
        {
            case Key.Enter:
                Commit();
                break;
            case Key.Escape:
                Cancel();
                break;
            case Key.Up or Key.Down or Key.PageUp or Key.PageDown:
                Commit();
                Press(e.Key);
                break;
            default:
                return;
        }

        ValueBox.SelectAll();
        e.Handled = true;
    }

    /// <summary>The whole value is chosen when the box is entered, so that typing replaces it.</summary>
    private void OnBoxFocus(object sender, KeyboardFocusChangedEventArgs e) => ValueBox.SelectAll();

    private void OnBoxPressed(object sender, MouseButtonEventArgs e)
    {
        if (ValueBox.IsKeyboardFocusWithin) return;
        // The press that enters the box would put the caret in it and undo that.
        ValueBox.Focus();
        e.Handled = true;
    }

    private void OnBoxLeft(object sender, KeyboardFocusChangedEventArgs e) => Commit();

    // ---- The keys ---------------------------------------------------------------------------------

    private void OnSliderKey(object sender, KeyEventArgs e) => e.Handled = Press(e.Key);

    /// <summary>
    /// The keys of a slider in the row's own steps: the arrows one, Page Up and Page Down five. Home
    /// and End are the slider's own. True when the key was one of them.
    /// </summary>
    internal bool Press(Key key)
    {
        var steps = key switch
        {
            Key.Up or Key.Right => 1,
            Key.Down or Key.Left => -1,
            Key.PageUp => StepRowViewModel.LargeSteps,
            Key.PageDown => -StepRowViewModel.LargeSteps,
            _ => 0,
        };
        if (steps == 0) return false;
        Row?.Step(steps);
        return true;
    }
}
