using System.Diagnostics;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// A reload of the graphics driver as the page sees it. The service answers
/// <c>reload_driver</c> as soon as Windows has answered the restart of the display adapter;
/// a few seconds later it takes a new engine into use and drops every connection, and the
/// window's connection loop connects again by itself. What came of the reload is in the
/// override's state after that: while <c>reload_begun_at_unix_s</c> is set it is under way.
/// </summary>
/// <remarks>
/// What the page waits for lives here, in the view model, not in the connection: it survives
/// <see cref="SetClient"/> with null and the next connection. Every state of the GPU that
/// arrives (a read, an <c>override</c> event) is looked at; while connected the state is read
/// once a second as well, for at most <see cref="ReloadLimit"/>. A step that has to be sent
/// after a reload goes on the connection the window has then, and is tried again on the next
/// one when its connection is lost before an answer, for up to <see cref="StepRetryLimit"/>:
/// a removal is sent again; a reload only when the state read first says that none is under
/// way and that the status is still the one it was asked in (a status that has moved on
/// after a request that was sent and lost means the reload has ended already). That is
/// what the command line's link.rs does. Only the service restarts anything.
/// </remarks>
public sealed partial class OverrideViewModel
{
    /// <summary>The longest wait for the end of a reload.</summary>
    internal static readonly TimeSpan ReloadLimit = TimeSpan.FromSeconds(90);

    /// <summary>How long a step after a reload is tried again after its connection was lost.</summary>
    internal static readonly TimeSpan StepRetryLimit = TimeSpan.FromSeconds(10);

    private readonly Dictionary<string, (Part Part, string Text, bool IsError)> _held = new(StringComparer.Ordinal);
    private readonly List<string> _steps = [];
    private string? _stepsGpu;
    private Waiting? _waiting;
    private long _epoch;
    private bool _carrying;
    private bool _delivering;

    /// <summary>The clock the ninety and the ten seconds are counted on. Tests give their own.</summary>
    internal Func<DateTimeOffset> Now { get; set; } = () => DateTimeOffset.UtcNow;

    /// <summary>How often the state is read while a reload is under way; anything but a second is for tests.</summary>
    internal TimeSpan ReloadPoll { get; set; } = TimeSpan.FromSeconds(1);

    /// <summary>The pause between two tries of a step; anything but a second is for tests.</summary>
    internal TimeSpan RetryPause { get; set; } = TimeSpan.FromSeconds(1);

    /// <summary>
    /// True while a reload the window began is under way, or a step that belongs to one is
    /// being sent. The window then shows a calm line in place of its "not running" panel and
    /// connects again every second.
    /// </summary>
    public bool CarriesReload => _waiting is not null || _delivering;

    /// <summary>A reload being waited on: which GPU, under which part its line goes, and what it began from.</summary>
    private sealed class Waiting(string gpu, Part part, OverrideStatus begun, DateTimeOffset since, long epoch)
    {
        public string Gpu { get; } = gpu;

        public Part Part { get; } = part;

        public OverrideStatus Begun { get; } = begun;

        public DateTimeOffset Since { get; } = since;

        /// <summary>Only states asked for from this epoch on can say what came of it.</summary>
        public long Epoch { get; } = epoch;

        public string Why { get; set; } = NotReadSinceWhy;

        /// <summary>The state it ended at, or null after the ninety seconds.</summary>
        public TaskCompletionSource<OverrideState?> Ended { get; } =
            new(TaskCreationOptions.RunContinuationsAsynchronously);
    }

    /// <summary>What a reload came to: the state it ended at, or null when it did not end (its line says why).</summary>
    private sealed record Reloaded(OverrideState? Ended, OverrideStatus Begun, string Said = "");

    /// <summary>What came of sending one step: its answer, a reload found under way, a refusal, or a failure line.</summary>
    private sealed class Delivered<T>
    {
        public T? Answer { get; init; }

        public OverrideState? UnderWay { get; init; }

        /// <summary>The state read after a reload's answer was lost, when it says the reload has ended.</summary>
        public OverrideState? Ended { get; init; }

        public ServiceErrorException? Refusal { get; init; }

        public string? Failure { get; init; }
    }

    /// <summary>A state of <paramref name="gpu"/> arrived; it ends the wait when it no longer says a reload is under way.</summary>
    private void Observe(string gpu, OverrideState state, long epoch)
    {
        if (_waiting is not { } waiting || !string.Equals(waiting.Gpu, gpu, StringComparison.Ordinal)) return;
        // A read asked for before the reload began says nothing about how it ended.
        if (epoch < waiting.Epoch) return;
        if (state.ReloadBegunAtUnixS is { } begun)
        {
            waiting.Why = UnderWayWhy(begun);
            return;
        }

        _waiting = null;
        waiting.Ended.TrySetResult(state);
    }

    /// <summary>
    /// Says <paramref name="text"/> under <paramref name="part"/> for <paramref name="gpu"/>.
    /// While another GPU is selected, or while the flow is still running, the line is kept and
    /// shown again when that GPU is selected.
    /// </summary>
    private void ReportFor(string gpu, Part part, string text, bool isError, bool last = false)
    {
        var selected = string.Equals(gpu, _gpu, StringComparison.Ordinal);
        if (selected) Report(part, text, isError);
        if (!selected || !last) _held[gpu] = (part, text, isError);
        else _held.Remove(gpu);
        Render();
    }

    /// <summary>
    /// Runs one flow of the page's own that may reload the driver. While it runs nothing else
    /// that changes something can be pressed. Never throws.
    /// </summary>
    private async Task CarryAsync(Func<Task> flow)
    {
        _carrying = true;
        Render();
        try
        {
            await flow();
        }
        finally
        {
            _carrying = false;
            _delivering = false;
            Render();
        }
    }

    /// <summary>
    /// Sends one step through the connection the window has, and tries it again on the next one
    /// when its connection is lost before an answer, for up to <see cref="StepRetryLimit"/>. For
    /// a reload every try after a lost one first reads the state, and a reload under way says
    /// that the first request arrived; so does, after a request that was sent and lost, a
    /// status other than <paramref name="from"/>, the one the reload was asked in: it has
    /// ended. Never throws.
    /// </summary>
    private async Task<Delivered<T>> DeliverAsync<T>(
        string gpu, string method, string what, bool reload, Func<ServiceClient, CancellationToken, Task<T>> send,
        OverrideStatus from = OverrideStatus.Other)
    {
        _delivering = true;
        try
        {
            var start = Now();
            ServiceClient? stale = null;
            var again = false;
            var sentAndLost = false;
            while (true)
            {
                var client = _client;
                if (client is not null && !ReferenceEquals(client, stale))
                {
                    var sending = false;
                    try
                    {
                        if (again && reload)
                        {
                            var read = (await MainViewModel.WithTimeoutAsync(
                                t => client.GetOverrideAsync(gpu, t), Methods.GetOverride, CallTimeout,
                                CancellationToken.None)).State;
                            if (read is not null && string.Equals(read.Gpu, gpu, StringComparison.Ordinal))
                            {
                                if (ReferenceEquals(_client, client)) Store(gpu, read, _epoch);
                                if (read.ReloadBegunAtUnixS is not null) return new Delivered<T> { UnderWay = read };
                                if (sentAndLost && ReloadEnded(from, read.Status)) return new Delivered<T> { Ended = read };
                            }
                        }

                        sending = true;
                        var answer = await MainViewModel.WithTimeoutAsync(
                            t => send(client, t), method, WriteTimeout, CancellationToken.None);
                        return new Delivered<T> { Answer = answer };
                    }
                    catch (ServiceErrorException ex) when (MainViewModel.IsComeBackLater(ex))
                    {
                        // Not yet: the service is there, but not ready.
                    }
                    catch (ServiceErrorException ex) when (sending)
                    {
                        if (ex is NotPermittedException && ReferenceEquals(_client, client)) _permissionRefused = true;
                        return new Delivered<T> { Refusal = ex };
                    }
                    catch (ServiceErrorException)
                    {
                        // The read before a reload was refused (the adapter is restarting): not yet.
                    }
                    catch (ServiceDisconnectedException ex) when (sending && TuningViewModel.IsUnreadableAnswer(ex, client))
                    {
                        return new Delivered<T> { Failure = UnreadableResult };
                    }
                    catch (TimeoutException ex)
                    {
                        sentAndLost |= sending;
                        stale = client;
                        if (ReferenceEquals(_client, client)) _dropConnection?.Invoke(ex);
                    }
                    // Deliberately broad: a connection that ended is the usual cause. The next
                    // connection is tried.
                    catch (Exception)
                    {
                        sentAndLost |= sending;
                        stale = client;
                    }

                    again = true;
                }

                if (Now() - start >= StepRetryLimit)
                {
                    return new Delivered<T> { Failure = sentAndLost ? LostStep(what) : UndeliveredStep };
                }

                await PauseAsync(client);
            }
        }
        finally
        {
            _delivering = false;
        }
    }

    /// <summary>
    /// Whether a reload asked for in the status <paramref name="from"/> has ended, going by the
    /// status read afterwards with no reload under way: a reload is asked for in
    /// <c>written</c> or <c>removal_pending</c> only, and every end of one leaves that status.
    /// </summary>
    internal static bool ReloadEnded(OverrideStatus from, OverrideStatus now) =>
        from is OverrideStatus.Written or OverrideStatus.RemovalPending && now != from;

    /// <summary>Waits <see cref="RetryPause"/>, or less when a new connection comes.</summary>
    private async Task PauseAsync(ServiceClient? at)
    {
        var clock = Stopwatch.StartNew();
        while (clock.Elapsed < RetryPause)
        {
            await Task.Delay(TimeSpan.FromMilliseconds(25));
            if (_client is not null && !ReferenceEquals(_client, at)) return;
        }
    }

    /// <summary>Reads <paramref name="gpu"/> again when connected, for the state after a step; a failure only leaves it old.</summary>
    private async Task ReadQuietlyAsync(string gpu)
    {
        if (_client is not { } client || _inFlight.Contains(gpu)) return;
        try
        {
            var problem = await ReadStateAsync(client, gpu);
            if (problem is not null && ReferenceEquals(_client, client)) Fail(gpu, problem);
        }
        // Deliberately broad: the connection loop notices a lost connection by itself.
        catch (Exception)
        {
        }

        ReadTuningAgain?.Invoke(gpu);
    }

    /// <summary>
    /// Asks the service to reload the driver of <paramref name="gpu"/>, and waits for what came
    /// of it. Every line goes under <paramref name="part"/>: the reload under way, Windows'
    /// answer that a restart of Windows is needed, a refusal, or the ninety seconds. The line
    /// that says how it ended is the caller's.
    /// </summary>
    private async Task<Reloaded> ReloadAndWaitAsync(string gpu, Part part)
    {
        var before = _states.TryGetValue(gpu, out var known) ? known.Status : OverrideStatus.Other;
        var delivered = await DeliverAsync(
            gpu, Methods.ReloadDriver, "the graphics driver is being reloaded", reload: true,
            (client, ct) => client.ReloadDriverAsync(gpu, ct), before);
        if (delivered.Ended is { } already)
        {
            // The answer was lost, and the state read since says that the reload has ended:
            // there is nothing to wait for, and nothing to ask for again.
            ReadTuningAgain?.Invoke(gpu);
            Render();
            return new Reloaded(already, before);
        }

        if (delivered.Refusal is { } refusal)
        {
            ReportFor(gpu, part, Refused("Not reloaded. ", refusal), isError: true);
            await ReadQuietlyAsync(gpu);
            return new Reloaded(null, before, "refused");
        }

        if (delivered.Failure is { } failure)
        {
            ReportFor(gpu, part, failure, isError: true);
            return new Reloaded(null, before, "not known");
        }

        OverrideState begun;
        if (delivered.UnderWay is { } underWay)
        {
            // The answer was lost, but the state read since says the reload is under way.
            begun = underWay;
        }
        else
        {
            var result = delivered.Answer!;
            if (result.State is not { } state || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal))
            {
                ReportFor(gpu, part, UnreadableResult, isError: true);
                await ReadQuietlyAsync(gpu);
                return new Reloaded(null, before, "not known");
            }

            Store(gpu, state, _epoch);
            if (result.Answer == ReloadAnswer.WindowsRestartNeeded)
            {
                // Nothing was done: there is nothing to wait for, and the state stays as it was.
                ReportFor(gpu, part, WindowsRestartLine(state), isError: true);
                await ReadQuietlyAsync(gpu);
                return new Reloaded(null, state.Status, "Windows asks for a restart of Windows");
            }

            if (result.Answer != ReloadAnswer.Restarting && state.ReloadBegunAtUnixS is null)
            {
                ReportFor(gpu, part, OtherAnswer, isError: true);
                await ReadQuietlyAsync(gpu);
                return new Reloaded(null, state.Status, "not known");
            }

            begun = state;
        }

        var waiting = new Waiting(gpu, part, begun.Status, Now(), ++_epoch);
        if (begun.ReloadBegunAtUnixS is { } at) waiting.Why = UnderWayWhy(at);
        _waiting = waiting;
        ReportFor(gpu, part, ReloadingLine, isError: false);
        _ = WatchAsync(waiting);
        var ended = await waiting.Ended.Task;
        ReadTuningAgain?.Invoke(gpu);
        Render();
        if (ended is null) ReportFor(gpu, part, TimedOutLine(waiting.Why), isError: true);
        return new Reloaded(ended, begun.Status, ended is null ? "no end within 90 seconds" : string.Empty);
    }

    /// <summary>
    /// Reads the state of the GPU being waited on once every <see cref="ReloadPoll"/> while
    /// connected, and ends the wait after <see cref="ReloadLimit"/>. Only reads.
    /// </summary>
    private async Task WatchAsync(Waiting waiting)
    {
        while (ReferenceEquals(_waiting, waiting))
        {
            await Task.Delay(ReloadPoll);
            if (!ReferenceEquals(_waiting, waiting)) return;
            if (Now() - waiting.Since >= ReloadLimit)
            {
                _waiting = null;
                waiting.Ended.TrySetResult(null);
                Render();
                return;
            }

            if (_client is not { } client || _older || _inFlight.Contains(waiting.Gpu)) continue;
            try
            {
                var problem = await ReadStateAsync(client, waiting.Gpu);
                if (problem is not null) waiting.Why = "the last read of the state was refused";
            }
            catch (TimeoutException ex)
            {
                waiting.Why = SilentWhy;
                if (ReferenceEquals(_client, client)) _dropConnection?.Invoke(ex);
            }
            // Deliberately broad: a lost connection is what a reload does; the next one is read.
            catch (Exception)
            {
                waiting.Why = LostWhy;
            }

            Render();
        }
    }

    /// <summary>Says what came of a reload under <paramref name="part"/>; returns whether it ended where it was meant to.</summary>
    private bool SayEnding(string gpu, Part part, Reloaded reloaded, bool last)
    {
        if (reloaded.Ended is not { } ended) return false;
        var meant = AsMeant(reloaded.Begun, EndingOf(ended));
        ReportFor(gpu, part, EndingLine(ended), isError: !meant, last);
        return meant;
    }

    /// <summary>The state of <paramref name="gpu"/> as last known.</summary>
    private OverrideState? Known(string gpu) => _states.TryGetValue(gpu, out var state) ? state : null;

    /// <summary>After a write the user chose to have loaded now: the reload, the wait, and one line under the plan.</summary>
    private async Task ReloadAfterWriteAsync(string gpu)
    {
        if (Known(gpu) is not { Status: OverrideStatus.Written }) return;
        var reloaded = await ReloadAndWaitAsync(gpu, Part.Plan);
        SayEnding(gpu, Part.Plan, reloaded, last: true);
    }

    /// <summary>After a removal the user chose to have unloaded now: the reload while it is pending, and one line.</summary>
    private async Task ReloadAfterRemovalAsync(string gpu)
    {
        switch (Known(gpu)?.Status)
        {
            case OverrideStatus.RemovalPending:
                var reloaded = await ReloadAndWaitAsync(gpu, Part.KeepRemove);
                SayEnding(gpu, Part.KeepRemove, reloaded, last: true);
                return;
            case OverrideStatus.None:
                ReportFor(gpu, Part.KeepRemove, Said(Part.KeepRemove, gpu) + NothingToReload, isError: false, last: true);
                return;
            default:
                return; // The removal's own line says what holds.
        }
    }

    /// <summary>"Reload the graphics driver now...": one question that says what a reload does, then reload_driver. Never throws.</summary>
    public Task ReloadAsync()
    {
        if (!CanReload || _gpu is not { } gpu || Shown is not { } state) return Task.CompletedTask;
        if (!Ask(ReloadQuestion(state, Sample(gpu))))
        {
            Report(Part.Reload, "Nothing was reloaded: you chose not to go on.", isError: false);
            Render();
            return Task.CompletedTask;
        }

        if (!CanReload || !string.Equals(_gpu, gpu, StringComparison.Ordinal)) return Task.CompletedTask;
        var run = CarryAsync(async () =>
        {
            var reloaded = await ReloadAndWaitAsync(gpu, Part.Reload);
            SayEnding(gpu, Part.Reload, reloaded, last: true);
        });
        Busy = run;
        return run;
    }

    /// <summary>One line of the proof's chain, as it happens; <paramref name="replace"/> replaces the step's earlier line.</summary>
    private void Step(string gpu, string line, bool replace = false)
    {
        if (!string.Equals(_stepsGpu, gpu, StringComparison.Ordinal))
        {
            _steps.Clear();
            _stepsGpu = gpu;
        }

        if (replace && _steps.Count > 0) _steps[^1] = line;
        else _steps.Add(line);
        Render();
    }

    /// <summary>
    /// The whole proof, after the write: reload and wait; when the proof has passed, remove,
    /// reload and wait until the state is <c>none</c>. A step that does not end as it should
    /// stops the chain there, with the state and what takes the value away.
    /// </summary>
    private async Task ProofChainAsync(string gpu)
    {
        if (Known(gpu) is not { Status: OverrideStatus.Written } written)
        {
            return; // The write's own line says why.
        }

        Step(gpu, "1. Written to the driver's settings: " + (written.Own?.Proof == true
            ? "the proof, which raises nothing."
            : "values that are not the proof."));

        // 2. The first reload: the proof is loaded and checked.
        Step(gpu, "2. Reload of the graphics driver: under way.");
        var first = await ReloadAndWaitAsync(gpu, Part.Plan);
        if (first.Ended is not { } loaded || EndingOf(loaded) != Ending.ProofPassed)
        {
            Step(gpu, "2. Reload of the graphics driver: " + (first.Ended is { } end ? ShortEnding(end) : first.Said) + ".", replace: true);
            if (first.Ended is { } other) ReportFor(gpu, Part.Plan, EndingLine(other) + " " + StoppedLine(2, other), isError: true, last: true);
            else Stop(gpu, 2);
            return;
        }

        Step(gpu, "2. Reload of the graphics driver: the proof passed.", replace: true);

        // 3. The removal, on the connection the window has now; sent again when it is lost.
        Step(gpu, "3. Removal of the value: under way.");
        var removal = await DeliverAsync(
            gpu, Methods.RemoveOverride, "the value was removed", reload: false,
            (client, ct) => client.RemoveOverrideAsync(gpu, ct));
        if (removal.Refusal is { } refusal)
        {
            Step(gpu, "3. Removal of the value: refused.", replace: true);
            await ReadQuietlyAsync(gpu);
            ReportFor(gpu, Part.Plan, Refused("Not removed. ", refusal) + " " + StoppedLine(3, Known(gpu)), isError: true, last: true);
            return;
        }

        if (removal.Failure is { } failure || removal.Answer?.State is not { } removed
            || !string.Equals(removed.Gpu, gpu, StringComparison.Ordinal))
        {
            Step(gpu, "3. Removal of the value: not known.", replace: true);
            ReportFor(gpu, Part.Plan, (removal.Failure ?? UnreadableResult) + " " + StoppedLine(3, Known(gpu)), isError: true, last: true);
            return;
        }

        Store(gpu, removed, _epoch);
        Step(gpu, "3. Removal of the value: " + ShortStatus(removed.Status) + ".", replace: true);
        if (removed.Status != OverrideStatus.RemovalPending)
        {
            ReportFor(gpu, Part.Plan, StoppedLine(3, removed), isError: true, last: true);
            return;
        }

        // 4. The second reload: the driver lets go of the value.
        Step(gpu, "4. Reload of the graphics driver: under way.");
        var second = await ReloadAndWaitAsync(gpu, Part.Plan);
        if (second.Ended is not { } back || EndingOf(back) != Ending.Removed)
        {
            Step(gpu, "4. Reload of the graphics driver: " + (second.Ended is { } end ? ShortEnding(end) : second.Said) + ".", replace: true);
            if (second.Ended is { } other) ReportFor(gpu, Part.Plan, EndingLine(other) + " " + StoppedLine(4, other), isError: true, last: true);
            else Stop(gpu, 4);
            return;
        }

        Step(gpu, "4. Reload of the graphics driver: the driver reports the factory value again.", replace: true);
        ReportFor(gpu, Part.Plan, ProofDone, isError: false, last: true);
    }

    /// <summary>
    /// The chain stopped at <paramref name="step"/> without an end of its reload: the line
    /// the reload left (Windows' answer, a refusal, the ninety seconds) is kept, and the state
    /// and what takes the value away are added.
    /// </summary>
    private void Stop(string gpu, int step) =>
        ReportFor(gpu, Part.Plan, Said(Part.Plan, gpu) + StoppedLine(step, Known(gpu)), isError: true, last: true);

    /// <summary>The line said under <paramref name="part"/> for <paramref name="gpu"/>, with a space after it; empty when none is.</summary>
    private string Said(Part part, string gpu)
    {
        string said;
        if (string.Equals(gpu, _gpu, StringComparison.Ordinal))
        {
            said = part switch
            {
                Part.Plan => _planMessage.Text,
                Part.KeepRemove => _keepRemoveMessage.Text,
                Part.Reload => _reloadMessage.Text,
                _ => string.Empty,
            };
        }
        else
        {
            said = _held.TryGetValue(gpu, out var held) && held.Part == part ? held.Text : string.Empty;
        }

        return said.Length > 0 ? said + " " : string.Empty;
    }

    private TelemetrySample? Sample(string gpu)
    {
        try
        {
            return LatestSample?.Invoke(gpu);
        }
        catch (InvalidOperationException)
        {
            return null;
        }
    }
}
