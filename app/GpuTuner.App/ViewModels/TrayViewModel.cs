using System.Collections.ObjectModel;
using System.Windows.Input;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One line of the card: a profile, or "Not tuned", and its shortcut.</summary>
public sealed class ShortcutRowViewModel : ObservableObject
{
    private string _name;
    private string _keys = string.Empty;
    private string _note = string.Empty;
    private bool _isWaiting;

    internal ShortcutRowViewModel(string? profile, string name) => (Profile, _name) = (profile, name);

    /// <summary>The profile's id; null for "Not tuned".</summary>
    internal string? Profile { get; }

    public string Name { get => _name; internal set { if (Set(ref _name, value)) RaiseLabels(); } }

    /// <summary>The shortcut; empty for none.</summary>
    public string Keys { get => _keys; internal set { if (Set(ref _keys, value)) Changed(); } }

    /// <summary>True while the box takes the next keys that are pressed.</summary>
    public bool IsWaiting { get => _isWaiting; internal set { if (Set(ref _isWaiting, value)) Changed(); } }

    /// <summary>What the box shows.</summary>
    public string Text => _isWaiting ? TrayViewModel.WaitingText : _keys.Length > 0 ? _keys : TrayViewModel.NoneText;

    /// <summary>True while that is not a shortcut.</summary>
    public bool IsEmpty => _isWaiting || _keys.Length == 0;

    public bool CanClear => !IsEmpty;

    /// <summary>Why the keys pressed were not taken, or do not work; empty otherwise.</summary>
    public string Note { get => _note; internal set { if (Set(ref _note, value)) Raise(nameof(HasNote)); } }

    public bool HasNote => _note.Length > 0;

    /// <summary>What a screen reader calls the box.</summary>
    public string BoxLabel => $"Shortcut for {_name}, {Text}";

    public string ClearLabel => $"Remove the shortcut for {_name}";

    private void Changed()
    {
        Raise(nameof(Text));
        Raise(nameof(IsEmpty));
        Raise(nameof(CanClear));
        RaiseLabels();
    }

    private void RaiseLabels()
    {
        Raise(nameof(BoxLabel));
        Raise(nameof(ClearLabel));
    }
}

/// <summary>
/// The card "Tray icon and shortcuts" on the Profiles page (docs/ARCHITECTURE.md, "The tray icon
/// and profile shortcuts"): one switch, and with it on a shortcut for each kept profile and for
/// "Not tuned". Every choice is written to the user's own file at once (<see cref="TraySettings"/>),
/// where the program in the background finds it, also from a window that runs as administrator, as
/// on the Overlay page.
/// </summary>
public sealed class TrayViewModel : ObservableObject
{
    public const string SwitchName = "Tray icon and shortcuts";

    public const string NotTunedName = "Not tuned";

    public const string WaitingText = "Press keys";

    public const string NoneText = "None";

    public const string TakenText = "Another program uses it.";

    public const string OverlayUsesText = "The overlay uses it.";

    public const string NotAcceptedText = "Press Ctrl+Shift with a key.";

    public const string DebuggerText = "F12 cannot be used.";

    public const string ElevatedText = "Open GPUTuner normally to change this.";

    public const string NotSavedText = "The choice could not be saved.";

    public const string NotRunningText = "It is not running. Switch it off and on again.";

    public const string NotWithWindowsText = "It will not start with Windows, only with this window.";

    private readonly IOverlayProgram _program;
    private readonly string _folder;
    private readonly Func<bool> _hasUserRights;
    private readonly Func<bool> _mayTune;
    private readonly Func<DateTime> _now;
    private TraySettings _settings = new();
    private TrayState _state = new();
    private IReadOnlyList<Profile>? _profiles;
    private DateTime _started = DateTime.MinValue;
    private bool _notSaved;
    private bool _notStarted;
    private bool _notWithWindows;
    private string _problem = string.Empty;

    /// <param name="program">The program in the background, or a test's.</param>
    /// <param name="folder">The folder of the user's own files.</param>
    /// <param name="hasUserRights">Whether the user's own files and programs are within reach.</param>
    /// <param name="mayTune">Whether this account may apply a profile.</param>
    /// <param name="now">The time, for tests.</param>
    public TrayViewModel(
        IOverlayProgram program, string folder, Func<bool> hasUserRights, Func<bool> mayTune, Func<DateTime>? now = null)
    {
        (_program, _folder, _hasUserRights, _mayTune) = (program, folder, hasUserRights, mayTune);
        _now = now ?? (() => DateTime.UtcNow);
    }

    /// <summary>Whether there is a card: only where the program is installed beside this window.</summary>
    public bool IsListed => _program.IsThere;

    public bool CanChange => _hasUserRights();

    /// <summary>A window that runs as administrator under another account than the desktop's.</summary>
    public bool IsOutOfReach => !CanChange;

    public bool IsOn => _settings.Enabled;

    /// <summary>The kept profiles of the selected GPU's model, then "Not tuned".</summary>
    public ObservableCollection<ShortcutRowViewModel> Rows { get; } = [];

    public bool ShowsRows => IsOn && Rows.Count > 0;

    /// <summary>What keeps it from working, in a few words; empty otherwise.</summary>
    public string Problem { get => _problem; private set { if (Set(ref _problem, value)) Raise(nameof(HasProblem)); } }

    public bool HasProblem => _problem.Length > 0;

    /// <summary>
    /// Once, as the window opens: reads the choices, and starts the program when it is to run and
    /// does not. With the overlay on, the Overlay page has started it already.
    /// </summary>
    public void Begin()
    {
        if (!IsListed || !CanChange) return;
        _settings = TraySettings.Load(_folder);
        if (IsOn && !OverlaySettings.Load(_folder).Enabled && !_program.IsRunning) Start();
        Look();
        Show();
    }

    /// <summary>Every two seconds while the page is shown: what the program says of itself.</summary>
    public void Look()
    {
        if (!IsListed || !CanChange) return;
        _state = TrayState.Load(_folder);
        if (IsOn && _now() - _started > OverlayViewModel.StartTime) _notStarted = !_program.IsRunning;
        ShowProblems();
    }

    /// <summary>The switch was pressed.</summary>
    public void Switch()
    {
        var on = !IsOn;
        Leave();
        if (!Change(_settings with { Enabled = on })) return;
        // Off: the program reads it, and ends by itself unless the overlay is on.
        _notStarted = false;
        var runs = on || OverlaySettings.Load(_folder).Enabled;
        _notWithWindows = !_program.StartWithWindows(runs) && on;
        if (on) Start();
        ShowProblems();
    }

    /// <summary>
    /// The profiles as the page lists them now: <paramref name="listed"/>, of
    /// <paramref name="all"/> there are.
    /// </summary>
    internal void ShowProfiles(IReadOnlyList<Profile> all, IReadOnlyList<Profile> listed)
    {
        _profiles = all;
        var kept = _mayTune() ? listed.Where(p => p.State == ProfileState.Kept).ToList() : null;
        string?[] ids = kept is null ? [] : [.. kept.Select(p => p.Id), null];
        if (!ids.SequenceEqual(Rows.Select(row => row.Profile), StringComparer.Ordinal))
        {
            Leave();
            var known = Rows.ToList();
            Rows.Clear();
            foreach (var id in ids)
            {
                Rows.Add(known.Find(row => row.Profile == id) ?? new ShortcutRowViewModel(id, NotTunedName));
            }

            Raise(nameof(ShowsRows));
        }

        foreach (var profile in kept ?? []) Rows.First(row => row.Profile == profile.Id).Name = profile.Name;
        ShowKeys();
    }

    /// <summary>The box was clicked: it takes the next keys, and the program lets go of its own meanwhile.</summary>
    public void Wait(ShortcutRowViewModel row)
    {
        if (!CanChange || row.IsWaiting) return;
        Leave();
        row.Note = string.Empty;
        row.IsWaiting = true;
        _program.PauseShortcuts(true);
    }

    /// <summary>The box lost the focus, or was left with Esc: nothing changes.</summary>
    public void Leave()
    {
        if (Rows.FirstOrDefault(row => row.IsWaiting) is not { } waiting) return;
        waiting.IsWaiting = false;
        _program.PauseShortcuts(false);
        ShowProblems();
    }

    /// <summary>Keys were pressed while <paramref name="row"/> waits.</summary>
    public void Press(ShortcutRowViewModel row, ModifierKeys with, Key key)
    {
        if (!row.IsWaiting || ShortcutKeys.IsHeld(key)) return;
        if (with == ModifierKeys.None && key is Key.Delete or Key.Back)
        {
            Clear(row);
            return;
        }

        var keys = ShortcutKeys.Of(with, key);
        var refusal = key == Key.F12 ? DebuggerText : keys is null ? NotAcceptedText : UserOf(keys, row);
        if (refusal is not null)
        {
            row.Note = refusal;
            return;
        }

        Set(row, keys);
        Leave();
    }

    /// <summary>Takes the shortcut away.</summary>
    public void Clear(ShortcutRowViewModel row)
    {
        Set(row, null);
        Leave();
    }

    /// <summary>Who has these keys already, in a sentence; null when nobody of this app's has.</summary>
    private string? UserOf(string keys, ShortcutRowViewModel but)
    {
        if (OverlayViewModel.TextOf(OverlaySettings.Load(_folder).Shortcut) == keys) return OverlayUsesText;
        if (but.Profile is not null && _settings.NotTuned == keys) return $"{NotTunedName} uses it.";
        var other = There(_settings.Shortcuts).FirstOrDefault(s => s.Keys == keys && s.Profile != but.Profile);
        return other is null ? null : $"{_profiles?.FirstOrDefault(p => p.Id == other.Profile)?.Name ?? "Another profile"} uses it.";
    }

    /// <summary>The shortcuts whose profile has not been deleted.</summary>
    private IEnumerable<TrayShortcut> There(IEnumerable<TrayShortcut> shortcuts) =>
        shortcuts.Where(s => _profiles is null || _profiles.Any(p => p.Id == s.Profile));

    private void Set(ShortcutRowViewModel row, string? keys)
    {
        if (row.Profile is not { } profile)
        {
            Change(_settings with { NotTuned = keys });
            return;
        }

        var others = There(_settings.Shortcuts).Where(s => s.Profile != profile);
        Change(_settings with { Shortcuts = keys is null ? [.. others] : [.. others, new(profile, keys)] });
    }

    private void Start()
    {
        _started = _now();
        _notStarted = !_program.Start();
    }

    /// <summary>Writes the choices; what could not be written is not chosen.</summary>
    private bool Change(TraySettings settings)
    {
        if (!CanChange) return false;
        _notSaved = !settings.Save(_folder);
        if (!_notSaved) _settings = settings;
        Show();
        return !_notSaved;
    }

    private void Show()
    {
        Raise(nameof(IsOn));
        Raise(nameof(ShowsRows));
        ShowKeys();
    }

    private void ShowKeys()
    {
        foreach (var row in Rows)
        {
            row.Keys = (row.Profile is { } id ? _settings.Shortcuts.FirstOrDefault(s => s.Profile == id)?.Keys : _settings.NotTuned)
                ?? string.Empty;
        }

        ShowProblems();
    }

    private void ShowProblems()
    {
        foreach (var row in Rows.Where(row => !row.IsWaiting))
        {
            row.Note = row.Keys.Length > 0 && _state.Taken?.Contains(row.Keys) == true ? TakenText : string.Empty;
        }

        Problem = _notSaved ? NotSavedText
            : !IsOn ? string.Empty
            : _notStarted ? NotRunningText
            : _notWithWindows ? NotWithWindowsText
            : string.Empty;
    }
}
