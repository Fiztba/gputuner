using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The dashboard's Tuning card: the limits of the selected GPU (the temperature limit, and
/// under it the power limit, the current limits and the platform power budget, as the service
/// lists them), and under those the profiles stored for that GPU's model. The card itself
/// changes nothing. Apply and Put back
/// ask the service, which validates, journals, writes and reads back; the profile buttons ask
/// it to store, apply, keep or delete a profile. The card shows what the service answers.
/// Every member must be used on the UI thread.
/// </summary>
/// <remarks>
/// What is shown comes from one complete answer per GPU (<see cref="TuningLoad"/>) and one
/// about the stored profiles (<see cref="ProfilesLoad"/>), each read in full and then put in
/// place of the one before it. A call that fails, or a connection that drops, therefore leaves
/// the card exactly as it was. This file holds what is shown of the temperature limit; the
/// other limits are in TuningViewModel.Limits.cs (their rows in LimitRowViewModel.cs, the
/// sentences in TuningViewModel.LimitText.cs); the calls are in TuningViewModel.Calls.cs and
/// the sentences in TuningViewModel.Text.cs. The
/// profile section has the same three parts in TuningViewModel.Profiles.cs,
/// TuningViewModel.ProfileCalls.cs and TuningViewModel.ProfileText.cs.
/// </remarks>
public sealed partial class TuningViewModel : ObservableObject
{
    private readonly Dictionary<string, TuningLoad> _loads = new(StringComparer.Ordinal);
    private readonly Dictionary<string, long?> _live = new(StringComparer.Ordinal);
    private readonly Dictionary<string, long> _lastLive = new(StringComparer.Ordinal);
    private string? _gpu;
    private TempLimitRange? _range;
    private long _sliderMc;
    private bool _sliderMoved;
    private bool _canChange;
    private bool _mayPutBack;
    private bool _unknown;
    private string _minimumText = string.Empty;
    private string _maximumText = string.Empty;
    private string _currentText = "Now: " + Format.NotAvailable;
    private string _appliedText = string.Empty;
    private string _stateNote = string.Empty;
    private bool _stateNoteIsCaution;
    private string _appliedLine = string.Empty;
    private bool _appliedLineIsCaution;
    private string _incidentLine = string.Empty;
    private string _message = string.Empty;
    private bool _messageIsError;

    /// <summary>Lower end of the slider in degrees C; 0 while there is no range to offer.</summary>
    public double SliderMinimum => _range?.MinDegrees ?? 0;

    /// <summary>Upper end of the slider in degrees C; 1 while there is no range to offer.</summary>
    public double SliderMaximum => _range?.MaxDegrees ?? 1;

    /// <summary>Distance between two values the slider offers, in degrees C.</summary>
    public double SliderStep => _range?.StepDegrees ?? 1;

    /// <summary>
    /// The slider's position in degrees C. Whatever is written is moved to the nearest value
    /// the control offers and kept inside its range, and is ignored while nothing can be
    /// changed.
    /// </summary>
    public double SliderDegrees
    {
        get => _range is null ? 0 : _sliderMc / 1000.0;
        set
        {
            if (_range is not { } range || !CanMoveSlider) return;
            var snapped = range.SnapDegrees(value);
            if (snapped == _sliderMc) return;
            _sliderMc = snapped;
            _sliderMoved = true;
            Raise();
            Raise(nameof(SliderText));
            Raise(nameof(TempCaption));
            Raise(nameof(HasTempCaption));
        }
    }

    /// <summary>The value Apply would send, shown as the slider moves; "n/a" without a range.</summary>
    public string SliderText => _range is null ? Format.NotAvailable : Format.Degrees(_sliderMc);

    public string MinimumText { get => _minimumText; private set => Set(ref _minimumText, value); }

    public string MaximumText { get => _maximumText; private set => Set(ref _maximumText, value); }

    /// <summary>The value the hardware holds now, as the service last read it.</summary>
    public string CurrentText { get => _currentText; private set => Set(ref _currentText, value); }

    /// <summary>What this app applied; shown only when it differs from the current value.</summary>
    public string AppliedText
    {
        get => _appliedText;
        private set
        {
            if (!Set(ref _appliedText, value)) return;
            Raise(nameof(HasAppliedText));
        }
    }

    public bool HasAppliedText => _appliedText.Length > 0;

    public string ReduceOnlyNoteText => ReduceOnlyNote;

    /// <summary>
    /// Why the control is as it is: the note that the first change is a test, the reason it is
    /// read-only or unavailable, or that the installed service is older than this window.
    /// </summary>
    public string StateNote
    {
        get => _stateNote;
        private set
        {
            if (!Set(ref _stateNote, value)) return;
            Raise(nameof(HasStateNote));
        }
    }

    public bool HasStateNote => _stateNote.Length > 0;

    /// <summary>True when the note says the card cannot work, not merely how the control is.</summary>
    public bool StateNoteIsCaution { get => _stateNoteIsCaution; private set => Set(ref _stateNoteIsCaution, value); }

    /// <summary>
    /// What this app has applied, from which profile and since when; that nothing is; or that
    /// the service does not know, with its reason.
    /// </summary>
    public string AppliedLine
    {
        get => _appliedLine;
        private set
        {
            if (!Set(ref _appliedLine, value)) return;
            Raise(nameof(HasAppliedLine));
        }
    }

    public bool HasAppliedLine => _appliedLine.Length > 0;

    /// <summary>True when the line says that what is applied is not known.</summary>
    public bool AppliedLineIsCaution
    {
        get => _appliedLineIsCaution;
        private set => Set(ref _appliedLineIsCaution, value);
    }

    /// <summary>The last time applied values went away by themselves; empty when there is none.</summary>
    public string IncidentLine
    {
        get => _incidentLine;
        private set
        {
            if (!Set(ref _incidentLine, value)) return;
            Raise(nameof(HasIncidentLine));
            Raise(nameof(HasIncidentDetails));
        }
    }

    public bool HasIncidentLine => _incidentLine.Length > 0;

    /// <summary>
    /// What the last Apply or Put back came to; empty when there is nothing to say. What a
    /// profile's button came to is said under the profiles, in <see cref="ProfileMessage"/>.
    /// </summary>
    public string Message
    {
        get => _message;
        private set
        {
            if (!Set(ref _message, value)) return;
            Raise(nameof(HasMessage));
            RaiseOutcome();
        }
    }

    public bool HasMessage => _message.Length > 0;

    public bool MessageIsError
    {
        get => _messageIsError;
        private set
        {
            if (Set(ref _messageIsError, value)) RaiseOutcome();
        }
    }

    /// <summary>True while the slider may be moved: the control can be changed and no call is running.</summary>
    public bool CanMoveSlider => _client is not null && _canChange && !_calling;

    /// <summary>
    /// True while Apply may be pressed: there is something to send (a moved slider, or else the
    /// temperature limit as today). False during any call, the card's own reads included, while
    /// the service does not know what is applied (it applies nothing on top of that), and while
    /// a moved slider stands above its factory maximum and the window does not run as
    /// administrator (the service would refuse it).
    /// </summary>
    /// <remarks>
    /// Above the maximum in force (a raise first, TuningViewModel.Raise.cs) also not while
    /// something stands in the way of the raise, while one runs, or while the override is busy.
    /// </remarks>
    /// <remarks>
    /// A moved CPU limit (TuningViewModel.Cpu.cs) is enough on its own; with a GPU slider moved
    /// too, the GPU's conditions hold as well, since the CPU limits follow the GPU's apply.
    /// </remarks>
    public bool CanApply =>
        _client is not null && !_calling && !_reading && _raise is null && !CpuCalling
        && (CpuMoved && !GpuMoved || GpuMayApply);

    private bool GpuMayApply =>
        !_unknown
        && (_canChange || MovedLimits().Count > 0 || Fans.Moved || Clocks.Moved)
        && (MovedAbove() is null || Elevated())
        && (!MovedWouldRaise() || (Override is { IsBusy: false } && Obstacle() is null));

    /// <summary>
    /// True while Put back may be pressed: the service says something of this app is applied,
    /// or that it does not know what is, or a CPU limit is applied, and no call is running. It
    /// does not depend on the control's state, because putting back must stay possible for as
    /// long as anything is, or may be, applied.
    /// </summary>
    public bool CanPutBack =>
        _client is not null && !_calling && !_reading && _raise is null && !CpuCalling
        && ((_gpu is not null && _mayPutBack) || CpuApplied);

    /// <summary>
    /// Puts a new session's answers in place of everything the card knew: one answer per GPU
    /// id, the stored profiles, and each GPU's model (its PCI ids; null where it has none), by
    /// which its profiles are found. Makes no call. Events that arrived while the session was
    /// being read stay noted and are followed up once <see cref="SetClient"/> hands over the
    /// connection.
    /// </summary>
    internal void ShowSession(
        IReadOnlyDictionary<string, TuningLoad> loads,
        ProfilesLoad? profiles = null,
        IReadOnlyDictionary<string, PciIds?>? models = null)
    {
        _loads.Clear();
        foreach (var (gpu, load) in loads) _loads[gpu] = load;
        _models.Clear();
        if (models is not null)
        {
            foreach (var (gpu, model) in models) _models[gpu] = model;
        }

        _profiles = profiles;
        _live.Clear();
        _lastLive.Clear();
        _sliderMoved = false;
        _refusedForRights = false;
        RestLimits();
        Report(string.Empty, isError: false);
        Render();
    }

    /// <summary>The GPU the card is about; null when none is selected.</summary>
    internal void SetGpu(string? gpu)
    {
        if (string.Equals(_gpu, gpu, StringComparison.Ordinal)) return;
        _gpu = gpu;
        _sliderMoved = false;
        _refusedForRights = false;
        _raiseKeepPressed = false;
        RestLimits();
        // The result line was about the GPU that was selected before.
        Report(string.Empty, isError: false);
        Render();
    }

    /// <summary>
    /// The temperature limit in a GPU's latest live reading; null when the reading has none.
    /// It is shown only where the service gave no current value for the control. When it
    /// changes to something other than what the card last read, the card reads that GPU again,
    /// so a change made by another program does not leave a stale value on the card.
    /// </summary>
    internal void ObserveLimit(string gpu, long? tempLimitMc)
    {
        _live[gpu] = tempLimitMc;
        if (tempLimitMc is { } now)
        {
            var changed = _lastLive.TryGetValue(gpu, out var before) && before != now;
            _lastLive[gpu] = now;
            if (changed && _loads.TryGetValue(gpu, out var load)
                && load.Kind == TuningLoadKind.Loaded && load.TempLimit?.Current != now)
            {
                _stale.Add(gpu);
                Pump();
            }
        }

        if (string.Equals(gpu, _gpu, StringComparison.Ordinal)) RenderCurrent(Selected());
    }

    /// <summary>A pushed <c>tuning</c> event: what is applied on a GPU changed, so read it again.</summary>
    internal void OnTuningEvent(TuningState state)
    {
        if (state?.Gpu is not { } gpu) return;
        _stale.Add(gpu);
        Pump();
    }

    /// <summary>
    /// Something outside the card changed what a GPU's controls offer: the power-ceiling
    /// override's state, which decides how far a limit may go. The card reads that GPU again.
    /// </summary>
    internal void ReadAgain(string? gpu)
    {
        if (gpu is null) return;
        _stale.Add(gpu);
        Pump();
    }

    private TuningLoad? Selected() =>
        _gpu is { } gpu && _loads.TryGetValue(gpu, out var load) ? load : null;

    /// <summary>The selected GPU's answer, for the Tests page.</summary>
    internal TuningLoad? SelectedLoad => Selected();

    /// <summary>Told after every change of what the card shows: the Tests page tests what is applied.</summary>
    internal Action? Rendered { get; set; }

    /// <summary>The versions a profile's pass has to be of; null while the service knows no tests.</summary>
    internal Func<TestVersions?>? TestVersions { get; set; }

    /// <summary>Shows everything again without a call: something the rows say has changed elsewhere.</summary>
    internal void RenderAgain() => Render();

    /// <summary>Values in short, as a profile's row on the selected GPU has them.</summary>
    internal string ShortValuesOf(TuningValues values) => ShortProfileValues(values, Controls(Selected()));

    /// <summary>For Overview's state word: the service says values of this app are in force on the selected GPU.</summary>
    internal bool SelectedIsApplied => Selected()?.IsApplied == true;

    /// <summary>For Overview's state word: the service says it does not know what is applied on the selected GPU.</summary>
    internal bool SelectedIsUnknown => Selected()?.IsUnknown == true;

    /// <summary>For Overview's state word: the profile applied on the selected GPU is on trial.</summary>
    internal bool SelectedOnTrial => Profiles.Any(row => row.IsApplied && row.Profile.State == ProfileState.OnTrial);

    /// <summary>
    /// Shows one result line and takes the other away: the card says what the latest request
    /// came to, under the part it belonged to. An empty message clears both.
    /// </summary>
    private void Report(string message, bool isError, bool aboutProfiles = false)
    {
        MessageIsError = isError && !aboutProfiles;
        Message = aboutProfiles ? string.Empty : message;
        ProfileMessageIsError = isError && aboutProfiles;
        ProfileMessage = aboutProfiles ? message : string.Empty;
    }

    private void RaiseEnabled()
    {
        Raise(nameof(CanMoveSlider));
        Raise(nameof(CanApply));
        Raise(nameof(CanApplyPending));
        Raise(nameof(CanPutBack));
        Raise(nameof(CanNameProfile));
        Raise(nameof(CanSaveProfile));
        Raise(nameof(SaveProfileNote));
        Raise(nameof(HasSaveProfileNote));
        ShowLimitSwitches();
        ShowProfileSwitches(Selected());
        Raise(nameof(CanKeepTrial));
        Raise(nameof(TrialRow));
        Raise(nameof(HasTrial));
        Raise(nameof(ApplyIsPrimary));
        Raise(nameof(TrialTitle));
        Rendered?.Invoke();
    }

    /// <summary>Shows the selected GPU's answer, whole. Makes no call.</summary>
    private void Render()
    {
        var load = Selected();
        var control = load?.Kind == TuningLoadKind.Loaded ? load.TempLimit : null;
        var range = TempLimitRange.From(control);
        // Offered only when the service says it can be written, gives a range the slider can
        // show, and marks the limit as one that only goes down (hard rule 6).
        _canChange = range is not null
            && control is { State: CapabilityState.Available or CapabilityState.Unverified, ReduceOnly: true };
        _mayPutBack = load?.MayPutBack == true;
        _unknown = load?.IsUnknown == true;

        if (range is { } offered)
        {
            // A value the user chose and has not applied stays, inside the range as it is now.
            // Otherwise the slider sits on what this app applied, else on the current value,
            // else at the top of the range, which is the end that changes least.
            var resting = control?.Applied ?? control?.Current;
            _sliderMc = _sliderMoved && _canChange ? offered.Snap(_sliderMc)
                : resting is { } value ? offered.Snap(value)
                : offered.MaxMc;
        }

        if (!_canChange) _sliderMoved = false;
        _range = range;

        // Ends before the position: the slider keeps a position inside the ends it has.
        Raise(nameof(SliderMinimum));
        Raise(nameof(SliderMaximum));
        Raise(nameof(SliderStep));
        Raise(nameof(SliderDegrees));
        Raise(nameof(SliderText));
        MinimumText = range is { } r ? Format.Degrees(r.MinMc) : string.Empty;
        MaximumText = range is { } s ? Format.Degrees(s.MaxMc) : string.Empty;
        RenderCurrent(load);

        var (note, caution) = DescribeState(load, control, range is not null);
        StateNoteIsCaution = caution;
        StateNote = note;
        RenderLimits(load);
        AppliedLineIsCaution = _unknown;
        AppliedLine = DescribeApplied(load, _profiles);
        // While what is applied is not known, the last incident is the service's reason, and
        // the line above has just given it.
        IncidentLine = _unknown ? string.Empty : DescribeIncident(load?.State?.LastIncident);
        RenderProfiles(load);
        RaiseEnabled();
        // After the profiles' switches: whether the fans are on trial follows the rows' state.
        RenderFans(load);
        RenderClocks(load);
        RenderPage(load);
    }

    /// <summary>
    /// The current value and, when it differs, what this app applied. The service's reading of
    /// the control comes first; where it gave none, the latest live reading stands in.
    /// </summary>
    private void RenderCurrent(TuningLoad? load)
    {
        var control = load?.Kind == TuningLoadKind.Loaded ? load.TempLimit : null;
        var current = control?.Current ?? (_gpu is { } gpu && _live.TryGetValue(gpu, out var live) ? live : null);
        CurrentText = "Now: " + Format.Degrees(current);
        AppliedText = control?.Applied is { } applied && applied != current
            ? "Applied by this app: " + Format.Degrees(applied)
            : string.Empty;
    }
}
