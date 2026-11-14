using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One real power policy as the card's table lists it, every value already in words.</summary>
public sealed record PowerPolicyRow(
    string Index, string Role, string Minimum, string Default, string Maximum, string InForce);

/// <summary>
/// The dashboard's "Power limits" card: what decides the selected GPU's power limit, from one
/// <c>get_power_policies</c> answer. It only reads, and only when it is asked to: when a GPU is
/// selected, when the connection comes up, and when the user presses "Read again". Each read
/// makes the service read megabytes from the driver, so the card never polls. Nothing on it
/// changes anything. Every member must be used on the UI thread.
/// </summary>
/// <remarks>
/// The last good answer for each GPU is kept. A read that fails, or a connection that drops,
/// leaves it on the card marked as old, with one line that says why. This file holds what is
/// shown; the read is in PowerLimitsViewModel.Calls.cs and the words in
/// PowerLimitsViewModel.Text.cs.
/// </remarks>
public sealed partial class PowerLimitsViewModel : ObservableObject
{
    private readonly Dictionary<string, GetPowerPoliciesResult> _readings = new(StringComparer.Ordinal);
    private readonly HashSet<string> _fresh = new(StringComparer.Ordinal);
    private readonly Dictionary<string, string> _problems = new(StringComparer.Ordinal);
    private readonly Dictionary<string, IReadOnlyList<Capability>> _capabilities = new(StringComparer.Ordinal);
    private string? _gpu;
    private bool _older;
    private bool _showPolicies;
    private string _statusLine = string.Empty;
    private bool _statusIsCaution;
    private bool _hasReading;
    private bool _isOld;
    private string _limitText = string.Empty;
    private string _limitSourceText = string.Empty;
    private string _enforcedText = string.Empty;
    private bool _hasPlatform;
    private string _envelopeText = string.Empty;
    private string _targetText = string.Empty;
    private string _targetBoundsText = string.Empty;
    private string _platformNote = string.Empty;
    private IReadOnlyList<PowerPolicyRow> _policies = [];
    private string _placeholderLine = string.Empty;
    private string _policiesNote = string.Empty;
    private IReadOnlyList<string> _errorLines = [];

    /// <summary>
    /// One line about the card as a whole: that the installed service is older than this
    /// window, that there is no connection, that the last read failed, or that a read is under
    /// way. Empty when there is nothing to say.
    /// </summary>
    public string StatusLine
    {
        get => _statusLine;
        private set
        {
            if (!Set(ref _statusLine, value)) return;
            Raise(nameof(HasStatusLine));
        }
    }

    public bool HasStatusLine => _statusLine.Length > 0;

    /// <summary>True when the status line says the card cannot show a fresh reading.</summary>
    public bool StatusIsCaution { get => _statusIsCaution; private set => Set(ref _statusIsCaution, value); }

    /// <summary>True when there is a reading for the selected GPU to show.</summary>
    public bool HasReading { get => _hasReading; private set => Set(ref _hasReading, value); }

    /// <summary>
    /// True when the reading shown is not from the present connection, or a later read of it
    /// failed: it may be out of date.
    /// </summary>
    public bool IsOld { get => _isOld; private set => Set(ref _isOld, value); }

    /// <summary>The power limit in force, or "not known".</summary>
    public string LimitText { get => _limitText; private set => Set(ref _limitText, value); }

    /// <summary>Where the limit in force was read, in words; empty when there is no limit.</summary>
    public string LimitSourceText
    {
        get => _limitSourceText;
        private set
        {
            if (!Set(ref _limitSourceText, value)) return;
            Raise(nameof(HasLimitSource));
        }
    }

    public bool HasLimitSource => _limitSourceText.Length > 0;

    /// <summary>The limit the driver enforces now, or "n/a".</summary>
    public string EnforcedText { get => _enforcedText; private set => Set(ref _enforcedText, value); }

    public string EnforcedNoteText => EnforcedNote;

    /// <summary>True when the reading has the platform controller's values.</summary>
    public bool HasPlatform { get => _hasPlatform; private set => Set(ref _hasPlatform, value); }

    /// <summary>The budget for CPU and GPU together.</summary>
    public string EnvelopeText { get => _envelopeText; private set => Set(ref _envelopeText, value); }

    /// <summary>What the platform controller grants the GPU now.</summary>
    public string TargetText { get => _targetText; private set => Set(ref _targetText, value); }

    /// <summary>The two values the controller holds beside the target, lower first.</summary>
    public string TargetBoundsText { get => _targetBoundsText; private set => Set(ref _targetBoundsText, value); }

    public string EnvelopeNoteText => EnvelopeNote;

    public string TargetBoundsNoteText => TargetBoundsNote;

    /// <summary>Why there is no platform power budget to show; empty when there is one.</summary>
    public string PlatformNote
    {
        get => _platformNote;
        private set
        {
            if (!Set(ref _platformNote, value)) return;
            Raise(nameof(HasPlatformNote));
        }
    }

    public bool HasPlatformNote => _platformNote.Length > 0;

    /// <summary>The real policies, in table order. Placeholders are not rows.</summary>
    public IReadOnlyList<PowerPolicyRow> Policies
    {
        get => _policies;
        private set
        {
            _policies = value;
            Raise();
            Raise(nameof(HasPolicyRows));
        }
    }

    public bool HasPolicyRows => _policies.Count > 0;

    /// <summary>The indices of the placeholder policies, in one line; empty when there are none.</summary>
    public string PlaceholderLine
    {
        get => _placeholderLine;
        private set
        {
            if (!Set(ref _placeholderLine, value)) return;
            Raise(nameof(HasPlaceholderLine));
        }
    }

    public bool HasPlaceholderLine => _placeholderLine.Length > 0;

    /// <summary>True when the reading has any policy at all, a placeholder included.</summary>
    public bool HasAnyPolicy => HasPolicyRows || HasPlaceholderLine;

    /// <summary>Why there are no power policies to show; empty when there are.</summary>
    public string PoliciesNote
    {
        get => _policiesNote;
        private set
        {
            if (!Set(ref _policiesNote, value)) return;
            Raise(nameof(HasPoliciesNote));
        }
    }

    public bool HasPoliciesNote => _policiesNote.Length > 0;

    /// <summary>
    /// The "Show the power policies" toggle. The table is collapsed by default so that the
    /// card stays short.
    /// </summary>
    public bool ShowPolicies
    {
        get => _showPolicies;
        set
        {
            if (!Set(ref _showPolicies, value)) return;
            Raise(nameof(PoliciesExpanded));
        }
    }

    /// <summary>True while the table is shown: the toggle is on and there is something in it.</summary>
    public bool PoliciesExpanded => _showPolicies && HasAnyPolicy;

    public string ShowPoliciesLabel => ShowPoliciesText;

    /// <summary>What could not be read, one line per item; empty when everything was.</summary>
    public IReadOnlyList<string> ErrorLines
    {
        get => _errorLines;
        private set
        {
            _errorLines = value;
            Raise();
            Raise(nameof(HasErrors));
        }
    }

    public bool HasErrors => _errorLines.Count > 0;

    /// <summary>
    /// Puts a new session's capability lists in place: they give the reasons the card shows
    /// when a GPU has no platform power budget or no power policies. Makes no call; the
    /// readings already on the card stay until the GPU is read again.
    /// </summary>
    internal void ShowSession(IEnumerable<SystemGpu> gpus)
    {
        _capabilities.Clear();
        foreach (var gpu in gpus)
        {
            if (gpu?.Identity?.Id is { } id) _capabilities[id] = gpu.Capabilities ?? [];
        }

        Render();
    }

    /// <summary>The GPU the card is about; null when none is selected. Reads it when connected.</summary>
    internal void SetGpu(string? gpu)
    {
        if (string.Equals(_gpu, gpu, StringComparison.Ordinal)) return;
        _gpu = gpu;
        Render();
        StartRead();
    }

    /// <summary>Shows the selected GPU's reading and the line about it, whole. Makes no call.</summary>
    private void Render()
    {
        var gpu = _gpu;
        var reading = gpu is not null && _readings.TryGetValue(gpu, out var r) ? r : null;
        var shown = _older ? null : reading;
        var old = shown is not null && gpu is not null && !_fresh.Contains(gpu);

        var (status, caution) = DescribeStatus(shown is not null, old);
        StatusIsCaution = caution;
        StatusLine = status;
        IsOld = old;
        HasReading = shown is not null;

        var power = shown?.Power;
        var capabilities = gpu is not null && _capabilities.TryGetValue(gpu, out var c) ? c : [];
        LimitText = power is null ? string.Empty : LimitInForce(power.LimitMw);
        LimitSourceText = power is null ? string.Empty : Source(power.LimitMw, power.LimitSource);
        EnforcedText = power is null ? string.Empty : Format.Watts(power.EnforcedLimitMw);

        var platform = power?.Platform;
        HasPlatform = platform is not null;
        EnvelopeText = Format.Watts(platform?.EnvelopeMw);
        TargetText = Format.Watts(platform?.TargetMw);
        TargetBoundsText = Format.Watts(platform?.TargetLowMw) + " and " + Format.Watts(platform?.TargetHighMw);
        PlatformNote = power is null || platform is not null ? string.Empty : NoPlatform(capabilities);

        var policies = power?.Policies ?? [];
        Policies = policies.Where(p => p is { Placeholder: false }).Select(Row).ToList();
        PlaceholderLine = Placeholders(policies);
        PoliciesNote = power is null || policies.Count > 0 ? string.Empty : NoPolicies(capabilities);
        Raise(nameof(HasAnyPolicy));
        Raise(nameof(PoliciesExpanded));

        ErrorLines = (shown?.Errors ?? []).Where(e => e is not null).Select(ErrorLine).ToList();
        Raise(nameof(CanReadAgain));
    }
}
