using System.Diagnostics;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>Where the raise sequence stands; <see cref="Idle"/> while none runs.</summary>
internal enum RaisePhase { Idle, ReadingImage, Checking, Asking, Allowing, Proving, Raising, Applying }

/// <summary>
/// Raising above factory, on the Limits page (docs/ARCHITECTURE.md, "Raising above factory, on
/// the Limits page"). The power limit's, the core rail's and the input current's sliders reach the
/// ends of <see cref="RaiseEnds"/> while a raise could be asked for (<see cref="EndFor"/>); Apply
/// with a slider above the maximum in force runs one sequence (<see cref="RaiseAsync"/>): the image
/// read where it is needed, the plan of the ends, one question, then the switch, the proof, the
/// raise and the ordinary apply of the moved limits. Every call of the override goes through the
/// override's own calls, waits and outcome words (OverrideViewModel.Raise.cs). The main level gains
/// only one line beside Apply, one line under the title while a raise is in force, one bar while
/// something stands in the way of a moved slider, and the raise's Keep on the trial bar. Nothing
/// here starts the image read or the sequence but Apply.
/// </summary>
public sealed partial class TuningViewModel
{
    /// <summary>The longest the last step waits for the limits to be read again with the raised maximums.</summary>
    internal TimeSpan RaiseApplyWait { get; set; } = TimeSpan.FromSeconds(15);

    private RaiseRun? _raise;
    private (string Gpu, string Text, bool IsError)? _raiseLine;
    private bool _raiseKeepPressed;

    /// <summary>A raise under way: for which GPU, the values to apply at its end, and the slider ends it froze.</summary>
    private sealed class RaiseRun(
        string gpu, IReadOnlyList<(LimitKind Kind, long Value)> values, FanSetting? fans, VfSetting? vfCurve,
        IReadOnlyDictionary<ControlId, long> ends)
    {
        public string Gpu { get; } = gpu;

        public IReadOnlyList<(LimitKind Kind, long Value)> Values { get; } = values;

        /// <summary>The fan setting the apply at the end sends with the values; null when the fans were not changed.</summary>
        public FanSetting? Fans { get; } = fans;

        /// <summary>The V/F curve's shape or points the apply at the end sends with the values; null when the curve was not changed.</summary>
        public VfSetting? VfCurve { get; } = vfCurve;

        public IReadOnlyDictionary<ControlId, long> Ends { get; } = ends;

        public bool Proving { get; set; }

        public int Reloads { get; set; }
    }

    /// <summary>The override of the selected GPU, whose state decides how far a slider reaches. The window sets it.</summary>
    internal OverrideViewModel? Override { get; set; }

    /// <summary>
    /// Asks the one question before a raise and returns true for "Raise and reload". The window
    /// shows its question dialog with "Cancel" as the default; tests give their own. Without it
    /// no raise is ever begun.
    /// </summary>
    public Func<Question, Answer>? AskRaise { get; set; }

    /// <summary>Where the raise sequence stands. For tests.</summary>
    internal RaisePhase Phase { get; private set; }

    /// <summary>The raise sequence in flight, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Raising { get; private set; } = Task.CompletedTask;

    /// <summary>The controls whose maximum a raise lifts, and the role of the map's policy each answers to.</summary>
    private static readonly (ControlId Id, PowerPolicyRole Role)[] Raisable =
    [
        (ControlId.PowerLimit, PowerPolicyRole.TotalBoardPower),
        (ControlId.CoreRailCurrentLimit, PowerPolicyRole.CoreRail),
        (ControlId.InputCurrentLimit, PowerPolicyRole.BoardInputCurrent),
    ];

    /// <summary>
    /// The ends of rule 1 for <paramref name="controls"/>, by arithmetic alone: the power limit's
    /// at 1.5 times its factory maximum, each current's scaled as the power's is. A control the
    /// held map does not name gets none (without a map, every one does).
    /// </summary>
    private static Dictionary<ControlId, long> ComputeEnds(IReadOnlyList<ControlInfo> controls, PowerMap? map)
    {
        var ends = new Dictionary<ControlId, long>();
        var power = controls.FirstOrDefault(c => c.Id == ControlId.PowerLimit);
        var powerEnd = RaiseEnds.PowerEndMw(power?.Max);
        var roles = map is null ? null : (map.Policies ?? []).Where(p => p is not null).Select(p => p.Role).ToHashSet();
        foreach (var (id, role) in Raisable)
        {
            if (roles is not null && !roles.Contains(role)) continue;
            var control = controls.FirstOrDefault(c => c.Id == id);
            if (control is null) continue;
            var end = id == ControlId.PowerLimit ? powerEnd : RaiseEnds.CurrentEndMa(control.Max, powerEnd, power?.Max);
            if (end is { } value) ends[id] = value;
        }

        return ends;
    }

    /// <summary>
    /// Whether a raise could be asked for on <paramref name="gpu"/> as the override stands: its
    /// state is known (not "state not read", not an older service), the proof has not failed here,
    /// the override was not closed as ineffective, and no raise of this app's is in force (then the
    /// sliders reach the maximum in force, and a higher raise waits for its removal).
    /// </summary>
    private bool MayReach(string gpu)
    {
        if (Override?.StateOf(gpu) is not { } state) return false;
        if (state.Proof is { Passed: false } || state.Status == OverrideStatus.Ineffective) return false;
        return state is not { Status: OverrideStatus.OnTrial or OverrideStatus.Kept, Own.Proof: false };
    }

    /// <summary>The ends the selected GPU's sliders reach now: frozen while its raise runs.</summary>
    private IReadOnlyDictionary<ControlId, long> EndsNow(IReadOnlyList<ControlInfo> controls)
    {
        if (_gpu is not { } gpu) return new Dictionary<ControlId, long>();
        if (_raise is { } run && string.Equals(run.Gpu, gpu, StringComparison.Ordinal)) return run.Ends;
        if (!MayReach(gpu)) return new Dictionary<ControlId, long>();
        return ComputeEnds(controls, Override?.StateOf(gpu)?.Map);
    }

    /// <summary>The end of <paramref name="kind"/>'s slider on the selected GPU; null where it reaches what the service reports.</summary>
    internal long? EndFor(LimitKind kind)
    {
        var controls = Selected() is { Kind: TuningLoadKind.Loaded } load ? load.Limits : [];
        return EndsNow(controls).TryGetValue(kind.Id, out var end) ? end : null;
    }

    /// <summary>For the override's Details: a raise of this app's in force on the selected GPU lies below the sliders' ends.</summary>
    internal bool RaiseBelowEnds(OverrideState state)
    {
        if (!string.Equals(state.Gpu, _gpu, StringComparison.Ordinal)) return false;
        if (state is not { Status: OverrideStatus.OnTrial or OverrideStatus.Kept, Own.Proof: false }) return false;
        var controls = Selected() is { Kind: TuningLoadKind.Loaded } load ? load.Limits : [];
        // The factory maximums are the controls' own; the ceilings in force do not count.
        var ends = ComputeEnds(controls, state.Map);
        foreach (var (id, role) in Raisable)
        {
            var value = (state.Own?.Values ?? []).FirstOrDefault(v => v?.Touches is { Field: MapFieldKind.Maximum } t && t.Role == role);
            if (value is not null && ends.TryGetValue(id, out var end) && value.Value < end) return true;
        }

        return false;
    }

    /// <summary>A state of the override was put in place: the page works its main level out again, without a call.</summary>
    internal void OnOverrideState(string gpu)
    {
        if (string.Equals(gpu, _gpu, StringComparison.Ordinal)) Render();
    }

    /// <summary>True while a moved slider stands above the maximum in force: Apply then begins a raise.</summary>
    private bool MovedWouldRaise() => MovedLimits().Any(row => row.WouldRaise);

    /// <summary>
    /// What stands in the way of a raise of the selected GPU while a moved slider stands above the
    /// maximum in force: a reload under way, another program's values, a state the raise cannot
    /// start from, or a firmware image the driver does not hand over. Null when nothing does.
    /// </summary>
    private (string Title, string Message, bool Image)? Obstacle()
    {
        if (_raise is not null || _gpu is not { } gpu || Override is not { } ov || !MovedWouldRaise()) return null;
        if (ov.StateOf(gpu) is not { } state) return null;
        if (state.ReloadBegunAtUnixS is not null) return (StateTitle, ReloadUnderWayMessage, false);
        if (state.KeyError is null && (state.KeyValues ?? []).Any(v => v is { Own: false })) return (ForeignTitle, ForeignMessage, false);
        if (state.Status is OverrideStatus.Written or OverrideStatus.RemovalPending or OverrideStatus.Unknown
            or OverrideStatus.RemovedExternally or OverrideStatus.Other or OverrideStatus.OnTrial or OverrideStatus.Kept)
        {
            return (StateTitle, StateMessage(state), false);
        }

        if (ov.ShowPickerAtMain) return (ImageTitle, ImageMessage, true);
        return null;
    }

    public bool HasObstacle => Obstacle() is not null;

    public string ObstacleTitle => Obstacle()?.Title ?? string.Empty;

    public string ObstacleMessage => Obstacle()?.Message ?? string.Empty;

    /// <summary>True while the bar holds the button that gives the service a firmware image file.</summary>
    public bool ObstacleShowsImage => Obstacle()?.Image == true;

    /// <summary>"Give a firmware image..." in the bar: the override's own button.</summary>
    public Task GiveImageAsync() => Override?.GiveImageAsync() ?? Task.CompletedTask;

    /// <summary>True while the image may be given from the bar.</summary>
    public bool CanGiveImage => Override?.CanGiveImage == true;

    /// <summary>
    /// The one line under the page's title while a raise of this app's is kept; empty otherwise.
    /// On trial the raise is said once, as the trial bar's title.
    /// </summary>
    public string RaisedLine =>
        _gpu is { } gpu && Override?.StateOf(gpu) is { Status: OverrideStatus.Kept, Own.Proof: false } state
            ? RaisedWords(state)
            : string.Empty;

    /// <summary>The trial bar's title for the raise on trial: "Maximums raised to 262 W, 283.0 A and 18.7 A."</summary>
    private string RaiseTrialTitle =>
        _gpu is { } gpu && Override?.StateOf(gpu) is { Status: OverrideStatus.OnTrial, Own.Proof: false } state
            ? NonEmptyTitle(RaisedWords(state))
            : string.Empty;

    private static string NonEmptyTitle(string words) => words.Length > 0 ? words : "Maximums raised.";

    public bool HasRaisedLine => RaisedLine.Length > 0;

    /// <summary>True while a raise of this app's is on trial on the selected GPU: its Keep stands on the trial bar.</summary>
    private bool RaiseOnTrial => Override?.RaiseOnTrial == true;

    /// <summary>The line under the buttons: the raise's while it runs or ended, else what the last Apply or Put back came to.</summary>
    public string OutcomeText =>
        _raiseLine is { } line && string.Equals(line.Gpu, _gpu, StringComparison.Ordinal) ? line.Text : Message;

    public bool OutcomeIsError =>
        _raiseLine is { } line && string.Equals(line.Gpu, _gpu, StringComparison.Ordinal) ? line.IsError : MessageIsError;

    public bool HasOutcome => OutcomeText.Length > 0;

    private void SayRaise(string gpu, string text, bool isError = false)
    {
        _raiseLine = (gpu, text, isError);
        RaiseOutcome();
    }

    private void RaiseOutcome()
    {
        Raise(nameof(OutcomeText));
        Raise(nameof(OutcomeIsError));
        Raise(nameof(HasOutcome));
    }

    private static readonly string[] RaiseProperties =
    [
        nameof(HasObstacle), nameof(ObstacleTitle), nameof(ObstacleMessage), nameof(ObstacleShowsImage), nameof(CanGiveImage),
        nameof(RaisedLine), nameof(HasRaisedLine), nameof(TrialText), nameof(OutcomeText), nameof(OutcomeIsError), nameof(HasOutcome),
    ];

    /// <summary>
    /// The values Apply sends: every moved slider's, and the temperature limit's when it was moved
    /// or nothing else was (the fan setting chosen on the Fans page counts: <see cref="FansSending"/>;
    /// so does the V/F curve changed on the Clocks page: <see cref="VfSending"/>).
    /// </summary>
    private List<(LimitKind Kind, long Value)> Sending()
    {
        var sent = new List<(LimitKind Kind, long Value)>();
        var moved = MovedLimits();
        if (_canChange && (_sliderMoved || (moved.Count == 0 && !Fans.Moved && !Clocks.Moved))) sent.Add((LimitKinds.Temp, _sliderMc));
        sent.AddRange(moved.Select(row => (row.Kind, row.Value)));
        return sent;
    }

    /// <summary>
    /// Apply above the maximum in force: the raise sequence, then the ordinary apply. Each step's
    /// line stands under the buttons; a step that is refused or fails stops it there with the
    /// override's words, and nothing is tried again. Never throws.
    /// </summary>
    private Task RaiseAsync()
    {
        if (_gpu is not { } gpu || Override is not { } ov || _raise is not null) return Task.CompletedTask;
        var controls = Selected() is { Kind: TuningLoadKind.Loaded } load ? load.Limits : [];
        var run = new RaiseRun(gpu, Sending(), FansSending(), VfSending(), new Dictionary<ControlId, long>(EndsNow(controls)));
        var above = MovedLimits()
            .Where(row => row.Range is { } range && range.IsAbove(row.Value) && row.FactoryMax is not null)
            .Select(row => (row.Kind, row.Value, row.FactoryMax!.Value))
            .ToList();
        _raise = run;
        Report(string.Empty, isError: false);
        var task = ov.CarryRaiseAsync(() => RaiseFlowAsync(ov, run, above), () => OnRaiseReload(run));
        Raising = FinishRaiseAsync(task, run);
        RaiseEnabled();
        return Raising;
    }

    private async Task FinishRaiseAsync(Task flow, RaiseRun run)
    {
        try
        {
            await flow;
        }
        finally
        {
            if (ReferenceEquals(_raise, run)) _raise = null;
            Phase = RaisePhase.Idle;
            Render();
        }
    }

    private void OnRaiseReload(RaiseRun run)
    {
        run.Reloads++;
        SayRaise(run.Gpu, run.Proving ? ProvingLine(Math.Min(run.Reloads, 2)) : run.Reloads >= 3 ? RaisingWithProofLine : RaisingLine);
    }

    /// <summary>Stops the sequence with <paramref name="line"/>: the step's own words, said once.</summary>
    private void Stop(RaiseRun run, string line, bool isError = true) =>
        SayRaise(run.Gpu, line.Length == 0 ? NotRaised : line, isError);

    private async Task RaiseFlowAsync(OverrideViewModel ov, RaiseRun run, IReadOnlyList<(LimitKind Kind, long Value, long Factory)> above)
    {
        var gpu = run.Gpu;

        // 1. The firmware image, read from the driver where no map is held and the service can read it.
        if (ov.WouldReadImage(gpu))
        {
            Phase = RaisePhase.ReadingImage;
            SayRaise(gpu, OverrideViewModel.ReadingImage);
            var read = await ov.ReadImageForRaiseAsync(gpu);
            if (!read.Done)
            {
                Stop(run, read.Line);
                return;
            }
        }

        // 2. The plan of the ends, as far as the map names each policy.
        Phase = RaisePhase.Checking;
        SayRaise(gpu, CheckingRaiseLine);
        var request = RequestFor(run, ov.StateOf(gpu)?.Map);
        var (plan, planLine) = await ov.PlanForRaiseAsync(gpu, request);
        if (plan is null)
        {
            Stop(run, planLine);
            return;
        }

        var blockers = (plan.Blockers ?? []).Where(b => b is not null).ToList();
        var stopping = blockers.Where(b => b.Id is not (PlanBlockerId.ProofNeeded or PlanBlockerId.UnvalidatedNotAllowed
            or PlanBlockerId.UnacknowledgedWarning)).ToList();
        if (stopping.Count > 0)
        {
            Stop(run, BlockedLine(stopping));
            return;
        }

        var warnings = (plan.Warnings ?? []).Where(w => w is not null).ToList();
        if (warnings.Any(w => w.Id == OverrideWarningId.Other))
        {
            Stop(run, OtherWarningStop);
            return;
        }

        var proof = blockers.Any(b => b.Id == PlanBlockerId.ProofNeeded);
        var allow = blockers.Any(b => b.Id == PlanBlockerId.UnvalidatedNotAllowed);

        // 3. The one question, and the only one of this Apply. "Cancel" sends nothing more.
        Phase = RaisePhase.Asking;
        var before = ov.StateOf(gpu);
        if (!Ask(RaiseQuestion(above, proof, warnings, plan, SampleOf(ov, gpu)), out var asked))
        {
            Stop(run, asked ? RaiseDeclined : RaiseNotAsked, isError: false);
            return;
        }

        // While the question stood open the connection, the GPU shown or the override's state
        // may have changed: then the answer was about something else, and nothing is sent.
        if (!string.Equals(_gpu, gpu, StringComparison.Ordinal) || !ov.IsConnected || !SameForRaise(before, ov.StateOf(gpu)))
        {
            Stop(run, ChangedWhileAsked);
            return;
        }

        // 4. The switch, when it is off.
        if (allow)
        {
            Phase = RaisePhase.Allowing;
            SayRaise(gpu, AllowingLine);
            var allowed = await ov.AllowForRaiseAsync();
            if (!allowed.Done)
            {
                Stop(run, allowed.Line);
                return;
            }
        }

        // 5. The proof, when none has passed here: two reloads.
        if (proof)
        {
            Phase = RaisePhase.Proving;
            run.Proving = true;
            SayRaise(gpu, ProvingLine(1));
            var proved = await ov.ProveForRaiseAsync(gpu);
            run.Proving = false;
            if (!proved.Done)
            {
                Stop(run, proved.Line);
                return;
            }

        }

        // The plan once more, immediately before the raise is written: the question, the switch
        // and the proof took time, and anything may have changed what stands in the way.
        Phase = RaisePhase.Checking;
        SayRaise(gpu, CheckingRaiseLine);
        (plan, planLine) = await ov.PlanForRaiseAsync(gpu, request);
        if (plan is null)
        {
            Stop(run, planLine);
            return;
        }

        var still = (plan.Blockers ?? []).Where(b => b is not null && b.Id != PlanBlockerId.UnacknowledgedWarning).ToList();
        if (still.Count > 0)
        {
            Stop(run, BlockedLine(still));
            return;
        }

        var askedIds = warnings.Select(w => w.Id).ToHashSet();
        if ((plan.Warnings ?? []).Any(w => w is not null && !askedIds.Contains(w.Id)))
        {
            Stop(run, PlanChangedStop);
            return;
        }

        // 6. The raise, with the soft limits that were asked about acknowledged: one reload.
        Phase = RaisePhase.Raising;
        SayRaise(gpu, run.Reloads >= 2 ? RaisingWithProofLine : RaisingLine);
        var acknowledged = (plan.Warnings ?? []).Where(w => w is not null).Select(w => w.Id).Distinct().ToList();
        var raised = await ov.RaiseCeilingsAsync(gpu, request with { Acknowledged = acknowledged.Count > 0 ? acknowledged : null });
        if (!raised.Done)
        {
            Stop(run, raised.Line);
            return;
        }

        // 7. The ordinary apply of the moved limits, once they are read again with the raised maximums.
        Phase = RaisePhase.Applying;
        SayRaise(gpu, ApplyingLine);
        if (!await WaitForRaisedLimitsAsync(run))
        {
            SayRaise(gpu, NotAppliedAfterRaise, isError: true);
            return;
        }

        foreach (var (kind, value) in run.Values)
        {
            if (Limits.FirstOrDefault(row => row.Kind == kind) is not { } row) continue;
            row.Hold(value);
            if (row.Range is { } range && range.IsAbove(value)) _raiseConfirmed.Add((gpu, row.Id));
        }

        _raise = null;
        // The moved CPU limits follow only an apply that ended well (TuningViewModel.Cpu.cs).
        if (_client is { } client && await SendApply(client, gpu, run.Values, run.Fans, run.VfCurve)) await FollowWithCpuAsync(client);
    }

    /// <summary>True when two states of a GPU agree in everything the question was about.</summary>
    private static bool SameForRaise(OverrideState? a, OverrideState? b) =>
        a is not null && b is not null
        && a.Status == b.Status
        && a.Own?.WrittenAtUnixS == b.Own?.WrittenAtUnixS
        && a.Proof?.Passed == b.Proof?.Passed
        && (a.KeyValues?.Count ?? 0) == (b.KeyValues?.Count ?? 0)
        && (a.Map is null) == (b.Map is null)
        && a.ReloadBegunAtUnixS == b.ReloadBegunAtUnixS;

    /// <summary>The request of the ends: a ceiling for each control the map names, or every one without a map.</summary>
    private static OverrideRequest RequestFor(RaiseRun run, PowerMap? map)
    {
        var roles = map is null ? null : (map.Policies ?? []).Where(p => p is not null).Select(p => p.Role).ToHashSet();
        long? End(ControlId id, PowerPolicyRole role) =>
            (roles is null || roles.Contains(role)) && run.Ends.TryGetValue(id, out var end) ? end : null;
        return new OverrideRequest
        {
            Proof = false,
            PowerCeilingMw = End(ControlId.PowerLimit, PowerPolicyRole.TotalBoardPower),
            CoreRailCeilingMa = End(ControlId.CoreRailCurrentLimit, PowerPolicyRole.CoreRail),
            InputCurrentCeilingMa = End(ControlId.InputCurrentLimit, PowerPolicyRole.BoardInputCurrent),
        };
    }

    /// <summary>Asks the question; <paramref name="asked"/> says whether it could be asked at all.</summary>
    private bool Ask(Question question, out bool asked)
    {
        asked = AskRaise is not null;
        try
        {
            return AskRaise?.Invoke(question) == Answer.Go;
        }
        // Deliberately broad: a question that could not be asked was not answered "Raise".
        catch (Exception)
        {
            asked = false;
            return false;
        }
    }

    private static TelemetrySample? SampleOf(OverrideViewModel ov, string gpu)
    {
        try
        {
            return ov.LatestSample?.Invoke(gpu);
        }
        catch (InvalidOperationException)
        {
            return null;
        }
    }

    /// <summary>
    /// Waits until the selected GPU's limits are read again on a connection and every value to
    /// apply lies within its maximum in force; false after <see cref="RaiseApplyWait"/>.
    /// </summary>
    private async Task<bool> WaitForRaisedLimitsAsync(RaiseRun run)
    {
        ReadAgain(run.Gpu);
        var clock = Stopwatch.StartNew();
        while (clock.Elapsed < RaiseApplyWait)
        {
            if (_client is not null && !_reading && !_calling && string.Equals(_gpu, run.Gpu, StringComparison.Ordinal)
                && !_stale.Contains(run.Gpu) && run.Values.All(Fits))
            {
                return true;
            }

            await Task.Delay(TimeSpan.FromMilliseconds(25));
        }

        return false;
    }

    private bool Fits((LimitKind Kind, long Value) entry) =>
        entry.Kind == LimitKinds.Temp
        || Limits.FirstOrDefault(row => row.Kind == entry.Kind) is { Range: { } range } && !range.WouldRaise(entry.Value);

    /// <summary>The sliders of the raise keep the values the user chose while the window reconnects.</summary>
    private void HoldRaised()
    {
        if (_raise is not { } run || !string.Equals(run.Gpu, _gpu, StringComparison.Ordinal)) return;
        foreach (var (kind, value) in run.Values)
        {
            if (kind == LimitKinds.Temp)
            {
                if (_range is { } temp && _canChange)
                {
                    _sliderMc = temp.Snap(value);
                    _sliderMoved = true;
                }

                continue;
            }

            Limits.FirstOrDefault(row => row.Kind == kind)?.Hold(value);
        }
    }
}
