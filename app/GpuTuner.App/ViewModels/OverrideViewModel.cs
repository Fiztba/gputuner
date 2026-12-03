using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The "Beyond factory limits" page: the power-ceiling override of the GPU selected on the
/// dashboard, from one <c>get_override</c> answer, and the requests that change it. It reads
/// when a GPU is selected, when the connection comes up, when an <c>override</c> event names
/// the GPU (whose state is shown as it came) and after every call of its own; it polls only
/// while a reload of the graphics driver that it began is under way, once a second for at
/// most ninety seconds (OverrideViewModel.Reload.cs), and reads once more when the two
/// minutes after a reload that a state names are over (OverrideViewModel.KeepWait.cs).
/// Everything that needs the <c>override</c> level is off while the window is not elevated,
/// and nothing is sent that is known to be refused. Every member must be used on the UI thread.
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
    private readonly Dictionary<string, string> _problems = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> _names = new(StringComparer.Ordinal);
    private int _gpuCount;
    private string? _gpu;
    private bool _older;
    private bool _foreignOlder;
    private bool _permissionRefused;
    private MachineSettings? _settings;
    private (string Text, bool IsError) _adminMessage = (string.Empty, false);
    private (string Text, bool IsError) _foreignMessage = (string.Empty, false);
    private (string Text, bool IsError) _planMessage = (string.Empty, false);
    private (string Text, bool IsError) _keepRemoveMessage = (string.Empty, false);
    private (string Text, bool IsError) _allowMessage = (string.Empty, false);
    private (string Text, bool IsError) _reloadMessage = (string.Empty, false);
    private (string Text, bool IsError) _imageMessage = (string.Empty, false);

    public OverrideViewModel()
    {
        PowerInput = new CeilingInput(PowerPolicyRole.TotalBoardPower, "Power ceiling", "Power ceiling in watts", InputChanged);
        CoreInput = new CeilingInput(
            PowerPolicyRole.CoreRail, "Core rail current ceiling", "Core rail current ceiling in amperes", InputChanged);
        BoardInput = new CeilingInput(
            PowerPolicyRole.BoardInputCurrent, "Board input current ceiling",
            "Board input current ceiling in amperes", InputChanged);
    }

    /// <summary>Whether the window runs as an elevated administrator. Tests give their own.</summary>
    public Func<bool> IsElevated { get; set; } = () => Elevation.IsElevated;

    /// <summary>Starts the window again as administrator. Tests give their own; nothing else calls it.</summary>
    public Func<ElevatedRestart> Restart { get; set; } = Elevation.Restart;

    /// <summary>Closes the application, once the window has been started again as administrator.</summary>
    public Action? Shutdown { get; set; }

    /// <summary>
    /// Asks the user one question and returns true for "Yes". The window shows a message box
    /// with "No" as its default; tests give their own. Without it nothing is ever sent that
    /// asks first.
    /// </summary>
    public Func<string, bool>? Confirm { get; set; }

    /// <summary>
    /// Asks the user one question with three answers: go on and reload the graphics driver now,
    /// go on and leave the load to the next restart of Windows, or cancel. The window shows a
    /// dialog of its own with "Cancel" as the default; tests give their own. Without it nothing
    /// is ever sent that asks first.
    /// </summary>
    public Func<LoadQuestion, LoadChoice>? Choose { get; set; }

    /// <summary>The latest telemetry sample of a GPU, for its utilisation in the questions; null when none has arrived.</summary>
    public Func<string, TelemetrySample?>? LatestSample { get; set; }

    /// <summary>
    /// Tells the Tuning card to read a GPU again: the override decides how far a limit slider
    /// goes. Asked after every call of the page's own and after every <c>override</c> event.
    /// </summary>
    public Action<string>? ReadTuningAgain { get; set; }

    public CeilingInput PowerInput { get; }

    public CeilingInput CoreInput { get; }

    public CeilingInput BoardInput { get; }

    private IEnumerable<CeilingInput> Inputs => [PowerInput, CoreInput, BoardInput];

    /// <summary>The state shown: the selected GPU's, unless the service is older than this window.</summary>
    private OverrideState? Shown => !_older && _gpu is { } gpu && _states.TryGetValue(gpu, out var state) ? state : null;

    /// <summary>The plan shown: only one for the GPU the page shows now (OverrideViewModel.Plan.cs).</summary>
    private OverridePlan? ShownPlan =>
        Shown is not null && _plan is { } plan && IsFor(plan, _gpu) ? plan : null;

    private bool Elevated
    {
        get
        {
            try { return IsElevated(); }
            catch (Exception ex) when (ex is InvalidOperationException or UnauthorizedAccessException) { return false; }
        }
    }

    // The heading and the line about the page as a whole.

    public string Heading => Title;

    public string GpuLine => _gpu is not { } gpu ? NoGpu
        : "GPU: " + (_names.TryGetValue(gpu, out var name) ? name : gpu);

    public bool HasSelectionNote => _gpuCount > 1;

    public string SelectionNoteText => SelectionNote;

    public string StatusLine => DescribeStatus().Line;

    public bool StatusIsCaution => DescribeStatus().IsCaution;

    public bool HasStatusLine => StatusLine.Length > 0;

    /// <summary>True when there is a state for the selected GPU to show: the sections below show then.</summary>
    public bool HasState => Shown is not null;

    /// <summary>True when the state shown is not from the present connection, or a later read of it failed.</summary>
    public bool IsOld => Shown is not null && _gpu is { } gpu && !_fresh.Contains(gpu);

    // 1. Administrator.

    public bool ShowAdmin => !_older && (!Elevated || _permissionRefused);

    public string AdminText => Elevated ? AdminRefusedLine : AdminLine;

    public string RestartLabel => Elevation.RestartLabel;

    public bool CanRestart => !_calling;

    public string AdminMessage => _adminMessage.Text;

    public bool AdminMessageIsError => _adminMessage.IsError;

    public bool HasAdminMessage => _adminMessage.Text.Length > 0;

    /// <summary>Why a button that needs the <c>override</c> level is off, as its tip; null while elevated.</summary>
    public string? NeedsAdminTip => Elevated ? null : Elevation.Needed;

    // 2. State.

    public string StateText => Shown is { } state ? StatusText(state) : string.Empty;

    public bool StateIsCaution => Shown is { } state && IsCautionStatus(state.Status);

    /// <summary>The line for a reload of the graphics driver that the state says is under way; empty when none is.</summary>
    public string ReloadStateLine => Shown?.ReloadBegunAtUnixS is { } begun ? ReloadUnderWayText(begun) : string.Empty;

    public bool HasReloadStateLine => ReloadStateLine.Length > 0;

    public IReadOnlyList<string> WrittenLines => WrittenLinesOf(Shown?.Own);

    public bool HasWrittenLines => WrittenLines.Count > 0;

    public IReadOnlyList<string> AfterLines => Shown is { } state ? AfterLinesOf(state) : [];

    public bool HasAfterLines => AfterLines.Count > 0;

    // 3. Factory values.

    public string ImageLine => Shown is { } state ? ImageText(state.Image) : string.Empty;

    public bool HasMap => Shown?.Map is not null;

    public string FactoryHeading => Shown?.Map is { } map
        ? $"Factory values from the firmware image, firmware version {Format.Text(map.FirmwareVersion)}:"
        : string.Empty;

    public IReadOnlyList<string> FactoryRows => Shown?.Map is { } map ? FactoryRowsOf(map).Rows : [];

    public bool HasUnconfirmed => Shown?.Map is { } map && FactoryRowsOf(map).Unconfirmed;

    public string UnconfirmedNoteText => UnconfirmedNote;

    public bool HasNoMap => Shown is { Map: null };

    public string NoMapLine => Shown is { Map: null } state
        ? string.IsNullOrWhiteSpace(state.NoMapReason)
            ? "No map of the factory values, and the service gave no reason."
            : "No map of the factory values: " + Format.WithStop(state.NoMapReason)
        : string.Empty;

    // 4. In the driver's settings now.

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

    // 5. Raise a ceiling.

    public bool HasInputs => Shown is not null && Inputs.Any(i => i.IsOffered);

    public bool ShowNoInputs => Shown is not null && !HasInputs;

    public string NoInputsText => NoInputs;

    public string RaiseNoteText => RaiseNote;

    public string CheckText => CheckLabel;

    public string WriteText => WriteLabel;

    public string ProofText => ProofLabel;

    /// <summary>True while "Check this request" may be pressed: something is asked for, and nothing typed is wrong.</summary>
    public bool CanCheck =>
        CanRead && HasInputs
        && Inputs.Where(i => i.IsOffered).All(i => !i.HasError)
        && Inputs.Any(i => i.IsOffered && !i.IsEmpty);

    public bool HasPlan => ShownPlan is not null;

    public string PlanHeadingLine => ShownPlan is { } plan ? PlanHeading(plan) : string.Empty;

    public IReadOnlyList<string> PlanValueLines => (ShownPlan?.Values ?? []).Where(v => v is not null)
        .Select(v => "Would write " + ValueLine(v)).ToList();

    public IReadOnlyList<string> PlanWarningLines => (ShownPlan?.Warnings ?? []).Where(w => w is not null)
        .Select(w => "Warning: " + Format.Sentence(w.Text)).ToList();

    public IReadOnlyList<string> PlanBlockerLines => (ShownPlan?.Blockers ?? []).Where(b => b is not null)
        .Select(b => "In the way: " + Format.Sentence(b.Text)).ToList();

    public string PlanVerdictLine => ShownPlan is { } plan ? PlanVerdict(plan) : string.Empty;

    public bool ShowProofSuggested => ShownPlan?.Blockers?.Any(b => b?.Id == PlanBlockerId.ProofNeeded) == true;

    public string ProofSuggestedText => ProofSuggested;

    public bool ShowOtherWarning => ShownPlan?.Warnings?.Any(w => w?.Id == OverrideWarningId.Other) == true;

    public string OtherWarningText => OtherWarning;

    /// <summary>
    /// True while the shown plan of ceilings may be written: it has values, nothing but
    /// unacknowledged warnings stands in its way, and every warning is one this window can
    /// name back to the service.
    /// </summary>
    public bool CanWrite =>
        CanChange && ShownPlan is { Proof: false } plan && _planRequest is { Proof: false }
        && (plan.Values ?? []).Any(v => v is not null)
        && (plan.Blockers ?? []).All(b => b is null || b.Id == PlanBlockerId.UnacknowledgedWarning)
        && !(plan.Warnings ?? []).Any(w => w?.Id == OverrideWarningId.Other);

    public bool CanRunProof => CanChange;

    public string PlanMessage => _planMessage.Text;

    public bool PlanMessageIsError => _planMessage.IsError;

    public bool HasPlanMessage => _planMessage.Text.Length > 0;

    /// <summary>The proof's chain, one line per step as it happens; only for the GPU it runs on.</summary>
    public IReadOnlyList<string> StepLines =>
        _stepsGpu is { } gpu && string.Equals(gpu, _gpu, StringComparison.Ordinal) ? _steps.ToList() : [];

    public bool HasStepLines => StepLines.Count > 0;

    // 6. Keep and remove.

    private bool ProofOnTrial => Shown is { Status: OverrideStatus.OnTrial, Own.Proof: true };

    public bool ShowKeep => Shown is { Status: OverrideStatus.OnTrial };

    /// <summary>
    /// True while "Keep" may be pressed: also not while the state shown names the seconds left of
    /// the two minutes after a reload (OverrideViewModel.KeepWait.cs).
    /// </summary>
    public bool CanKeep => CanChange && ShowKeep && !ProofOnTrial && !KeepWaits;

    /// <summary>True while this app has values in the key, or its override is still written or in force.</summary>
    public bool ShowRemove => Shown is { } state
        && (KeyValues.Any(v => v.Own)
            || state.Status is OverrideStatus.Written or OverrideStatus.OnTrial or OverrideStatus.Kept);

    public bool CanRemove => CanChange && ShowRemove;

    // 6b. The load of the driver.

    /// <summary>
    /// True while the driver has to load again for the override to change anything: its values
    /// are written and not loaded, or deleted and still held by the driver; and no reload is
    /// under way.
    /// </summary>
    public bool ShowReload => Shown is { } state && state.ReloadBegunAtUnixS is null
        && (state.Status == OverrideStatus.RemovalPending
            || state is { Status: OverrideStatus.Written, Own.RestartNeeded: true });

    public bool CanReload => CanChange && ShowReload;

    public bool ShowReloadCard => ShowReload || HasReloadMessage;

    public string ReloadHeadingText => ReloadHeading;

    public string ReloadText => ReloadLabel;

    public string ReloadMessage => _reloadMessage.Text;

    public bool ReloadMessageIsError => _reloadMessage.IsError;

    public bool HasReloadMessage => _reloadMessage.Text.Length > 0;

    public bool ShowKeepRemove => ShowKeep || ShowRemove || HasKeepRemoveMessage;

    public string KeepText => KeepLabel;

    public string RemoveText => RemoveLabel;

    public string KeepRemoveMessage => _keepRemoveMessage.Text;

    public bool KeepRemoveMessageIsError => _keepRemoveMessage.IsError;

    public bool HasKeepRemoveMessage => _keepRemoveMessage.Text.Length > 0;

    // 7. Allow ceilings that have not been validated.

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

    /// <summary>
    /// Puts a new session's GPU names, their count and the machine settings in place. Makes no
    /// call; the states already shown stay until the GPU is read again.
    /// </summary>
    internal void ShowSession(IEnumerable<SystemGpu> gpus, MachineSettings? settings)
    {
        _names.Clear();
        _gpuCount = 0;
        foreach (var gpu in gpus)
        {
            if (gpu?.Identity?.Id is not { } id) continue;
            _names[id] = gpu.Identity.Name ?? id;
            _gpuCount++;
        }

        _settings = settings;
        Render();
    }

    /// <summary>The GPU the page is about; null when none is selected. Reads it when connected.</summary>
    internal void SetGpu(string? gpu)
    {
        if (string.Equals(_gpu, gpu, StringComparison.Ordinal)) return;
        _gpu = gpu;
        // What was planned and said was about the GPU selected before.
        ForgetPlan();
        _foreignMessage = _planMessage = _keepRemoveMessage = _reloadMessage = _imageMessage = (string.Empty, false);
        // A line about a reload of this GPU that was said while another was selected, or that
        // belongs to a reload still being carried out, is shown again.
        if (gpu is not null && _held.Remove(gpu, out var held)) Report(held.Part, held.Text, held.IsError);
        var map = gpu is not null && _states.TryGetValue(gpu, out var state) ? state.Map : null;
        foreach (var input in Inputs) input.Reset(FactoryMax(map, input.Role));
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
    /// Puts one state in place, and the factory maxima of the selected GPU's map beside the
    /// boxes. <paramref name="epoch"/> says when the state was asked for (an event:
    /// <see cref="long.MaxValue"/>): a reload that is being waited on looks at the states asked
    /// for since it began.
    /// </summary>
    private void Store(string gpu, OverrideState state, long epoch)
    {
        _states[gpu] = state;
        NoteKeepWait(gpu, state);
        if (string.Equals(gpu, _gpu, StringComparison.Ordinal))
        {
            foreach (var input in Inputs) input.Refresh(FactoryMax(state.Map, input.Role));
        }

        Observe(gpu, state, epoch);
    }

    private static MapField? FactoryMax(PowerMap? map, PowerPolicyRole role) =>
        map?.Policies?.FirstOrDefault(p => p is not null && p.Role == role)?.Max;

    /// <summary>A box changed: the plan shown was for what was typed before.</summary>
    private void InputChanged()
    {
        ForgetPlan();
        _planMessage = (string.Empty, false);
        Render();
    }

    /// <summary>The line about the page as a whole, and whether it says something went wrong.</summary>
    private (string Line, bool IsCaution) DescribeStatus()
    {
        if (_older) return (OlderService, true);
        if (_gpu is not { } gpu) return (string.Empty, false);
        var shown = Shown is not null;
        var suffix = shown && IsOld ? " " + OldState : string.Empty;
        if (_problems.TryGetValue(gpu, out var problem)) return (problem + suffix, true);
        if (_client is null) return (shown ? NotConnected + suffix : NotConnected, true);
        if (_inFlight.Contains(gpu) && !shown) return (ReadingNow, false);
        return (string.Empty, false);
    }

    /// <summary>Shows everything again: every property is computed from the state kept.</summary>
    private void Render()
    {
        foreach (var input in Inputs) input.IsEnabled = CanRead;
        Raise(string.Empty);
    }
}
