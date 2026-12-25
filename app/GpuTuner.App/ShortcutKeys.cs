using System.Windows.Input;

namespace GpuTuner.App;

/// <summary>
/// The keys a shortcut may have, and how they are written. The same rules as
/// <c>crates/gt-overlay/src/keys.rs</c>, which says why: Ctrl+Shift or Alt+Shift with a letter, a
/// digit or a function key; Ctrl+Alt, with or without Shift, with a function key; F13 to F24 by
/// themselves; never F12 and never the Windows key.
/// </summary>
public static class ShortcutKeys
{
    /// <summary>Whether a key only goes with others.</summary>
    public static bool IsHeld(Key key) => key is Key.LeftCtrl or Key.RightCtrl or Key.LeftShift or Key.RightShift
        or Key.LeftAlt or Key.RightAlt or Key.LWin or Key.RWin;

    /// <summary>The shortcut, for example "Ctrl+Shift+1"; null for keys that are not accepted.</summary>
    public static string? Of(ModifierKeys with, Key key)
    {
        var (name, function) = key switch
        {
            >= Key.A and <= Key.Z => (key.ToString(), 0),
            >= Key.D0 and <= Key.D9 => ((key - Key.D0).ToString(System.Globalization.CultureInfo.InvariantCulture), 0),
            >= Key.F1 and <= Key.F24 => (key.ToString(), key - Key.F1 + 1),
            _ => (null, 0),
        };
        if (name is null || function == 12) return null;
        var (before, accepted) = with switch
        {
            ModifierKeys.Control | ModifierKeys.Shift => ("Ctrl+Shift+", true),
            ModifierKeys.Alt | ModifierKeys.Shift => ("Alt+Shift+", true),
            ModifierKeys.Control | ModifierKeys.Alt => ("Ctrl+Alt+", function > 0),
            ModifierKeys.Control | ModifierKeys.Alt | ModifierKeys.Shift => ("Ctrl+Alt+Shift+", function > 0),
            ModifierKeys.None => (string.Empty, function >= 13),
            _ => (string.Empty, false),
        };
        return accepted ? before + name : null;
    }
}
