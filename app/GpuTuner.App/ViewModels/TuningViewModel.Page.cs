using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// What the Limits page shows on its main level, worked out from what the card already holds
/// (docs/ARCHITECTURE.md, "The window's design (2026-12-02)", and its part "Decided by the owner
/// while trying the first slice", items 4 to 6): the page's state word and its one line, the
/// trial and its Keep, the last incident in one short line with its age, the few words beside
/// Apply about administrator rights, the input current a power limit needs, and which limits
/// stand on the main level and which are lines in Details. Nothing here makes a call; Keep goes
/// through <see cref="KeepProfileAsync"/>.
/// </summary>
public sealed partial class TuningViewModel
{
    // The page's state word: one or two words each, decided in this order (PageStateOf).
    public const string NotReadWord = "Not read";
    public const string NotKnownWord = "Not known";
    public const string OnTrialWord = "On trial";
    public const string AboveFactoryWord = "Above factory";
    public const string AppliedWord = "Applied";
    public const string NotTunedWord = "Not tuned";

    /// <summary>The page's line while the service does not know what is applied (Overview's bar says the same).</summary>
    public const string NotKnownLine = "GPUTuner cannot tell what it has applied to this GPU.";

    /// <summary>The bar's title while the service's answer could not be read.</summary>
    public const string NotReadTitle = "Limits not read";

    /// <summary>The bar's message while the service's answer could not be read; its own words are in Details.</summary>
    public const string NotReadMessage = "Tuning could not be read from the service.";

    /// <summary>The line on the main level when no limit of this GPU can be changed here.</summary>
    public const string NothingToChange = "No limit can be changed on this GPU. Details says why.";

    /// <summary>The short form of the note that a first change is a test; its full words are in Details.</summary>
    public const string FirstChangeShort = "Not yet confirmed on this GPU and driver: the first change is a test.";

    /// <summary>Beside Apply while a moved slider stands above its factory maximum and the window is not elevated.</summary>
    public const string AboveNeedsRights = "Above the factory maximum needs administrator rights.";

    /// <summary>The trial bar's message (the title names the profile).</summary>
    public const string TrialMessage = "It is applied and not yet kept. Keep it once the GPU has run well with it.";

    private string _incidentShort = string.Empty;
    private string _incidentTip = string.Empty;
    private string _estimateNote = string.Empty;

    /// <summary>The clock for the incident's age, in Unix seconds. Tests give their own.</summary>
    internal Func<long> Clock { get; set; } = () => DateTimeOffset.UtcNow.ToUnixTimeSeconds();

    /// <summary>The page's state word (<see cref="PageStateOf"/>); empty before anything is read.</summary>
    public string PageWord { get; private set; } = string.Empty;

    /// <summary>The look of the state word.</summary>
    public StateKind PageKind { get; private set; } = StateKind.Information;

    /// <summary>True while there is a state word to show.</summary>
    public bool HasPageWord => PageWord.Length > 0;

    /// <summary>
    /// The one line under the page's title: where the applied values came from and how long
    /// ago ("From the profile Quiet · 2 hours ago"), or that the service does not know what is
    /// applied. Empty when nothing is applied: a calm page says nothing about it.
    /// </summary>
    public string PageLine { get; private set; } = string.Empty;

    /// <summary>The tooltip of the line: since when, as a date and time.</summary>
    public string PageLineTip { get; private set; } = string.Empty;

    public bool HasPageLine => PageLine.Length > 0;

    /// <summary>True while the card cannot work at all: the service is older than this window, or its answer could not be read.</summary>
    public bool HasProblem => ProblemMessage.Length > 0;

    public string ProblemTitle => Selected()?.Kind == TuningLoadKind.OlderService ? "Service out of date" : NotReadTitle;

    /// <summary>The bar's message: the older service's two short sentences, or that the answer could not be read.</summary>
    public string ProblemMessage => Selected()?.Kind switch
    {
        TuningLoadKind.OlderService => OlderService,
        TuningLoadKind.Unreadable => NotReadMessage,
        _ => string.Empty,
    };

    /// <summary>The service's own words about an answer that could not be read, for Details; empty otherwise.</summary>
    public string ProblemDetail => Selected()?.Kind == TuningLoadKind.Unreadable ? StateNote : string.Empty;

    public bool HasProblemDetail => ProblemDetail.Length > 0;

    /// <summary>True when the temperature limit stands on the main level: it can be changed here.</summary>
    public bool TempIsMain => _canChange;

    /// <summary>
    /// The temperature limit's line in Details while it cannot be changed here: its value now
    /// and why. Empty while it is on the main level, and before anything is read.
    /// </summary>
    public string TempDetailsLine
    {
        get
        {
            var load = Selected();
            if (_canChange || load?.Kind != TuningLoadKind.Loaded) return string.Empty;
            if (load.TempLimit is not { } control) return NoControl;
            var now = control.Current is { } current ? " " + Format.Degrees(current) + "." : string.Empty;
            return LimitKinds.Temp.Heading + ":" + now + " " + StateNote;
        }
    }

    public bool HasTempDetailsLine => TempDetailsLine.Length > 0;

    /// <summary>The temperature limit's quiet line under its name, as a row's (<see cref="LimitRowViewModel.AppliedCaption"/>).</summary>
    public string TempCaption
    {
        get
        {
            var control = Selected() is { Kind: TuningLoadKind.Loaded } load ? load.TempLimit : null;
            if (control is null || !_canChange) return string.Empty;
            return LimitRowViewModel.Caption(LimitKinds.Temp, control.Applied, TempBefore(), control.Current, _sliderMoved ? _sliderMc : null);
        }
    }

    public bool HasTempCaption => TempCaption.Length > 0;

    /// <summary>What Put back does with the temperature limit, as the caption's tooltip.</summary>
    public string TempTip
    {
        get
        {
            var control = Selected() is { Kind: TuningLoadKind.Loaded } load ? load.TempLimit : null;
            return LimitRowViewModel.PutBackTip(LimitKinds.Temp, control?.Applied, TempBefore());
        }
    }

    /// <summary>The temperature limit's factory range for Details: "75 °C to 87 °C".</summary>
    public string TempFactoryText => _range is { } range ? Format.Degrees(range.MinMc) + " to " + Format.Degrees(range.MaxMc) : string.Empty;

    /// <summary>True when at least one limit stands on the main level.</summary>
    public bool HasMainRows => _canChange || LimitsPageRows.Any(row => row.IsMain);

    /// <summary>The Limits page's line before the selected GPU's limits have been read.</summary>
    public const string ReadingLimits = "Reading the limits from the service.";

    /// <summary>What the page says before anything is read; empty once the answer is in.</summary>
    public string WaitingText => _gpu is not null && Selected() is null ? ReadingLimits : string.Empty;

    public bool HasWaitingText => WaitingText.Length > 0;

    /// <summary>True while the card of rows has something in it: a row, or the line that there is none.</summary>
    public bool ShowsLimitCard => HasMainRows || ShowNothingToChange;

    /// <summary>True when the service's answer was read and yet no limit can be changed here.</summary>
    public bool ShowNothingToChange => Selected()?.Kind == TuningLoadKind.Loaded && !HasMainRows;

    /// <summary>True when Details has a line for a limit that is read-only, unavailable or has no usable range.</summary>
    public bool HasDetailsRows => TempDetailsLine.Length > 0 || LimitsPageRows.Any(row => row.IsInDetails);

    /// <summary>
    /// The short note that a first change is a test, once for the page, while a limit on the
    /// main level is not yet confirmed. The full words (the service's own where it gave them)
    /// are in Details.
    /// </summary>
    public string FirstChangeNote =>
        (_canChange && Selected()?.TempLimit?.State == CapabilityState.Unverified)
        || LimitsPageRows.Any(row => row.IsMain && row.TestNote is not null)
            ? FirstChangeShort
            : string.Empty;

    public bool HasFirstChangeNote => FirstChangeNote.Length > 0;

    /// <summary>The service's notes about the limits, said once each, for Details: the full words of the note that a first change is a test, and any other.</summary>
    public string NotesText
    {
        get
        {
            var notes = new List<string>();
            if (_canChange && StateNote.Length > 0) notes.Add(StateNote);
            if (TestNote.Length > 0) notes.Add(TestNote);
            foreach (var row in LimitsPageRows.Where(r => r.IsMain && r.HasNote)) notes.Add(row.Name + ": " + row.Note);
            return string.Join(" ", notes.Distinct(StringComparer.Ordinal));
        }
    }

    public bool HasNotesText => NotesText.Length > 0;

    /// <summary>
    /// The few words beside Apply about administrator rights, while a moved slider stands above
    /// its factory maximum and the window does not have them; empty otherwise. After a refusal
    /// for want of rights the outcome line says it, and it is not said twice.
    /// </summary>
    /// <remarks>
    /// With the rights, while a moved slider stands above the maximum in force and nothing stands
    /// in the way, it says instead that applying reloads the graphics driver (a raise first).
    /// </remarks>
    public string RightsNote =>
        _refusedForRights ? string.Empty
        : !Elevated() ? (MovedAbove() is not null ? AboveNeedsRights : string.Empty)
        : MovedWouldRaise() && _raise is null && Obstacle() is null ? RaiseReloadsNote
        : string.Empty;

    public bool HasRightsNote => RightsNote.Length > 0;

    /// <summary>The profile applied on the selected GPU while it is on trial; null otherwise.</summary>
    public ProfileRowViewModel? TrialRow =>
        Selected() is { IsApplied: true, IsUnknown: false }
            ? Profiles.FirstOrDefault(row => row.IsApplied && row.Profile.State == ProfileState.OnTrial)
            : null;

    /// <summary>
    /// True while a profile, or a raise of the maximum, is on trial on the selected GPU: the bar
    /// with Keep is shown. One trial is shown at a time, the raise's first: while it stands the
    /// profile's Keep is on the Profiles page.
    /// </summary>
    public bool HasTrial => RaiseOnTrial || TrialRow is not null;

    /// <summary>The trial bar's message: the raise's, or when its Keep becomes possible while it must wait; else the profile's.</summary>
    public string TrialText => RaiseOnTrial
        ? Override is { KeepShortLine.Length: > 0 } ov ? ov.KeepShortLine : RaiseTrialMessage
        : TrialMessage;

    /// <summary>
    /// True while Apply is the page's primary button: no profile is on trial. During a trial the
    /// one thing waiting on the user is whether to keep it, so Keep on the trial bar is primary
    /// and Apply takes the standard look.
    /// </summary>
    public bool ApplyIsPrimary => !HasTrial;

    /// <summary>The trial bar's title: "Keep the profile Quiet?", or for a raise "Maximums raised to 262 W, 283.0 A and 18.7 A."</summary>
    public string TrialTitle => RaiseOnTrial ? RaiseTrialTitle
        : TrialRow is { } row ? "Keep " + ProfileNamed(row.Name) + "?" : string.Empty;

    /// <summary>True while the bar's Keep may be pressed: the raise's as the override's Keep, with its wait.</summary>
    public bool CanKeepTrial => RaiseOnTrial ? Override?.CanKeep == true : TrialRow?.CanKeep == true;

    /// <summary>
    /// What the last Keep came to, under the trial bar, when that Keep was pressed there or on
    /// the Profiles page; empty otherwise. Its words are the profile line's, or the override's
    /// after the raise's Keep.
    /// </summary>
    public string KeepMessage => _raiseKeepPressed ? Override?.KeepRemoveMessage ?? string.Empty
        : _lastProfileCallWasKeep ? ProfileMessage : string.Empty;

    public bool HasKeepMessage => KeepMessage.Length > 0;

    private bool _lastProfileCallWasKeep;

    /// <summary>Keep on the trial bar: the raise on trial is kept as the override's Keep does; else the profile, as its row's Keep does.</summary>
    public async Task KeepTrialAsync()
    {
        if (RaiseOnTrial && Override is { } ov)
        {
            _raiseKeepPressed = true;
            await ov.KeepAsync();
            Render();
            return;
        }

        _raiseKeepPressed = false;
        if (TrialRow is { } row) await KeepProfileAsync(row.Id);
    }

    /// <summary>
    /// The last incident in one short line with its age: "Last incident, 3 days ago: applied
    /// values were dropped." Empty when there is none, or while what is applied is not known
    /// (the page's line says that). The account is in Details.
    /// </summary>
    public string IncidentShort { get => _incidentShort; private set => Set(ref _incidentShort, value); }

    /// <summary>The incident's date and time, as the short line's tooltip.</summary>
    public string IncidentTip { get => _incidentTip; private set => Set(ref _incidentTip, value); }

    public bool HasIncidentShort => _incidentShort.Length > 0;

    /// <summary>The one sentence in Details that names the input current figure as an estimate; empty while there is none.</summary>
    public string EstimateNote
    {
        get => _estimateNote;
        private set
        {
            if (!Set(ref _estimateNote, value)) return;
            Raise(nameof(HasEstimateNote));
        }
    }

    public bool HasEstimateNote => _estimateNote.Length > 0;

    /// <summary>True while a call of the card's own is out: an event that arrives meanwhile is followed by the call's own read.</summary>
    internal bool IsCalling => _calling;

    /// <summary>
    /// Told after every apply, put back or applied profile of this window's that the service
    /// carried out, with the GPU: what decides the power limit is read again (item 6). The
    /// window sets it.
    /// </summary>
    public Action<string>? Changed { get; set; }

    /// <summary>
    /// The page's state word, its look, and its line, decided in this order: the answer could
    /// not be read ("Not read"); the service does not know what is applied ("Not known"); a
    /// profile is on trial ("On trial"); a value applied lies above its factory maximum ("Above
    /// factory"); values of this app are applied ("Applied"); otherwise "Not tuned".
    /// </summary>
    internal static (string Word, StateKind Kind) PageStateOf(bool notRead, bool unknown, bool onTrial, bool above, bool applied) =>
        notRead ? (NotReadWord, StateKind.Problem)
        : unknown ? (NotKnownWord, StateKind.Problem)
        : onTrial ? (OnTrialWord, StateKind.Attention)
        : above ? (AboveFactoryWord, StateKind.Attention)
        : applied ? (AppliedWord, StateKind.Fine)
        : (NotTunedWord, StateKind.Fine);

    /// <summary>
    /// Where the applied values came from, and how long ago: "From the profile Quiet · 2 hours
    /// ago", "From the profile Quiet at start-up · yesterday", "Set by hand · just now".
    /// </summary>
    internal static string SourceLine(TuningState state, ProfilesLoad? profiles, long now)
    {
        var name = profiles?.Find(state.Profile) is { } known ? ProfileNamed(known.Name) : "a profile";
        var from = state.Source switch
        {
            TuningSource.StartUp => "From " + name + " at start-up",
            TuningSource.PluggedIn => "From " + name + ", plugged in",
            TuningSource.OnBattery => "From " + name + ", on battery",
            TuningSource.Profile or TuningSource.AfterUpdate => "From " + name,
            _ when state.Profile is not null => "From " + name,
            _ => "Set by hand",
        };
        return state.AppliedAtUnixS is { } at ? from + " · " + Format.Ago(at, now) : from;
    }

    /// <summary>
    /// The incident in a few words, after "Last incident, 3 days ago: ". The service's own
    /// account is in Details.
    /// </summary>
    internal static string IncidentWords(TuningIncidentKind kind) => kind switch
    {
        TuningIncidentKind.Dropped => "applied values were dropped.",
        TuningIncidentKind.Lost => "applied values were lost when Windows or the driver restarted.",
        TuningIncidentKind.RevertedAtStart => "values were put back when the service started.",
        TuningIncidentKind.UnresolvedAtStart => "the service found other values when it started.",
        TuningIncidentKind.ApplyFailed => "an apply failed and was put back.",
        TuningIncidentKind.PutBackFailed => "values could not be put back.",
        TuningIncidentKind.SetAside => "the safeguard set a raised limit aside.",
        TuningIncidentKind.TestFailed => "a test of what was applied failed.",
        TuningIncidentKind.SuspectAtStart => "the PC may have gone down under a profile applied automatically.",
        TuningIncidentKind.StartApplyRefused or TuningIncidentKind.SwitchRefused => "a profile was not applied automatically.",
        _ => "the service recorded an incident.",
    };

    /// <summary>The short incident line for <paramref name="incident"/>, with its age at <paramref name="now"/>.</summary>
    internal static string IncidentLineShort(TuningIncident incident, long now) =>
        "Last incident, " + Format.Ago(incident.AtUnixS, now) + ": " + IncidentWords(incident.Kind);

    /// <summary>The temperature limit's value from before this app's first change; null when none is named.</summary>
    private long? TempBefore() =>
        Selected() is { IsApplied: true, State: { } state } ? LimitValues.Get(state.Before, LimitKinds.Temp) : null;

    /// <summary>Works the page's main level out again from what the card holds. Makes no call.</summary>
    private void RenderPage(TuningLoad? load)
    {
        var applied = load?.IsApplied == true;
        var above = applied && Limits.Any(row => row.Applied is { } value && row.Range is { } range && range.IsAbove(value));
        var notRead = load?.Kind is TuningLoadKind.OlderService or TuningLoadKind.Unreadable;
        var (word, kind) = PageStateOf(notRead, _unknown, HasTrial, above, applied);
        PageWord = load is null ? string.Empty : word;
        PageKind = kind;
        var now = SafeNow();
        PageLine = _unknown ? NotKnownLine
            : applied && load?.State is { } state ? SourceLine(state, _profiles, now)
            : string.Empty;
        PageLineTip = applied && load?.State?.AppliedAtUnixS is { } since ? "Since " + Format.LocalTime(since) : string.Empty;

        var incident = _unknown ? null : load?.State?.LastIncident;
        IncidentShort = incident is null ? string.Empty : IncidentLineShort(incident, now);
        IncidentTip = incident is null ? string.Empty : Format.LocalTime(incident.AtUnixS);
        ShowCurrentHint();

        foreach (var name in PageProperties) Raise(name);
        foreach (var name in RaiseProperties) Raise(name);
    }

    private static readonly string[] PageProperties =
    [
        nameof(PageWord), nameof(PageKind), nameof(HasPageWord), nameof(PageLine), nameof(PageLineTip), nameof(HasPageLine),
        nameof(HasProblem), nameof(ProblemTitle), nameof(ProblemMessage), nameof(ProblemDetail), nameof(HasProblemDetail),
        nameof(TempIsMain), nameof(TempDetailsLine), nameof(HasTempDetailsLine),nameof(TempCaption), nameof(HasTempCaption), nameof(TempTip),
        nameof(TempFactoryText), nameof(HasMainRows), nameof(ShowsLimitCard), nameof(WaitingText), nameof(HasWaitingText), nameof(ShowNothingToChange), nameof(HasDetailsRows),
        nameof(FirstChangeNote), nameof(HasFirstChangeNote), nameof(NotesText), nameof(HasNotesText),
        nameof(RightsNote), nameof(HasRightsNote), nameof(TrialRow), nameof(HasTrial), nameof(ApplyIsPrimary), nameof(TrialTitle),
        nameof(CanKeepTrial), nameof(KeepMessage), nameof(HasKeepMessage), nameof(HasIncidentShort),
        nameof(ShowsCard), nameof(ShowsButtons), nameof(HasReadOnlyDetails),
    ];

    /// <summary>The clock, or 0 when it cannot say (every age is then "just now" at worst, never a failure).</summary>
    private long SafeNow()
    {
        try
        {
            return Clock();
        }
        // Deliberately broad: an age that cannot be worked out is not worth a failure.
        catch (Exception)
        {
            return 0;
        }
    }

    /// <summary>
    /// Puts the input current a power limit needs on the input current row (item 4): the factory
    /// input current maximum times the power limit as its slider stands over the factory power
    /// maximum; the attention look when the input current chosen lies below it. Nothing when
    /// either control is missing, unavailable or has no factory maximum, or the factory power
    /// maximum is zero.
    /// </summary>
    private void ShowCurrentHint()
    {
        var power = Limits.FirstOrDefault(row => row.Id == ControlId.PowerLimit);
        var input = Limits.FirstOrDefault(row => row.Id == ControlId.InputCurrentLimit);
        foreach (var row in Limits.Where(r => !ReferenceEquals(r, input))) row.ShowHint(string.Empty, false);
        if (input is null) return;
        if (power is not { IsListed: true, FactoryMax: { } powerMax, Standing: { } chosenPower } || !input.IsListed
            || input.FactoryMax is not { } inputMax
            || CurrentEstimate.NeededMa(chosenPower, powerMax, inputMax) is not { } needed)
        {
            input.ShowHint(string.Empty, false);
            EstimateNote = string.Empty;
            return;
        }

        var shortOf = input.Standing is { } chosenInput && CurrentEstimate.IsShort(chosenInput, chosenPower, powerMax, inputMax);
        input.ShowHint(CurrentEstimate.Text(chosenPower, needed), shortOf);
        EstimateNote = CurrentEstimate.Explanation(powerMax, inputMax);
    }
}
