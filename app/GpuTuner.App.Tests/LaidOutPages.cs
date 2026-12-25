using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App.Tests;

/// <summary>
/// The window's real frame (the sidebar and its five pages), bound to a view model and laid out
/// in memory at the size of the window's inside. Use it on <see cref="WpfHost.Ui"/> only.
/// Nothing is ever shown.
/// </summary>
internal sealed class LaidOutPages
{
    /// <summary>The window's inside at its smallest size (720 by 480): the frame and title bar take 16 by 39.</summary>
    public static readonly Size Smallest = new(704, 441);

    /// <summary>The same at the window's usual size (1100 by 720).</summary>
    public static readonly Size Usual = new(1084, 681);

    /// <summary>
    /// A page's width beside the sidebar at those two sizes: the sidebar is icons only at the
    /// smallest, and has its words at the usual size.
    /// </summary>
    public static readonly double[] PageWidths = [Smallest.Width - PagesView.SidebarNarrow, Usual.Width - PagesView.SidebarWide];

    private readonly Border _root;

    public LaidOutPages(MainViewModel window, Size size)
    {
        View = new PagesView { DataContext = window };
        _root = new Border { Child = View, Width = size.Width, Height = size.Height };
        WpfHost.AsWindow(_root);
    }

    public PagesView View { get; }

    /// <summary>The pages, as a tab control without its strip; the sidebar chooses among them.</summary>
    public TabControl Strip => View.Strip;

    /// <summary>The whole frame, sidebar and page.</summary>
    public FrameworkElement Frame => View;

    /// <summary>
    /// The page's own panel, inside its scroll viewer: everything on the page lies within it. The
    /// panel of the page the sidebar shows.
    /// </summary>
    public FrameworkElement PageRoot => (FrameworkElement)(Strip.SelectedIndex switch
    {
        MainViewModel.OverviewPageIndex => View.OverviewPage.FindName("PageRoot"),
        MainViewModel.LimitsPageIndex => View.LimitsPage.FindName("PageRoot"),
        MainViewModel.ProfilesPageIndex => View.ProfilesPage.FindName("PageRoot"),
        MainViewModel.FansPageIndex => View.FansViewPage.FindName("PageRoot"),
        MainViewModel.ClocksPageIndex => View.ClocksViewPage.FindName("PageRoot"),
        MainViewModel.TestsPageIndex => View.TestsViewPage.FindName("PageRoot"),
        MainViewModel.OverlayPageIndex => View.OverlayViewPage.FindName("PageRoot"),
        MainViewModel.HistoryPageIndex => View.HistoryViewPage.FindName("PageRoot"),
        _ => View.BudgetViewPage.FindName("PageRoot"),
    });

    /// <summary>Measures and arranges everything at <paramref name="size"/>, as a window would.</summary>
    public void Layout(Size? size = null)
    {
        if (size is { } value)
        {
            _root.Width = value.Width;
            _root.Height = value.Height;
        }

        _root.Measure(new Size(_root.Width, _root.Height));
        _root.Arrange(new Rect(0, 0, _root.Width, _root.Height));
        _root.UpdateLayout();
    }

    /// <summary>
    /// Every element under <paramref name="root"/> in the visual tree, in order. A text box is
    /// one element: the host inside its template scrolls the text by design, and the
    /// dashboard's layout tests do not look inside it either.
    /// </summary>
    private static IEnumerable<FrameworkElement> Below(DependencyObject root)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is FrameworkElement element) yield return element;
            if (child is TextBox) continue;
            foreach (var below in Below(child)) yield return below;
        }
    }

    private static bool IsShown(FrameworkElement element, FrameworkElement root)
    {
        for (DependencyObject? at = element; at is not null && !ReferenceEquals(at, root); at = VisualTreeHelper.GetParent(at))
        {
            if (at is UIElement { Visibility: not Visibility.Visible }) return false;
        }

        return true;
    }

    private static bool InsideAButton(FrameworkElement element, FrameworkElement root)
    {
        for (var at = VisualTreeHelper.GetParent(element); at is not null && !ReferenceEquals(at, root); at = VisualTreeHelper.GetParent(at))
        {
            if (at is ButtonBase and not CheckBox) return true;
        }

        return false;
    }

    /// <summary>
    /// Everything on the page that a user could not see whole: a part that layout had to clip,
    /// or that lies outside the page's panel. Empty when the page is laid out as meant.
    /// </summary>
    public List<string> Problems()
    {
        var root = PageRoot;
        var problems = new List<string>();
        var page = new Rect(root.RenderSize);
        if (page.Width <= 0 || page.Height <= 0) problems.Add("the page has no size");
        foreach (var element in Below(root))
        {
            if (!IsShown(element, root)) continue;
            var name = Describe(element);
            if (element.ActualWidth <= 0 || element.ActualHeight <= 0)
            {
                if (element is TextBlock { Text.Length: > 0 }) problems.Add(name + " has no size");
                continue;
            }

            if (LayoutInformation.GetLayoutClip(element) is not null) problems.Add(name + " is clipped");
            var box = element.TransformToAncestor(root).TransformBounds(new Rect(element.RenderSize));
            if (box.Left < -0.5 || box.Top < -0.5 || box.Right > page.Right + 0.5 || box.Bottom > page.Bottom + 0.5)
            {
                problems.Add(name + " lies outside the page");
            }
        }

        return problems;
    }

    /// <summary>The texts the page shows, top to bottom; the words on buttons are not texts.</summary>
    public List<string> ShownTexts() => TextsUnder(PageRoot);

    /// <summary>The texts shown under <paramref name="root"/>, top to bottom; the words on buttons are not texts.</summary>
    public static List<string> TextsUnder(FrameworkElement root)
    {
        return Below(root)
            .Where(e => IsShown(e, root) && !InsideAButton(e, root))
            .OfType<TextBlock>()
            .Select(t => t.Text)
            .Where(t => t.Length > 0)
            .ToList();
    }

    /// <summary>What stands in the boxes shown under <paramref name="root"/>, top to bottom: values that can be typed over are no texts.</summary>
    public static List<string> BoxesUnder(FrameworkElement root) =>
        Below(root).OfType<TextBox>().Where(box => IsShown(box, root)).Select(box => box.Text).ToList();

    /// <summary>The buttons the page shows, by their words, with whether each can be pressed.</summary>
    public List<(string Content, bool Enabled)> ShownButtons()
    {
        var root = PageRoot;
        return Below(root).OfType<Button>()
            .Where(b => IsShown(b, root))
            .Select(b => (b.Content as string ?? string.Empty, b.IsEnabled))
            .ToList();
    }

    /// <summary>Saves a picture of the whole page, laid out at <paramref name="width"/> with room for all of it.</summary>
    public void SavePage(string folder, string name, double width)
    {
        Directory.CreateDirectory(folder);
        var height = Math.Ceiling(PageRoot.ActualHeight + 80);
        Layout(new Size(width, height));
        var bitmap = new RenderTargetBitmap((int)width, (int)height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(_root);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var file = File.Create(Path.Combine(folder, name + ".png"));
        encoder.Save(file);
    }

    /// <summary>Saves a picture of the frame as it is laid out now: what the window would show, no more.</summary>
    public void SaveWindow(string folder, string name)
    {
        Directory.CreateDirectory(folder);
        var bitmap = new RenderTargetBitmap((int)_root.Width, (int)_root.Height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(_root);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var file = File.Create(Path.Combine(folder, name + ".png"));
        encoder.Save(file);
    }

    private static string Describe(FrameworkElement element) => element switch
    {
        TextBlock text => $"the text \"{text.Text}\"",
        Button button => $"the {button.Content} button",
        CheckBox => "the allow box",
        TextBox box => $"the box \"{System.Windows.Automation.AutomationProperties.GetName(box)}\"",
        _ => "a " + element.GetType().Name,
    };
}
