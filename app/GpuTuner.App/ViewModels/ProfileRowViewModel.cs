using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// What a profile's row may do right now. The Tuning card decides; the row only shows it.
/// <see cref="ElevationText"/> says why the start mark, or Apply too, needs the window run as
/// administrator; empty when neither does.
/// </summary>
internal readonly record struct ProfileSwitches(
    bool IsApplied, bool CanApply, bool CanKeep, bool CanDelete, bool CanSetAtStart, string ElevationText = "",
    bool CanSetOnBattery = false, bool HasBattery = false, bool CanLower = false, bool ApplyNeedsElevation = false)
{
    /// <summary>The line about rights, never null (a default value of the struct has none).</summary>
    public string Elevation => ElevationText ?? string.Empty;
}

/// <summary>
/// One stored profile as the Tuning card lists it: its name, what it sets, its state in plain
/// words, whether it is the one applied now, and which of its buttons may be pressed. The row
/// changes nothing itself: the card fills it from the service's list and makes the calls. It
/// stays the same object for as long as the profile is listed, so that a button keeps the
/// keyboard focus while the list is refreshed around it. Use it on the UI thread.
/// </summary>
public sealed class ProfileRowViewModel : ObservableObject
{
    private string _name = string.Empty;
    private string _valuesText = string.Empty;
    private string _stateText = string.Empty;
    private bool _stateIsCaution;
    private ProfileSwitches _switches;
    private string _shortValues = string.Empty;
    private string _testNote = string.Empty;

    internal ProfileRowViewModel(Profile profile)
    {
        Id = profile.Id;
        Profile = profile;
        Show(profile);
    }

    /// <summary>
    /// The line that says why "Apply when Windows starts", or Apply too, needs the window run as
    /// administrator: the profile holds a limit above its factory maximum. Empty otherwise.
    /// </summary>
    public string ElevationText => _switches.Elevation;

    public bool HasElevationText => ElevationText.Length > 0;

    /// <summary>True while Apply itself needs those rights, which the row then says: the profile is not kept yet.</summary>
    public bool NeedsElevation => _switches.ApplyNeedsElevation;

    /// <summary>The profile's id, which never changes; requests name the profile by it.</summary>
    public string Id { get; }

    /// <summary>The profile as the service last sent it.</summary>
    internal Profile Profile { get; private set; }

    public string Name
    {
        get => _name;
        private set
        {
            if (!Set(ref _name, value)) return;
            Raise(nameof(ApplyLabel));
            Raise(nameof(KeepLabel));
            Raise(nameof(DeleteLabel));
            Raise(nameof(LowerLabel));
            Raise(nameof(AtStartLabel));
            Raise(nameof(OnBatteryLabel));
        }
    }

    /// <summary>What the profile sets, for example "GPU temperature limit 80 °C".</summary>
    public string ValuesText { get => _valuesText; private set => Set(ref _valuesText, value); }

    /// <summary>
    /// How far the profile has been tried, in plain words, with the service's sentence where it
    /// gave one: why it failed, or why it is suspect.
    /// </summary>
    public string StateText { get => _stateText; private set => Set(ref _stateText, value); }

    /// <summary>True when the state is one the user should not miss: failed or suspect.</summary>
    public bool StateIsCaution { get => _stateIsCaution; private set => Set(ref _stateIsCaution, value); }

    /// <summary>True when the service says this profile's values are the ones in force on the selected GPU.</summary>
    public bool IsApplied => _switches.IsApplied;

    /// <summary>True while Apply may be pressed for this profile.</summary>
    public bool CanApply => _switches.CanApply;

    /// <summary>True while Keep may be pressed: this profile is the one applied, and it is on trial.</summary>
    public bool CanKeep => _switches.CanKeep;

    /// <summary>True while Delete may be pressed. False while the profile is applied.</summary>
    public bool CanDelete => _switches.CanDelete;

    /// <summary>True while the row offers a lower core clock: it failed, or the PC went down under it, with a raised one.</summary>
    public bool ShowsLower => !IsApplied && TuningViewModel.Lowered(Profile) is not null;

    /// <summary>True while that may be pressed.</summary>
    public bool CanLower => _switches.CanLower;

    /// <summary>True on a PC with a battery: then the row has a switch for each power source.</summary>
    public bool HasBattery => _switches.HasBattery;

    /// <summary>
    /// True while the row's first switch may be changed: the service says this profile's values
    /// allow it.
    /// </summary>
    public bool CanSetAtStart => _switches.CanSetAtStart;

    /// <summary>The same for the switch for the battery.</summary>
    public bool CanSetOnBattery => _switches.CanSetOnBattery;

    /// <summary>
    /// The row's first switch: whether the service applies this profile by itself while the PC is
    /// plugged in, or on a PC without a battery when Windows starts. It shows what is stored: a
    /// click asks the service and the switch follows the answer.
    /// </summary>
    public bool ApplyAtStart => HasBattery ? Profile.Automatic.Mains : Profile.Automatic.Any;

    /// <summary>The switch for the battery, on a PC that has one.</summary>
    public bool ApplyOnBattery => Profile.Automatic.Battery;

    /// <summary>What a screen reader calls this row's Apply button: every row has one.</summary>
    public string ApplyLabel => "Apply " + TuningViewModel.ProfileNamed(_name);

    public string KeepLabel => "Keep " + TuningViewModel.ProfileNamed(_name);

    public string DeleteLabel => "Delete " + TuningViewModel.ProfileNamed(_name);

    public string LowerLabel => "Lower the core clock of " + TuningViewModel.ProfileNamed(_name) + " by 30 MHz";

    public string AtStartLabel => "Apply " + TuningViewModel.ProfileNamed(_name)
        + (HasBattery ? " when plugged in" : " when Windows starts");

    public string OnBatteryLabel => "Apply " + TuningViewModel.ProfileNamed(_name) + " on battery";

    /// <summary>
    /// Shows <paramref name="profile"/> (the same profile, as the service sent it now).
    /// <paramref name="controls"/> gives the selected GPU's controls, by which a value above its
    /// factory maximum is marked as such.
    /// </summary>
    internal void Show(Profile profile, Func<ControlId, ControlInfo?>? controls = null)
    {
        Profile = profile;
        Name = profile.Name;
        ValuesText = TuningViewModel.DescribeProfileValues(profile.Values, controls);
        ShortValues = TuningViewModel.ShortProfileValues(profile.Values, controls);
        StateText = TuningViewModel.DescribeProfileState(profile);
        StateIsCaution = profile.State is ProfileState.Failed or ProfileState.Suspect;
        ShowStoredMark();
        RaiseBadge();
    }

    private void RaiseBadge()
    {
        Raise(nameof(Badge));
        Raise(nameof(BadgeKind));
        Raise(nameof(HasBadge));
        Raise(nameof(ShowsKeep));
        Raise(nameof(ShowsLower));
    }

    /// <summary>Puts in place what the row may do now.</summary>
    internal void Show(ProfileSwitches switches)
    {
        if (switches == _switches) return;
        var before = _switches;
        _switches = switches;
        if (before.IsApplied != switches.IsApplied)
        {
            Raise(nameof(IsApplied));
            RaiseBadge();
        }

        if (before.CanApply != switches.CanApply) Raise(nameof(CanApply));
        if (before.CanKeep != switches.CanKeep) Raise(nameof(CanKeep));
        if (before.CanDelete != switches.CanDelete) Raise(nameof(CanDelete));
        if (before.CanLower != switches.CanLower) Raise(nameof(CanLower));
        if (before.CanSetAtStart != switches.CanSetAtStart) Raise(nameof(CanSetAtStart));
        if (before.CanSetOnBattery != switches.CanSetOnBattery) Raise(nameof(CanSetOnBattery));
        if (before.HasBattery != switches.HasBattery)
        {
            Raise(nameof(HasBattery));
            Raise(nameof(AtStartLabel));
            ShowStoredMark();
        }

        if (before.Elevation != switches.Elevation || before.ApplyNeedsElevation != switches.ApplyNeedsElevation)
        {
            Raise(nameof(ElevationText));
            Raise(nameof(HasElevationText));
            Raise(nameof(NeedsElevation));
            Raise(nameof(RightsNote));
        }
    }

    /// <summary>
    /// The row's state word, said only where there is something to know: "On trial" (applied
    /// and not yet kept), "Applied", "Failed", "Suspect". A profile that is merely stored says
    /// nothing; its state in full is in Details.
    /// </summary>
    public string Badge => BadgeOf(IsApplied, Profile.State).Word;

    /// <summary>The look of <see cref="Badge"/>.</summary>
    public StateKind BadgeKind => BadgeOf(IsApplied, Profile.State).Kind;

    public bool HasBadge => Badge.Length > 0;

    internal static (string Word, StateKind Kind) BadgeOf(bool applied, ProfileState state) => (applied, state) switch
    {
        (true, ProfileState.OnTrial) => (TuningViewModel.OnTrialWord, StateKind.Attention),
        (true, _) => (TuningViewModel.AppliedWord, StateKind.Fine),
        (false, ProfileState.Failed) => ("Failed", StateKind.Problem),
        (false, ProfileState.Suspect) => ("Suspect", StateKind.Attention),
        _ => (string.Empty, StateKind.Information),
    };

    /// <summary>True while the row shows Keep: this profile is the one applied, and it is on trial.</summary>
    public bool ShowsKeep => IsApplied && Profile.State == ProfileState.OnTrial;

    /// <summary>What the profile sets, short: "Temperature 80 °C · Power 145 W". In full in Details.</summary>
    public string ShortValues { get => _shortValues; private set => Set(ref _shortValues, value); }

    /// <summary>The few words beside Apply while it needs administrator rights; the whole sentence is in Details.</summary>
    public string RightsNote => NeedsElevation ? "Needs administrator rights" : string.Empty;

    /// <summary>
    /// Why the profile is not, or cannot be, started with Windows for want of a stability test, in
    /// a few words; empty otherwise (<see cref="TestsViewModel.NoteFor"/>).
    /// </summary>
    public string TestNote { get => _testNote; internal set { if (Set(ref _testNote, value)) Raise(nameof(HasTestNote)); } }

    public bool HasTestNote => _testNote.Length > 0;

    /// <summary>
    /// Makes the switches show the stored marks again. A click turns a switch by itself; this takes
    /// that back until the service has answered.
    /// </summary>
    internal void ShowStoredMark()
    {
        Raise(nameof(ApplyAtStart));
        Raise(nameof(ApplyOnBattery));
    }

    public override string ToString() => _name;
}
