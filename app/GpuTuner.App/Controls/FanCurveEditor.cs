using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Shapes;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App.Controls;

/// <summary>
/// The fan curve's editor on the Fans page, drawn here without any library: the temperature
/// along the bottom (<see cref="FanCurve.AxisMinC"/> to <see cref="FanCurve.AxisMaxC"/>), the
/// speed up the side over the card's range, the points joined by straight lines and level
/// outside them, and a dashed mark at the GPU's temperature now. Each point is a focusable
/// thumb named by its values for a screen reader ("62 °C, 55 %"): it is dragged with the
/// pointer, or, once it has the keyboard, moved with the arrow keys and Page Up and Page Down
/// (<see cref="FanCurve.Press"/>). The rules of the curve are the model's; this only draws it
/// and hands it the pointer and the keys.
/// </summary>
public sealed class FanCurveEditor : UserControl
{
    public static readonly DependencyProperty CurveProperty = DependencyProperty.Register(
        nameof(Curve), typeof(FanCurve), typeof(FanCurveEditor), new PropertyMetadata(null, OnCurveChanged));

    /// <summary>Room for the speed's labels on the left and the temperatures' under the plot.</summary>
    private const double Left = 44;
    private const double Bottom = 24;
    private const double Top = 8;
    private const double Right = 12;
    private const double PointSize = 14;

    private static readonly long[] GridC = [20, 40, 60, 80, 100];

    private readonly Canvas _canvas = new() { ClipToBounds = false, Background = Brushes.Transparent };
    private readonly Polyline _line = new() { StrokeThickness = 2, StrokeLineJoin = PenLineJoin.Round };
    private readonly Line _mark = new() { StrokeThickness = 1.5, StrokeDashArray = [4, 3], IsHitTestVisible = false };
    private readonly List<UIElement> _grid = [];
    private readonly List<Thumb> _thumbs = [];

    public FanCurveEditor()
    {
        Height = 220;
        Focusable = false;
        IsTabStop = false;
        Content = _canvas;
        _line.SetResourceReference(Shape.StrokeProperty, "AccentBrush");
        _line.IsHitTestVisible = false;
        _mark.SetResourceReference(Shape.StrokeProperty, "MutedTextBrush");
        SizeChanged += (_, _) => Draw();
        PreviewKeyDown += OnPreviewKeyDown;
        // The editor is one group for a screen reader, named as the mode is.
        AutomationProperties.SetName(this, "Curve");
    }

    /// <summary>The curve to draw and edit.</summary>
    public FanCurve? Curve
    {
        get => (FanCurve?)GetValue(CurveProperty);
        set => SetValue(CurveProperty, value);
    }

    /// <summary>The thumbs of the points, in order. For tests.</summary>
    internal IReadOnlyList<Thumb> Points => _thumbs;

    private static void OnCurveChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var editor = (FanCurveEditor)d;
        if (e.OldValue is FanCurve old) old.Changed -= editor.Draw;
        if (e.NewValue is FanCurve curve) curve.Changed += editor.Draw;
        editor.Draw();
    }

    /// <summary>The plot's area, inside the room for the labels.</summary>
    private Rect Plot => new(Left, Top, Math.Max(1, ActualWidth - Left - Right), Math.Max(1, ActualHeight - Top - Bottom));

    private Point At(Rect plot, long c, long p, FanCurve curve)
    {
        var span = Math.Max(1, curve.MaxPercent - curve.MinPercent);
        var x = plot.Left + (c - FanCurve.AxisMinC) * plot.Width / (FanCurve.AxisMaxC - FanCurve.AxisMinC);
        var y = plot.Bottom - (p - curve.MinPercent) * plot.Height / span;
        return new Point(x, y);
    }

    private (long C, long P) ValueAt(Rect plot, Point point, FanCurve curve)
    {
        var span = Math.Max(1, curve.MaxPercent - curve.MinPercent);
        var c = FanCurve.AxisMinC + (point.X - plot.Left) * (FanCurve.AxisMaxC - FanCurve.AxisMinC) / plot.Width;
        var p = curve.MinPercent + (plot.Bottom - point.Y) * span / plot.Height;
        return ((long)Math.Round(c, MidpointRounding.AwayFromZero), (long)Math.Round(p, MidpointRounding.AwayFromZero));
    }

    private void Draw()
    {
        if (Curve is not { } curve)
        {
            _canvas.Children.Clear();
            _thumbs.Clear();
            _grid.Clear();
            return;
        }

        var plot = Plot;
        DrawGrid(plot, curve);
        var values = curve.Values;

        // The line: level from the axis's start to the first point, through every point, level to the end.
        var line = new PointCollection();
        if (values.Count > 0)
        {
            line.Add(At(plot, FanCurve.AxisMinC, values[0].P, curve));
            foreach (var (c, p) in values) line.Add(At(plot, c, p, curve));
            line.Add(At(plot, FanCurve.AxisMaxC, values[^1].P, curve));
        }

        _line.Points = line;
        if (!_canvas.Children.Contains(_line)) _canvas.Children.Add(_line);

        // The mark at the GPU's temperature now, while it lies on the axis.
        if (curve.GpuC is { } now && now >= FanCurve.AxisMinC && now <= FanCurve.AxisMaxC)
        {
            var x = At(plot, now, curve.MinPercent, curve).X;
            _mark.X1 = x;
            _mark.X2 = x;
            _mark.Y1 = plot.Top;
            _mark.Y2 = plot.Bottom;
            _mark.Visibility = Visibility.Visible;
        }
        else
        {
            _mark.Visibility = Visibility.Collapsed;
        }

        if (!_canvas.Children.Contains(_mark)) _canvas.Children.Add(_mark);

        DrawPoints(plot, curve, values);
    }

    private void DrawGrid(Rect plot, FanCurve curve)
    {
        foreach (var element in _grid) _canvas.Children.Remove(element);
        _grid.Clear();

        // The plot's frame: the foot and the side, and faint lines at each 20 °C.
        foreach (var c in GridC)
        {
            var x = At(plot, c, curve.MinPercent, curve).X;
            var rule = new Line { X1 = x, X2 = x, Y1 = plot.Top, Y2 = plot.Bottom, StrokeThickness = 1, IsHitTestVisible = false };
            rule.SetResourceReference(Shape.StrokeProperty, "BorderBrush");
            _grid.Add(rule);
            var label = Label(c == GridC[^1] ? c.ToString(CultureInfo.InvariantCulture) + " °C" : c.ToString(CultureInfo.InvariantCulture));
            label.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            var left = c == GridC[0] ? x : c == GridC[^1] ? x - label.DesiredSize.Width : x - label.DesiredSize.Width / 2;
            Canvas.SetLeft(label, left);
            Canvas.SetTop(label, plot.Bottom + 4);
            _grid.Add(label);
        }

        foreach (var (y, percent) in new[] { (plot.Top, curve.MaxPercent), (plot.Bottom, curve.MinPercent) })
        {
            var rule = new Line { X1 = plot.Left, X2 = plot.Right, Y1 = y, Y2 = y, StrokeThickness = 1, IsHitTestVisible = false };
            rule.SetResourceReference(Shape.StrokeProperty, y == plot.Bottom ? "ControlBorderBrush" : "BorderBrush");
            _grid.Add(rule);
            var label = Label(Format.Percent(percent));
            label.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            Canvas.SetLeft(label, plot.Left - 8 - label.DesiredSize.Width);
            Canvas.SetTop(label, y - label.DesiredSize.Height / 2);
            _grid.Add(label);
        }

        for (var i = 0; i < _grid.Count; i++) _canvas.Children.Insert(i, _grid[i]);
    }

    private static TextBlock Label(string text)
    {
        var label = new TextBlock { Text = text, FontSize = 12, IsHitTestVisible = false };
        label.SetResourceReference(TextBlock.ForegroundProperty, "MutedTextBrush");
        return label;
    }

    private void DrawPoints(Rect plot, FanCurve curve, IReadOnlyList<(long C, long P)> values)
    {
        if (_thumbs.Count != values.Count)
        {
            // A point was added or taken away: the thumbs are made again, and the selected one
            // keeps the keyboard if a point had it.
            var hadFocus = _thumbs.Any(t => t.IsKeyboardFocused);
            foreach (var thumb in _thumbs) _canvas.Children.Remove(thumb);
            _thumbs.Clear();
            for (var i = 0; i < values.Count; i++)
            {
                var thumb = MakeThumb(i);
                _thumbs.Add(thumb);
                _canvas.Children.Add(thumb);
            }

            if (hadFocus && curve.Selected >= 0) _thumbs[curve.Selected].Focus();
        }

        for (var i = 0; i < values.Count; i++)
        {
            var thumb = _thumbs[i];
            var at = At(plot, values[i].C, values[i].P, curve);
            Canvas.SetLeft(thumb, at.X - PointSize / 2);
            Canvas.SetTop(thumb, at.Y - PointSize / 2);
            AutomationProperties.SetName(thumb, FanCurve.Text(values[i]));
            thumb.Tag = i == curve.Selected;
            thumb.IsEnabled = curve.MayAct;
        }
    }

    private Thumb MakeThumb(int index)
    {
        var thumb = new Thumb
        {
            Width = PointSize,
            Height = PointSize,
            Focusable = true,
            IsTabStop = true,
            Cursor = Cursors.SizeAll,
            Template = PointTemplate(),
        };
        thumb.SetResourceReference(FrameworkElement.FocusVisualStyleProperty, "FocusRing");
        thumb.GotKeyboardFocus += (_, _) =>
        {
            if (Curve is { } curve) curve.Selected = index;
        };
        thumb.DragStarted += (_, _) =>
        {
            thumb.Focus();
            if (Curve is { } curve) curve.Selected = index;
        };
        // The pointer's place in the plot, read at every move, is where the point goes, as far as
        // the rules let it (Mouse.GetPosition: https://learn.microsoft.com/dotnet/api/system.windows.input.mouse.getposition).
        thumb.DragDelta += (_, _) =>
        {
            if (Curve is not { } curve) return;
            var (c, p) = ValueAt(Plot, Mouse.GetPosition(_canvas), curve);
            curve.MoveTo(index, c, p);
        };
        return thumb;
    }

    /// <summary>A point: a dot in the accent colour; the selected one larger, ringed in the text colour.</summary>
    private static ControlTemplate PointTemplate()
    {
        var template = new ControlTemplate(typeof(Thumb));
        var dot = new FrameworkElementFactory(typeof(Ellipse), "Dot");
        dot.SetResourceReference(Shape.FillProperty, "AccentBrush");
        dot.SetResourceReference(Shape.StrokeProperty, "SurfaceBrush");
        dot.SetValue(Shape.StrokeThicknessProperty, 2.0);
        template.VisualTree = dot;
        var selected = new Trigger { Property = FrameworkElement.TagProperty, Value = true };
        selected.Setters.Add(new Setter(Shape.StrokeProperty, new DynamicResourceExtension("TextBrush"), "Dot"));
        template.Triggers.Add(selected);
        var off = new Trigger { Property = UIElement.IsEnabledProperty, Value = false };
        off.Setters.Add(new Setter(Shape.FillProperty, new DynamicResourceExtension("DisabledTextBrush"), "Dot"));
        template.Triggers.Add(off);
        return template;
    }

    /// <summary>The keys of a point that has the keyboard: handed to the curve, which moves the selected point.</summary>
    private void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (Curve is not { } curve || e.OriginalSource is not Thumb thumb || !_thumbs.Contains(thumb)) return;
        curve.Selected = _thumbs.IndexOf(thumb);
        if (curve.Press(e.Key)) e.Handled = true;
    }
}
