using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using GpuTuner.App.Themes;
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

    /// <summary>The theme the tests are laid out in unless one says otherwise: dark, with Windows' default blue.</summary>
    public static readonly ThemeChoice Usual = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static UiThread Start()
    {
        var ui = new UiThread();
        ui.Run(() =>
        {
            var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            // As App.xaml and App.OnStartup: the shared styles, with the palette in front of them.
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri("pack://application:,,,/GPUTuner;component/Themes/Shared.xaml"),
            });
            Theme.Apply(app.Resources, Usual);
        }).GetAwaiter().GetResult();
        return ui;
    }

    /// <summary>Paints everything in <paramref name="choice"/>; on <see cref="Ui"/> only. Put <see cref="Usual"/> back after.</summary>
    public static void UseTheme(ThemeChoice choice) => Theme.Apply(Application.Current.Resources, choice);

    /// <summary>
    /// What the window's style gives what it holds: background, font, text colour and layout
    /// rounding. For a root that stands in for the window in a test.
    /// </summary>
    public static void AsWindow(Border root)
    {
        root.SetResourceReference(Border.BackgroundProperty, "WindowBrush");
        root.UseLayoutRounding = true;
        root.SetResourceReference(TextElement.FontFamilyProperty, "UiFont");
        TextElement.SetFontSize(root, 14);
        root.SetResourceReference(TextElement.ForegroundProperty, "TextBrush");
        TextOptions.SetTextFormattingMode(root, TextFormattingMode.Display);
    }
}

/// <summary>
/// The window's real Limits, Profiles and Overview pages, one under the other, bound to a view
/// model and laid out in memory at the width a window would give a page. Use it on
/// <see cref="WpfHost.Ui"/> only. <see cref="Card"/> is the part a test looks at, by its x:Name
/// on one of the pages: "TuningPanel" (the default) is the whole Limits page together with the
/// whole Profiles page, which were one card before the pages were split; any other name is that
/// element alone ("PowerPanel", "PowerLines", "GpuPanel"). Every Details part of Overview is
/// opened unless <c>details</c> is false, so that what it holds can be looked at; those of Limits
/// and Profiles only when <c>pageDetails</c> is true, since they are closed at first.
/// </summary>
internal sealed class LaidOutDashboard
{
    private readonly Border _root;
    private readonly FrameworkElement[] _parts;

    public LaidOutDashboard(MainViewModel window, double width, double height = 1500, string card = "TuningPanel",
                            bool details = true, bool pageDetails = false)
    {
        Limits = new LimitsView { DataContext = window };
        Profiles = new ProfilesView { DataContext = window };
        Overview = new OverviewView { DataContext = window };
        View = new StackPanel { Children = { Limits, Profiles, Overview } };
        _root = new Border { Child = View, Width = width, Height = height };
        WpfHost.AsWindow(_root);
        _parts = card == "TuningPanel"
            ? [(FrameworkElement)Limits.FindName("PageRoot"), (FrameworkElement)Profiles.FindName("PageRoot")]
            : [Find(card)];
        Card = _parts[0];
        if (details)
        {
            foreach (var expander in Declared(Overview).OfType<Expander>()) expander.IsExpanded = true;
        }

        if (pageDetails)
        {
            foreach (var expander in Declared(Limits).Concat(Declared(Profiles)).OfType<Expander>()) expander.IsExpanded = true;
        }

        Slider = (Slider)Find("TempLimitSlider");
        ProfileList = (ItemsControl)Find("ProfileList");
        LimitList = (ItemsControl)Find("LimitList");
        NameBox = (TextBox)Find("ProfileNameBox");
    }

    /// <summary>The three pages, one under the other.</summary>
    public StackPanel View { get; }

    public LimitsView Limits { get; }

    public ProfilesView Profiles { get; }

    public OverviewView Overview { get; }

    /// <summary>An element of one of the pages by its x:Name.</summary>
    public FrameworkElement Find(string name) =>
        (FrameworkElement?)Limits.FindName(name) ?? (FrameworkElement?)Profiles.FindName(name)
        ?? (FrameworkElement?)Overview.FindName(name)
        ?? throw new InvalidOperationException($"No element is named '{name}' on Limits, Profiles or Overview.");

    /// <summary>The (first) part this layout looks at.</summary>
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

    /// <summary>A button of the pages' own XAML by its name (x:Name).</summary>
    public Button Named(string name) => (Button)Find(name);

    /// <summary>True when <paramref name="element"/> and everything above it up to its part is shown.</summary>
    public bool IsVisible(FrameworkElement element) => IsShown(element);

    /// <summary>The name box of "Save as profile".</summary>
    public TextBox NameBox { get; }

    /// <summary>
    /// A button written in the part's own XAML, outside the rows of the profile list; of two with
    /// the same words (Apply in its primary and its plain look), the one that is shown.
    /// </summary>
    public Button Button(string content)
    {
        var all = _parts.SelectMany(Declared).OfType<Button>().Where(b => b.Content as string == content).ToList();
        return all.Count == 1 ? all[0] : all.SingleOrDefault(IsShown) ?? all[0];
    }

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
    /// Everything in the part that a user could not see whole: a piece that layout had to
    /// clip, or that lies outside its part. Empty when the part is laid out as meant.
    /// </summary>
    public List<string> Problems()
    {
        var problems = new List<string>();
        foreach (var part in _parts)
        {
            if (!IsShownUpTo(part, View)) continue;
            var bounds = new Rect(part.RenderSize);
            if (bounds.Width <= 0 || bounds.Height <= 0) problems.Add("the card has no size");
            foreach (var element in Shown(part))
            {
                if (!IsShown(element)) continue;
                var name = Describe(element);
                if (element.ActualWidth <= 0 || element.ActualHeight <= 0)
                {
                    if (element is TextBlock { Text.Length: > 0 }) problems.Add(name + " has no size");
                    continue;
                }

                if (LayoutInformation.GetLayoutClip(element) is not null) problems.Add(name + " is clipped");
                var box = element.TransformToAncestor(part).TransformBounds(new Rect(element.RenderSize));
                if (box.Left < -0.5 || box.Top < -0.5 || box.Right > bounds.Right + 0.5 || box.Bottom > bounds.Bottom + 0.5)
                {
                    problems.Add(name + " lies outside the card");
                }
            }
        }

        return problems;
    }

    /// <summary>
    /// The texts the part shows, top to bottom, as a user would read them: its lines, the rows
    /// of the profile list, and the label of each row's box. Buttons are not texts.
    /// </summary>
    public List<string> ShownTexts() =>
        _parts
            .Where(part => IsShownUpTo(part, View))
            .SelectMany(Shown)
            .Where(IsShown)
            .Select(element => element switch
            {
                TextBlock text => text.Text,
                CheckBox { Content: string label } => label,
                // Their words are drawn by their templates, which the XAML's own tree does not hold.
                Controls.StateBadge badge => badge.Text ?? string.Empty,
                Controls.InfoBar bar => ((bar.Title ?? string.Empty) + " " + (bar.Message ?? string.Empty)).Trim(),
                _ => string.Empty,
            })
            .Where(text => text.Length > 0)
            .ToList();

    /// <summary>Saves a picture of the pages from their top down to the end of the last part.</summary>
    public void Save(string folder, string name)
    {
        Directory.CreateDirectory(folder);
        var last = _parts[^1];
        var bottom = last.TransformToAncestor(_root).TransformBounds(new Rect(last.RenderSize)).Bottom + 16;
        var bitmap = Render();
        var cropped = new CroppedBitmap(
            bitmap, new Int32Rect(0, 0, (int)_root.Width, (int)Math.Max(1, Math.Min(bottom, _root.Height))));
        Write(cropped, folder, name);
    }

    /// <summary>
    /// Saves a picture of the parts alone, from the first's top to the last's bottom (or to
    /// <paramref name="maxHeight"/> below the top), for a part that lies far down the pages.
    /// </summary>
    public void SaveCard(string folder, string name, double maxHeight = double.PositiveInfinity)
    {
        Directory.CreateDirectory(folder);
        var first = Card.TransformToAncestor(_root).TransformBounds(new Rect(Card.RenderSize));
        var last = _parts[^1].TransformToAncestor(_root).TransformBounds(new Rect(_parts[^1].RenderSize));
        var bitmap = Render();
        // A part that lies below what was laid out has no picture to cut: the last row stands for it.
        var top = (int)Math.Clamp(first.Top - 8, 0, _root.Height - 1);
        var bottom = (int)Math.Min(_root.Height, Math.Min(last.Bottom + 8, first.Top + maxHeight));
        var cropped = new CroppedBitmap(bitmap, new Int32Rect(0, top, (int)_root.Width, Math.Max(1, bottom - top)));
        Write(cropped, folder, name);
    }

    private RenderTargetBitmap Render()
    {
        var bitmap = new RenderTargetBitmap((int)_root.Width, (int)_root.Height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(_root);
        return bitmap;
    }

    private static void Write(BitmapSource picture, string folder, string name)
    {
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(picture));
        using var file = File.Create(Path.Combine(folder, name + ".png"));
        encoder.Save(file);
    }

    /// <summary>The elements written in the pages' XAML under <paramref name="root"/>, in order.</summary>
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
    /// True when nothing from <paramref name="element"/> up to its part is hidden. A row of a
    /// list has no parent in the XAML's own tree, so the walk goes on through what the list
    /// built around it.
    /// </summary>
    private bool IsShown(FrameworkElement element)
    {
        var part = _parts.FirstOrDefault(p => IsWithin(element, p)) ?? Card;
        return IsShownUpTo(element, part);
    }

    private static IEnumerable<DependencyObject> Up(DependencyObject element)
    {
        for (DependencyObject? at = element; at is not null;
             at = LogicalTreeHelper.GetParent(at) ?? (at is Visual ? VisualTreeHelper.GetParent(at) : null))
        {
            yield return at;
        }
    }

    private static bool IsWithin(DependencyObject element, FrameworkElement part) => Up(element).Any(at => ReferenceEquals(at, part));

    private static bool IsShownUpTo(DependencyObject element, DependencyObject top)
    {
        foreach (var at in Up(element))
        {
            if (at is UIElement { Visibility: not Visibility.Visible }) return false;
            // A closed Details part shows its header only; what it holds is not on the page.
            if (at is Expander { IsExpanded: false } && !ReferenceEquals(at, element)) return false;
            if (ReferenceEquals(at, top)) return true;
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
