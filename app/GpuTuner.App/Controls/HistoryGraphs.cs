using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Controls;
using System.Windows.Media;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App.Controls;

/// <summary>
/// What the pieces of the History page share: the room at the right for a scale's labels, so
/// that a moment lies at the same place in every one of them, and the theme's brushes. All of
/// it is drawn here, without any library.
/// </summary>
public abstract class HistoryPiece : FrameworkElement
{
    /// <summary>Room at the right of every piece for the labels of a scale.</summary>
    public const double LabelRoom = 64;

    protected const double LabelSize = 12;

    public static readonly DependencyProperty AccentProperty = Brush(nameof(Accent));
    public static readonly DependencyProperty QuietProperty = Brush(nameof(Quiet));
    public static readonly DependencyProperty MutedProperty = Brush(nameof(Muted));
    public static readonly DependencyProperty InkProperty = Brush(nameof(Ink));
    public static readonly DependencyProperty SurfaceProperty = Brush(nameof(Surface));

    protected HistoryPiece()
    {
        Focusable = false;
        IsHitTestVisible = false;
        SnapsToDevicePixels = true;
        SetResourceReference(AccentProperty, "AccentBrush");
        SetResourceReference(QuietProperty, "BorderBrush");
        SetResourceReference(MutedProperty, "MutedTextBrush");
        SetResourceReference(InkProperty, "TextBrush");
        SetResourceReference(SurfaceProperty, "SurfaceBrush");
    }

    public Brush? Accent { get => (Brush?)GetValue(AccentProperty); set => SetValue(AccentProperty, value); }

    public Brush? Quiet { get => (Brush?)GetValue(QuietProperty); set => SetValue(QuietProperty, value); }

    public Brush? Muted { get => (Brush?)GetValue(MutedProperty); set => SetValue(MutedProperty, value); }

    public Brush? Ink { get => (Brush?)GetValue(InkProperty); set => SetValue(InkProperty, value); }

    public Brush? Surface { get => (Brush?)GetValue(SurfaceProperty); set => SetValue(SurfaceProperty, value); }

    /// <summary>The width in which time runs, of a piece that wide.</summary>
    public static double TimeWidth(double width) => Math.Max(1, width - LabelRoom);

    /// <summary>Where a moment lies in a piece that wide.</summary>
    public static double XOf(HistoryAxis axis, double ms, double width) => axis.At(ms) * TimeWidth(width);

    private static DependencyProperty Brush(string name) => DependencyProperty.Register(
        name, typeof(Brush), typeof(HistoryPiece),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));

    protected static DependencyProperty Drawn(string name, Type type, Type owner) => DependencyProperty.Register(
        name, type, owner, new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));

    protected FormattedText Label(string text, Brush? brush) => new(
        text, CultureInfo.InvariantCulture, FlowDirection.LeftToRight,
        new Typeface(System.Windows.Documents.TextElement.GetFontFamily(this), FontStyles.Normal, FontWeights.Normal, FontStretches.Normal),
        LabelSize, brush, VisualTreeHelper.GetDpi(this).PixelsPerDip);

    /// <summary>A level line one pixel high that stays sharp at every scaling of the screen.</summary>
    protected static void Rule(DrawingContext dc, Brush? brush, double left, double right, double y)
    {
        dc.PushGuidelineSet(new GuidelineSet([], [y, y + 1]));
        dc.DrawRectangle(brush, null, new Rect(left, y, Math.Max(0, right - left), 1));
        dc.Pop();
    }
}

/// <summary>
/// One reading over time: a faint line at each end of its scale, the reading as a line in the
/// accent colour that ends where readings are missing, the limit as a dashed one, and a dot
/// at the moment pointed at.
/// </summary>
public sealed class HistoryGraph : HistoryPiece
{
    public static readonly DependencyProperty DataProperty = Drawn(nameof(Data), typeof(HistoryGraphData), typeof(HistoryGraph));

    public static readonly DependencyProperty MarkProperty = Drawn(nameof(Mark), typeof(HistoryValue?), typeof(HistoryGraph));

    /// <summary>Room above and below the scale, for half a label and for what lies a little above a limit.</summary>
    private const double Pad = 8;

    /// <summary>The least room between two labels at the right.</summary>
    private const double LabelStep = 15;

    private HistoryGraphData? _traced;
    private Size _tracedSize;
    private Geometry? _line;
    private Geometry? _limit;

    public HistoryGraph() => Height = 84;

    public HistoryGraphData? Data { get => (HistoryGraphData?)GetValue(DataProperty); set => SetValue(DataProperty, value); }

    public HistoryValue? Mark { get => (HistoryValue?)GetValue(MarkProperty); set => SetValue(MarkProperty, value); }

    private double YOf(HistoryGraphData data, double value)
    {
        var height = ActualHeight - 2 * Pad;
        return Pad + height - (value - data.Bottom) / (data.Top - data.Bottom) * height;
    }

    protected override void OnRender(DrawingContext dc)
    {
        if (Data is not { } data || ActualWidth <= LabelRoom || ActualHeight <= 2 * Pad) return;
        var right = TimeWidth(ActualWidth);
        var top = Math.Round(YOf(data, data.Top));
        var bottom = Math.Round(YOf(data, data.Bottom));
        var limitY = data.Limit.Count > 0 ? YOf(data, data.Limit[^1].Value) : double.NaN;
        // A limit along the top of the scale takes the place of the line there.
        if (!(data.Limit.Count > 0 && data.Limit.All(v => v.Value >= data.Top))) Rule(dc, Quiet, 0, right, top);
        Rule(dc, Quiet, 0, right, bottom);

        Trace(data);
        dc.PushClip(new RectangleGeometry(new Rect(0, 0, right, ActualHeight)));
        if (_limit is not null) dc.DrawGeometry(null, Dashed(), _limit);
        if (_line is not null) dc.DrawGeometry(null, Solid(), _line);
        dc.Pop();

        if (data.LimitText.Length > 0) Write(dc, data.LimitText, limitY, right);
        if (double.IsNaN(limitY) || Math.Abs(limitY - top) >= LabelStep) Write(dc, data.TopText, top, right);
        if (double.IsNaN(limitY) || Math.Abs(limitY - bottom) >= LabelStep) Write(dc, data.BottomText, bottom, right);

        if (Mark is { } mark)
        {
            var at = new Point(Math.Clamp(XOf(data.Axis, mark.Ms, ActualWidth), 0, right), YOf(data, mark.Value));
            dc.DrawEllipse(Accent, new Pen(Surface, 2), at, 5, 5);
        }
    }

    private void Write(DrawingContext dc, string text, double y, double right)
    {
        var label = Label(text, Muted);
        dc.DrawText(label, new Point(right + 8, y - label.Height / 2));
    }

    private Pen Solid() => new(Accent, 2) { LineJoin = PenLineJoin.Round, StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round };

    private Pen Dashed() => new(Muted, 1) { DashStyle = new DashStyle([4, 4], 0) };

    /// <summary>The lines' shapes, made once for each set of points and size: the moment pointed at moves without them.</summary>
    private void Trace(HistoryGraphData data)
    {
        var size = new Size(ActualWidth, ActualHeight);
        if (ReferenceEquals(_traced, data) && _tracedSize == size) return;
        _traced = data;
        _tracedSize = size;
        _line = Path(data, data.Lines);
        _limit = data.Limit.Count > 0 ? Path(data, [data.Limit]) : null;
    }

    private Geometry? Path(HistoryGraphData data, IReadOnlyList<IReadOnlyList<HistoryValue>> lines)
    {
        if (lines.Count == 0) return null;
        var path = new StreamGeometry();
        using (var pen = path.Open())
        {
            foreach (var line in lines)
            {
                var first = At(data, line[0]);
                pen.BeginFigure(first, isFilled: false, isClosed: false);
                // A point on its own, between two gaps, is a dot.
                if (line.Count == 1) pen.LineTo(new Point(first.X + 0.5, first.Y), isStroked: true, isSmoothJoin: false);
                else pen.PolyLineTo(line.Skip(1).Select(v => At(data, v)).ToList(), isStroked: true, isSmoothJoin: true);
            }
        }

        path.Freeze();
        return path;
    }

    private Point At(HistoryGraphData data, HistoryValue value) =>
        new(XOf(data.Axis, value.Ms, ActualWidth), YOf(data, value.Value));
}

/// <summary>Where one thing held the GPU back: a track over the whole time, filled where it applied, lighter where only at times.</summary>
public sealed class HistoryLane : HistoryPiece
{
    public static readonly DependencyProperty DataProperty = Drawn(nameof(Data), typeof(HistoryLaneData), typeof(HistoryLane));

    private static readonly double[] Strength = [0.35, 0.55, 0.75, 1];

    public HistoryLane() => Height = 10;

    public HistoryLaneData? Data { get => (HistoryLaneData?)GetValue(DataProperty); set => SetValue(DataProperty, value); }

    protected override void OnRender(DrawingContext dc)
    {
        if (Data is not { } data || ActualWidth <= LabelRoom) return;
        var right = TimeWidth(ActualWidth);
        dc.DrawRectangle(Quiet, null, new Rect(0, 0, right, ActualHeight));
        foreach (var strength in data.Stretches.GroupBy(s => s.Level))
        {
            dc.PushOpacity(Strength[strength.Key - 1]);
            foreach (var stretch in strength)
            {
                var from = XOf(data.Axis, stretch.FromMs, ActualWidth);
                // At least one pixel: a moment among four hours is still seen.
                var width = Math.Max(1, XOf(data.Axis, stretch.ToMs, ActualWidth) - from);
                dc.DrawRectangle(Accent, null, new Rect(from, 0, Math.Min(width, right - from), ActualHeight));
            }

            dc.Pop();
        }
    }
}

/// <summary>The times of day under the graphs, and with a moment pointed at the line through all of them and its time.</summary>
public sealed class HistoryTimes : HistoryPiece
{
    public static readonly DependencyProperty AxisProperty = Drawn(nameof(Axis), typeof(HistoryAxis), typeof(HistoryTimes));

    public static readonly DependencyProperty CursorMsProperty = Drawn(nameof(CursorMs), typeof(long?), typeof(HistoryTimes));

    public static readonly DependencyProperty CursorTextProperty = Drawn(nameof(CursorText), typeof(string), typeof(HistoryTimes));

    /// <summary>The height of the times at the foot; the rest is the graphs', which this lies over.</summary>
    public const double Foot = 22;

    public HistoryAxis? Axis { get => (HistoryAxis?)GetValue(AxisProperty); set => SetValue(AxisProperty, value); }

    public long? CursorMs { get => (long?)GetValue(CursorMsProperty); set => SetValue(CursorMsProperty, value); }

    public string? CursorText { get => (string?)GetValue(CursorTextProperty); set => SetValue(CursorTextProperty, value); }

    protected override void OnRender(DrawingContext dc)
    {
        if (Axis is not { } axis || ActualWidth <= LabelRoom || ActualHeight <= Foot) return;
        var right = TimeWidth(ActualWidth);
        var middle = ActualHeight - Foot / 2;
        double boxLeft = double.NaN, boxRight = double.NaN;
        FormattedText? moment = null;
        var at = 0.0;
        if (CursorMs is { } ms && !string.IsNullOrEmpty(CursorText))
        {
            at = Math.Round(Math.Clamp(XOf(axis, ms, ActualWidth), 0, right));
            moment = Label(CursorText, Surface);
            boxLeft = Math.Clamp(at - moment.Width / 2 - 8, 0, Math.Max(0, ActualWidth - moment.Width - 16));
            boxRight = boxLeft + moment.Width + 16;
        }

        var free = 0.0;
        foreach (var tick in axis.Ticks)
        {
            var label = Label(tick.Text, Muted);
            var left = XOf(axis, tick.Ms, ActualWidth) - label.Width / 2;
            // Whole or not at all, clear of the one before and of the moment's.
            if (left < free || left + label.Width > right) continue;
            free = left + label.Width + 12;
            if (left < boxRight + 4 && left + label.Width > boxLeft - 4) continue;
            dc.DrawText(label, new Point(left, middle - label.Height / 2));
        }

        if (moment is null) return;
        dc.PushGuidelineSet(new GuidelineSet([at, at + 1], []));
        dc.DrawRectangle(Ink, null, new Rect(at, 0, 1, ActualHeight - Foot));
        dc.Pop();
        dc.DrawRoundedRectangle(Ink, null, new Rect(boxLeft, ActualHeight - Foot + 1, boxRight - boxLeft, Foot - 2), 4, 4);
        dc.DrawText(moment, new Point(boxLeft + 8, middle - moment.Height / 2));
    }
}

/// <summary>
/// The graphs as one thing for the keyboard and a screen reader: it takes the focus as a
/// whole, and says the moment pointed at and its values (<see cref="Spoken"/>) as they change.
/// </summary>
public sealed class HistoryGroup : ContentControl
{
    public static readonly DependencyProperty SpokenProperty = DependencyProperty.Register(
        nameof(Spoken), typeof(string), typeof(HistoryGroup), new PropertyMetadata(string.Empty, OnSpokenChanged));

    public HistoryGroup()
    {
        Focusable = true;
        IsTabStop = true;
        HorizontalContentAlignment = HorizontalAlignment.Stretch;
        SetResourceReference(FocusVisualStyleProperty, "FocusRing");
        AutomationProperties.SetLiveSetting(this, AutomationLiveSetting.Polite);
    }

    public string Spoken { get => (string)GetValue(SpokenProperty); set => SetValue(SpokenProperty, value); }

    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private static void OnSpokenChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var group = (HistoryGroup)d;
        AutomationProperties.SetName(group, (string)e.NewValue);
        // Said only while the keyboard moves through the graphs, not at each new reading.
        if (group.IsKeyboardFocused) UIElementAutomationPeer.FromElement(group)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
    }

    private sealed class Peer(HistoryGroup owner) : FrameworkElementAutomationPeer(owner)
    {
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Group;

        protected override string GetClassNameCore() => nameof(HistoryGroup);
    }
}
