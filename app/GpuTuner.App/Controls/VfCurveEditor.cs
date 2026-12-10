using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Shapes;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App.Controls;

/// <summary>
/// The V/F curve on the Clocks page, drawn here without any library: the voltage along the
/// bottom in mV, the frequency up the side in MHz, the GPU's own curve thin and muted behind the
/// curve as it would be with what is set, each a line through every point. In the points mode the
/// selected point is a dot on the curve; the pointer picks the point nearest to it along the
/// voltage and drags its offset up and down, and the editor, once it has the keyboard, hands
/// the keys to the model (<see cref="VfCurveModel.Press"/>). The rules are the model's; this only
/// draws the curve and hands it the pointer and the keys.
/// </summary>
public sealed class VfCurveEditor : UserControl
{
    public static readonly DependencyProperty CurveProperty = DependencyProperty.Register(
        nameof(Curve), typeof(VfCurveModel), typeof(VfCurveEditor), new PropertyMetadata(null, OnCurveChanged));

    /// <summary>Room for the frequencies' labels on the left and the voltages' under the plot.</summary>
    private const double Left = 64;
    private const double Bottom = 24;
    private const double Top = 8;
    private const double Right = 12;
    private const double PointSize = 12;

    /// <summary>The voltages' rules, every 100 mV; their labels every 100 mV, or every 200 where the plot is narrow.</summary>
    private const double VoltStep = 100;

    /// <summary>The frequencies' rules, every 500 MHz; their labels at every 1000 MHz.</summary>
    private const double FrequencyStep = 500;

    private readonly Canvas _canvas = new() { ClipToBounds = false, Background = Brushes.Transparent };
    private readonly Polyline _stock = new() { StrokeThickness = 1.5, StrokeLineJoin = PenLineJoin.Round, IsHitTestVisible = false };
    private readonly Polyline _line = new() { StrokeThickness = 2, StrokeLineJoin = PenLineJoin.Round, IsHitTestVisible = false };
    private readonly Ellipse _dot = new() { Width = PointSize, Height = PointSize, StrokeThickness = 2, IsHitTestVisible = false };
    private readonly List<UIElement> _grid = [];
    private bool _dragging;

    public VfCurveEditor()
    {
        Height = 280;
        Content = _canvas;
        _stock.SetResourceReference(Shape.StrokeProperty, "ControlBorderBrush");
        _line.SetResourceReference(Shape.StrokeProperty, "AccentBrush");
        _dot.SetResourceReference(Shape.FillProperty, "AccentBrush");
        _dot.SetResourceReference(Shape.StrokeProperty, "TextBrush");
        SetResourceReference(FocusVisualStyleProperty, "FocusRing");
        _canvas.Children.Add(_stock);
        _canvas.Children.Add(_line);
        _canvas.Children.Add(_dot);
        SizeChanged += (_, _) => Draw();
        PreviewKeyDown += OnPreviewKeyDown;
        MouseLeftButtonDown += OnPointerDown;
        MouseMove += OnPointerMove;
        MouseLeftButtonUp += OnPointerUp;
        LostMouseCapture += (_, _) => _dragging = false;
    }

    /// <summary>The curve to draw and edit.</summary>
    public VfCurveModel? Curve
    {
        get => (VfCurveModel?)GetValue(CurveProperty);
        set => SetValue(CurveProperty, value);
    }

    /// <summary>Where the selected point is drawn, in the editor's coordinates; null while none is. For tests.</summary>
    internal Point? SelectedAt => _dot.Visibility == Visibility.Visible
        ? new Point(Canvas.GetLeft(_dot) + PointSize / 2, Canvas.GetTop(_dot) + PointSize / 2)
        : null;

    /// <summary>How many points each line is drawn through: the GPU's own, and the one as set. For tests.</summary>
    internal (int Stock, int Line) LinePoints => (_stock.Points?.Count ?? 0, _line.Points?.Count ?? 0);

    private static void OnCurveChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var editor = (VfCurveEditor)d;
        if (e.OldValue is VfCurveModel old) old.Changed -= editor.Draw;
        if (e.NewValue is VfCurveModel curve) curve.Changed += editor.Draw;
        editor.Draw();
    }

    /// <summary>The plot's area, inside the room for the labels.</summary>
    private Rect Plot => new(Left, Top, Math.Max(1, ActualWidth - Left - Right), Math.Max(1, ActualHeight - Top - Bottom));

    /// <summary>The axes' ends: the voltages out to whole 100 mV, the frequencies from 0 up to a whole 500 MHz above the highest point.</summary>
    private static (double MinMv, double MaxMv, double MaxMhz) Axes(VfCurveModel curve)
    {
        var points = curve.Stock.Concat(curve.Effective).ToList();
        if (points.Count == 0) return (0, 1, 1);
        var minMv = Math.Floor(points.Min(p => p.Mv) / VoltStep) * VoltStep;
        var maxMv = Math.Ceiling(points.Max(p => p.Mv) / VoltStep) * VoltStep;
        if (maxMv <= minMv) maxMv = minMv + VoltStep;
        var maxMhz = Math.Max(FrequencyStep, Math.Ceiling(points.Max(p => p.Mhz) / FrequencyStep) * FrequencyStep);
        // A curve that reaches the top rule exactly gets room above it.
        if (points.Max(p => p.Mhz) > maxMhz - FrequencyStep / 5) maxMhz += FrequencyStep;
        return (minMv, maxMv, maxMhz);
    }

    private static Point At(Rect plot, (double MinMv, double MaxMv, double MaxMhz) axes, double mv, double mhz) =>
        new(plot.Left + (mv - axes.MinMv) * plot.Width / (axes.MaxMv - axes.MinMv),
            plot.Bottom - mhz * plot.Height / axes.MaxMhz);

    private void Draw()
    {
        foreach (var element in _grid) _canvas.Children.Remove(element);
        _grid.Clear();
        if (Curve is not { HasCurve: true } curve)
        {
            _stock.Points = [];
            _line.Points = [];
            _dot.Visibility = Visibility.Collapsed;
            return;
        }

        var plot = Plot;
        var axes = Axes(curve);
        DrawGrid(plot, axes);

        _stock.Points = new PointCollection(curve.Stock.Select(p => At(plot, axes, p.Mv, p.Mhz)));
        _line.Points = new PointCollection(curve.Effective.Select(p => At(plot, axes, p.Mv, p.Mhz)));

        // The selected point, in the points mode, on the curve as set.
        if (curve.IsPoints && curve.Selected >= 0 && curve.Changeable[curve.Selected] is { VoltageUv: { } uv, FrequencyKhz: { } khz })
        {
            var at = At(plot, axes, uv / 1000.0, (khz + curve.OffsetAt(curve.Selected)) / 1000.0);
            Canvas.SetLeft(_dot, at.X - PointSize / 2);
            Canvas.SetTop(_dot, at.Y - PointSize / 2);
            _dot.SetResourceReference(Shape.FillProperty, curve.MayAct ? "AccentBrush" : "DisabledTextBrush");
            _dot.Visibility = Visibility.Visible;
        }
        else
        {
            _dot.Visibility = Visibility.Collapsed;
        }

        // The keyboard reaches the editor only while a point can be moved; a screen reader hears the selected point.
        Focusable = curve.IsPoints && curve.MayAct;
        IsTabStop = Focusable;
        Cursor = Focusable ? Cursors.SizeNS : null;
        AutomationProperties.SetName(this, curve.SelectedText.Length > 0 ? curve.SelectedText : VfText.Name);
    }

    private void DrawGrid(Rect plot, (double MinMv, double MaxMv, double MaxMhz) axes)
    {
        // Rules every 500 MHz, the foot stronger; labels at each 1000 MHz, with the unit.
        for (var mhz = 0.0; mhz <= axes.MaxMhz + 0.5; mhz += FrequencyStep)
        {
            var y = At(plot, axes, axes.MinMv, mhz).Y;
            var rule = new Line { X1 = plot.Left, X2 = plot.Right, Y1 = y, Y2 = y, StrokeThickness = 1, IsHitTestVisible = false };
            rule.SetResourceReference(Shape.StrokeProperty, mhz == 0 ? "ControlBorderBrush" : "BorderBrush");
            _grid.Add(rule);
            if (mhz == 0 || mhz % 1000 != 0) continue;
            var label = Label(mhz.ToString("0", CultureInfo.InvariantCulture) + " MHz");
            label.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            Canvas.SetLeft(label, plot.Left - 8 - label.DesiredSize.Width);
            Canvas.SetTop(label, y - label.DesiredSize.Height / 2);
            _grid.Add(label);
        }

        // Rules every 100 mV; labels every 100 mV, or 200 where the plot is narrow. The first carries the unit and
        // starts at its rule; the others are centred on theirs, and one that would run past the plot's end is left out.
        var labelStep = plot.Width / ((axes.MaxMv - axes.MinMv) / VoltStep) < 56 ? 2 * VoltStep : VoltStep;
        for (var mv = axes.MinMv; mv <= axes.MaxMv + 0.5; mv += VoltStep)
        {
            var x = At(plot, axes, mv, 0).X;
            var rule = new Line { X1 = x, X2 = x, Y1 = plot.Top, Y2 = plot.Bottom, StrokeThickness = 1, IsHitTestVisible = false };
            rule.SetResourceReference(Shape.StrokeProperty, "BorderBrush");
            _grid.Add(rule);
            if ((mv - axes.MinMv) % labelStep != 0) continue;
            var first = mv == axes.MinMv;
            var text = mv.ToString("0", CultureInfo.InvariantCulture);
            var label = Label(first ? text + " mV" : text);
            label.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            if (!first && x + label.DesiredSize.Width / 2 > plot.Right + Right) continue;
            var left = first ? x : x - label.DesiredSize.Width / 2;
            Canvas.SetLeft(label, left);
            Canvas.SetTop(label, plot.Bottom + 4);
            _grid.Add(label);
        }

        // Behind the curves.
        for (var i = 0; i < _grid.Count; i++) _canvas.Children.Insert(i, _grid[i]);
    }

    private static TextBlock Label(string text)
    {
        var label = new TextBlock { Text = text, FontSize = 12, IsHitTestVisible = false };
        label.SetResourceReference(TextBlock.ForegroundProperty, "MutedTextBrush");
        return label;
    }

    /// <summary>The pointer picks the point nearest to it along the voltage, and starts dragging it.</summary>
    private void OnPointerDown(object sender, MouseButtonEventArgs e)
    {
        if (Curve is not { IsPoints: true, MayAct: true, HasCurve: true } curve) return;
        var axes = Axes(curve);
        var plot = Plot;
        var mv = axes.MinMv + (e.GetPosition(_canvas).X - plot.Left) * (axes.MaxMv - axes.MinMv) / plot.Width;
        var index = curve.Nearest(mv);
        if (index < 0) return;
        curve.Selected = index;
        Focus();
        _dragging = CaptureMouse();
        e.Handled = true;
    }

    /// <summary>
    /// While dragging, the pointer's height is the frequency the selected point goes to, as far as
    /// the rules let it. The editor holds the pointer while the button is down, so a drag that
    /// leaves the plot still moves the point (UIElement.CaptureMouse:
    /// https://learn.microsoft.com/dotnet/api/system.windows.uielement.capturemouse).
    /// </summary>
    private void OnPointerMove(object sender, MouseEventArgs e)
    {
        if (!_dragging || Curve is not { } curve || curve.Selected < 0) return;
        if (curve.Changeable[curve.Selected].FrequencyKhz is not { } stock) return;
        var axes = Axes(curve);
        var plot = Plot;
        var mhz = (plot.Bottom - e.GetPosition(_canvas).Y) * axes.MaxMhz / plot.Height;
        curve.MoveTo(curve.Selected, (long)Math.Round(mhz * 1000) - stock);
    }

    private void OnPointerUp(object sender, MouseButtonEventArgs e)
    {
        if (!_dragging) return;
        _dragging = false;
        ReleaseMouseCapture();
    }

    /// <summary>The keys, while the editor has the keyboard: handed to the model, which moves the selection or the selected point.</summary>
    private void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (Curve is { } curve && curve.Press(e.Key)) e.Handled = true;
    }
}
