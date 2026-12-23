namespace GpuTuner.App.ViewModels;

/// <summary>One of a row of choices on the Overlay page.</summary>
public sealed class OverlayOption : ObservableObject
{
    private readonly Action _choose;
    private bool _isChecked;

    internal OverlayOption(string label, Action choose, string? picture = null)
    {
        Label = label;
        Picture = picture;
        _choose = choose;
    }

    public string Label { get; }

    /// <summary>The layout's picture, made by the overlay's own drawing; null for the other choices.</summary>
    public string? Picture { get; }

    /// <summary>True while this is the one chosen. Checking it chooses it, at once.</summary>
    public bool IsChecked
    {
        get => _isChecked;
        set
        {
            if (value && !_isChecked) _choose();
            // A choice that could not be written springs back.
            Raise();
        }
    }

    internal void Show(bool isChecked)
    {
        if (_isChecked == isChecked) return;
        _isChecked = isChecked;
        Raise(nameof(IsChecked));
    }
}

/// <summary>
/// The Overlay page (docs/ARCHITECTURE.md, "Milestone 5: the overlay"): on or off, the layout, the
/// corner, the size, the shortcut. Every choice is written to the user's own file at once
/// (<see cref="OverlaySettings"/>), where the overlay finds it; nothing goes to the service. What
/// keeps the overlay from being seen has one bar. A window that runs as administrator neither
/// reads nor writes the user's files and starts nothing of the user's: its page says so.
/// </summary>
public sealed class OverlayViewModel : ObservableObject
{
    public const string Page = "Overlay";

    public const string SwitchName = "Show in games";

    public const string LayoutLabel = "Layout";

    public const string CornerLabel = "Corner";

    public const string SizeLabel = "Size";

    public const string ShortcutLabel = "Show or hide over any program";

    public const string ShortcutTakenText = "Another program uses it.";

    public const string ElevatedTitle = "Not while GPUTuner runs as administrator";

    public const string ElevatedText = "Open it normally to change the overlay.";

    public const string NotSavedTitle = "The choice could not be saved";

    public const string NotRunningTitle = "The overlay is not running";

    public const string NotRunningText = "Switch it off and on again.";

    public const string NotWithWindowsTitle = "The overlay will not start with Windows";

    public const string NotWithWindowsText = "Windows did not take the entry. It starts with this window.";

    public const string ExclusiveText = "The game has the screen to itself. Set it to borderless or a window.";

    public const string NoFramesTitle = "No frame rate";

    public const string NoFramesText = "Windows does not let the service measure it.";

    /// <summary>How long an overlay just started may take to be found running.</summary>
    internal static readonly TimeSpan StartTime = TimeSpan.FromSeconds(4);

    private static readonly (OverlayShortcut Keys, string Text)[] Keys =
    [
        (OverlayShortcut.CtrlShiftF9, "Ctrl+Shift+F9"),
        (OverlayShortcut.CtrlShiftF10, "Ctrl+Shift+F10"),
        (OverlayShortcut.CtrlShiftF11, "Ctrl+Shift+F11"),
        (OverlayShortcut.CtrlShiftInsert, "Ctrl+Shift+Insert"),
        (OverlayShortcut.None, "No shortcut"),
    ];

    private readonly IOverlayProgram _program;
    private readonly string _folder;
    private readonly Func<bool> _isElevated;
    private readonly Func<DateTime> _now;
    private readonly Dictionary<OverlayLayout, OverlayOption> _layouts;
    private readonly Dictionary<OverlayCorner, OverlayOption> _corners;
    private readonly Dictionary<OverlaySize, OverlayOption> _sizes;
    private OverlaySettings _settings = new();
    private OverlayState _state = new();
    private DateTime _started = DateTime.MinValue;
    private bool _notSaved;
    private bool _notStarted;
    private bool _notWithWindows;
    private (string Title, string Text, string? Tip)? _problem;

    /// <param name="program">The overlay's program, or a test's.</param>
    /// <param name="folder">The folder of the user's own files.</param>
    /// <param name="isElevated">Whether this window runs as administrator.</param>
    /// <param name="now">The time, for tests.</param>
    public OverlayViewModel(IOverlayProgram program, string folder, Func<bool> isElevated, Func<DateTime>? now = null)
    {
        _program = program;
        _folder = folder;
        _isElevated = isElevated;
        _now = now ?? (() => DateTime.UtcNow);
        OverlayOption Layout(OverlayLayout layout, string label, string picture) =>
            new(label, () => Change(_settings with { Layout = layout }), $"pack://application:,,,/GPUTuner;component/Assets/{picture}.png");
        OverlayOption Corner(OverlayCorner corner, string label) => new(label, () => Change(_settings with { Corner = corner }));
        OverlayOption Size(OverlaySize size, string label) => new(label, () => Change(_settings with { Size = size }));
        _layouts = new()
        {
            [OverlayLayout.Minimal] = Layout(OverlayLayout.Minimal, "Minimal", "overlay-minimal"),
            [OverlayLayout.Standard] = Layout(OverlayLayout.Standard, "Standard", "overlay-standard"),
            [OverlayLayout.Tuning] = Layout(OverlayLayout.Tuning, "Tuning", "overlay-tuning"),
        };
        _corners = new()
        {
            [OverlayCorner.TopLeft] = Corner(OverlayCorner.TopLeft, "Top left"),
            [OverlayCorner.TopRight] = Corner(OverlayCorner.TopRight, "Top right"),
            [OverlayCorner.BottomLeft] = Corner(OverlayCorner.BottomLeft, "Bottom left"),
            [OverlayCorner.BottomRight] = Corner(OverlayCorner.BottomRight, "Bottom right"),
        };
        _sizes = new()
        {
            [OverlaySize.Small] = Size(OverlaySize.Small, "Small"),
            [OverlaySize.Medium] = Size(OverlaySize.Medium, "Medium"),
            [OverlaySize.Large] = Size(OverlaySize.Large, "Large"),
        };
        Show();
    }

    /// <summary>Whether the page is in the sidebar: only where the overlay is installed beside this window.</summary>
    public bool IsListed => _program.IsThere;

    /// <summary>False in a window that runs as administrator.</summary>
    public bool CanChange => !_isElevated();

    public bool IsElevated => !CanChange;

    public bool IsOn => _settings.Enabled;

    public IReadOnlyCollection<OverlayOption> Layouts => _layouts.Values;

    public IReadOnlyCollection<OverlayOption> Corners => _corners.Values;

    public IReadOnlyCollection<OverlayOption> Sizes => _sizes.Values;

    public IReadOnlyList<string> Shortcuts { get; } = [.. Keys.Select(k => k.Text)];

    /// <summary>The shortcut chosen, by its place in <see cref="Shortcuts"/>.</summary>
    public int ShortcutIndex
    {
        get => Array.FindIndex(Keys, k => k.Keys == _settings.Shortcut);
        set
        {
            if (value >= 0 && value < Keys.Length && Keys[value].Keys != _settings.Shortcut)
            {
                Change(_settings with { Shortcut = Keys[value].Keys });
            }

            Raise();
        }
    }

    /// <summary>The overlay runs and could not have the shortcut.</summary>
    public bool IsShortcutTaken => IsOn && _state.ShortcutTaken && _settings.Shortcut != OverlayShortcut.None;

    public bool HasProblem => _problem is not null;

    public string ProblemTitle => _problem?.Title ?? string.Empty;

    public string ProblemText => _problem?.Text ?? string.Empty;

    /// <summary>The reason in full, where there is more of it than the bar says.</summary>
    public string? ProblemTip => _problem?.Tip;

    /// <summary>
    /// Once, as the window opens: reads the choices, and starts an overlay that is on and does not
    /// run (it was ended, or Windows did not start it).
    /// </summary>
    public void Begin()
    {
        if (!IsListed || !CanChange) return;
        _settings = OverlaySettings.Load(_folder);
        if (IsOn && !_program.IsRunning) Start();
        Look();
        Show();
    }

    /// <summary>Every two seconds while the page is shown: what the overlay says of itself.</summary>
    public void Look()
    {
        if (!IsListed || !CanChange) return;
        _state = OverlayState.Load(_folder);
        if (IsOn && _now() - _started > StartTime) _notStarted = !_program.IsRunning;
        ShowProblem();
    }

    /// <summary>The switch was pressed.</summary>
    public void Switch()
    {
        var on = !IsOn;
        if (!Change(_settings with { Enabled = on })) return;
        // Off: the overlay reads it and ends by itself.
        _notStarted = false;
        _notWithWindows = !_program.StartWithWindows(on) && on;
        if (on) Start();
        ShowProblem();
    }

    private void Start()
    {
        _started = _now();
        _notStarted = !_program.Start();
    }

    /// <summary>Writes the choices; what could not be written is not chosen.</summary>
    private bool Change(OverlaySettings settings)
    {
        if (!CanChange) return false;
        _notSaved = !settings.Save(_folder);
        if (!_notSaved) _settings = settings;
        Show();
        return !_notSaved;
    }

    private void Show()
    {
        foreach (var (layout, option) in _layouts) option.Show(layout == _settings.Layout);
        foreach (var (corner, option) in _corners) option.Show(corner == _settings.Corner);
        foreach (var (size, option) in _sizes) option.Show(size == _settings.Size);
        Raise(nameof(IsOn));
        Raise(nameof(ShortcutIndex));
        ShowProblem();
    }

    /// <summary>One thing at a time, the one that keeps the most from working first.</summary>
    private void ShowProblem()
    {
        _problem =
            _notSaved ? (NotSavedTitle, string.Empty, null)
            : !IsOn ? null
            : _notStarted ? (NotRunningTitle, NotRunningText, null)
            : _state.Exclusive is { Length: > 0 } game ? ($"Not seen in {game}", ExclusiveText, null)
            : _state.NoFrames is { Length: > 0 } reason ? (NoFramesTitle, NoFramesText, reason)
            : _notWithWindows ? (NotWithWindowsTitle, NotWithWindowsText, null)
            : null;
        Raise(nameof(HasProblem));
        Raise(nameof(ProblemTitle));
        Raise(nameof(ProblemText));
        Raise(nameof(ProblemTip));
        Raise(nameof(IsShortcutTaken));
    }
}
