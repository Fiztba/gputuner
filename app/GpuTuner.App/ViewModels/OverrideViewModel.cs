using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The power-ceiling override of the selected GPU, from one <c>get_override</c> answer, and the
/// requests that change it. Since the page "Beyond factory limits" folded into Limits
/// (docs/ARCHITECTURE.md, "Raising above factory, on the Limits page") its parts are under the
/// Limits page's Details (RaiseDetailsView.xaml), and a raise is begun by Apply on that page
/// (TuningViewModel.Raise.cs), which makes its calls through OverrideViewModel.Raise.cs. It reads
/// when a GPU is selected, when the connection comes up, when an <c>override</c> event names the
/// GPU (whose state is shown as it came) and after every call of its own; it polls only while a
/// reload of the graphics driver that it began is under way, once a second for at most ninety
/// seconds (OverrideViewModel.Reload.cs), and reads once more when the two minutes after a reload
/// that a state names are over (OverrideViewModel.KeepWait.cs). Everything that needs the
/// <c>override</c> level is off while the window is not elevated, and nothing is sent that is
/// known to be refused. Every member must be used on the UI thread.
/// </summary>
/// <remarks>
/// The last good state for each GPU is kept, replaced whole, and marked old when a later read
/// fails or the connection is gone. This file holds what is shown; the reads and the calls
/// are in OverrideViewModel.Calls.cs and OverrideViewModel.Actions.cs, the words in
/// OverrideViewModel.Text.cs.
/// </remarks>
public sealed partial class OverrideViewModel : ObservableObject
{
    private readonly Dictionary<string, OverrideState> _states = new(StringComparer.Ordinal);
    private readonly HashSet<string> _fresh = new(StringComparer.Ordinal);

    /// <summary>The GPUs for which the service answered that the override cannot exist there.</summary>
    private readonly HashSet<string> _absent = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> _problems = new(StringComparer.Ordinal);
    private string? _gpu;
    private bool _older;
    private bool _foreignOlder;
    private MachineSettings? _settings;
    private (string Text, bool IsError) _foreignMessage = (string.Empty, false);
    private (string Text, bool IsError) _planMessage = (string.Empty, false);
    private (string Text, bool IsError) _keepRemoveMessage = (string.Empty, false);
    private (string Text, bool IsError) _allowMessage = (string.Empty, false);
    private (string Text, bool IsError) _reloadMessage = (string.Empty, false);
    private (string Text, bool IsError) _imageMessage = (string.Empty, false);

    /// <summary>Whether the window runs as an elevated administrator. Tests give their own.</summary>
    public Func<bool> IsElevated { get; set; } = () => Elevation.IsElevated;

    /// <summary>
    /// Asks the user every question of the override's parts (the removal, the lone reload,
    /// another program's values, the switch, replacing the firmware image) and returns the
    /// answer. The window shows its question dialog with "Cancel" as the default; tests give
    /// their own. Without it, or when it fails, the answer is "Cancel" and nothing is sent that
    /// asks first.
    /// </summary>
    public Func<Question, Answer>? Ask { get; set; }

    /// <summary>The latest telemetry sample of a GPU, for its utilisation in the questions; null when none has arrived.</summary>
    public Func<string, TelemetrySample?>? LatestSample { get; set; }

    /// <summary>
    /// Tells the Tuning card to read a GPU again: the override decides how far a limit slider
    /// goes. Asked after every call of the page's own and after every <c>override</c> event.
    /// </summary>
    public Action<string>? ReadTuningAgain { get; set; }

    /// <summary>
    /// Told with the GPU each time a state of it is put in place, however it came (a read, an
    /// event, an answer): the Limits page works the reach of its sliders out again from it
    /// without a call of its own.
    /// </summary>
    public Action<string>? StateChanged { get; set; }

    /// <summary>The state shown: the selected GPU's, unless the service is older than this window.</summary>
    private OverrideState? Shown => !_older && _gpu is { } gpu && _states.TryGetValue(gpu, out var state) ? state : null;

    private bool Elevated
    {
        get
        {
            try { return IsElevated(); }
            catch (Exception ex) when (ex is InvalidOperationException or UnauthorizedAccessException) { return false; }
        }
    }

    // The line about the part as a whole: an older service, no connection, a failed read.

    public string StatusLine => DescribeStatus().Line;

    public bool StatusIsCaution => DescribeStatus().IsCaution;

    public bool HasStatusLine => StatusLine.Length > 0;

    /// <summary>For Overview's state word: the override's status on the selected GPU; null when none is known.</summary>
    internal OverrideStatus? ShownStatus => Shown?.Status;

    /// <summary>True when there is a state for the selected GPU to show: the parts under Details show then.</summary>
    public bool HasState => Shown is not null;

    /// <summary>
    /// True while "The raise" under Details has something to say: a state, or why there is none.
    /// Nothing is shown for a GPU the override cannot exist on.
    /// </summary>
    public bool ShowRaisePart => !(_gpu is { } gpu && _absent.Contains(gpu) && Shown is null) && (HasState || HasStatusLine);

    /// <summary>
    /// True while the part about the driver's settings shows under "The raise": while the key
    /// holds values, cannot be read, or a removal of another program's values just said something.
    /// </summary>
    public bool ShowKeyPart => HasKeyError || KeyValues.Count > 0 || HasForeignMessage;

    /// <summary>True when the state shown is not from the present connection, or a later read of it failed.</summary>
    public bool IsOld => Shown is not null && _gpu is { } gpu && !_fresh.Contains(gpu);

    /// <summary>Why a button that needs the <c>override</c> level is off, as its tip; null while elevated.</summary>
    public string? NeedsAdminTip => Elevated ? null : Elevation.Needed;

    // The raise.

    public string StateText => Shown is { } state ? StatusText(state) : string.Empty;

    public bool StateIsCaution => Shown is { } state && IsCautionStatus(state.Status);

    /// <summary>The line for a reload of the graphics driver that the state says is under way; empty when none is.</summary>
    public string ReloadStateLine => Shown?.ReloadBegunAtUnixS is { } begun ? ReloadUnderWayText(begun) : string.Empty;

    public bool HasReloadStateLine => ReloadStateLine.Length > 0;

    public IReadOnlyList<string> WrittenLines => WrittenLinesOf(Shown?.Own);

    public bool HasWrittenLines => WrittenLines.Count > 0;

    public IReadOnlyList<string> AfterLines => Shown is { } state ? AfterLinesOf(state) : [];

    public bool HasAfterLines => AfterLines.Count > 0;

    /// <summary>
    /// The line that a raise of this app's is in force below the sliders' ends, so that a higher
    /// one has to wait for its removal (the contract's first special case); empty otherwise.
    /// </summary>
    public string LowerRaiseLine => Shown is { } state && LowerThanEnds?.Invoke(state) == true ? LowerRaise : string.Empty;

    public bool HasLowerRaiseLine => LowerRaiseLine.Length > 0;

    /// <summary>Whether a raise in force lies below the sliders' ends; the Limits page knows the ends.</summary>
    public Func<OverrideState, bool>? LowerThanEnds { get; set; }

    // Factory values.

    /// <summary>The image's line; after a read that was just refused or failed, the file is the way.</summary>
    public string ImageLine => Shown is { } state
        ? ImageText(state, ReadPossible(state) && !string.Equals(_readFailed, _gpu, StringComparison.Ordinal))
        : string.Empty;

    public bool HasMap => Shown?.Map is not null;

    public string FactoryHeading => Shown?.Map is { } map
        ? $"From the firmware image, version {Format.Text(map.FirmwareVersion)}:"
        : string.Empty;

    public IReadOnlyList<string> FactoryRows => Shown?.Map is { } map ? FactoryRowsOf(map).Rows : [];

    public bool HasUnconfirmed => Shown?.Map is { } map && FactoryRowsOf(map).Unconfirmed;

    public string UnconfirmedNoteText => UnconfirmedNote;

    public bool HasNoMap => Shown is { Map: null };

    public string NoMapLine => Shown is { Map: null } state
        ? ReadAwaits ? ReadWhenRaised
        : string.IsNullOrWhiteSpace(state.NoMapReason)
            ? "No map of the factory values, and the service gave no reason."
            : "No map of the factory values: " + Format.WithStop(state.NoMapReason)
        : string.Empty;

    // In the driver's settings now.

    private IReadOnlyList<KeyValue> KeyValues => (Shown?.KeyValues ?? []).Where(v => v is not null).ToList();

    public string KeyErrorLine => Shown?.KeyError is { } error && !string.IsNullOrWhiteSpace(error)
        ? "The driver's settings could not be read: " + Format.WithStop(error)
        : string.Empty;

    public bool HasKeyError => KeyErrorLine.Length > 0;

    public bool IsKeyEmpty => Shown is not null && !HasKeyError && KeyValues.Count == 0;

    public string KeyEmptyText => KeyEmpty;

    public IReadOnlyList<string> KeyLines => HasKeyError ? [] : KeyValues.Select(v => KeyLine(v, HasMap)).ToList();

    public string KeyEffectLine => HasKeyError ? string.Empty : EffectText(Shown?.Map, KeyValues.Count > 0);

    public bool HasKeyEffect => KeyEffectLine.Length > 0;

    private IReadOnlyList<KeyValue> Foreign => KeyValues.Where(v => !v.Own).ToList();

    public bool HasForeign => !HasKeyError && Foreign.Count > 0;

    public string ForeignNoteText => ForeignNote;

    public string RemoveForeignText => RemoveForeignLabel;

    public bool CanRemoveForeign => CanChange && HasForeign && !_foreignOlder;

    public bool ShowForeignOlder => HasForeign && _foreignOlder;

    public string ForeignOlderText => ForeignOlderService;

    public string ForeignMessage => _foreignMessage.Text;

    public bool ForeignMessageIsError => _foreignMessage.IsError;

    public bool HasForeignMessage => _foreignMessage.Text.Length > 0;

    // What came of the proof and of a raise: their outcome line and the proof's steps.

    public string PlanMessage => _planMessage.Text;

    public bool PlanMessageIsError => _planMessage.IsError;

    public bool HasPlanMessage => _planMessage.Text.Length > 0;

    /// <summary>The proof's chain, one line per step as it happens; only for the GPU it runs on.</summary>
    public IReadOnlyList<string> StepLines =>
        _stepsGpu is { } gpu && string.Equals(gpu, _gpu, StringComparison.Ordinal) ? _steps.ToList() : [];

    public bool HasStepLines => StepLines.Count > 0;

    // Keep and remove.

    private bool ProofOnTrial => Shown is { Status: OverrideStatus.OnTrial, Own.Proof: true };

    public bool ShowKeep => Shown is { Status: OverrideStatus.OnTrial };

    /// <summary>
    /// True while "Keep" may be pressed: also not while the state shown names the seconds left of
    /// the two minutes after a reload (OverrideViewModel.KeepWait.cs).
    /// </summary>
    public bool CanKeep => CanChange && ShowKeep && !ProofOnTrial && !KeepWaits;

    /// <summary>True while a raise of this app's is on trial: its Keep stands on the Limits page's main level.</summary>
    internal bool RaiseOnTrial => Shown is { Status: OverrideStatus.OnTrial, Own.Proof: false };

    /// <summary>True while this app has values in the key, or its override is still written or in force.</summary>
    public bool ShowRemove => Shown is { } state
        && (KeyValues.Any(v => v.Own)
            || state.Status is OverrideStatus.Written or OverrideStatus.OnTrial or OverrideStatus.Kept);

    public bool CanRemove => CanChange && ShowRemove;

    // The load of the driver.

    /// <summary>
    /// True while the driver has to load again for the override to change anything: its values
    /// are written and not loaded, or deleted and still held by the driver; and no reload is
    /// under way.
    /// </summary>
    public bool ShowReload => Shown is { } state && state.ReloadBegunAtUnixS is null
        && (state.Status == OverrideStatus.RemovalPending
            || state is { Status: OverrideStatus.Written, Own.RestartNeeded: true });

    public bool CanReload => CanChange && ShowReload;

    public string ReloadText => ReloadLabel;

    public string ReloadMessage => _reloadMessage.Text;

    public bool ReloadMessageIsError => _reloadMessage.IsError;

    public bool HasReloadMessage => _reloadMessage.Text.Length > 0;

    public string KeepText => KeepLabel;

    public string RemoveText => RemoveLabel;

    public string KeepRemoveMessage => _keepRemoveMessage.Text;

    public bool KeepRemoveMessageIsError => _keepRemoveMessage.IsError;

    public bool HasKeepRemoveMessage => _keepRemoveMessage.Text.Length > 0;

    // Allow ceilings that have not been validated.

    public string AllowText => AllowLabel;

    /// <summary>What the service has stored. The box always goes back to it.</summary>
    public bool AllowChecked => _settings?.AllowUnvalidatedOverrides == true;

    public string AllowLine => _settings is null ? AllowUnknownText
        : _settings.AllowUnvalidatedOverrides ? AllowOnText : AllowOffText;

    public bool CanToggleAllow =>
        _client is not null && !_calling && !_carrying && !_older && Elevated && _settings is not null;

    public string AllowMessage => _allowMessage.Text;

    public bool AllowMessageIsError => _allowMessage.IsError;

    public bool HasAllowMessage => _allowMessage.Text.Length > 0;

    /// <summary>True while a call that only reads may be made for the selected GPU.</summary>
    private bool CanRead => _client is not null && !_calling && Shown is not null;

    /// <summary>True while a call that needs the <c>override</c> level may be made for the selected GPU.</summary>
    private bool CanChange => CanRead && !_carrying && Elevated;

    /// <summary>Puts a new session's machine settings in place. Makes no call; the states already shown stay until the GPU is read again.</summary>
    internal void ShowSession(MachineSettings? settings)
    {
        _settings = settings;
        Render();
    }

    /// <summary>The GPU the page is about; null when none is selected. Reads it when connected.</summary>
    internal void SetGpu(string? gpu)
    {
        if (string.Equals(_gpu, gpu, StringComparison.Ordinal)) return;
        _gpu = gpu;
        // What was said was about the GPU selected before.
        _foreignMessage = _planMessage = _keepRemoveMessage = _reloadMessage = _imageMessage = (string.Empty, false);
        _readFailed = null;
        // A line about a reload of this GPU that was said while another was selected, or that
        // belongs to a reload still being carried out, is shown again.
        if (gpu is not null && _held.Remove(gpu, out var held)) Report(held.Part, held.Text, held.IsError);
        Render();
        StartRead();
    }

    /// <summary>
    /// An <c>override</c> event: the state it carries replaces the GPU's whole. The Tuning card
    /// is told to read that GPU again.
    /// </summary>
    internal void OnOverrideEvent(OverrideState? state)
    {
        if (state?.Gpu is not { } gpu) return;
        Store(gpu, state, long.MaxValue);
        if (_client is not null) _fresh.Add(gpu);
        _problems.Remove(gpu);
        ReadTuningAgain?.Invoke(gpu);
        Render();
    }

    /// <summary>
    /// Puts one state in place. <paramref name="epoch"/> says when the state was asked for (an
    /// event: <see cref="long.MaxValue"/>): a reload that is being waited on looks at the states
    /// asked for since it began.
    /// </summary>
    private void Store(string gpu, OverrideState state, long epoch)
    {
        _states[gpu] = state;
        NoteKeepWait(gpu, state);
        Observe(gpu, state, epoch);
        TellStateChanged(gpu);
    }

    /// <summary>Tells <see cref="StateChanged"/>; a handler that fails costs its own work and nothing of the page's.</summary>
    private void TellStateChanged(string gpu)
    {
        try
        {
            StateChanged?.Invoke(gpu);
        }
        // Deliberately broad: the page's own state must still be kept.
        catch (Exception)
        {
        }
    }

    /// <summary>The line about the part as a whole, and whether it says something went wrong.</summary>
    private (string Line, bool IsCaution) DescribeStatus()
    {
        if (_older) return (OlderService, true);
        if (_gpu is not { } gpu) return (string.Empty, false);
        var shown = Shown is not null;
        if (!shown && _absent.Contains(gpu)) return (string.Empty, false);
        var suffix = shown && IsOld ? " " + OldState : string.Empty;
        if (_problems.TryGetValue(gpu, out var problem)) return (problem + suffix, true);
        if (_client is null) return (shown ? NotConnected + suffix : NotConnected, true);
        if (_inFlight.Contains(gpu) && !shown) return (ReadingNow, false);
        return (string.Empty, false);
    }

    /// <summary>Shows everything again: every property is computed from the state kept.</summary>
    private void Render() => Raise(string.Empty);
}
