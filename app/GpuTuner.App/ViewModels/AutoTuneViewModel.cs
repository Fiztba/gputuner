using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The auto-tuner on the Clocks page (docs/ARCHITECTURE.md, "Milestone 6: the auto-tuner"): the way
/// in, what is said before the start, the search under way, what it found and what cut it short.
/// While it is the auto-tuner's, the page has the curve and nothing to set (<see cref="ShowsSettings"/>).
/// The service decides, writes and judges, and says how it stands; the search is run by the command
/// line, which the window starts and which outlives it (<see cref="TestProgram"/>). Every member
/// must be used on the UI thread.
/// </summary>
/// <remarks>The calls are in AutoTuneViewModel.Calls.cs, the words in AutoTuneViewModel.Text.cs.</remarks>
public sealed partial class AutoTuneViewModel : ObservableObject
{
    private readonly TuningViewModel _tuning;
    private readonly TestsViewModel _tests;
    private SearchState? _state;
    private long _stateAt;
    private string? _gpu;
    private TelemetrySample? _sample;
    private bool _onBattery;
    private bool _asked;
    private SearchGoal _goal = SearchGoal.Faster;
    private IReadOnlyList<ComparedValue> _tiles = [];
    private Comparison? _tilesOf;

    internal AutoTuneViewModel(TuningViewModel tuning, TestsViewModel tests)
    {
        (_tuning, _tests) = (tuning, tests);
        // What is applied, the profiles and the trial are the Tuning card's to know.
        _tuning.Rendered += Render;
    }

    /// <summary>The time now, in Unix seconds. Tests put a clock of their own here.</summary>
    internal Func<long> Clock { get; set; } = () => DateTimeOffset.UtcNow.ToUnixTimeSeconds();

    /// <summary>The state shown, for tests; null before one was read.</summary>
    internal SearchState? State => _state;

    // ---- What the page shows ----------------------------------------------------------------

    /// <summary>The search under way on this GPU; only one runs at a time.</summary>
    private SearchRun? Run => _state?.Run is { } run && run.Gpu == _gpu ? run : null;

    public bool IsRunning => Run is not null;

    /// <summary>True while the page asks whether to start.</summary>
    public bool IsAsked => _asked && !IsRunning && Found is null && IsOffered;

    /// <summary>What was found, while it is on trial; null otherwise.</summary>
    private (SearchResult Result, ProfileRowViewModel Row)? Found =>
        !IsRunning && _state?.Last is { Outcome: SearchOutcome.Found, OffsetKhz: not null } last && last.Gpu == _gpu
        && _tuning.TrialRow is { } row && row.Id == last.Profile
            ? (last, row)
            : null;

    public bool IsDone => Found is not null;

    /// <summary>True while the page is the user's: the sliders, Apply and Put back are there.</summary>
    public bool ShowsSettings => !IsRunning && !IsAsked && !IsDone;

    /// <summary>While what was found waits for Keep or Put back, only why one of them did nothing.</summary>
    public bool ShowsOutcome => ShowsSettings || (IsDone && _tuning.OutcomeIsError);

    public bool ShowsKeepMessage => ShowsSettings || (IsDone && _tuning.ProfileMessageIsError);

    /// <summary>The service knows searches, and a clock of this GPU can be changed here.</summary>
    private bool IsOffered => _state is not null && (OffersCore || OffersMemory);

    /// <summary>A goal has its button only where the clock it is about can be changed.</summary>
    public bool OffersCore => _tuning.Clocks.CanChange;

    public bool OffersMemory => _tuning.Clocks.MemClockIsMain;

    // ---- The way in and the start -----------------------------------------------------------

    public bool ShowsOpen => IsOffered && ShowsSettings;

    public bool CanOpen => _client is not null && !_starting;

    /// <summary>What a start is for: of the buttons that are there, one is always down.</summary>
    internal SearchGoal Goal => _goal == SearchGoal.Memory
        ? OffersMemory ? SearchGoal.Memory : SearchGoal.Faster
        : OffersCore ? _goal : SearchGoal.Memory;

    public bool IsFaster { get => Goal == SearchGoal.Faster; set => Choose(value, SearchGoal.Faster); }

    public bool IsQuieter { get => Goal == SearchGoal.Quieter; set => Choose(value, SearchGoal.Quieter); }

    public bool IsMemory { get => Goal == SearchGoal.Memory; set => Choose(value, SearchGoal.Memory); }

    private void Choose(bool chosen, SearchGoal goal)
    {
        if (!chosen || Goal == goal || _starting) return;
        _goal = goal;
        Render();
    }

    /// <summary>What stands in the way of a start, in a few words; null when nothing does.</summary>
    private string? Obstacle() =>
        _onBattery ? OnBatteryNote
        : _state?.Run is not null ? OtherGpuNote
        : _tests.State?.Run is not null ? TestNote
        : _tuning.SelectedLoad is not { Kind: TuningLoadKind.Loaded, IsUnknown: false } ? TuningViewModel.NotKnownLine
        : null;

    /// <summary>True from the press of the button until the service says that the search runs.</summary>
    private bool IsStarting => _starting && !_sawRun;

    public bool CanStart => !IsRunning && !_starting && _client is not null && _state is not null && Obstacle() is null;

    public string StartWord => IsStarting ? TestsViewModel.StartingText : StartText;

    public string LengthLine => Obstacle() ?? (IsQuieter ? QuieterLengthNote : LengthNote);

    public bool HasSaveLine => Obstacle() is null;

    // ---- The search under way ---------------------------------------------------------------

    public string Doing => Run is { } run ? DoingOf(run) : string.Empty;

    /// <summary>How long it still takes, counted down from what the service last said.</summary>
    private long Left => Run is { } run ? Math.Max(0, run.LeftS - Math.Max(0, Clock() - _stateAt)) : 0;

    public string TimeLeft => IsRunning ? TimeLeftText(Left) : string.Empty;

    public double Lasted => Run is { } run ? Math.Max(0, Clock() - run.StartedAtUnixS) : 0;

    public double Seconds => Math.Max(1, Lasted + Left);

    /// <summary>The highest value that held, while it climbs.</summary>
    public string Held => Run is { Stage: SearchStage.Climbing, HeldKhz: > 0 and var held } ? OffsetText(held) : string.Empty;

    public bool HasHeld => Held.Length > 0;

    public string Power => Whole(_sample?.PowerMw, "W");

    public string CoreTemp => Whole(_sample?.CoreTempMc, "°C");

    public string HotspotTemp => Whole(_sample?.HotspotTempMc, "°C");

    public bool HasHotspot => _sample?.HotspotTempMc is not null && !TriesMemory;

    private bool TriesMemory => Run is { Goal: SearchGoal.Memory };

    /// <summary>"2.2 % faster": the memory at the last value that held, against before the first.</summary>
    public string MemorySpeed => Run is { Goal: SearchGoal.Memory, MemoryGainHundredths: { } gain }
        ? TestsViewModel.InWords(new Difference(gain, Clear: true)) ?? TestsViewModel.NoDifference
        : string.Empty;

    public bool HasMemorySpeed => MemorySpeed.Length > 0;

    public string MemoryTemp => Whole(_sample?.MemoryTempMc, "°C");

    /// <summary>While it is the memory that is tried its temperature is shown, in place of the hotspot's.</summary>
    public bool HasMemoryTemp => TriesMemory && _sample?.MemoryTempMc is not null;

    public bool CanStop => Run is { Stopping: false } && !_stopping && _client is not null;

    public string StopWord => _stopping || Run is { Stopping: true } ? TestsViewModel.StoppingText : TestsViewModel.StopText;

    // ---- What it found ----------------------------------------------------------------------

    public string FoundName => Found?.Row.Name ?? string.Empty;

    /// <summary>What was gained in one number: how far the clock went up, or with a search for less power the watts.</summary>
    public string FoundValue => Found is not { } found ? string.Empty
        : FoundLessPower && _tilesOf is not null ? TestsViewModel.PowerText(_tilesOf) ?? TestsViewModel.NoDifference
        : OffsetText(found.Result.OffsetKhz!.Value);

    private bool FoundLessPower => Found is { Result.Goal: SearchGoal.Quieter };

    private bool FoundMemory => Found is { Result.Goal: SearchGoal.Memory };

    /// <summary>
    /// How it compares with the GPU's own settings. A search for the core clock does not touch the
    /// memory, so that is left out. Where <see cref="FoundValue"/> says the power, it is left out too, and
    /// of the rest only the full load is said when there is no difference: that is what was aimed at.
    /// With the memory clock it is the memory that is always said. The list stays the same object while
    /// the comparison does.
    /// </summary>
    public IReadOnlyList<ComparedValue> Tiles => _tiles;

    public bool HasTiles => _tiles.Count > 0;

    /// <summary>A lower value had failed before: that is said, and then neither button is the page's primary one.</summary>
    private FailedBefore? Doubt => Found?.Result.FailedBefore;

    public bool HasDoubt => Doubt is not null;

    public string DoubtTitle => Doubt is { } before
        ? $"{(FoundMemory ? "Memory " : string.Empty)}{OffsetText(before.OffsetKhz)} failed a test {Format.Ago(before.AtUnixS, Clock())}" : string.Empty;

    public bool KeepIsPrimary => IsDone && !HasDoubt;

    public bool KeepIsStandard => IsDone && HasDoubt;

    public bool CanKeep => Found?.Row.CanKeep == true;

    public bool CanPutBack => IsDone && _tuning.CanPutBack;

    // ---- The bar: a search that was cut short, or one that found nothing ----------------------

    private SearchLeft? LeftOver =>
        !IsRunning && !IsAsked && !IsDone && IsOffered && !_tuning.HasTrial
        && _state?.Left is { } left && left.Gpu == _gpu ? left : null;

    /// <summary>It waits while something else is on trial: the page asks one thing at a time.</summary>
    public bool HasLeft => LeftOver is not null;

    /// <summary>Try lower is the page's primary button then, and Apply takes the standard look.</summary>
    public bool ApplyIsPrimary => _tuning.ApplyIsPrimary && !HasLeft;

    public bool ApplyIsStandard => !ApplyIsPrimary;

    /// <summary>A stop was the user's own doing, and no news to them.</summary>
    public StateKind LeftKind => LeftOver is { Stopped: true } ? StateKind.Information : StateKind.Attention;

    public string LeftTitle => LeftOver is { } left
        ? (left.Stopped ? "Stopped at " : "The PC went down while trying ") + ValueOf(left.Goal, left.OffsetKhz)
        : string.Empty;

    /// <summary>What stands in the way of going on, else that nothing is applied.</summary>
    public string LeftMessage => Obstacle() ?? NothingApplied;

    public bool CanDiscard => _client is not null && !_starting && !_discarding;

    /// <summary>
    /// How the last search ended, when that is worth a bar: it found nothing, it is not older than a
    /// day, and nothing was applied since.
    /// </summary>
    private SearchResult? Ended =>
        !IsRunning && !IsAsked && !IsDone && LeftOver is null
        && _state?.Last is { Outcome: SearchOutcome.Nothing or SearchOutcome.OwnErrors or SearchOutcome.Ended or SearchOutcome.Stopped } last
        && last.Gpu == _gpu && Clock() - last.AtUnixS < TestsViewModel.BarSeconds
        && !(_tuning.SelectedLoad is { IsApplied: true, State.AppliedAtUnixS: { } since } && since > last.AtUnixS)
            ? last
            : null;

    public bool HasEnded => Ended is not null;

    public StateKind EndedKind => Ended?.Outcome switch
    {
        SearchOutcome.OwnErrors => StateKind.Problem,
        SearchOutcome.Nothing or null => StateKind.Information,
        _ => StateKind.Attention,
    };

    public string EndedTitle => Ended is { } ended ? EndedTitleOf(ended) : string.Empty;

    /// <summary>The service's sentence where something ended it; that nothing was changed where it ran to its end.</summary>
    public string EndedMessage => Ended switch
    {
        null => string.Empty,
        { Outcome: SearchOutcome.Nothing or SearchOutcome.OwnErrors } => NothingChanged,
        var ended => Format.WithStop(Format.Sentence(ended.Detail)),
    };

    /// <summary>Why the last press did nothing, in the service's words; empty when all is well.</summary>
    public string Problem => _problem;

    public bool HasProblem => _problem.Length > 0;

    // ---- What comes from the window ---------------------------------------------------------

    /// <summary>The GPU the page is about; null when none is selected.</summary>
    internal void SetGpu(string? gpu)
    {
        if (!string.Equals(_gpu, gpu, StringComparison.Ordinal))
        {
            (_sample, _asked) = (null, false);
            if (!_starting) _problem = string.Empty;
        }

        _gpu = gpu;
        Render();
    }

    /// <summary>A pushed <c>search</c> event: its state replaces what is shown.</summary>
    internal void OnSearchEvent(SearchState? state)
    {
        if (state is null) return;
        _events++;
        Take(state);
    }

    /// <summary>A GPU's newest reading, once a second: the time left follows it too.</summary>
    internal void ObserveSample(string gpu, TelemetrySample? sample)
    {
        if (gpu != _gpu) return;
        _sample = sample;
        if (IsRunning || IsAsked || IsDone || HasLeft || HasEnded) Render();
    }

    /// <summary>The machine's newest reading: on battery no search begins.</summary>
    internal void ObserveSystem(SystemSample? sample)
    {
        var onBattery = sample?.OnAc == false;
        if (onBattery == _onBattery) return;
        _onBattery = onBattery;
        Render();
    }

    private void Take(SearchState state)
    {
        (_state, _stateAt) = (state, Clock());
        if (state.Run is not null) (_sawRun, _asked, _problem) = (true, false, string.Empty);
        Render();
    }

    /// <summary>Shows everything again: every property is worked out from what is kept.</summary>
    private void Render()
    {
        // The search's result names the profile, which holds what the comparison came to.
        var compared = Found?.Row.Profile.Tests?.Comparison?.Comparison;
        if (!Equals(compared, _tilesOf))
        {
            _tilesOf = compared;
            Func<ComparedValue, bool> shown = Found?.Result.Goal switch
            {
                SearchGoal.Memory => tile => tile.Label == TestsViewModel.MemoryLabel || !tile.IsSame,
                SearchGoal.Quieter => tile => tile.Label == TestsViewModel.FullLoadLabel
                    || (tile.Label is not (TestsViewModel.MemoryLabel or TestsViewModel.PowerLabel) && !tile.IsSame),
                _ => tile => tile.Label != TestsViewModel.MemoryLabel,
            };
            _tiles = compared is null ? [] : TestsViewModel.TilesOf(compared).Where(shown)
                .OrderBy(tile => FoundMemory && tile.Label != TestsViewModel.MemoryLabel).ToList();
        }

        _tuning.Clocks.Hold(!ShowsSettings);
        Raise(string.Empty);
    }
}
