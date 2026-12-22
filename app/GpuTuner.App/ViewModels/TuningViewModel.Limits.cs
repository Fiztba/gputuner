using System.Collections.ObjectModel;
using System.Windows;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    private readonly HashSet<(string Gpu, ControlId Id)> _raiseConfirmed = [];
    private string _testNote = string.Empty;
    private string _elevationText = string.Empty;
    private string _restartMessage = string.Empty;
    private bool _refusedForRights;
    private bool _showIncidentRestart;

    /// <summary>
    /// The limits under the temperature limit (the power limit, the current limits, the
    /// platform power budget), one row each, in the order of the service's answer. A control
    /// this window does not know is not offered.
    /// </summary>
    public ObservableCollection<LimitRowViewModel> Limits { get; } = [];

    /// <summary>
    /// The rows of <see cref="Limits"/> that stand on the Limits page: all but the memory clock
    /// offset's, which is on the Clocks page (<see cref="MemClock"/>). The same objects; the card
    /// owns them all, and Apply sends every moved one wherever it stands.
    /// </summary>
    public ObservableCollection<LimitRowViewModel> LimitsPageRows { get; } = [];

    /// <summary>The memory clock offset's row, on the Clocks page; null while the GPU does not list it.</summary>
    public LimitRowViewModel? MemClock => Limits.FirstOrDefault(row => row.Id == ControlId.MemClockOffset);

    /// <summary>True when the selected GPU has any limit besides the temperature limit.</summary>
    public bool HasLimits => Limits.Count > 0;

    /// <summary>
    /// Asks the one question Apply asks before it sends a limit above its factory maximum, within
    /// the maximum in force, that is not yet confirmed (docs/ARCHITECTURE.md, "The questions",
    /// rule 3). The window sets it; with nobody to ask, or a question that cannot be shown,
    /// nothing is sent.
    /// </summary>
    public Func<Question, Answer>? AskAbove { get; set; }

    /// <summary>Whether this window runs as an elevated administrator. Tests put their own answer here.</summary>
    public Func<bool> IsElevated { get; set; } = () => Elevation.IsElevated;

    /// <summary>Starts the window again as administrator. Tests put a function of their own here.</summary>
    public Func<ElevatedRestart> RestartElevated { get; set; } = Elevation.Restart;

    /// <summary>What ends this window once the one started as administrator is running.</summary>
    public Action ShutDown { get; set; } = () => (Application.Current as App)?.End();

    /// <summary>The program this window runs from, for the line that says why it was not restarted. Tests put their own here.</summary>
    public Func<string?> ProgramPath { get; set; } = () => Elevation.ProgramPath;

    /// <summary>
    /// For a window started as administrator: the path of its program when that place fails
    /// the trust check; null otherwise. Tests put their own answer here.
    /// </summary>
    public Func<string?> ElevatedFromUnprotectedPlace { get; set; } = () => Elevation.ElevatedFromUnprotectedPlace;

    /// <summary>
    /// The line, in Overview's Details, of a window that runs as administrator from a folder
    /// that is not protected; empty otherwise. It changes nothing else: the user started the
    /// window that way.
    /// </summary>
    public string UnprotectedPlaceLine
    {
        get
        {
            try
            {
                return ElevatedFromUnprotectedPlace() is { Length: > 0 } path
                    ? Elevation.ElevatedUnprotectedText(path)
                    : string.Empty;
            }
            // Deliberately broad: a line that cannot be worked out is not shown.
            catch (Exception)
            {
                return string.Empty;
            }
        }
    }

    /// <summary>True while <see cref="UnprotectedPlaceLine"/> has something to say.</summary>
    public bool HasUnprotectedPlaceLine => UnprotectedPlaceLine.Length > 0;

    /// <summary>
    /// The note that a first change is a test, said once for the limits that say it; empty
    /// when the note at the top of the card says it already, or no limit is unverified.
    /// </summary>
    public string TestNote
    {
        get => _testNote;
        private set
        {
            if (!Set(ref _testNote, value)) return;
            Raise(nameof(HasTestNote));
        }
    }

    /// <summary>True while <see cref="TestNote"/> has something to say.</summary>
    public bool HasTestNote => _testNote.Length > 0;

    /// <summary>What every button that starts the window again as administrator says.</summary>
    public string RestartLabel => Elevation.RestartLabel;

    /// <summary>
    /// The line under Apply and Put back that says why something on the card needs the window
    /// run as administrator; empty when nothing does, or the window already runs so.
    /// </summary>
    public string ElevationText
    {
        get => _elevationText;
        private set
        {
            if (!Set(ref _elevationText, value)) return;
            Raise(nameof(ShowElevation));
        }
    }

    /// <summary>True while the line and its "Restart as administrator" button are shown.</summary>
    public bool ShowElevation => _elevationText.Length > 0;

    /// <summary>
    /// True while the incident line says that the safeguard set a limit aside and the window
    /// does not run as administrator: the button to restart it so stands beside the line.
    /// </summary>
    public bool ShowIncidentRestart
    {
        get => _showIncidentRestart;
        private set => Set(ref _showIncidentRestart, value);
    }

    /// <summary>What came of the last "Restart as administrator": that it was declined or failed; empty otherwise.</summary>
    public string RestartMessage
    {
        get => _restartMessage;
        private set
        {
            if (!Set(ref _restartMessage, value)) return;
            Raise(nameof(HasRestartMessage));
            Raise(nameof(RestartShort));
        }
    }

    /// <summary>
    /// <see cref="RestartMessage"/> in one short line, for the bar above the page: the two
    /// short outcomes as they are, and the refusal of a place that is not protected as what
    /// to do about it (its whole account, with the path, is the bar's tooltip).
    /// </summary>
    public string RestartShort =>
        _restartMessage.Length == 0 ? string.Empty
        : _restartMessage is Elevation.DeclinedText or Elevation.FailedText ? _restartMessage
        : Elevation.NotProtectedShort;

    /// <summary>True while <see cref="RestartMessage"/> has something to say.</summary>
    public bool HasRestartMessage => _restartMessage.Length > 0;

    /// <summary>The muted line beside Apply: what an apply does with the limits that were not moved.</summary>
    public string ApplyNoteText => ApplyNote;

    /// <summary>True when the card shows any limit besides the temperature limit, and so the note beside Apply.</summary>
    public bool HasApplyNote => HasLimits;

    /// <summary>
    /// Starts the window again as administrator, through the function the card was given. Once
    /// the new window has started this one shuts down; otherwise the line beside the button
    /// says why it did not. Never throws.
    /// </summary>
    public void RestartAsAdministrator()
    {
        ElevatedRestart outcome;
        try
        {
            outcome = RestartElevated();
        }
        // Deliberately broad: the caller is a button's handler, and whatever went wrong, the
        // window was not started.
        catch (Exception)
        {
            outcome = ElevatedRestart.Failed;
        }

        switch (outcome)
        {
            case ElevatedRestart.Started:
                RestartMessage = string.Empty;
                ShutDown();
                break;
            case ElevatedRestart.Declined:
                RestartMessage = Elevation.DeclinedText;
                break;
            case ElevatedRestart.NotProtected:
                RestartMessage = Elevation.NotProtectedText(SafeProgramPath());
                break;
            default:
                RestartMessage = Elevation.FailedText;
                break;
        }
    }

    /// <summary>The program's path, or null when the function cannot say.</summary>
    private string? SafeProgramPath()
    {
        try
        {
            return ProgramPath();
        }
        // Deliberately broad: the line then says that Windows does not name the place.
        catch (Exception)
        {
            return null;
        }
    }

    /// <summary>The limits whose sliders the user moved and that may be sent, in the order of their rows.</summary>
    private List<LimitRowViewModel> MovedLimits() => Limits.Where(row => row is { Moved: true, CanChange: true }).ToList();

    /// <summary>The first moved slider that stands above its factory maximum; null when none does.</summary>
    private LimitRowViewModel? MovedAbove() =>
        MovedLimits().FirstOrDefault(row => row.Range is { } range && range.IsAbove(row.Value));

    /// <summary>True while the window runs as administrator; false when the function cannot say.</summary>
    private bool Elevated()
    {
        try
        {
            return IsElevated();
        }
        // Deliberately broad: not knowing counts as not elevated, which only disables.
        catch (Exception)
        {
            return false;
        }
    }

    /// <summary>
    /// The moved limits Apply asks about: above their factory maximum, within the maximum in
    /// force, and not confirmed for <paramref name="gpu"/> since the window started.
    /// </summary>
    private List<LimitRowViewModel> AboveUnconfirmed(string gpu) =>
        MovedLimits()
            .Where(row => row.Range is { } range && range.IsAbove(row.Value) && !range.WouldRaise(row.Value)
                          && !_raiseConfirmed.Contains((gpu, row.Id)))
            .ToList();

    /// <summary>A slider of a limit moved: Apply and the line about rights follow it.</summary>
    private void OnLimitMoved()
    {
        Raise(nameof(CanApply));
        Raise(nameof(CanApplyPending));
        Raise(nameof(CanNameProfile));
        Raise(nameof(CanSaveProfile));
        Raise(nameof(SaveProfileNote));
        Raise(nameof(HasSaveProfileNote));
        ShowElevationLine();
        // The input current a power limit needs follows the power slider as it moves.
        ShowCurrentHint();
        // A slider above the maximum in force: the line beside Apply, or the bar of what stands in the way.
        foreach (var name in RaiseProperties) Raise(name);
    }

    /// <summary>The memory clock moved: the Clocks page's word follows it too.</summary>
    private void OnMemClockMoved()
    {
        OnLimitMoved();
        Clocks.MemoryClockMoved();
    }

    /// <summary>
    /// Shows the selected GPU's limits, whole. A row stays the same object for as long as its
    /// control is listed. Makes no call.
    /// </summary>
    private void RenderLimits(TuningLoad? load)
    {
        var listed = load?.Kind == TuningLoadKind.Loaded
            ? load.Limits.Where(control => LimitKinds.Row(control.Id) is not null).ToList()
            : [];
        if (!listed.Select(c => c.Id).SequenceEqual(Limits.Select(row => row.Id)))
        {
            var known = Limits.ToDictionary(row => row.Id);
            Limits.Clear();
            foreach (var control in listed)
            {
                Limits.Add(known.TryGetValue(control.Id, out var row)
                    ? row
                    : new LimitRowViewModel(LimitKinds.Row(control.Id)!, control.Id == ControlId.MemClockOffset ? OnMemClockMoved : OnLimitMoved));
            }

            LimitsPageRows.Clear();
            foreach (var row in Limits.Where(row => row.Id != ControlId.MemClockOffset)) LimitsPageRows.Add(row);
            Raise(nameof(HasLimits));
            Raise(nameof(HasApplyNote));
            Raise(nameof(MemClock));
        }

        // Each row's value from before this app's first change: what Put back returns it to.
        var before = load is { IsApplied: true, State: { } state } ? state.Before : null;
        // How far each slider reaches while a raise could be asked for (TuningViewModel.Raise.cs).
        var ends = EndsNow(listed);
        for (var i = 0; i < listed.Count; i++)
        {
            Limits[i].Show(listed[i], LimitValues.Get(before, Limits[i].Kind), ends.TryGetValue(listed[i].Id, out var end) ? end : null);
        }

        HoldRaised();

        // Said once for the Limits page, and not again where the note at the top says it already.
        var notes = LimitsPageRows.Select(row => row.TestNote).OfType<string>().Distinct(StringComparer.Ordinal)
            .Where(note => !string.Equals(note, StateNote, StringComparison.Ordinal));
        TestNote = string.Join(" ", notes);
    }

    /// <summary>Lets the limits' sliders be moved while the card is idle and connected.</summary>
    private void ShowLimitSwitches()
    {
        var mayAct = _client is not null && !_calling;
        foreach (var row in Limits) row.Allow(mayAct);
        // The fans' choice waits out a raise as the CPU limits do: its apply is under way.
        Fans.Allow(mayAct && _raise is null);
        Clocks.Allow(mayAct && _raise is null);
        _cpu?.Allow(mayAct && _raise is null);
        ShowElevationLine();
    }

    /// <summary>Puts every limit's slider, the fans' choice and the V/F curve back on what the service reports.</summary>
    private void RestLimits()
    {
        foreach (var row in Limits) row.Rest();
        Fans.Rest();
        Clocks.Rest();
    }

    /// <summary>
    /// The line under the buttons: a moved slider above its factory maximum, or a refusal for
    /// want of rights, while the window does not run as administrator.
    /// </summary>
    private void ShowElevationLine()
    {
        var elevated = Elevated();
        ElevationText = elevated ? string.Empty
            : MovedAbove() is { Range: { } range } above ? AboveNeedsElevation(above.Kind, above.Value, range.Max)
            : _refusedForRights ? NotPermittedNeedsElevation
            : string.Empty;
        ShowIncidentRestart = !elevated && !_unknown
                              && Selected()?.State?.LastIncident is { Kind: TuningIncidentKind.SetAside };
        Raise(nameof(RightsNote));
        Raise(nameof(HasRightsNote));
    }
}
