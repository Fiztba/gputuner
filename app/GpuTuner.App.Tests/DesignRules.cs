using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App.Tests;

/// <summary>
/// The design's rules for words, as checks that any laid-out part of the window can be put
/// through (docs/ARCHITECTURE.md, "The window's design (2026-12-02)"): no sentence on the main
/// level longer than about 110 characters; nothing said twice; no internals outside Details;
/// whole watts and degrees; at most one primary button. "The main level" is what is shown
/// without opening anything: every text that is laid out and visible, except what a Details
/// part (an Expander) holds and the words on buttons, which are checked on their own.
/// </summary>
internal static partial class DesignRules
{
    /// <summary>The longest a sentence on the main level may be.</summary>
    public const int LongestSentence = 110;

    /// <summary>Every visual below <paramref name="root"/>, in order, without what a Details part holds.</summary>
    private static IEnumerable<DependencyObject> MainLevel(DependencyObject root)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is UIElement { Visibility: not Visibility.Visible }) continue;
            // What a Details part holds is not on the main level, open or closed.
            if (child is FrameworkElement { Name: "ExpandSite" }) continue;
            yield return child;
            if (child is TextBox) continue;
            foreach (var below in MainLevel(child)) yield return below;
        }
    }

    private static bool InsideAButton(DependencyObject element, DependencyObject root)
    {
        for (var at = VisualTreeHelper.GetParent(element); at is not null && !ReferenceEquals(at, root); at = VisualTreeHelper.GetParent(at))
        {
            if (at is ButtonBase and not CheckBox) return true;
        }

        return false;
    }

    /// <summary>The texts of the main level under <paramref name="root"/>, top to bottom; not the words on buttons, not icons.</summary>
    public static List<string> Texts(FrameworkElement root) =>
        MainLevel(root)
            .OfType<TextBlock>()
            .Where(t => !InsideAButton(t, root))
            .Select(t => t.Text.Trim())
            .Where(t => t.Length > 0 && !IsIcon(t))
            .ToList();

    /// <summary>The words on the buttons of the main level, and the buttons themselves.</summary>
    public static List<Button> Buttons(FrameworkElement root) => MainLevel(root).OfType<Button>().ToList();

    /// <summary>A glyph of the icon font: a character of Unicode's private use area.</summary>
    private static bool IsIcon(string text) => text.All(c => c is >= '' and <= '');

    /// <summary>The sentences of <paramref name="text"/>: split after ".", "!" or "?" and a space.</summary>
    public static IEnumerable<string> Sentences(string text) => SentenceEnd().Split(text).Where(s => s.Length > 0);

    /// <summary>Every sentence longer than <see cref="LongestSentence"/>.</summary>
    public static List<string> TooLong(IEnumerable<string> texts) =>
        texts.SelectMany(Sentences).Where(s => s.Length > LongestSentence).ToList();

    /// <summary>
    /// The values a row of its own may show beside other rows showing the same (rules 22 and 23):
    /// a CPU group's "No limit" or "Applied", a stored number's "Not set". Each says something of
    /// its own row; the same word in two rows is not the same thing said twice.
    /// </summary>
    public static readonly IReadOnlySet<string> RowValues = new HashSet<string>(StringComparer.Ordinal)
    {
        "No limit", "Now no limit", "Applied", "Not set",
    };

    /// <summary>Every text that is shown more than once, except a row's value (<see cref="RowValues"/>).</summary>
    public static List<string> Repeated(IEnumerable<string> texts) =>
        texts.Where(t => !RowValues.Contains(t))
            .GroupBy(t => t, StringComparer.OrdinalIgnoreCase).Where(g => g.Count() > 1).Select(g => g.Key).ToList();

    /// <summary>
    /// The internals that belong in Details only: an identifier of the service's (snake_case or
    /// camelCase with a digit), a hex number, a power state's code name, a program's or a
    /// driver interface's name, a unit people do not read (mW, m°C, kHz), and a number of watts
    /// or degrees with a decimal point.
    /// </summary>
    public static List<string> Internals(IEnumerable<string> texts) =>
        texts.Where(t => Internal().IsMatch(t)).ToList();

    /// <summary>The buttons of the main level in the primary look.</summary>
    public static List<Button> PrimaryButtons(FrameworkElement root)
    {
        var primary = Application.Current.FindResource("PrimaryButton");
        return Buttons(root).Where(b => ReferenceEquals(b.Style, primary)).ToList();
    }

    /// <summary>Every rule broken under <paramref name="root"/>, said in a line each; empty when there is none.</summary>
    public static List<string> Broken(FrameworkElement root)
    {
        var texts = Texts(root);
        var broken = new List<string>();
        broken.AddRange(TooLong(texts).Select(s => $"longer than {LongestSentence} characters ({s.Length}): \"{s}\""));
        // A profile's name stands in the list and again over its shortcut: there it names a row, and
        // is not the same thing said twice.
        var once = texts.ToList();
        foreach (var name in MainLevel(root).OfType<TextBlock>().Where(t => t.DataContext is ShortcutRowViewModel row && t.Text == row.Name))
        {
            once.Remove(name.Text);
        }

        broken.AddRange(Repeated(once).Select(t => $"said twice: \"{t}\""));
        broken.AddRange(Internals(texts).Select(t => $"an internal outside Details: \"{t}\""));
        var primary = PrimaryButtons(root);
        if (primary.Count > 1) broken.Add($"{primary.Count} primary buttons: {string.Join(", ", primary.Select(b => b.Content))}");
        return broken;
    }

    /// <summary>
    /// Every text shown under <paramref name="root"/>, Details included, whose colour has less
    /// than 4.5 to 1 against what it is drawn on: the nearest background below it that is not
    /// transparent. Texts of a control that is switched off are left out, as WCAG leaves them out.
    /// </summary>
    public static List<string> Faint(FrameworkElement root)
    {
        var faint = new List<string>();
        foreach (var text in Everything(root).OfType<TextBlock>())
        {
            if (!text.IsEnabled || text.Text.Trim().Length == 0 || text.Foreground is not SolidColorBrush ink) continue;
            var back = BackgroundOf(text);
            if (back is null) continue;
            var ratio = Themes.Theme.Contrast(ink.Color, back.Value);
            if (ratio < Themes.Theme.TextContrast) faint.Add($"\"{Short(text.Text)}\" at {ratio:0.0} to 1");
        }

        return faint;
    }

    private static string Short(string text) => text.Length > 50 ? text[..50] + "…" : text;

    private static IEnumerable<DependencyObject> Everything(DependencyObject root)
    {
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is UIElement { Visibility: not Visibility.Visible }) continue;
            yield return child;
            foreach (var below in Everything(child)) yield return below;
        }
    }

    private static Color? BackgroundOf(DependencyObject element)
    {
        for (var at = VisualTreeHelper.GetParent(element); at is not null; at = VisualTreeHelper.GetParent(at))
        {
            var brush = at switch
            {
                Border border => border.Background,
                Panel panel => panel.Background,
                Control control => control.Background,
                _ => null,
            };
            if (brush is SolidColorBrush { Color.A: 255 } solid) return solid.Color;
        }

        return null;
    }

    [GeneratedRegex(@"(?<=[.!?])\s+")]
    private static partial Regex SentenceEnd();

    [GeneratedRegex(
        @"\b[a-z]+_[a-z_]+\b|\b0x[0-9A-Fa-f]+\b|\b(D0|D3|D3cold|RTD3|NVAPI|NVML|ADLX|IGCL|WMI|VBIOS|JSON|romOverride\w*)\b|" +
        @"\d\s?(mW|mV|kHz)\b|m°C|\d+\.\d+\s?(W|°C)\b")]
    private static partial Regex Internal();
}
