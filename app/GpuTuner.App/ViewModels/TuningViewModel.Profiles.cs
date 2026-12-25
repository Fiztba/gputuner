using System.Collections.ObjectModel;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    private readonly Dictionary<string, PciIds?> _models = new(StringComparer.Ordinal);
    private ProfilesLoad? _profiles;
    private bool _profilesStale;
    private bool _showProfiles;
    private bool _showProfileSave;
    private string _profilesNote = string.Empty;
    private bool _profilesNoteIsCaution;
    private string _profileName = string.Empty;
    private string _profileMessage = string.Empty;
    private bool _profileMessageIsError;

    /// <summary>
    /// The profiles stored for the selected GPU's model, in the service's order. A profile made
    /// for another model is not listed: the service would not apply it to this GPU.
    /// </summary>
    public ObservableCollection<ProfileRowViewModel> Profiles { get; } = [];

    public bool HasProfiles => Profiles.Count > 0;

    /// <summary>
    /// True while the card has a profile section to show: a GPU is selected, the service knows
    /// tuning, and it was asked about profiles. A service that knows tuning but not profiles
    /// still has the section, with the "older service" line in it.
    /// </summary>
    public bool ShowProfiles { get => _showProfiles; private set => Set(ref _showProfiles, value); }

    /// <summary>True while the name box and its button are shown: the list of profiles was read.</summary>
    public bool ShowProfileSave { get => _showProfileSave; private set => Set(ref _showProfileSave, value); }

    /// <summary>
    /// Why the section is as it is: no profile is stored yet for this model, the profiles could
    /// not be read, or the installed service is older than this window.
    /// </summary>
    public string ProfilesNote
    {
        get => _profilesNote;
        private set
        {
            if (!Set(ref _profilesNote, value)) return;
            Raise(nameof(HasProfilesNote));
        }
    }

    public bool HasProfilesNote => _profilesNote.Length > 0;

    /// <summary>True when the note says the section cannot work, not merely that it is empty.</summary>
    public bool ProfilesNoteIsCaution
    {
        get => _profilesNoteIsCaution;
        private set => Set(ref _profilesNoteIsCaution, value);
    }

    public string AtStartNoteText => HasBattery ? AutomaticNote : AtStartNote;

    /// <summary>The heading over that rule in Details.</summary>
    public string AtStartHeading => HasBattery ? "Applying automatically" : "Starting with Windows";

    /// <summary>Over the first switch of each row.</summary>
    public string FirstSwitchHeading => HasBattery ? "Plugged in" : "Start with Windows";

    private bool _hasBattery;

    /// <summary>True on a PC with a battery: a profile then has a switch for each power source.</summary>
    public bool HasBattery
    {
        get => _hasBattery;
        private set
        {
            if (!Set(ref _hasBattery, value)) return;
            Raise(nameof(AtStartNoteText));
            Raise(nameof(AtStartHeading));
            Raise(nameof(FirstSwitchHeading));
            RenderAgain();
        }
    }

    /// <summary>The PC's newest reading: whether there is a battery. One that cannot tell changes nothing.</summary>
    internal void ObserveSystem(SystemSample? sample)
    {
        if (sample?.BatteryPresent is { } present) HasBattery = present;
    }

    private bool _hasRaisedProfile;

    /// <summary>True when a listed profile holds a limit above its factory maximum: the rule for it is shown under the list.</summary>
    public bool HasRaisedProfile { get => _hasRaisedProfile; private set => Set(ref _hasRaisedProfile, value); }

    /// <summary>The rule for a profile above the factory maximum and "Apply when Windows starts".</summary>
    public string RaisedAtStartNoteText => RaisedAtStartNote;

    /// <summary>
    /// The name box. Whatever is typed is sent as it is: the service decides whether a name is
    /// too long or already used, and its sentence is shown. Nothing is sent without a name:
    /// "Save as profile" is off until one is typed.
    /// </summary>
    public string ProfileName
    {
        get => _profileName;
        set
        {
            if (Set(ref _profileName, value ?? string.Empty)) Raise(nameof(CanSaveProfile));
        }
    }

    /// <summary>
    /// True while a name may be typed: a slider has a value of the user's choosing to store
    /// and the list of profiles is known. It does not follow the card's own reads, so that the
    /// box does not lose the keyboard while a name is being typed.
    /// </summary>
    public bool CanNameProfile =>
        _client is not null && (_canChange || Limits.Any(row => row.CanChange) || Fans.CanChange || Clocks.CanChange)
        && _profiles is { Kind: ProfilesLoadKind.Loaded };

    /// <summary>
    /// True while "Save as profile" may be pressed: there is something to store, a name is typed
    /// (blanks alone are none), and no call is running. Where the temperature limit cannot be
    /// set, nothing is applied by this app and no slider was moved, there is nothing to store;
    /// <see cref="SaveProfileNote"/> then says so.
    /// </summary>
    public bool CanSaveProfile =>
        CanNameProfile && HasProfileValues && !string.IsNullOrWhiteSpace(_profileName) && !_calling && !_reading;

    /// <summary>
    /// Under the name box, while the box may be typed in but there is nothing to store: why
    /// "Save as profile" is off, and what makes it work. Empty otherwise.
    /// </summary>
    public string SaveProfileNote => CanNameProfile && !HasProfileValues ? NothingToSave : string.Empty;

    public bool HasSaveProfileNote => SaveProfileNote.Length > 0;

    /// <summary>True when a new profile would store at least one value.</summary>
    private bool HasProfileValues => !LimitValues.IsEmpty(ProfileValues());

    /// <summary>What the last request about a profile came to; empty when there is nothing to say.</summary>
    public string ProfileMessage
    {
        get => _profileMessage;
        private set
        {
            if (!Set(ref _profileMessage, value)) return;
            Raise(nameof(HasProfileMessage));
            Raise(nameof(KeepMessage));
            Raise(nameof(HasKeepMessage));
        }
    }

    public bool HasProfileMessage => _profileMessage.Length > 0;

    public bool ProfileMessageIsError
    {
        get => _profileMessageIsError;
        private set => Set(ref _profileMessageIsError, value);
    }

    /// <summary>
    /// A pushed <c>profiles</c> event from the connection <paramref name="from"/>: the whole
    /// list as it is now. It is shown as it is when nothing else is in flight, because the
    /// card has then seen every answer that was sent before it. In every other case (a call or
    /// a read of the card is running, the session is still being read, the event is from an
    /// earlier connection) an answer that is older than the event may still be on its way, so
    /// the card asks for the list again once it can.
    /// </summary>
    internal void OnProfilesEvent(ServiceClient? from, IReadOnlyList<Profile>? profiles)
    {
        if (_client is null || !ReferenceEquals(from, _client) || _calling || _reading)
        {
            _profilesStale = true;
            Pump();
            return;
        }

        var list = ProfilesLoad.From(profiles);
        if (list.SameAs(_profiles)) return;
        _profiles = list;
        // The result line described what was there before this change.
        Report(string.Empty, isError: false);
        Render();
    }

    /// <summary>
    /// Called with every stored profile, and with those listed for the selected GPU, each time the
    /// list is shown: the card for the shortcuts follows it.
    /// </summary>
    internal Action<IReadOnlyList<Profile>, IReadOnlyList<Profile>>? ProfilesShown { get; set; }

    /// <summary>The row of the profile <paramref name="id"/>, if it is listed now.</summary>
    private ProfileRowViewModel? Row(string? id) =>
        Profiles.FirstOrDefault(row => string.Equals(row.Id, id, StringComparison.Ordinal));

    /// <summary>
    /// Shows the profiles of the selected GPU's model, whole. A row stays the same object for
    /// as long as its profile is listed. Makes no call.
    /// </summary>
    private void RenderProfiles(TuningLoad? load)
    {
        // Nothing to show without a GPU; and where the service does not know tuning at all,
        // the note at the top of the card has said so for the whole card.
        var shown = load is not null && load.Kind != TuningLoadKind.OlderService ? _profiles : null;
        var model = _gpu is { } gpu && _models.TryGetValue(gpu, out var ids) ? ids : null;
        var listed = shown is { Kind: ProfilesLoadKind.Loaded } ? shown.For(model).ToList() : [];

        if (!listed.Select(p => p.Id).SequenceEqual(Profiles.Select(row => row.Id), StringComparer.Ordinal))
        {
            var known = Profiles.ToDictionary(row => row.Id, StringComparer.Ordinal);
            Profiles.Clear();
            foreach (var profile in listed)
            {
                Profiles.Add(known.TryGetValue(profile.Id, out var row) ? row : new ProfileRowViewModel(profile));
            }

            Raise(nameof(HasProfiles));
        }

        var controls = Controls(load);
        var versions = TestVersions?.Invoke();
        for (var i = 0; i < listed.Count; i++)
        {
            Profiles[i].Show(listed[i], controls);
            // While rights are missing for a raised limit, the row says that and no more.
            Profiles[i].TestNote = TestsViewModel.NoteFor(listed[i], versions, Raised(listed[i], load) is { Max: not null } && Elevated(), HasBattery);
        }

        HasRaisedProfile = listed.Any(profile => Raised(profile, load) is not null);
        if (shown is { Kind: ProfilesLoadKind.Loaded }) ProfilesShown?.Invoke(shown.Profiles, listed);

        var (note, caution) = DescribeProfiles(shown, listed.Count > 0);
        ProfilesNoteIsCaution = caution;
        ProfilesNote = note;
        ShowProfileSave = shown is { Kind: ProfilesLoadKind.Loaded };
        ShowProfiles = shown is not null;
        Raise(nameof(ProfilesWaitingText));
        Raise(nameof(HasProfilesWaiting));
        Raise(nameof(ShowsNoProfiles));
        Raise(nameof(ProfilesNoteIsProblem));
    }

    /// <summary>
    /// What the Profiles page says while it has no section to show: that the installed service
    /// is older than this window, or that the profiles are being read. Empty once they are.
    /// </summary>
    public string ProfilesWaitingText =>
        ShowProfiles ? string.Empty
        : Selected()?.Kind == TuningLoadKind.OlderService ? OlderService
        : ReadingProfiles;

    public bool HasProfilesWaiting => ProfilesWaitingText.Length > 0;

    /// <summary>True when the list was read and holds no profile for this GPU's model: the page's empty state.</summary>
    public bool ShowsNoProfiles => ShowProfileSave && Profiles.Count == 0;

    /// <summary>True when the note under the title says the section cannot work: it is a problem bar.</summary>
    public bool ProfilesNoteIsProblem => HasProfilesNote && ProfilesNoteIsCaution;

    /// <summary>Puts in place what each listed profile's buttons may do now.</summary>
    private void ShowProfileSwitches(TuningLoad? load)
    {
        foreach (var row in Profiles) row.Show(SwitchesFor(row.Profile, load));
    }

    /// <summary>
    /// What the row of <paramref name="profile"/> may do, given what is applied on the selected
    /// GPU (<paramref name="load"/>). Nothing may be pressed while a call or a read of the card
    /// is running, or without a connection.
    /// </summary>
    private ProfileSwitches SwitchesFor(Profile profile, TuningLoad? load)
    {
        var idle = _client is not null && !_calling && !_reading
                   && _profiles is { Kind: ProfilesLoadKind.Loaded };
        var applied = load is { IsApplied: true }
                      && string.Equals(load.State?.Profile, profile.Id, StringComparison.Ordinal);
        // Apply needs to know what is applied now, and the service applies nothing on top of a
        // state it does not know. A profile that sets the temperature limit is offered only
        // where the card would let the slider set that limit (hard rule 6).
        var canApply = idle && load is { Kind: TuningLoadKind.Loaded, IsUnknown: false }
                       && (profile.Values.GpuTempLimitMc is null || _canChange);
        // A limit above the factory maximum is marked to be applied at start only for an elevated
        // administrator, and applied only for one until the profile is kept: from then on these
        // very values need no more than tuning does, as taking the mark away.
        var raised = Raised(profile, load);
        var needsElevation = raised is not null && !Elevated();
        var applyNeedsElevation = needsElevation && profile.State != ProfileState.Kept;
        // And it is marked only once it has passed the stability test, by a service that knows tests.
        var needsTest = raised is { Max: not null } && TestVersions?.Invoke() is not null
                        && profile.Tests?.Stability is not { Outcome: TestOutcome.Passed };
        return new ProfileSwitches(
            IsApplied: applied,
            CanApply: canApply && !applyNeedsElevation,
            CanKeep: idle && applied && profile.State == ProfileState.OnTrial,
            // Not while its values are, or may still be, on any GPU: the service would refuse.
            CanDelete: idle && !_loads.Values.Any(other => other.Holds(profile.Id)),
            CanSetAtStart: MayMark(HasBattery ? profile.Automatic.Mains : profile.Automatic.Any),
            ElevationText: needsElevation ? RaisedProfileNeedsElevation(raised!.Value, applyNeedsElevation) : string.Empty,
            CanSetOnBattery: MayMark(profile.Automatic.Battery),
            HasBattery: HasBattery,
            CanLower: idle && !_loads.Values.Any(other => other.Holds(profile.Id)),
            ApplyNeedsElevation: applyNeedsElevation);

        // A mark that is there can always be taken away.
        bool MayMark(bool marked) => idle && profile.CanApplyAutomatically && ((!needsElevation && !needsTest) || marked);
    }

    /// <summary>The selected GPU's controls by id, as its answer lists them; null for one it does not list.</summary>
    private static Func<ControlId, ControlInfo?> Controls(TuningLoad? load) =>
        id => load?.Kind == TuningLoadKind.Loaded ? load.Limit(id) : null;

    /// <summary>
    /// The first value of <paramref name="profile"/> that lies above its control's factory
    /// maximum on the selected GPU, with that maximum; null when none does. A limit the
    /// override can raise whose factory maximum is not known here counts as above it: what
    /// cannot be told is treated as needing the most.
    /// </summary>
    private static (LimitKind Kind, long Value, long? Max)? Raised(Profile profile, TuningLoad? load)
    {
        foreach (var (kind, value) in LimitValues.Known(profile.Values))
        {
            if (!kind.Raisable) continue;
            var max = Controls(load)(kind.Id)?.Max;
            if (max is null || value > max) return (kind, value, max);
        }

        return null;
    }
}
