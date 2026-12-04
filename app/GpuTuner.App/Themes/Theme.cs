using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using Microsoft.Win32;

namespace GpuTuner.App.Themes;

/// <summary>Light or dark, as the user's Windows setting for apps says.</summary>
public enum ThemeMode
{
    Light,
    Dark,
}

/// <summary>
/// What the window is painted with: the mode, the accent colour, and whether Windows is in a
/// contrast theme (then the system's own colours are used and the other two do not count).
/// </summary>
public sealed record ThemeChoice(ThemeMode Mode, Color Accent, bool HighContrast)
{
    public bool IsDark => !HighContrast && Mode == ThemeMode.Dark;
}

/// <summary>
/// The window's theme: one of the two palettes (Themes/Light.xaml, Themes/Dark.xaml), or the
/// system's colours in a contrast theme, with the accent's brushes worked out here, merged in
/// front of the shared styles (Themes/Shared.xaml). Every style takes its colours as
/// DynamicResource, so <see cref="Apply"/> repaints everything that is open.
/// </summary>
/// <remarks>
/// What this relies on (Microsoft Learn):
/// <list type="bullet">
/// <item>The accent: <see cref="SystemParameters.WindowGlassColor"/>, the colour of the
/// window frame that Windows takes from the accent.
/// https://learn.microsoft.com/en-us/dotnet/api/system.windows.systemparameters.windowglasscolor</item>
/// <item>A contrast theme: <see cref="SystemParameters.HighContrast"/>, and the system's
/// colours in <see cref="SystemColors"/>; both change while the window runs, which
/// <see cref="SystemParameters.StaticPropertyChanged"/> reports.
/// https://learn.microsoft.com/en-us/dotnet/api/system.windows.systemparameters.highcontrast
/// https://learn.microsoft.com/en-us/dotnet/api/system.windows.systemparameters.staticpropertychanged</item>
/// <item>A change of the mode: WM_SETTINGCHANGE is sent to every top-level window when a
/// system setting changes; the window reads the setting again on it.
/// https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-settingchange
/// https://learn.microsoft.com/en-us/dotnet/api/system.windows.interop.hwndsource.addhook</item>
/// <item>The title bar: DWMWA_USE_IMMERSIVE_DARK_MODE (20) of DwmSetWindowAttribute, "supported
/// starting with Windows 11 Build 22000"; on an older Windows the call fails and the title bar
/// stays as Windows draws it.
/// https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
/// https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmsetwindowattribute</item>
/// <item>Light or dark: Windows' guide to light and dark apps describes the user's choice of
/// "app mode" (https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/ui/apply-windows-themes);
/// a WPF app on .NET 8 has no documented call that returns it, so the window reads the value
/// "AppsUseLightTheme" under HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize,
/// where Windows keeps that choice (0 is dark). It only reads it; light where it is missing.</item>
/// </list>
/// The contrast rule is WCAG's: relative luminance and the ratio (L1 + 0.05) / (L2 + 0.05).
/// </remarks>
public static class Theme
{
    /// <summary>The accent when the system's cannot be read: Windows' own default blue.</summary>
    public static readonly Color FallbackAccent = Color.FromRgb(0x00, 0x78, 0xD4);

    /// <summary>The least contrast of text against what it is drawn on.</summary>
    public const double TextContrast = 4.5;

    /// <summary>Marks the palette among the application's dictionaries, with the choice it was made for.</summary>
    internal const string PaletteMark = "ThemePalette";

    /// <summary>The keys every palette has, in each mode and in a contrast theme.</summary>
    public static readonly string[] PaletteKeys =
    [
        "WindowBrush", "SidebarBrush", "SurfaceBrush", "RaisedBrush", "SelectedBrush",
        "ControlBrush", "ControlHoverBrush", "ControlPressedBrush", "ControlBorderBrush", "StrongBorderBrush",
        "BorderBrush", "TextBrush", "MutedTextBrush", "DisabledTextBrush", "SelectedTextBrush", "FocusBrush",
        "CautionBrush", "CautionBackBrush", "ProblemBrush", "ProblemBackBrush",
        "InfoBrush", "InfoBackBrush",
        "AccentBrush", "AccentFillBrush", "AccentFillHoverBrush", "AccentFillPressedBrush", "OnAccentBrush",
    ];

    private static bool _following;
    private static bool _titleBarsHooked;

    /// <summary>The choice painted now; null before the first <see cref="Apply"/>.</summary>
    public static ThemeChoice? Current { get; private set; }

    /// <summary>The choice the system's settings make now.</summary>
    public static ThemeChoice FromSystem() => new(ReadMode(), ReadAccent() ?? FallbackAccent, ReadHighContrast());

    /// <summary>The user's choice of light or dark for apps; light where it cannot be read.</summary>
    public static ThemeMode ReadMode()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
            return key?.GetValue("AppsUseLightTheme") is int value && value == 0 ? ThemeMode.Dark : ThemeMode.Light;
        }
        catch (Exception ex) when (ex is System.Security.SecurityException or UnauthorizedAccessException or IOException)
        {
            return ThemeMode.Light;
        }
    }

    /// <summary>The system's accent colour, opaque; null when it cannot be read.</summary>
    public static Color? ReadAccent()
    {
        try
        {
            var glass = SystemParameters.WindowGlassColor;
            if (glass.A == 0 && glass.R == 0 && glass.G == 0 && glass.B == 0) return null;
            return Color.FromRgb(glass.R, glass.G, glass.B);
        }
        // Deliberately broad: a colour that cannot be read is the fixed blue, never a failure.
        catch (Exception)
        {
            return null;
        }
    }

    private static bool ReadHighContrast()
    {
        try
        {
            return SystemParameters.HighContrast;
        }
        // Deliberately broad: as above.
        catch (Exception)
        {
            return false;
        }
    }

    /// <summary>
    /// Puts the palette for <paramref name="choice"/> in front of the other dictionaries of
    /// <paramref name="resources"/> (the application's), in place of the one before it, and
    /// sets every open window's title bar to match.
    /// </summary>
    public static void Apply(ResourceDictionary resources, ThemeChoice choice)
    {
        var palette = Palette(choice);
        var merged = resources.MergedDictionaries;
        var index = -1;
        for (var i = 0; i < merged.Count; i++)
        {
            if (merged[i].Contains(PaletteMark))
            {
                index = i;
                break;
            }
        }

        // The dictionary App.xaml names first is the palette it starts with.
        if (index < 0 && merged.Count > 0 && merged[0].Contains("WindowBrush")) index = 0;
        if (index >= 0) merged[index] = palette;
        else merged.Insert(0, palette);
        Current = choice;
        if (Application.Current is { } app)
        {
            foreach (Window window in app.Windows) SetTitleBar(window);
        }
    }

    /// <summary>The palette for <paramref name="choice"/>: every key of <see cref="PaletteKeys"/>.</summary>
    public static ResourceDictionary Palette(ThemeChoice choice)
    {
        var palette = new ResourceDictionary();
        if (choice.HighContrast)
        {
            AddSystemColours(palette);
        }
        else
        {
            var source = new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/GPUTuner;component/Themes/{(choice.IsDark ? "Dark" : "Light")}.xaml"),
            };
            palette.MergedDictionaries.Add(source);
            AddAccent(palette, source, choice);
        }

        palette["UiFont"] = UiFont;
        palette["IconFont"] = IconFont;
        palette[PaletteMark] = choice;
        return palette;
    }

    /// <summary>The text face: Segoe UI, which every Windows 10 and 11 has.</summary>
    public static FontFamily UiFont { get; } = new("Segoe UI");

    /// <summary>The icons: Segoe Fluent Icons on Windows 11, Segoe MDL2 Assets on Windows 10 (WPF falls back along the list).</summary>
    public static FontFamily IconFont { get; } = new("Segoe Fluent Icons, Segoe MDL2 Assets");

    private static SolidColorBrush Frozen(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private static Color ColourOf(ResourceDictionary palette, string key) => ((SolidColorBrush)palette[key]).Color;

    /// <summary>
    /// The accent's brushes. As text and as the mark of what is selected, the accent is made
    /// lighter (dark mode) or darker (light mode) until it has 4.5 to 1 against every surface it
    /// stands on. As the fill of the primary button it is made lighter or darker until black
    /// (dark mode) or white (light mode) on it has 4.5 to 1: whatever the accent, the button's
    /// words can be read.
    /// </summary>
    private static void AddAccent(ResourceDictionary palette, ResourceDictionary source, ThemeChoice choice)
    {
        var dark = choice.IsDark;
        var surfaces = new[] { "WindowBrush", "SidebarBrush", "SurfaceBrush", "RaisedBrush", "SelectedBrush" }
            .Select(key => ColourOf(source, key)).ToList();
        var text = Toward(choice.Accent, lighter: dark, c => surfaces.All(s => Contrast(c, s) >= TextContrast));
        var onAccent = dark ? Colors.Black : Colors.White;
        var fill = Toward(choice.Accent, lighter: dark, c => Contrast(c, onAccent) >= TextContrast);
        palette["AccentBrush"] = Frozen(text);
        palette["AccentFillBrush"] = Frozen(fill);
        palette["AccentFillHoverBrush"] = Frozen(Shift(fill, dark ? 0.06 : -0.06));
        palette["AccentFillPressedBrush"] = Frozen(Shift(fill, dark ? 0.12 : -0.12));
        palette["OnAccentBrush"] = Frozen(onAccent);
    }

    /// <summary>
    /// A contrast theme: Windows' own colours for everything. The four looks of a state keep
    /// their words and icons; their colour is the text's, as the theme asks.
    /// </summary>
    private static void AddSystemColours(ResourceDictionary palette)
    {
        var window = SystemColors.WindowColor;
        var text = SystemColors.WindowTextColor;
        foreach (var key in new[]
                 {
                     "WindowBrush", "SidebarBrush", "SurfaceBrush", "RaisedBrush", "ControlBrush", "ControlHoverBrush",
                     "ControlPressedBrush", "CautionBackBrush", "ProblemBackBrush", "InfoBackBrush",
                 })
        {
            palette[key] = Frozen(window);
        }

        foreach (var key in new[]
                 {
                     "ControlBorderBrush", "StrongBorderBrush", "BorderBrush", "TextBrush", "MutedTextBrush", "FocusBrush",
                     "CautionBrush", "ProblemBrush", "InfoBrush",
                 })
        {
            palette[key] = Frozen(text);
        }

        palette["DisabledTextBrush"] = Frozen(SystemColors.GrayTextColor);
        palette["SelectedBrush"] = Frozen(SystemColors.HighlightColor);
        palette["SelectedTextBrush"] = Frozen(SystemColors.HighlightTextColor);
        palette["AccentBrush"] = Frozen(SystemColors.HotTrackColor);
        palette["AccentFillBrush"] = Frozen(SystemColors.HighlightColor);
        palette["AccentFillHoverBrush"] = Frozen(SystemColors.HighlightColor);
        palette["AccentFillPressedBrush"] = Frozen(SystemColors.HighlightColor);
        palette["OnAccentBrush"] = Frozen(SystemColors.HighlightTextColor);
    }

    // The colour arithmetic.

    /// <summary>WCAG's relative luminance of an sRGB colour.</summary>
    public static double Luminance(Color colour)
    {
        static double Channel(byte value)
        {
            var c = value / 255.0;
            return c <= 0.03928 ? c / 12.92 : Math.Pow((c + 0.055) / 1.055, 2.4);
        }

        return 0.2126 * Channel(colour.R) + 0.7152 * Channel(colour.G) + 0.0722 * Channel(colour.B);
    }

    /// <summary>WCAG's contrast ratio of two colours, from 1 to 21.</summary>
    public static double Contrast(Color a, Color b)
    {
        var (la, lb) = (Luminance(a), Luminance(b));
        return (Math.Max(la, lb) + 0.05) / (Math.Min(la, lb) + 0.05);
    }

    /// <summary>
    /// <paramref name="start"/> made lighter or darker in steps of its HSL lightness until
    /// <paramref name="good"/> holds; white or black when no step does.
    /// </summary>
    internal static Color Toward(Color start, bool lighter, Func<Color, bool> good)
    {
        var (h, s, l) = ToHsl(start);
        for (var step = 0; step <= 100; step++)
        {
            var candidate = FromHsl(h, s, Math.Clamp(l + (lighter ? step : -step) / 100.0, 0, 1));
            if (good(candidate)) return candidate;
        }

        return lighter ? Colors.White : Colors.Black;
    }

    /// <summary><paramref name="colour"/> with its HSL lightness moved by <paramref name="by"/>.</summary>
    internal static Color Shift(Color colour, double by)
    {
        var (h, s, l) = ToHsl(colour);
        return FromHsl(h, s, Math.Clamp(l + by, 0, 1));
    }

    private static (double H, double S, double L) ToHsl(Color c)
    {
        double r = c.R / 255.0, g = c.G / 255.0, b = c.B / 255.0;
        var max = Math.Max(r, Math.Max(g, b));
        var min = Math.Min(r, Math.Min(g, b));
        var l = (max + min) / 2;
        if (max - min < 1e-9) return (0, 0, l);
        var d = max - min;
        var s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
        var h = max == r ? (g - b) / d + (g < b ? 6 : 0)
            : max == g ? (b - r) / d + 2
            : (r - g) / d + 4;
        return (h / 6, s, l);
    }

    private static Color FromHsl(double h, double s, double l)
    {
        if (s < 1e-9)
        {
            var grey = (byte)Math.Round(l * 255);
            return Color.FromRgb(grey, grey, grey);
        }

        var q = l < 0.5 ? l * (1 + s) : l + s - l * s;
        var p = 2 * l - q;

        static double Hue(double p, double q, double t)
        {
            if (t < 0) t += 1;
            if (t > 1) t -= 1;
            if (t < 1.0 / 6) return p + (q - p) * 6 * t;
            if (t < 1.0 / 2) return q;
            if (t < 2.0 / 3) return p + (q - p) * (2.0 / 3 - t) * 6;
            return p;
        }

        return Color.FromRgb(
            (byte)Math.Round(Hue(p, q, h + 1.0 / 3) * 255),
            (byte)Math.Round(Hue(p, q, h) * 255),
            (byte)Math.Round(Hue(p, q, h - 1.0 / 3) * 255));
    }

    // Following the system while the window is open.

    /// <summary>
    /// Has the theme follow the system for as long as <paramref name="main"/> is open: the mode,
    /// the accent and a contrast theme, each read again whenever Windows says a setting changed.
    /// Every window's title bar follows the mode from the moment it is loaded.
    /// </summary>
    public static void Follow(Window main)
    {
        HookTitleBars();
        if (_following) return;
        _following = true;
        SystemParameters.StaticPropertyChanged += OnSystemParameterChanged;
        main.SourceInitialized += (_, _) =>
        {
            if (PresentationSource.FromVisual(main) is HwndSource source) source.AddHook(OnMessage);
        };
        main.Closed += (_, _) =>
        {
            SystemParameters.StaticPropertyChanged -= OnSystemParameterChanged;
            _following = false;
        };
    }

    /// <summary>Sets the title bar of every window to the mode once it is loaded.</summary>
    public static void HookTitleBars()
    {
        if (_titleBarsHooked) return;
        _titleBarsHooked = true;
        EventManager.RegisterClassHandler(typeof(Window), FrameworkElement.LoadedEvent,
            new RoutedEventHandler((sender, _) => SetTitleBar((Window)sender)));
    }

    private const int WmSettingChange = 0x001A;
    private const int WmSysColorChange = 0x0015;
    private const int WmThemeChanged = 0x031A;
    private const int WmDwmColorizationColorChanged = 0x0320;

    private static IntPtr OnMessage(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (message is WmSettingChange or WmSysColorChange or WmThemeChanged or WmDwmColorizationColorChanged)
        {
            // Posted: the system's parameters are read after WPF has taken the change itself.
            Application.Current?.Dispatcher.BeginInvoke(Refresh);
        }

        return IntPtr.Zero;
    }

    private static void OnSystemParameterChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(SystemParameters.HighContrast) or nameof(SystemParameters.WindowGlassColor))
        {
            Application.Current?.Dispatcher.BeginInvoke(Refresh);
        }
    }

    /// <summary>Reads the system again and repaints when anything differs.</summary>
    public static void Refresh()
    {
        if (Application.Current is not { } app) return;
        var next = FromSystem();
        if (next == Current) return;
        Apply(app.Resources, next);
    }

    private const int DwmUseImmersiveDarkMode = 20;

    [DllImport("dwmapi.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);

    /// <summary>Dark title bar in dark mode, Windows' own otherwise. Does nothing for a window that has no handle yet.</summary>
    public static void SetTitleBar(Window window)
    {
        var hwnd = new WindowInteropHelper(window).Handle;
        if (hwnd == IntPtr.Zero) return;
        var dark = Current?.IsDark == true ? 1 : 0;
        try
        {
            // An older Windows answers with an error and leaves the title bar as it is.
            _ = DwmSetWindowAttribute(hwnd, DwmUseImmersiveDarkMode, ref dark, sizeof(int));
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException)
        {
        }
    }
}
