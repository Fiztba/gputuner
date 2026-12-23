using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>The versions a pass counts on: those of the GPU's graphics driver and of its firmware.</summary>
internal sealed record TestVersions(string? Driver, string? Firmware);

/// <summary>One value of the Speed card: its name, how it compares, and whether that is no difference.</summary>
public sealed record ComparedValue(string Label, string Value, bool IsSame);

/// <summary>
/// The Tests page (docs/ARCHITECTURE.md, "Milestone 3: validation", slices C and D): what is
/// applied to the selected GPU now, what its stability test came to, and how fast it is against the
/// GPU's own settings; the start of either, and, while one runs, how long it still takes and Stop.
/// The service keeps the record and says what a test came to; the page only shows it. A pass is one
/// word, and its figures are in Details; a failure is a bar.
/// The test itself is run by the command line, which the window starts and which outlives it
/// (<see cref="TestProgram"/>). Every member must be used on the UI thread.
/// </summary>
/// <remarks>
/// The Speed card is in TestsViewModel.Speed.cs, the calls are in TestsViewModel.Calls.cs, the words
/// in TestsViewModel.Text.cs.
/// </remarks>
public sealed partial class TestsViewModel : ObservableObject
{
    /// <summary>How long a test that failed or was not finished is said in a bar. Details has it as long as the service does.</summary>
    internal const long BarSeconds = 24 * 3600;

    private readonly TuningViewModel _tuning;
    private TestState? _state;
    private bool _older;
    private string? _gpu;
    private TestVersions _versions = new(null, null);
    private TelemetrySample? _sample;
    private bool _onBattery;
    private IReadOnlyList<MissingRow> _figures = [];
    private TestResult? _figuresOf;

    internal TestsViewModel(TuningViewModel tuning)
    {
        _tuning = tuning;
        // What is applied, the profiles and the trial are the Tuning card's to know.
        _tuning.Rendered += Render;
        _tuning.TestVersions = () => VersionsForNotes;
    }

    /// <summary>The time now, in Unix seconds, for ages. Tests put a clock of their own here.</summary>
    internal Func<long> Clock { get; set; } = () => DateTimeOffset.UtcNow.ToUnixTimeSeconds();

    /// <summary>
    /// True once the service answered about tests: the sidebar lists the page, and the profiles
    /// say which of them needs a test. False for a service older than this window.
    /// </summary>
    public bool IsListed { get; private set; }

    /// <summary>Told when <see cref="IsListed"/> changed.</summary>
    internal Action? ListedChanged { get; set; }

    /// <summary>The state shown, for tests; null before one was read.</summary>
    internal TestState? State => _state;

    // ---- What is applied now ----------------------------------------------------------------

    private TuningLoad? Load => _tuning.SelectedLoad;

    /// <summary>Whether it is known what is applied: without that there is nothing certain to test.</summary>
    private bool IsKnown => Load is { Kind: TuningLoadKind.Loaded, IsUnknown: false };

    private TuningValues? Applied => IsKnown && Load is { IsApplied: true, State.Applied: { } applied } ? applied : null;

    /// <summary>
    /// The profile that is applied, when it is all that is: with another value applied beside it
    /// a result is not the profile's, as the service has it too.
    /// </summary>
    private ProfileRowViewModel? AppliedProfile =>
        Applied is { } applied
        && _tuning.Profiles.FirstOrDefault(row => row.IsApplied) is { } row
        && SameControls(applied, row.Profile.Values)
            ? row
            : null;

    public string Name =>
        !IsKnown ? NotKnownName
        : Applied is null ? OwnSettings
        : AppliedProfile?.Name ?? AppliedSettings;

    /// <summary>The applied values in short, in the words of a profile's row; empty for the GPU's own settings.</summary>
    public string Values => Applied is { } applied ? _tuning.ShortValuesOf(applied) : string.Empty;

    public bool HasValues => Values.Length > 0;

    /// <summary>The newest stability result of what is applied now, passed or failed; null when it was never tested.</summary>
    private TestResult? OfApplied
    {
        get
        {
            if (!IsKnown) return null;
            if (AppliedProfile is { } row) return row.Profile.Tests?.Stability;
            // A wrong answer during a comparison is a failure like one of the stability test.
            return NewestOfApplied(result => result.Outcome is TestOutcome.Passed or TestOutcome.Failed);
        }
    }

    /// <summary>The newest result the service keeps for the values applied now, of those <paramref name="wanted"/> wants.</summary>
    private TestResult? NewestOfApplied(Func<TestResult, bool> wanted)
    {
        var applied = Applied;
        return OfThisGpu
            .Where(test => wanted(test.Result) && (applied is null ? test.Values is null : Same(test.Values, applied)))
            .MaxBy(test => test.Result.AtUnixS)?.Result;
    }

    /// <summary>This GPU's results of the page's two tests.</summary>
    private IEnumerable<StoredTest> OfThisGpu => (_state?.Results ?? []).Where(
        test => test?.Result is { Figures: not null, Kind: TestKind.Stability or TestKind.Comparison } && test.Gpu == _gpu);

    /// <summary>The newest result on this GPU, whatever it tested and came to; null without one.</summary>
    private StoredTest? Newest => OfThisGpu.MaxBy(test => test.Result.AtUnixS);

    private StoredTest? NewestOf(TestKind kind) => OfThisGpu.Where(test => test.Result.Kind == kind).MaxBy(test => test.Result.AtUnixS);

    private static string Wire(TuningValues? values) => System.Text.Json.JsonSerializer.Serialize(values, JsonOptions.Wire);

    private static bool Same(TuningValues? one, TuningValues other) =>
        one is not null && string.Equals(Wire(one), Wire(other), StringComparison.Ordinal);

    private static bool SameControls(TuningValues one, TuningValues other) =>
        LimitValues.Keys(one).SetEquals(LimitValues.Keys(other));

    // ---- The test under way -----------------------------------------------------------------

    /// <summary>The test under way on this GPU; only one runs at a time.</summary>
    private TestRun? Run =>
        _state?.Run is { Kind: TestKind.Stability or TestKind.Comparison } run && run.Gpu == _gpu ? run : null;

    public bool IsRunning => Run is not null;

    public bool IsIdle => !IsRunning;

    /// <summary>True while it is the stability test that runs.</summary>
    public bool IsTesting => Run?.Kind == TestKind.Stability;

    private static long LeftOf(TestRun run) => Math.Max(0, run.LeftS ?? run.Seconds - run.LastedS);

    /// <summary>How long the test takes in all, as far as that is known now: the bar's length.</summary>
    public double Seconds => Run is { } run ? Math.Max(1, run.LastedS + LeftOf(run)) : 1;

    public double Lasted => Run?.LastedS ?? 0;

    public string TimeLeft => Run switch
    {
        null => string.Empty,
        { AtMost: true } or { Kind: TestKind.Comparison, Piece: null } => AtMostLeftText(LeftOf(Run)),
        var run => TimeLeftText(LeftOf(run)),
    };

    /// <summary>Under the card's name, once the test has had its ten minutes and goes on; empty otherwise.</summary>
    public string StabilityNote => IsTesting && Run!.AtMost ? HeatSettling : string.Empty;

    public bool HasStabilityNote => StabilityNote.Length > 0;

    public string Power => Whole(_sample?.PowerMw, "W");

    public string CoreTemp => Whole(_sample?.CoreTempMc, "°C");

    public string HotspotTemp => Whole(_sample?.HotspotTempMc, "°C");

    public bool HasHotspot => _sample?.HotspotTempMc is not null;

    public bool CanStop => Run is { Stopping: false } && !_stopping && _client is not null;

    public string StopWord => _stopping || Run is { Stopping: true } ? StoppingText : StopText;

    // ---- The bar: the newest result, while it is no pass ------------------------------------

    /// <summary>
    /// The newest result, when it is worth a bar: it failed or was not finished, it is not older
    /// than a day, and nothing was applied since.
    /// </summary>
    private StoredTest? Barred =>
        IsIdle && Newest is { Result.Outcome: TestOutcome.Failed or TestOutcome.NotFinished } newest
        && Clock() - newest.Result.AtUnixS < BarSeconds
        && !(Load is { IsApplied: true, State.AppliedAtUnixS: { } since } && since > newest.Result.AtUnixS)
            ? newest
            : null;

    public bool HasBar => Barred is not null;

    public StateKind BarKind => Barred?.Result.Outcome == TestOutcome.Failed ? StateKind.Problem : StateKind.Attention;

    public string BarTitle => Barred switch
    {
        null => string.Empty,
        { Result.Outcome: TestOutcome.NotFinished } => NotFinishedTitle,
        { Values: null } => OwnSettingsFailedTitle,
        var failed => TestedName(failed) + " failed",
    };

    /// <summary>
    /// The service's sentence without the figures behind its colon, which are in Details, and
    /// after a failure what became of the settings.
    /// </summary>
    public string BarMessage
    {
        get
        {
            if (Barred is not { } newest) return string.Empty;
            var said = Format.WithStop(Format.Sentence(newest.Result.Detail.Split(':', 2)[0]));
            if (newest.Result.Outcome != TestOutcome.Failed || newest.Values is null) return said;
            // That they are is said once the tuning state says so; that they are not, when the
            // service said that it tried and could not. In between nothing is claimed.
            return IsKnown && Applied is null ? said + " " + PutBack
                : newest.Result.Detail.Contains(ServiceNotPutBack, StringComparison.Ordinal) ? said + " " + NotPutBack
                : said;
        }
    }

    /// <summary>What a stored result tested, by its name.</summary>
    private string TestedName(StoredTest test) =>
        test.Values is null ? OwnSettings
        : _tuning.Profiles.FirstOrDefault(row => row.Id == test.Profile)?.Name ?? SettingsName;

    // ---- What the test of the settings applied now came to ----------------------------------

    public string Badge => OfApplied switch
    {
        { Outcome: TestOutcome.Passed } => PassedWord,
        { Outcome: TestOutcome.Failed } => FailedWord,
        _ => NotTestedWord,
    };

    /// <summary>A pass counts whatever driver it is of; one of another driver or firmware asks for attention.</summary>
    public StateKind BadgeKind => Badge switch
    {
        PassedWord => PassedOn(OfApplied!, _versions) is null ? StateKind.Fine : StateKind.Attention,
        FailedWord => StateKind.Problem,
        _ => StateKind.Information,
    };

    /// <summary>When it was, or that a pass is of another driver or firmware than there is now.</summary>
    public string BadgeNote => OfApplied switch
    {
        null => string.Empty,
        { Outcome: TestOutcome.Passed } passed when PassedOn(passed, _versions) is { } which => which,
        var result => Format.Ago(result.AtUnixS, Clock()),
    };

    public bool HasBadgeNote => BadgeNote.Length > 0;

    /// <summary>What a pass alone would not say; empty when there is nothing.</summary>
    public string PassedRemark => IsIdle && OfApplied is { Outcome: TestOutcome.Passed, Figures.Ending: { } ending }
        ? RemarkOf(ending) : string.Empty;

    public bool HasPassedRemark => PassedRemark.Length > 0;

    /// <summary>The result stands there but while the stability test runs: then the time left does.</summary>
    public bool ShowsBadge => !IsTesting;

    // ---- Keep, once the profile on trial has passed ------------------------------------------

    private ProfileRowViewModel? Trial => AppliedProfile is { ShowsKeep: true } row ? row : null;

    public bool AsksToKeep => IsIdle && Trial is not null && Badge == PassedWord;

    public string KeepTitle => Trial is { } row ? "Keep " + TuningViewModel.ProfileNamed(row.Name) + "?" : string.Empty;

    public bool CanKeep => Trial?.CanKeep == true;

    // ---- Start -------------------------------------------------------------------------------

    /// <summary>True from the press of its button until the service says that the test runs.</summary>
    private bool IsStarting(TestKind kind) => _starting == kind && !_sawRun;

    public bool CanStart => IsIdle && _starting is null && _client is not null && _state is not null && Obstacle() is null;

    public string StartWord => IsStarting(TestKind.Stability) ? StartingText : StartText;

    /// <summary>What stands in the way of a start, in a few words; null when nothing does.</summary>
    private string? Obstacle() =>
        _onBattery ? OnBatteryNote
        : !IsKnown ? NotKnownNote
        : _state?.Run is { } other && Run is null ? (other.Gpu == _gpu ? OtherTestNote : OtherGpuNote)
        : null;

    public string StartNote => Obstacle() ?? LengthNote;

    /// <summary>Start is the page's primary button until what is applied has passed: then nothing is left to do.</summary>
    public bool StartIsPrimary => IsIdle && Badge != PassedWord;

    public bool StartIsStandard => IsIdle && !StartIsPrimary;

    /// <summary>
    /// Why the last press of a button did nothing, in the service's words, or that the
    /// tests could not be read. Empty when all is well.
    /// </summary>
    public string Problem =>
        _problem.Length > 0 ? _problem
        : _keepPressed && _tuning.ProfileMessageIsError ? _tuning.KeepMessage
        : string.Empty;

    public bool HasProblem => Problem.Length > 0;

    // ---- Details: the figures of the newest result of each ------------------------------------

    /// <summary>
    /// The newest stability result in full. The list stays the same object while the result does, so that an
    /// open Details part is not built anew each second.
    /// </summary>
    public IReadOnlyList<MissingRow> Figures => _figures;

    public bool HasFigures => IsIdle && _figures.Count > 0;

    private void RenderFigures()
    {
        var stability = NewestOf(TestKind.Stability);
        if (!ReferenceEquals(stability?.Result, _figuresOf))
        {
            _figuresOf = stability?.Result;
            _figures = stability is null ? [] : FiguresOf(TestedName(stability), stability.Result);
        }

        var comparison = NewestOf(TestKind.Comparison);
        if (!ReferenceEquals(comparison?.Result, _comparedOf))
        {
            _comparedOf = comparison?.Result;
            _comparedFigures = comparison is null ? [] : FiguresOfComparison(TestedName(comparison), comparison.Result);
        }

        var shown = OfAppliedCompared;
        if (ReferenceEquals(shown, _tilesOf)) return;
        _tilesOf = shown;
        _tiles = shown?.Comparison is { } found ? TilesOf(found) : [];
    }

    // ---- What comes from the window -----------------------------------------------------------

    /// <summary>The versions a profile's pass has to be of, for the notes in the profiles' rows; null while the service knows no tests.</summary>
    internal TestVersions? VersionsForNotes => IsListed ? _versions : null;

    /// <summary>The GPU the page is about, with its versions; null when none is selected.</summary>
    internal void SetGpu(string? gpu, TestVersions versions)
    {
        if (!string.Equals(_gpu, gpu, StringComparison.Ordinal))
        {
            _sample = null;
            if (_starting is null) _problem = string.Empty;
        }

        _gpu = gpu;
        var changed = _versions != versions;
        _versions = versions;
        Render();
        if (changed) _tuning.RenderAgain();
    }

    /// <summary>A pushed <c>test</c> event: its state replaces what is shown.</summary>
    internal void OnTestEvent(TestState? state)
    {
        if (state is null) return;
        _events++;
        Take(state);
    }

    /// <summary>A GPU's newest reading. The ages on the page follow it too.</summary>
    internal void ObserveSample(string gpu, TelemetrySample? sample)
    {
        if (gpu != _gpu) return;
        _sample = sample;
        Raise(nameof(Power));
        Raise(nameof(CoreTemp));
        Raise(nameof(HotspotTemp));
        Raise(nameof(HasHotspot));
        Raise(nameof(BadgeNote));
        Raise(nameof(ComparedAgo));
        Raise(nameof(HasBar));
    }

    /// <summary>The machine's newest reading: on battery no test begins.</summary>
    internal void ObserveSystem(SystemSample? sample)
    {
        var onBattery = sample?.OnAc == false;
        if (onBattery == _onBattery) return;
        _onBattery = onBattery;
        Render();
    }

    private void Take(TestState state)
    {
        _state = state;
        if (state.Run is not null)
        {
            _sawRun = true;
            _problem = string.Empty;
        }

        Render();
    }

    /// <summary>Shows everything again: every property is worked out from what is kept.</summary>
    private void Render()
    {
        RenderFigures();
        Raise(string.Empty);
    }

    private void List(bool listed)
    {
        if (IsListed == listed) return;
        IsListed = listed;
        Raise(nameof(IsListed));
        ListedChanged?.Invoke();
        // The profiles' notes come and go with it.
        _tuning.RenderAgain();
    }
}
