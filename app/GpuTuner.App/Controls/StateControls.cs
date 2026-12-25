using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;

namespace GpuTuner.App.Controls;

/// <summary>
/// The four looks a state may have, and no more (the design's rule 6). Each is a word, an icon
/// and a colour together; colour alone never carries one.
/// </summary>
public enum StateKind
{
    /// <summary>Nothing to do: no colour, or the accent.</summary>
    Fine,

    /// <summary>Worth a look: amber.</summary>
    Attention,

    /// <summary>Something is wrong: red.</summary>
    Problem,

    /// <summary>Worth knowing: neutral.</summary>
    Information,
}

/// <summary>The icon of each look, from Segoe Fluent Icons (the same code points in Segoe MDL2 Assets).</summary>
public static class StateGlyphs
{
    public const string Fine = "";        // CheckMark
    public const string Attention = "";   // Warning
    public const string Problem = "";     // ErrorBadge
    public const string Information = ""; // Info

    public static string Of(StateKind kind) => kind switch
    {
        StateKind.Fine => Fine,
        StateKind.Attention => Attention,
        StateKind.Problem => Problem,
        _ => Information,
    };
}

/// <summary>
/// A bar that says one state in one line: its icon, its word in bold, and the message, on the
/// look's fill; anything put in as content (a button that leads to the page where it is dealt
/// with) stands at its end. The look is in Themes/Shared.xaml. A screen reader hears the word
/// and the message.
/// </summary>
public class InfoBar : ContentControl
{
    public static readonly DependencyProperty KindProperty = DependencyProperty.Register(
        nameof(Kind), typeof(StateKind), typeof(InfoBar), new PropertyMetadata(StateKind.Information, OnChanged));

    public static readonly DependencyProperty TitleProperty = DependencyProperty.Register(
        nameof(Title), typeof(string), typeof(InfoBar), new PropertyMetadata(string.Empty, OnChanged));

    public static readonly DependencyProperty MessageProperty = DependencyProperty.Register(
        nameof(Message), typeof(string), typeof(InfoBar), new PropertyMetadata(string.Empty, OnChanged));

    public static readonly DependencyProperty GlyphProperty = DependencyProperty.Register(
        nameof(Glyph), typeof(string), typeof(InfoBar), new PropertyMetadata(StateGlyphs.Information));

    public InfoBar()
    {
        Focusable = false;
        IsTabStop = false;
    }

    public StateKind Kind { get => (StateKind)GetValue(KindProperty); set => SetValue(KindProperty, value); }

    /// <summary>The state's word, in bold: "Attention", "Problem", or one that says more.</summary>
    public string Title { get => (string)GetValue(TitleProperty); set => SetValue(TitleProperty, value); }

    /// <summary>One line, at most about 110 characters.</summary>
    public string Message { get => (string)GetValue(MessageProperty); set => SetValue(MessageProperty, value); }

    /// <summary>The look's icon; follows <see cref="Kind"/>.</summary>
    public string Glyph { get => (string)GetValue(GlyphProperty); private set => SetValue(GlyphProperty, value); }

    private static void OnChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var bar = (InfoBar)d;
        bar.Glyph = StateGlyphs.Of(bar.Kind);
        AutomationProperties.SetName(bar, string.IsNullOrEmpty(bar.Message) ? bar.Title : bar.Title + ": " + bar.Message);
    }
}

/// <summary>A small pill with a state's icon and its one or two words, in the look of its kind.</summary>
public class StateBadge : Control
{
    public static readonly DependencyProperty KindProperty = DependencyProperty.Register(
        nameof(Kind), typeof(StateKind), typeof(StateBadge), new PropertyMetadata(StateKind.Information, OnChanged));

    public static readonly DependencyProperty TextProperty = DependencyProperty.Register(
        nameof(Text), typeof(string), typeof(StateBadge), new PropertyMetadata(string.Empty, OnChanged));

    public static readonly DependencyProperty GlyphProperty = DependencyProperty.Register(
        nameof(Glyph), typeof(string), typeof(StateBadge), new PropertyMetadata(StateGlyphs.Information));

    public StateBadge()
    {
        Focusable = false;
        IsTabStop = false;
    }

    public StateKind Kind { get => (StateKind)GetValue(KindProperty); set => SetValue(KindProperty, value); }

    public string Text { get => (string)GetValue(TextProperty); set => SetValue(TextProperty, value); }

    public string Glyph { get => (string)GetValue(GlyphProperty); private set => SetValue(GlyphProperty, value); }

    private static void OnChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var badge = (StateBadge)d;
        badge.Glyph = StateGlyphs.Of(badge.Kind);
        AutomationProperties.SetName(badge, badge.Text);
    }
}

/// <summary>A reading as a tile: its label, the number large, and one caption under it.</summary>
public class ReadingTile : Control
{
    public static readonly DependencyProperty LabelProperty = DependencyProperty.Register(
        nameof(Label), typeof(string), typeof(ReadingTile), new PropertyMetadata(string.Empty, OnChanged));

    public static readonly DependencyProperty ValueProperty = DependencyProperty.Register(
        nameof(Value), typeof(string), typeof(ReadingTile), new PropertyMetadata(string.Empty, OnChanged));

    public static readonly DependencyProperty CaptionProperty = DependencyProperty.Register(
        nameof(Caption), typeof(string), typeof(ReadingTile), new PropertyMetadata(string.Empty, OnChanged));

    public static readonly DependencyProperty IsLinkProperty = DependencyProperty.Register(
        nameof(IsLink), typeof(bool), typeof(ReadingTile), new PropertyMetadata(false));

    public ReadingTile()
    {
        Focusable = false;
        IsTabStop = false;
    }

    public string Label { get => (string)GetValue(LabelProperty); set => SetValue(LabelProperty, value); }

    public string Value { get => (string)GetValue(ValueProperty); set => SetValue(ValueProperty, value); }

    public string Caption { get => (string)GetValue(CaptionProperty); set => SetValue(CaptionProperty, value); }

    /// <summary>True for a tile a click on which leads to the reading's past: it answers the pointer.</summary>
    public bool IsLink { get => (bool)GetValue(IsLinkProperty); set => SetValue(IsLinkProperty, value); }

    private static void OnChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var tile = (ReadingTile)d;
        var caption = string.IsNullOrEmpty(tile.Caption) ? string.Empty : ", " + tile.Caption;
        AutomationProperties.SetName(tile, $"{tile.Label}: {tile.Value}{caption}");
    }
}
