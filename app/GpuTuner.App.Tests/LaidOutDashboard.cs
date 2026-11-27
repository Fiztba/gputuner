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
/// The one WPF application of the test process, on a UI thread of its own, with the window's
/// theme loaded. WPF allows a single application per process, so every test that builds real
/// controls shares this thread. Nothing is ever shown: controls are laid out in memory.
/// </summary>
internal static class WpfHost
{
    private static readonly Lazy<UiThread> Shared = new(Start, LazyThreadSafetyMode.ExecutionAndPublication);

    public static UiThread Ui => Shared.Value;

    private static UiThread Start()
    {
        var ui = new UiThread();
        ui.Run(() =>
        {
            var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri("pack://application:,,,/GPUTuner;component/Themes/Dark.xaml"),
            });
        }).GetAwaiter().GetResult();
        return ui;
    }
}

/// <summary>
/// The window's real dashboard, bound to a view model and laid out in memory at the size a
/// window would give it. Use it on <see cref="WpfHost.Ui"/> only. <see cref="Card"/> is the
/// Tuning card unless another card of the dashboard is named (x:Name, "PowerPanel").
/// </summary>
internal sealed class LaidOutDashboard
{
    private readonly Border _root;

    public LaidOutDashboard(MainViewModel window, double width, double height = 1500, string card = "TuningPanel")
    {
        View = new DashboardView { DataContext = window };
        // What MainWindow's style gives the dashboard: background, font and layout rounding.
        _root = new Border
        {
            Child = View,
            Width = width,
            Height = height,
            Background = (Brush)Application.Current.FindResource("WindowBrush"),
            UseLayoutRounding = true,
        };
        TextElement.SetFontFamily(_root, new FontFamily("Segoe UI"));
        TextElement.SetFontSize(_root, 13);
        TextElement.SetForeground(_root, (Brush)Application.Current.FindResource("TextBrush"));
        Card = (FrameworkElement)View.FindName(card);
        Slider = (Slider)View.FindName("TempLimitSlider");
        ProfileList = (ItemsControl)View.FindName("ProfileList");
        LimitList = (ItemsControl)View.FindName("LimitList");
        NameBox = (TextBox)View.FindName("ProfileNameBox");
    }

    public DashboardView View { get; }

    /// <summary>The outer border of the card this layout looks at: the Tuning card unless another was named.</summary>
    public FrameworkElement Card { get; }

    public Slider Slider { get; }

    /// <summary>The list of profiles: one row, built from the row template, per profile.</summary>
    public ItemsControl ProfileList { get; }

    /// <summary>The rows of the limits under the temperature limit: one per limit.</summary>
    public ItemsControl LimitList { get; }

    /// <summary>The elements of the row of the limit named <paramref name="name"/> ("Power limit"), in order.</summary>
    public List<FrameworkElement> LimitRow(string name)
    {
        for (var i = 0; i < LimitList.Items.Count; i++)
        {
            if (LimitList.Items[i] is LimitRowViewModel row && row.Name == name
                && LimitList.ItemContainerGenerator.ContainerFromIndex(i) is FrameworkElement container)
            {
                return Built(container).ToList();
            }
        }

        throw new InvalidOperationException($"No row is laid out for the limit '{name}'.");
    }

    /// <summary>A button of the card's own XAML by its name (x:Name).</summary>
    public Button Named(string name) => (Button)View.FindName(name);

    /// <summary>True when <paramref name="element"/> and everything above it up to the card is shown.</summary>
    public bool IsVisible(FrameworkElement element) => IsShown(element);

    /// <summary>The name box of "Save as profile".</summary>
    public TextBox NameBox { get; }

    /// <summary>A button written in the card's own XAML, outside the rows of the profile list.</summary>
    public Button Button(string content) =>
        Declared(Card).OfType<Button>().Single(b => (string)b.Content == content);

    /// <summary>The elements of the row of the profile named <paramref name="name"/>, in order.</summary>
    private List<FrameworkElement> Row(string name)
    {
        for (var i = 0; i < ProfileList.Items.Count; i++)
        {
            if (ProfileList.Items[i] is ProfileRowViewModel row && row.Name == name
                && ProfileList.ItemContainerGenerator.ContainerFromIndex(i) is FrameworkElement container)
            {
                return Built(container).ToList();
            }
        }

        throw new InvalidOperationException($"No row is laid out for the profile '{name}'.");
    }

    /// <summary>A button in the row of the profile named <paramref name="profile"/>.</summary>
    public Button RowButton(string profile, string content) =>
        Row(profile).OfType<Button>().Single(b => (string)b.Content == content);

    /// <summary>The "Apply when Windows starts" box in the row of the profile named <paramref name="profile"/>.</summary>
    public CheckBox RowBox(string profile) => Row(profile).OfType<CheckBox>().Single();

    /// <summary>Measures and arranges everything at <paramref name="width"/>, as a window would.</summary>
    public void Layout(double? width = null)
    {
        if (width is { } value) _root.Width = value;
        _root.Measure(new Size(_root.Width, _root.Height));
        _root.Arrange(new Rect(0, 0, _root.Width, _root.Height));
        _root.UpdateLayout();
    }

    /// <summary>
    /// Everything on the card that a user could not see whole: a part that layout had
    /// to clip, or that lies outside the card. Empty when the card is laid out as meant.
    /// </summary>
    public List<string> Problems()
    {
        var problems = new List<string>();
        var card = new Rect(Card.RenderSize);
        if (card.Width <= 0 || card.Height <= 0) problems.Add("the card has no size");
        foreach (var element in Shown(Card))
        {
            if (!IsShown(element)) continue;
            var name = Describe(element);
            if (element.ActualWidth <= 0 || element.ActualHeight <= 0)
            {
                if (element is TextBlock { Text.Length: > 0 }) problems.Add(name + " has no size");
                continue;
            }

            if (LayoutInformation.GetLayoutClip(element) is not null) problems.Add(name + " is clipped");
            var box = element.TransformToAncestor(Card).TransformBounds(new Rect(element.RenderSize));
            if (box.Left < -0.5 || box.Top < -0.5 || box.Right > card.Right + 0.5 || box.Bottom > card.Bottom + 0.5)
            {
                problems.Add(name + " lies outside the card");
            }
        }

        return problems;
    }

    /// <summary>
    /// The texts the card shows, top to bottom, as a user would read them: its lines, the rows
    /// of the profile list, and the label of each row's box. Buttons are not texts.
    /// </summary>
    public List<string> ShownTexts() =>
        Shown(Card)
            .Where(IsShown)
            .Select(element => element switch
            {
                TextBlock text => text.Text,
                CheckBox { Content: string label } => label,
                _ => string.Empty,
            })
            .Where(text => text.Length > 0)
            .ToList();

    /// <summary>Saves a picture of the dashboard from its top down to the end of <see cref="Card"/>.</summary>
    public void Save(string folder, string name)
    {
        Directory.CreateDirectory(folder);
        var bottom = Card.TransformToAncestor(_root).TransformBounds(new Rect(Card.RenderSize)).Bottom + 16;
        var bitmap = new RenderTargetBitmap(
            (int)_root.Width, (int)_root.Height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(_root);
        var cropped = new CroppedBitmap(
            bitmap, new Int32Rect(0, 0, (int)_root.Width, (int)Math.Min(bottom, _root.Height)));
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(cropped));
        using var file = File.Create(Path.Combine(folder, name + ".png"));
        encoder.Save(file);
    }

    /// <summary>
    /// Saves a picture of <see cref="Card"/> alone, from its top to its bottom (or to
    /// <paramref name="maxHeight"/> below its top), for a card that lies far down the dashboard.
    /// </summary>
    public void SaveCard(string folder, string name, double maxHeight = double.PositiveInfinity)
    {
        Directory.CreateDirectory(folder);
        var box = Card.TransformToAncestor(_root).TransformBounds(new Rect(Card.RenderSize));
        var bitmap = new RenderTargetBitmap(
            (int)_root.Width, (int)_root.Height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(_root);
        var top = (int)Math.Max(0, box.Top - 8);
        var bottom = (int)Math.Min(_root.Height, Math.Min(box.Bottom + 8, box.Top + maxHeight));
        var cropped = new CroppedBitmap(bitmap, new Int32Rect(0, top, (int)_root.Width, bottom - top));
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(cropped));
        using var file = File.Create(Path.Combine(folder, name + ".png"));
        encoder.Save(file);
    }

    /// <summary>The elements written in the dashboard's XAML under <paramref name="root"/>, in order.</summary>
    private static IEnumerable<FrameworkElement> Declared(FrameworkElement root)
    {
        foreach (var child in LogicalTreeHelper.GetChildren(root).OfType<FrameworkElement>())
        {
            yield return child;
            foreach (var below in Declared(child)) yield return below;
        }
    }

    /// <summary>
    /// <see cref="Declared"/>, and where a list stands, the rows that were built for its items
    /// from the row template: what a user sees under <paramref name="root"/>, in order.
    /// </summary>
    private static IEnumerable<FrameworkElement> Shown(FrameworkElement root)
    {
        foreach (var child in LogicalTreeHelper.GetChildren(root).OfType<FrameworkElement>())
        {
            yield return child;
            foreach (var below in Shown(child)) yield return below;
        }

        if (root is not ItemsControl list) yield break;
        for (var i = 0; i < list.Items.Count; i++)
        {
            if (list.ItemContainerGenerator.ContainerFromIndex(i) is not FrameworkElement container) continue;
            foreach (var built in Built(container)) yield return built;
        }
    }

    /// <summary>What the row template built inside one row's container, in order.</summary>
    private static IEnumerable<FrameworkElement> Built(FrameworkElement container)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(container); i++)
        {
            if (VisualTreeHelper.GetChild(container, i) is not FrameworkElement top) continue;
            yield return top;
            foreach (var below in Declared(top)) yield return below;
        }
    }

    /// <summary>
    /// True when nothing from <paramref name="element"/> up to the card is hidden. A row of a
    /// list has no parent in the XAML's own tree, so the walk goes on through what the list
    /// built around it.
    /// </summary>
    private bool IsShown(FrameworkElement element)
    {
        for (DependencyObject? at = element; at is not null && !ReferenceEquals(at, Card);
             at = LogicalTreeHelper.GetParent(at) ?? (at is Visual ? VisualTreeHelper.GetParent(at) : null))
        {
            if (at is UIElement { Visibility: not Visibility.Visible }) return false;
        }

        return true;
    }

    private static string Describe(FrameworkElement element) => element switch
    {
        TextBlock text => $"the text \"{text.Text}\"",
        Button button => $"the {button.Content} button",
        CheckBox box => $"the box \"{box.Content}\"",
        TextBox => "the name box",
        System.Windows.Controls.Slider => "the slider",
        _ => "a " + element.GetType().Name,
    };
}
