using System.IO;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// One question laid out as the window's one dialog lays it out (QuestionView in 640 pixels less
/// the frame), off-screen, in the theme in force: More details closed at first and then as asked,
/// every short line whole and on at most two rows, every button whole and inside the dialog,
/// "Cancel" the default and the cancel button, the icon of its look, nothing too faint. Nothing is
/// shown on the screen. Use it on <see cref="WpfHost.Ui"/>.
/// </summary>
internal static class QuestionLayout
{
    /// <summary>What the dialog's window gives its content: 640 wide less its frame.</summary>
    public const double Width = 624;

    /// <summary>The caution glyph and the information glyph of the icon font.</summary>
    public const string CautionGlyph = "";

    public const string InfoGlyph = "";

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    /// <summary>Lays <paramref name="question"/> out and checks it; saves a picture into <paramref name="folder"/> when one is given.</summary>
    public static async Task AssertFits(Question question, bool detailsOpen, string? folder = null, string? name = null)
    {
        var view = new QuestionView { DataContext = question };
        var root = new Border { Child = view, Width = Width };
        WpfHost.AsWindow(root);
        Arrange(root);
        await Idle();
        Arrange(root);

        // More details: closed at first, and absent without details.
        var more = (Expander)view.FindName("MoreDetails");
        Assert.Equal(question.HasDetails ? Visibility.Visible : Visibility.Collapsed, more.Visibility);
        Assert.False(more.IsExpanded);
        Assert.Equal("More details", (string)more.Header);
        if (detailsOpen)
        {
            Assert.True(question.HasDetails, "a question without details has nothing to open");
            more.IsExpanded = true;
            Arrange(root);
            await Idle();
            Arrange(root);
            var details = (TextBlock)view.FindName("DetailsText");
            Assert.Equal(question.Details, details.Text);
            Assert.True(details.ActualHeight > 0);
        }

        Assert.Equal(question.Title, ((TextBlock)view.FindName("TitleText")).Text);

        // The icon of its look: the amber triangle only for a caution.
        var icon = (TextBlock)view.FindName("QuestionIcon");
        Assert.Equal(question.IsCaution ? CautionGlyph : InfoGlyph, icon.Text);
        var look = (SolidColorBrush)Application.Current.FindResource(question.IsCaution ? "CautionBrush" : "InfoBrush");
        Assert.Equal(look.Color, ((SolidColorBrush)icon.Foreground).Color);

        // The short lines: separate lines, each whole, none wrapping to a third row.
        var lines = Below(view).OfType<TextBlock>()
            .Where(t => t.DataContext is string && IsUnder(t, (FrameworkElement)view.FindName("ShortLines"))).ToList();
        Assert.Equal(question.Lines, lines.Select(t => t.Text));
        foreach (var line in lines)
        {
            var row = line.FontSize * line.FontFamily.LineSpacing;
            var rows = (int)Math.Round(line.ActualHeight / row);
            Assert.True(rows <= 2, $"\"{line.Text}\" takes {rows} rows.");
            var box = line.TransformToAncestor(root).TransformBounds(new Rect(line.RenderSize));
            Assert.True(box.Left >= 0 && box.Right <= root.ActualWidth + 0.5, $"\"{line.Text}\" lies outside the dialog.");
        }

        // Read whole without scrolling while More details is closed; open, long details scroll
        // inside the dialog (the raise's, as built), never sideways.
        var scroller = (ScrollViewer)view.FindName("TextScroller");
        if (!detailsOpen)
        {
            Assert.True(scroller.ExtentHeight <= scroller.ViewportHeight + 0.5, $"The text needs {scroller.ExtentHeight:0} of {scroller.ViewportHeight:0}.");
        }

        Assert.True(scroller.ExtentWidth <= scroller.ViewportWidth + 0.5, $"The text is {scroller.ExtentWidth:0} wide in {scroller.ViewportWidth:0}.");

        // The buttons: one or two that go on in the standard look, then "Cancel", the default and the cancel button.
        var go = (Button)view.FindName("GoButton");
        var other = (Button)view.FindName("OtherButton");
        var cancel = (Button)view.FindName("CancelButton");
        var shown = new[] { go, other, cancel }.Where(b => b.Visibility == Visibility.Visible).ToList();
        var labels = new[] { question.GoLabel, question.OtherLabel, question.CancelLabel }.OfType<string>().ToList();
        Assert.Equal(labels, shown.Select(b => (string)b.Content));
        var primary = Application.Current.FindResource("PrimaryButton");
        foreach (var button in shown)
        {
            Assert.True(button.ActualWidth > 0 && button.ActualHeight > 0, $"{button.Content} has no size.");
            Assert.Null(LayoutInformation.GetLayoutClip(button));
            var box = button.TransformToAncestor(root).TransformBounds(new Rect(button.RenderSize));
            Assert.True(box.Left >= 0 && box.Right <= root.ActualWidth + 0.5, $"{button.Content} lies outside the dialog.");
            var label = (ContentPresenter)VisualTreeHelper.GetChild(VisualTreeHelper.GetChild(button, 0), 0);
            Assert.True(label.ActualWidth <= button.ActualWidth, $"{button.Content} is cut.");
            Assert.False(string.IsNullOrEmpty(AutomationProperties.GetName(button)));
            Assert.NotSame(primary, button.Style);
        }

        Assert.True(cancel.IsDefault && cancel.IsCancel);
        Assert.False(go.IsDefault || other.IsDefault || go.IsCancel || other.IsCancel);
        Assert.True(root.ActualHeight < 900, $"The dialog is {root.ActualHeight:0} high.");
        var faint = DesignRules.Faint(root);
        Assert.True(faint.Count == 0, "too faint: " + string.Join("; ", faint));

        if (folder is { } into && name is { } file)
        {
            Directory.CreateDirectory(into);
            var bitmap = new RenderTargetBitmap((int)Math.Ceiling(root.ActualWidth), (int)Math.Ceiling(root.ActualHeight), 96, 96, PixelFormats.Pbgra32);
            bitmap.Render(root);
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using var stream = File.Create(Path.Combine(into, file + ".png"));
            encoder.Save(stream);
        }
    }

    private static void Arrange(Border root)
    {
        root.Measure(new Size(Width, double.PositiveInfinity));
        root.Arrange(new Rect(root.DesiredSize));
        root.UpdateLayout();
    }

    private static bool IsUnder(DependencyObject element, DependencyObject ancestor)
    {
        for (var at = VisualTreeHelper.GetParent(element); at is not null; at = VisualTreeHelper.GetParent(at))
        {
            if (ReferenceEquals(at, ancestor)) return true;
        }

        return false;
    }

    private static IEnumerable<DependencyObject> Below(DependencyObject root)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            yield return child;
            foreach (var below in Below(child)) yield return below;
        }
    }
}
