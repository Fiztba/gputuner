using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace GpuTuner.App.Controls;

/// <summary>
/// A slider that is filled from the position at which nothing is changed (<see cref="Zero"/>), and
/// not from its left end: no change looks like none. Its look is in Themes/Shared.xaml.
/// </summary>
public sealed class ZeroSlider : Slider
{
    public static readonly DependencyProperty ZeroProperty = DependencyProperty.Register(
        nameof(Zero), typeof(double), typeof(ZeroSlider), new PropertyMetadata(0.0));

    public double Zero { get => (double)GetValue(ZeroProperty); set => SetValue(ZeroProperty, value); }
}

/// <summary>
/// The part of a <see cref="ZeroSlider"/> between its zero and its thumb, with a mark at the zero
/// where that is not an end. It lies behind the track, whose thumb is <see cref="Thumb"/> wide: the
/// positions run from half a thumb inside the one end to half a thumb inside the other.
/// </summary>
public sealed class ZeroFill : FrameworkElement
{
    /// <summary>The thumb's width in the slider's look.</summary>
    private const double Thumb = 20;

    private const double Thick = 4;
    private const double MarkTall = 12;

    private static DependencyProperty Register<T>(string name, T start) => DependencyProperty.Register(
        name, typeof(T), typeof(ZeroFill), new FrameworkPropertyMetadata(start, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty MinimumProperty = Register(nameof(Minimum), 0.0);
    public static readonly DependencyProperty MaximumProperty = Register(nameof(Maximum), 1.0);
    public static readonly DependencyProperty ValueProperty = Register(nameof(Value), 0.0);
    public static readonly DependencyProperty ZeroProperty = Register(nameof(Zero), 0.0);
    public static readonly DependencyProperty FillProperty = Register<Brush?>(nameof(Fill), null);
    public static readonly DependencyProperty TrackProperty = Register<Brush?>(nameof(Track), null);
    public static readonly DependencyProperty MarkProperty = Register<Brush?>(nameof(Mark), null);

    public double Minimum { get => (double)GetValue(MinimumProperty); set => SetValue(MinimumProperty, value); }

    public double Maximum { get => (double)GetValue(MaximumProperty); set => SetValue(MaximumProperty, value); }

    public double Value { get => (double)GetValue(ValueProperty); set => SetValue(ValueProperty, value); }

    public double Zero { get => (double)GetValue(ZeroProperty); set => SetValue(ZeroProperty, value); }

    public Brush? Fill { get => (Brush?)GetValue(FillProperty); set => SetValue(FillProperty, value); }

    public Brush? Track { get => (Brush?)GetValue(TrackProperty); set => SetValue(TrackProperty, value); }

    public Brush? Mark { get => (Brush?)GetValue(MarkProperty); set => SetValue(MarkProperty, value); }

    /// <summary>Where <paramref name="value"/> stands on a slider <paramref name="width"/> wide. Pure.</summary>
    internal static double At(double value, double minimum, double maximum, double width)
    {
        var part = maximum > minimum ? Math.Clamp((value - minimum) / (maximum - minimum), 0, 1) : 0;
        return Thumb / 2 + part * Math.Max(0, width - Thumb);
    }

    protected override void OnRender(DrawingContext drawing)
    {
        var (width, middle) = (ActualWidth, ActualHeight / 2);
        drawing.DrawRoundedRectangle(Track, null, new Rect(0, middle - Thick / 2, width, Thick), Thick / 2, Thick / 2);
        var (zero, value) = (At(Zero, Minimum, Maximum, width), At(Value, Minimum, Maximum, width));
        if (Zero > Minimum && Zero < Maximum) drawing.DrawRectangle(Mark, null, new Rect(zero - 1, middle - MarkTall / 2, 2, MarkTall));
        if (value == zero) return;
        // From an end it starts where the track does, not where the thumb would stand.
        if (Zero <= Minimum) zero = 0;
        if (Zero >= Maximum) zero = width;
        drawing.DrawRoundedRectangle(
            Fill, null, new Rect(Math.Min(zero, value), middle - Thick / 2, Math.Abs(value - zero), Thick), Thick / 2, Thick / 2);
    }
}
