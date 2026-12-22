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
/// The V/F curve on the Clocks page, drawn here without any library: the voltage along the bottom
/// in mV, the frequency up the side in MHz, only the part of it the GPU works in
/// (<see cref="VfCurveModel.Axes"/>). The GPU's own curve is muted; the curve as it is set stands
/// before it in the accent colour with the difference shaded. It is changed where it is seen: the
/// curve is taken near any place and pulled up or down, and the voltage limit is a line that is
/// moved sideways; without a limit it waits at the right edge. A ring says where the GPU is now. A
/// bubble names the point under the pointer, or the selected one. The keys move the selected point
/// (<see cref="VfCurveModel.Press"/>). The rules are the model's; this draws, and hands it the
/// pointer and the keys.
/// </summary>
public sealed class VfCurveEditor : UserControl
{
    public static readonly DependencyProperty CurveProperty = DependencyProperty.Register(
        nameof(Curve), typeof(VfCurveModel), typeof(VfCurveEditor), new PropertyMetadata(null, OnCurveChanged));

    /// <summary>Room for the frequencies' labels on the left and the voltages' under the plot.</summary>
    private const double Left = 68;
    private const double Bottom = 24;
    private const double Top = 8;
    private const double Right = 12;

    private const double PointSize = 13;
    private const double RingSize = 11;

    /// <summary>How near the pointer has to be to take the curve, up and down, and the limit's line, sideways.</summary>
    internal const double TakesCurveWithin = 28;
    internal const double TakesLimitWithin = 9;

    /// <summary>The voltages' rules, every 100 mV, and the frequencies', every 500 MHz.</summary>
    private const double VoltStep = 100;
    private const double FrequencyStep = 500;

    private enum Held { Nothing, Curve, Limit }

    private readonly Canvas _canvas = new() { ClipToBounds = false, Background = Brushes.Transparent };
    private readonly Canvas _grid = new() { IsHitTestVisible = false };
    private readonly Polygon _change = new() { Opacity = 0.18, IsHitTestVisible = false };
    private readonly Polyline _stock = new() { StrokeLineJoin = PenLineJoin.Round, IsHitTestVisible = false };
    private readonly Polyline _line = new() { StrokeThickness = 2.5, StrokeLineJoin = PenLineJoin.Round, IsHitTestVisible = false };
    private readonly Line _limit = new() { StrokeThickness = 1.5, StrokeDashArray = [4, 3], IsHitTestVisible = false };
    private readonly Ellipse _limitDot = Dot(PointSize, "AccentBrush");
    private readonly Ellipse _ring = Dot(RingSize, "SurfaceBrush");
    private readonly Ellipse _dot = Dot(PointSize, "AccentBrush");
    private readonly TextBlock _bubbleText = new() { FontSize = 12, TextWrapping = TextWrapping.NoWrap };
    private readonly Border _bubble;
    private (VfAxes Axes, Size Size) _gridOf;
    private Held _held;
    private double _heldBy;
    private int _hover = -1;
    private bool _overLimit;

    public VfCurveEditor()
    {
        Height = 330;
        _change.SetResourceReference(Shape.FillProperty, "AccentBrush");
        _stock.SetResourceReference(Shape.StrokeProperty, "MutedTextBrush");
        _line.SetResourceReference(Shape.StrokeProperty, "AccentBrush");
        _bubbleText.SetResourceReference(TextBlock.ForegroundProperty, "TextBrush");
        _bubble = new Border
        {
            Child = _bubbleText, Padding = new Thickness(8, 4, 8, 4), CornerRadius = new CornerRadius(4), BorderThickness = new Thickness(1),
            IsHitTestVisible = false,
        };
        _bubble.SetResourceReference(Border.BackgroundProperty, "RaisedBrush");
        _bubble.SetResourceReference(Border.BorderBrushProperty, "ControlBorderBrush");
        SetResourceReference(FocusVisualStyleProperty, "FocusRing");
        foreach (UIElement element in new UIElement[] { _grid, _change, _stock, _line, _limit, _limitDot, _ring, _dot, _bubble }) _canvas.Children.Add(element);
        Content = _canvas;
        SizeChanged += (_, _) => Draw();
        PreviewKeyDown += (_, e) => e.Handled = Curve?.Press(e.Key) == true;
        GotKeyboardFocus += (_, _) =>
        {
            // Reached with the keyboard: there is a point to move. A press of the pointer chooses its own.
            if (Mouse.LeftButton != MouseButtonState.Pressed) Curve?.SelectForKeys();
        };
        MouseLeftButtonDown += OnPointerDown;
        MouseMove += OnPointerMove;
        MouseLeftButtonUp += (_, _) => ReleaseMouseCapture();
        LostMouseCapture += (_, _) => Release();
        MouseLeave += (_, _) => Hover(-1, false);
    }

    /// <summary>The curve to draw and pull.</summary>
    public VfCurveModel? Curve
    {
        get => (VfCurveModel?)GetValue(CurveProperty);
        set => SetValue(CurveProperty, value);
    }

    /// <summary>Where the selected point is drawn, in the editor's coordinates; null while none is. For tests.</summary>
    internal Point? SelectedAt => Centre(_dot, PointSize);

    /// <summary>Where the ring of the GPU's present place is drawn; null while it is not. For tests.</summary>
    internal Point? NowAt => Centre(_ring, RingSize);

    /// <summary>How many points each line is drawn through: the GPU's own, and the one as set (none while they are the same). For tests.</summary>
    internal (int Stock, int Line) LinePoints => (_stock.Points?.Count ?? 0, _line.Points?.Count ?? 0);

    /// <summary>What the bubble says; empty while there is none. For tests.</summary>
    internal string BubbleText => _bubble.Visibility == Visibility.Visible ? _bubbleText.Text : string.Empty;

    private static Point? Centre(Ellipse dot, double size) =>
        dot.Visibility == Visibility.Visible ? new Point(Canvas.GetLeft(dot) + size / 2, Canvas.GetTop(dot) + size / 2) : null;

    private static Ellipse Dot(double size, string fill)
    {
        var dot = new Ellipse { Width = size, Height = size, StrokeThickness = 2, IsHitTestVisible = false, Visibility = Visibility.Collapsed };
        dot.SetResourceReference(Shape.FillProperty, fill);
        dot.SetResourceReference(Shape.StrokeProperty, "TextBrush");
        return dot;
    }

    private static void OnCurveChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var editor = (VfCurveEditor)d;
        if (e.OldValue is VfCurveModel old) old.Changed -= editor.Draw;
        if (e.NewValue is VfCurveModel curve) curve.Changed += editor.Draw;
        editor.Draw();
    }

    // ---- The plane ------------------------------------------------------------------------------

    /// <summary>The plot's area, inside the room for the labels.</summary>
    private Rect Plot => new(Left, Top, Math.Max(1, ActualWidth - Left - Right), Math.Max(1, ActualHeight - Top - Bottom));

    /// <summary>Where a voltage and a frequency are drawn, in the editor's coordinates.</summary>
    internal Point At(double mv, double mhz)
    {
        var (plot, axes) = (Plot, Curve!.Axes);
        return new Point(
            plot.Left + (mv - axes.MinMv) * plot.Width / (axes.MaxMv - axes.MinMv),
            plot.Bottom - (mhz - axes.MinMhz) * plot.Height / (axes.MaxMhz - axes.MinMhz));
    }

    private double MvAt(double x) => Curve!.Axes.MinMv + (x - Plot.Left) * (Curve.Axes.MaxMv - Curve.Axes.MinMv) / Plot.Width;

    private double MhzAt(double y) => Curve!.Axes.MinMhz + (Plot.Bottom - y) * (Curve.Axes.MaxMhz - Curve.Axes.MinMhz) / Plot.Height;

    /// <summary>Where the limit's line stands: at the limit, or at the right edge while there is none.</summary>
    private double LimitX => Curve!.LimitMv is { } mv ? At(mv, 0).X : Plot.Right;

    /// <summary>A curve's points inside the plot, with its ends cut at the plot's sides.</summary>
    private List<Point> Inside(IReadOnlyList<(double Mv, double Mhz)> curve)
    {
        var axes = Curve!.Axes;
        return curve.Where(point => point.Mv >= axes.MinMv && point.Mv <= axes.MaxMv)
            .Select(point => At(point.Mv, Math.Max(point.Mhz, axes.MinMhz))).ToList();
    }

    private void Draw()
    {
        if (Curve is not { HasCurve: true } curve)
        {
            foreach (UIElement element in _canvas.Children) element.Visibility = Visibility.Collapsed;
            _stock.Points = [];
            _line.Points = [];
            return;
        }

        _grid.Visibility = _stock.Visibility = Visibility.Visible;
        DrawGrid();
        var own = Inside(curve.Stock);
        _stock.Points = new PointCollection(own);
        _stock.StrokeThickness = curve.IsChanged ? 1.5 : 2;
        var set = curve.IsChanged ? Inside(curve.Effective) : [];
        _line.Points = new PointCollection(set);
        _change.Points = new PointCollection(set.Concat(Enumerable.Reverse(set.Count > 0 ? own : [])));
        _line.Visibility = _change.Visibility = curve.IsChanged ? Visibility.Visible : Visibility.Collapsed;

        // The voltage limit: its line, with a dot where the curve becomes flat. Without one it waits, muted, at the edge.
        var hasLimit = curve.LimitMv is not null;
        _limit.Visibility = hasLimit || curve.CanMove ? Visibility.Visible : Visibility.Collapsed;
        (_limit.X1, _limit.X2, _limit.Y1, _limit.Y2) = (LimitX, LimitX, Plot.Top, Plot.Bottom);
        _limit.SetResourceReference(Shape.StrokeProperty, hasLimit || _overLimit || _held == Held.Limit ? "AccentBrush" : "ControlBorderBrush");
        Place(_limitDot, PointSize, curve.LimitMv is { } mv ? At(mv, curve.LimitMhz) : null);

        Place(_ring, RingSize, curve.Now is { } now ? At(now.Mv, now.Mhz) : null);

        // One point is named: the one under the pointer, else the selected one, else the limit's.
        var named = _held == Held.Curve || _hover < 0 ? curve.Selected : _hover;
        var isDot = named >= 0 && !(_overLimit && _held == Held.Nothing) && _held != Held.Limit;
        Place(_dot, PointSize, isDot ? At(curve.MvAt(named), curve.MhzAt(named)) : null);
        if (isDot) Say(curve.Text(named), At(curve.MvAt(named), curve.MhzAt(named)));
        else if (curve.LimitMv is { } limit) Say(LimitName(curve), At(limit, curve.LimitMhz));
        else if (_overLimit || _held == Held.Limit) Say(VfText.NoLimit, new Point(LimitX, Plot.Top + 48));
        else _bubble.Visibility = Visibility.Collapsed;

        // The keyboard reaches the curve only while it can be pulled; a screen reader hears the selected point.
        Focusable = IsTabStop = curve.CanMove;
        AutomationProperties.SetName(this, curve.SelectedText.Length > 0 ? curve.SelectedText : VfText.Name);
    }

    private static string LimitName(VfCurveModel curve) => string.Create(
        CultureInfo.InvariantCulture, $"{curve.LimitMv:0.###} mV, {curve.LimitMhz:0.###} MHz");

    private static void Place(Ellipse dot, double size, Point? at)
    {
        dot.Visibility = at is null ? Visibility.Collapsed : Visibility.Visible;
        if (at is not { } centre) return;
        Canvas.SetLeft(dot, centre.X - size / 2);
        Canvas.SetTop(dot, centre.Y - size / 2);
    }

    /// <summary>The bubble over <paramref name="at"/>, kept inside the plot; under it where there is no room above.</summary>
    private void Say(string text, Point at)
    {
        _bubbleText.Text = text;
        _bubble.Visibility = Visibility.Visible;
        _bubble.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        var size = _bubble.DesiredSize;
        Canvas.SetLeft(_bubble, Math.Clamp(at.X - size.Width / 2, Plot.Left, Math.Max(Plot.Left, Plot.Right - size.Width)));
        var above = at.Y - 16 - size.Height;
        Canvas.SetTop(_bubble, above >= Plot.Top ? above : at.Y + 16);
    }

    /// <summary>The rules and their labels, drawn again only when the plane or its size changed.</summary>
    private void DrawGrid()
    {
        var (axes, plot) = (Curve!.Axes, Plot);
        if (_gridOf == (axes, plot.Size) && _grid.Children.Count > 0) return;
        _gridOf = (axes, plot.Size);
        _grid.Children.Clear();
        void Rule(Point from, Point to)
        {
            var rule = new Line { X1 = from.X, Y1 = from.Y, X2 = to.X, Y2 = to.Y, StrokeThickness = 1 };
            rule.SetResourceReference(Shape.StrokeProperty, "BorderBrush");
            _grid.Children.Add(rule);
        }

        void Label(string text, Func<Size, Point> at)
        {
            var label = new TextBlock { Text = text, FontSize = 12 };
            label.SetResourceReference(TextBlock.ForegroundProperty, "MutedTextBrush");
            label.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            var place = at(label.DesiredSize);
            Canvas.SetLeft(label, place.X);
            Canvas.SetTop(label, place.Y);
            _grid.Children.Add(label);
        }

        for (var mhz = axes.MinMhz; mhz <= axes.MaxMhz; mhz += FrequencyStep)
        {
            var foot = At(axes.MinMv, mhz);
            Rule(foot, At(axes.MaxMv, mhz));
            Label(mhz.ToString("0", CultureInfo.InvariantCulture) + " MHz", size => new Point(plot.Left - 8 - size.Width, foot.Y - size.Height / 2));
        }

        // The first voltage carries the unit and starts at its rule; the others are centred on theirs. Every second one where it is narrow.
        var every = plot.Width / ((axes.MaxMv - axes.MinMv) / VoltStep) < 56 ? 2 * VoltStep : VoltStep;
        for (var mv = axes.MinMv; mv <= axes.MaxMv; mv += VoltStep)
        {
            var foot = At(mv, axes.MinMhz);
            Rule(foot, At(mv, axes.MaxMhz));
            if ((mv - axes.MinMv) % every != 0) continue;
            var first = mv == axes.MinMv;
            Label(mv.ToString("0", CultureInfo.InvariantCulture) + (first ? " mV" : string.Empty),
                size => new Point(first ? foot.X : Math.Min(foot.X - size.Width / 2, ActualWidth - size.Width), plot.Bottom + 4));
        }
    }

    // ---- The pointer ----------------------------------------------------------------------------

    /// <summary>What the pointer would take at <paramref name="at"/>: the limit's line first, then the curve.</summary>
    private Held Under(Point at)
    {
        if (Curve is not { HasCurve: true, CanMove: true } curve) return Held.Nothing;
        var plot = Plot;
        if (at.Y < plot.Top - TakesLimitWithin || at.Y > plot.Bottom + TakesLimitWithin) return Held.Nothing;
        if (Math.Abs(at.X - LimitX) <= TakesLimitWithin) return Held.Limit;
        if (at.X < plot.Left - TakesLimitWithin || at.X > plot.Right) return Held.Nothing;
        var mv = MvAt(at.X);
        return Math.Abs(At(mv, curve.MhzNear(mv)).Y - at.Y) <= TakesCurveWithin ? Held.Curve : Held.Nothing;
    }

    private void OnPointerDown(object sender, MouseButtonEventArgs e)
    {
        Take(e.GetPosition(_canvas));
        if (_held == Held.Nothing) return;
        Focus();
        // Held while the button is down, so that a drag that leaves the plot goes on (UIElement.CaptureMouse:
        // https://learn.microsoft.com/dotnet/api/system.windows.uielement.capturemouse).
        if (!CaptureMouse()) Release();
        e.Handled = true;
    }

    private void OnPointerMove(object sender, MouseEventArgs e) => MoveTo(e.GetPosition(_canvas));

    /// <summary>
    /// The button went down at <paramref name="at"/>: what is there is held. The curve is held where
    /// it was taken, so that it does not jump to the pointer. A press beside it lets go of the
    /// selected point.
    /// </summary>
    internal void Take(Point at)
    {
        _held = Under(at);
        if (Curve is not { } curve) return;
        curve.HoldsAxes = _held != Held.Nothing;
        if (_held != Held.Curve)
        {
            curve.Selected = -1;
            Draw();
            return;
        }

        curve.Selected = curve.Nearest(MvAt(at.X));
        _heldBy = curve.Selected < 0 ? 0 : at.Y - At(0, curve.MhzAt(curve.Selected)).Y;
        Draw();
    }

    /// <summary>The pointer is at <paramref name="at"/>: what is held follows, else what it is over is shown.</summary>
    internal void MoveTo(Point at)
    {
        if (Curve is not { } curve) return;
        switch (_held)
        {
            case Held.Curve:
                curve.PullTo(MhzAt(at.Y - _heldBy));
                return;
            case Held.Limit:
                curve.MoveLimitTo(MvAt(at.X));
                Draw();
                return;
        }

        var under = Under(at);
        Cursor = under switch { Held.Limit => Cursors.SizeWE, Held.Curve => Cursors.SizeNS, _ => null };
        Hover(under == Held.Curve ? curve.Nearest(MvAt(at.X)) : -1, under == Held.Limit);
    }

    /// <summary>The button went up, or the pointer was lost: nothing is held any more.</summary>
    internal void Release()
    {
        _held = Held.Nothing;
        if (Curve is { } curve) curve.HoldsAxes = false;
        Draw();
    }

    private void Hover(int point, bool overLimit)
    {
        if (_hover == point && _overLimit == overLimit) return;
        (_hover, _overLimit) = (point, overLimit);
        Draw();
    }
}
