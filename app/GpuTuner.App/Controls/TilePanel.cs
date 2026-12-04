using System.Windows;
using System.Windows.Controls;

namespace GpuTuner.App.Controls;

/// <summary>
/// Tiles of one width in even rows: as many columns as fit tiles of at least
/// <see cref="Least"/> pixels, never more than there are tiles shown, and spread so that no row
/// is part empty while another is full when that can be helped (6 tiles in 4 columns become 3
/// and 3). The gaps are between tiles only, so the tiles line up with the page's other edges.
/// A collapsed child takes no place.
/// </summary>
/// <remarks>
/// A panel measures and arranges its children in MeasureOverride and ArrangeOverride
/// (https://learn.microsoft.com/en-us/dotnet/desktop/wpf/advanced/panels-overview#custom-panel-elements);
/// a collapsed element "does not reserve space in layout"
/// (https://learn.microsoft.com/en-us/dotnet/api/system.windows.visibility).
/// </remarks>
public sealed class TilePanel : Panel
{
    public static readonly DependencyProperty LeastProperty = DependencyProperty.Register(
        nameof(Least), typeof(double), typeof(TilePanel),
        new FrameworkPropertyMetadata(200.0, FrameworkPropertyMetadataOptions.AffectsMeasure));

    public static readonly DependencyProperty ColumnGapProperty = DependencyProperty.Register(
        nameof(ColumnGap), typeof(double), typeof(TilePanel),
        new FrameworkPropertyMetadata(12.0, FrameworkPropertyMetadataOptions.AffectsMeasure));

    public static readonly DependencyProperty RowGapProperty = DependencyProperty.Register(
        nameof(RowGap), typeof(double), typeof(TilePanel),
        new FrameworkPropertyMetadata(12.0, FrameworkPropertyMetadataOptions.AffectsMeasure));

    /// <summary>The narrowest a tile is laid out; below this the tiles take another row.</summary>
    public double Least { get => (double)GetValue(LeastProperty); set => SetValue(LeastProperty, value); }

    public double ColumnGap { get => (double)GetValue(ColumnGapProperty); set => SetValue(ColumnGapProperty, value); }

    public double RowGap { get => (double)GetValue(RowGapProperty); set => SetValue(RowGapProperty, value); }

    /// <summary>The columns laid out last.</summary>
    public int Columns { get; private set; } = 1;

    private List<UIElement> Shown() => InternalChildren.OfType<UIElement>().Where(c => c.Visibility != Visibility.Collapsed).ToList();

    /// <summary>The columns for <paramref name="shown"/> tiles in <paramref name="width"/> pixels.</summary>
    internal static int ColumnsFor(int shown, double width, double least, double gap)
    {
        if (shown == 0) return 1;
        var fit = double.IsInfinity(width) ? shown : (int)Math.Floor((width + gap + 0.5) / (least + gap));
        var columns = Math.Max(1, Math.Min(shown, fit));
        var rows = (int)Math.Ceiling(shown / (double)columns);
        return (int)Math.Ceiling(shown / (double)rows);
    }

    private double CellWidth(double width) =>
        Math.Max(0, (width - ColumnGap * (Columns - 1)) / Columns);

    protected override Size MeasureOverride(Size available)
    {
        var shown = Shown();
        foreach (var child in InternalChildren.OfType<UIElement>().Except(shown)) child.Measure(default);
        Columns = ColumnsFor(shown.Count, available.Width, Least, ColumnGap);
        var width = double.IsInfinity(available.Width) ? Columns * Least + ColumnGap * (Columns - 1) : available.Width;
        var cell = CellWidth(width);
        var height = 0.0;
        for (var start = 0; start < shown.Count; start += Columns)
        {
            var row = 0.0;
            foreach (var child in shown.Skip(start).Take(Columns))
            {
                child.Measure(new Size(cell, double.PositiveInfinity));
                row = Math.Max(row, child.DesiredSize.Height);
            }

            height += row + (start > 0 ? RowGap : 0);
        }

        return new Size(shown.Count == 0 ? 0 : width, height);
    }

    protected override Size ArrangeOverride(Size final)
    {
        var shown = Shown();
        var cell = CellWidth(final.Width);
        var top = 0.0;
        for (var start = 0; start < shown.Count; start += Columns)
        {
            var row = shown.Skip(start).Take(Columns).ToList();
            var height = row.Max(c => c.DesiredSize.Height);
            for (var i = 0; i < row.Count; i++)
            {
                row[i].Arrange(new Rect(i * (cell + ColumnGap), top, cell, height));
            }

            top += height + RowGap;
        }

        return final;
    }
}
