using System.Windows.Media;
using GpuTuner.App.Themes;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Every text colour of the two palettes against every surface it can be drawn on, at WCAG's
/// 4.5 to 1 (<see cref="Theme.TextContrast"/>); the accent worked out for a sweep of accents
/// people choose; and the contrast theme's palette, which has every key and takes Windows' own
/// colours. Only the palettes are built: nothing is shown and no setting is read or written.
/// </summary>
public sealed class ThemeContrastTests
{
    /// <summary>Everything text is drawn on: the window, the sidebar, cards, controls, a selected row and the bars.</summary>
    private static readonly string[] Surfaces =
    [
        "WindowBrush", "SidebarBrush", "SurfaceBrush", "RaisedBrush", "SelectedBrush",
        "ControlBrush", "ControlHoverBrush", "ControlPressedBrush", "CautionBackBrush", "ProblemBackBrush", "InfoBackBrush",
    ];

    /// <summary>Text of the page and of controls: on every surface.</summary>
    private static readonly string[] Texts = ["TextBrush", "MutedTextBrush"];

    /// <summary>
    /// The colours of a state's word and icon, and the accent as text: on the page's surfaces and
    /// on the selected row (never on a control's fill; a bar's own back is checked on its own).
    /// </summary>
    private static readonly string[] StateTexts = ["CautionBrush", "ProblemBrush", "InfoBrush", "AccentBrush"];

    private static readonly string[] PageSurfaces = ["WindowBrush", "SidebarBrush", "SurfaceBrush", "RaisedBrush", "SelectedBrush"];

    private static Color Of(System.Windows.ResourceDictionary palette, string key) =>
        ((SolidColorBrush)palette[key]).Color;

    private static Task<List<string>> TooFaint(ThemeChoice choice) => WpfHost.Ui.Run(() =>
    {
        var palette = Theme.Palette(choice);
        var faint = new List<string>();

        void Check(string text, string surface)
        {
            var ratio = Theme.Contrast(Of(palette, text), Of(palette, surface));
            if (ratio < Theme.TextContrast) faint.Add($"{text} on {surface}: {ratio:0.00}");
        }

        foreach (var text in Texts)
        {
            foreach (var surface in Surfaces) Check(text, surface);
        }

        foreach (var text in StateTexts)
        {
            foreach (var surface in PageSurfaces) Check(text, surface);
        }

        Check("CautionBrush", "CautionBackBrush");
        Check("ProblemBrush", "ProblemBackBrush");
        Check("InfoBrush", "InfoBackBrush");
        Check("SelectedTextBrush", "SelectedBrush");
        Check("OnAccentBrush", "AccentFillBrush");
        Check("OnAccentBrush", "AccentFillHoverBrush");
        Check("OnAccentBrush", "AccentFillPressedBrush");
        return faint;
    });

    public static TheoryData<string, string> Accents() => new()
    {
        // Windows' default blue, and accents from Windows' own choice of colours across the wheel,
        // from the palest to the darkest.
        { "Light", "#0078D4" }, { "Dark", "#0078D4" },
        { "Light", "#FFB900" }, { "Dark", "#FFB900" },
        { "Light", "#E81123" }, { "Dark", "#E81123" },
        { "Light", "#00CC6A" }, { "Dark", "#00CC6A" },
        { "Light", "#881798" }, { "Dark", "#881798" },
        { "Light", "#2D7D9A" }, { "Dark", "#2D7D9A" },
        { "Light", "#FFFFFF" }, { "Dark", "#FFFFFF" },
        { "Light", "#000000" }, { "Dark", "#000000" },
        { "Light", "#767676" }, { "Dark", "#767676" },
    };

    [Theory]
    [MemberData(nameof(Accents))]
    public async Task EveryTextHasFourAndAHalfToOneOnEverySurfaceItIsDrawnOnWhateverTheAccent(string mode, string accent)
    {
        var choice = new ThemeChoice(Enum.Parse<ThemeMode>(mode), (Color)ColorConverter.ConvertFromString(accent), HighContrast: false);
        var faint = await TooFaint(choice);
        Assert.True(faint.Count == 0, $"{mode}, accent {accent}: {string.Join("; ", faint)}");
    }

    [Fact]
    public async Task EveryPaletteHasEveryKeyAndTheContrastThemeTakesWindowsOwnColours()
    {
        var (missing, window, text, highlight) = await WpfHost.Ui.Run(() =>
        {
            var missing = new List<string>();
            foreach (var choice in new[]
                     {
                         new ThemeChoice(ThemeMode.Light, Theme.FallbackAccent, false),
                         new ThemeChoice(ThemeMode.Dark, Theme.FallbackAccent, false),
                         new ThemeChoice(ThemeMode.Dark, Theme.FallbackAccent, true),
                     })
            {
                var palette = Theme.Palette(choice);
                missing.AddRange(Theme.PaletteKeys.Where(k => palette[k] is not SolidColorBrush).Select(k => $"{choice}: {k}"));
                if (palette["UiFont"] is not FontFamily || palette["IconFont"] is not FontFamily) missing.Add($"{choice}: the fonts");
            }

            var contrast = Theme.Palette(new ThemeChoice(ThemeMode.Dark, Colors.Orange, HighContrast: true));
            return (missing, Of(contrast, "WindowBrush"), Of(contrast, "TextBrush"), Of(contrast, "AccentFillBrush"));
        });

        Assert.Empty(missing);
        // In a contrast theme the mode and the accent do not count: the system's colours do.
        Assert.Equal(System.Windows.SystemColors.WindowColor, window);
        Assert.Equal(System.Windows.SystemColors.WindowTextColor, text);
        Assert.Equal(System.Windows.SystemColors.HighlightColor, highlight);
    }

    [Fact]
    public void TheContrastIsWcagsRatio()
    {
        Assert.Equal(21, Theme.Contrast(Colors.Black, Colors.White), 3);
        Assert.Equal(1, Theme.Contrast(Colors.Gray, Colors.Gray), 3);
        // #767676 on white is the well-known edge: just over 4.5.
        Assert.InRange(Theme.Contrast(Color.FromRgb(0x76, 0x76, 0x76), Colors.White), 4.5, 4.6);
    }
}
