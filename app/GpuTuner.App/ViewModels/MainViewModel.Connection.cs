using System.IO;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class MainViewModel
{
    /// <summary>
    /// How long to wait before connecting again after the service answered a call with
    /// <paramref name="code"/>, or null when that answer is an ordinary failure. <c>starting</c>
    /// and <c>busy</c> are not failures: the service is there and says to come back.
    /// </summary>
    internal static TimeSpan? RetryAfter(ErrorCode code) => code switch
    {
        ErrorCode.Starting => StartingRetryInterval,
        ErrorCode.Busy => RetryInterval,
        _ => null,
    };

    /// <summary>
    /// What the window says while it waits after <paramref name="code"/>. The service says in
    /// <paramref name="said"/> why it is busy (every slot taken, too many connections of this
    /// account, readings asked for too fast): that sentence is shown, and only an answer
    /// without one gets the window's own.
    /// </summary>
    internal static string WaitingMessage(ErrorCode code, string? said = null) => code switch
    {
        ErrorCode.Starting => StartingMessage,
        _ when string.IsNullOrWhiteSpace(said) => BusyMessage,
        _ => BusyPrefix + Format.WithStop(said),
    };

    /// <summary>
    /// True for the two answers that are about the whole connection and never about one call, so
    /// that no single call swallows them as "this part is unavailable".
    /// </summary>
    internal static bool IsComeBackLater(ServiceErrorException ex) => RetryAfter(ex.Code) is not null;

    // Awaits here deliberately keep the captured (UI) context so state changes land on the UI thread.
    private async Task RunAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            var delay = RetryInterval;
            try
            {
                var connect = await ServiceClient.ConnectAsync(pipeName: _pipeName, cancellationToken: ct);
                if (connect.Client is null)
                {
                    ShowDisconnected(connect.Reason ?? "The GPUTuner service is not running.");
                }
                else
                {
                    await using var client = connect.Client;
                    await SessionAsync(client, ct);
                }
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested)
            {
                return;
            }
            catch (ServiceErrorException ex) when (RetryAfter(ex.Code) is { } wait)
            {
                // Not a failure. The connection is already closed and is made again after the wait.
                ShowWaiting(WaitingMessage(ex.Code, ex.Message));
                delay = wait;
            }
            catch (TimeoutException ex)
            {
                ShowDisconnected(ex.Message);
            }
            // Deliberately broad: an unexpected failure must never end the retry loop silently.
            catch (Exception ex)
            {
                ShowDisconnected("The connection to the GPUTuner service was lost: " + ex.Message);
            }

            // While a reload of the window's own is under way the service is expected back within
            // seconds: ask every second.
            if (OverrideCard.CarriesReload && delay > ReloadRetryInterval) delay = ReloadRetryInterval;
            try { await Task.Delay(delay, ct); }
            catch (OperationCanceledException) { return; }
        }
    }

    /// <summary>
    /// Runs one service call under <see cref="CallTimeout"/>. A service that accepts the pipe but
    /// never answers is treated as a lost connection (TimeoutException), so the loop retries.
    /// </summary>
    internal static async Task<T> WithTimeoutAsync<T>(
        Func<CancellationToken, Task<T>> call, string what, TimeSpan timeout, CancellationToken ct)
    {
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(timeout);
        try
        {
            return await call(cts.Token).WaitAsync(cts.Token);
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested)
        {
            throw new TimeoutException(
                $"The GPUTuner service did not answer {what} within {timeout.TotalSeconds:0} seconds.");
        }
    }

    /// <summary>How long without a telemetry event before readings are flagged stale.</summary>
    internal static TimeSpan StaleAfter(long intervalMs) =>
        TimeSpan.FromMilliseconds(Math.Max(3 * Math.Max(intervalMs, 0), 3000));

    private void MarkStale(long intervalMs)
    {
        foreach (var gpu in Gpus) gpu.MarkStale();
        PowerCard.MarkStale();
        IsStale = true;
        Status = $"Connected to service {ServiceVersion}, but no readings have arrived for " +
                 $"{StaleAfter(intervalMs).TotalSeconds:0} seconds. The values shown are stale.";
    }

    private void ShowDisconnected(string reason)
    {
        // A reload of the window's own ends every connection: that is not a service that is
        // not running, and the panel that says so would be wrong.
        if (OverrideCard.CarriesReload)
        {
            NotRunningReason = reason;
            ShowWaiting(ReloadingMessage);
            return;
        }

        _client = null;
        PowerCard.SetClient(null);
        TuningCard.SetClient(null);
        PowerLimitsCard.SetClient(null);
        OverrideCard.SetClient(null);
        BudgetCard.SetClient(null);
        CpuCapCard.SetClient(null);
        TestsCard.SetClient(null);
        AutoTuneCard.SetClient(null);
        HistoryCard.SetClient(null);
        NotRunningReason = reason;
        Status = reason;
        IsStale = false;
        IsConnected = false;
        WaitingReason = string.Empty;
    }

    /// <summary>
    /// The service answers but cannot serve this window yet. Shown in place of the "not running"
    /// panel, whose advice (install the service) would be wrong here.
    /// </summary>
    private void ShowWaiting(string reason)
    {
        if (OverrideCard.CarriesReload) reason = ReloadingMessage;
        _client = null;
        PowerCard.SetClient(null);
        TuningCard.SetClient(null);
        PowerLimitsCard.SetClient(null);
        OverrideCard.SetClient(null);
        BudgetCard.SetClient(null);
        CpuCapCard.SetClient(null);
        TestsCard.SetClient(null);
        AutoTuneCard.SetClient(null);
        HistoryCard.SetClient(null);
        Status = reason;
        IsStale = false;
        IsConnected = false;
        WaitingReason = reason;
    }

    private async Task SessionAsync(ServiceClient client, CancellationToken ct)
    {
        var lost = new TaskCompletionSource<Exception>(TaskCreationOptions.RunContinuationsAsynchronously);
        EventHandler<Exception> onLost = (_, ex) => lost.TrySetResult(ex);
        // Every event is shown on the UI thread through PostEvent: one that cannot be shown
        // costs that event and nothing else (MainViewModel.Problems.cs).
        EventHandler<TelemetryEvent> onTelemetry = (_, e) =>
        {
            Interlocked.Exchange(ref _lastEventTicks, Environment.TickCount64);
            PostEvent(() => OnTelemetry(e));
        };
        EventHandler<SystemTelemetryEvent> onSystemTelemetry = (_, e) => PostEvent(() => OnSystemTelemetry(e));
        // Attached before the session is read, so that a change made while it is being read
        // is not missed: the card notes it and reads that GPU again once it has the connection.
        // A change heard of moves the power limit in force too; the Limits page reads the power
        // policies again. One that comes during the card's own call is that call's: the card
        // says so itself once the call is answered (TuningViewModel.Changed).
        EventHandler<TuningEvent> onTuning = (_, e) => PostEvent(() =>
        {
            var own = TuningCard.IsCalling;
            TuningCard.OnTuningEvent(e.State);
            if (!own) PowerLimitsCard.OnChange(e.State?.Gpu);
        });
        // The same for the stored profiles. The card is told which connection the list came
        // from: it shows a list only from the connection it holds, and asks again otherwise.
        EventHandler<ProfilesEvent> onProfiles = (_, e) =>
            PostEvent(() => TuningCard.OnProfilesEvent(client, e.Profiles));
        client.Disconnected += onLost;
        client.TelemetryReceived += onTelemetry;
        client.SystemTelemetryReceived += onSystemTelemetry;
        client.TuningChanged += onTuning;
        // The override's state comes whole with its event, and is shown as it came.
        EventHandler<OverrideEvent> onOverride = (_, e) =>
            PostEvent(() => OverrideCard.OnOverrideEvent(e.State));
        client.ProfilesChanged += onProfiles;
        client.OverrideChanged += onOverride;
        // The budget's state comes whole with its event too, the measured total with it.
        EventHandler<BudgetEvent> onBudget = (_, e) => PostEvent(() => BudgetCard.OnBudgetEvent(e.State));
        client.BudgetChanged += onBudget;
        // The CPU limits' state comes whole with its event: a limit set from the command line,
        // the battery guard's hold, or an incident, shows on the Limits page as it comes.
        EventHandler<CpuCapEvent> onCpuCap = (_, e) => PostEvent(() => CpuCapCard.OnCpuCapEvent(e.State));
        client.CpuCapChanged += onCpuCap;
        // A test's state comes whole with its event, once a second while one runs.
        EventHandler<TestEvent> onTest = (_, e) => PostEvent(() => TestsCard.OnTestEvent(e.State));
        client.TestChanged += onTest;
        EventHandler<SearchEvent> onSearch = (_, e) => PostEvent(() => AutoTuneCard.OnSearchEvent(e.State));
        client.SearchChanged += onSearch;
        try
        {
            // Everything is read before any of it is shown: see SessionData.
            var data = await ReadSessionAsync(client, ct);
            var subscription = data.Subscription;
            Show(data);

            _client = client;
            // A rating call that goes unanswered ends this session like any lost connection;
            // the next one reads the stored rating again.
            PowerCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The same holds for an apply, a put back or a request about a profile that goes
            // unanswered: the next session reads what is really applied and stored.
            TuningCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The power limits card reads the selected GPU now; its read, too, ends the
            // session when it goes unanswered.
            PowerLimitsCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The override page reads the selected GPU now, and any call of its own that goes
            // unanswered ends the session in the same way.
            OverrideCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The budget page reads the budget now, and any call of its own that goes
            // unanswered ends the session in the same way.
            BudgetCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The CPU limits are read now; an unanswered read or call ends the session in the
            // same way.
            CpuCapCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The tests are read now, and any call of the page that goes unanswered ends the
            // session in the same way.
            TestsCard.SetClient(client, ex => lost.TrySetResult(ex));
            AutoTuneCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The record is read only while its page is shown, and as often as there is a new point.
            HistoryCard.SetInterval(subscription.IntervalMs);
            HistoryCard.Observe(SelectedGpu?.LatestSample);
            HistoryCard.SetClient(client, ex => lost.TrySetResult(ex));
            // The window's own calls (the compatibility report) end the session in the same way.
            _dropSession = ex => lost.TrySetResult(ex);
            ServiceVersion = data.Hello.Build is null
                ? data.Hello.ServiceVersion
                : $"{data.Hello.ServiceVersion} ({data.Hello.Build})";
            Status = $"Connected to service {ServiceVersion}. Updating every {subscription.IntervalMs} ms.";
            IsStale = false;
            WaitingReason = string.Empty;
            IsConnected = true;
            Raise(nameof(HasNoGpus));
            // An update stops and starts the service: a session that begins is when to look
            // whether this window's own program was replaced with it.
            CheckReplaced();

            // Watchdog: the pipe can stay open while events stop; say so rather than show
            // frozen values as if they were live.
            var connectedStatus = Status;
            var staleAfter = StaleAfter(subscription.IntervalMs);
            _lastEventTicks = Environment.TickCount64;
            var stale = false;
            while (Gpus.Count > 0)
            {
                var first = await Task.WhenAny(lost.Task, Task.Delay(TimeSpan.FromSeconds(1), ct));
                if (first == lost.Task) break;
                ct.ThrowIfCancellationRequested();
                var silent = Environment.TickCount64 - Interlocked.Read(ref _lastEventTicks)
                             >= (long)staleAfter.TotalMilliseconds;
                if (silent && !stale) MarkStale(subscription.IntervalMs);
                else if (!silent && stale)
                {
                    Status = connectedStatus;
                    IsStale = false;
                }
                stale = silent;
            }

            var cause = await lost.Task.WaitAsync(ct);
            ShowDisconnected("The connection to the GPUTuner service was lost: " + cause.Message);
        }
        finally
        {
            client.Disconnected -= onLost;
            client.TelemetryReceived -= onTelemetry;
            client.SystemTelemetryReceived -= onSystemTelemetry;
            client.TuningChanged -= onTuning;
            client.ProfilesChanged -= onProfiles;
            client.OverrideChanged -= onOverride;
            client.BudgetChanged -= onBudget;
            client.CpuCapChanged -= onCpuCap;
            client.TestChanged -= onTest;
            client.SearchChanged -= onSearch;
            _client = null;
            _dropSession = null;
            PowerCard.SetClient(null);
            TuningCard.SetClient(null);
            PowerLimitsCard.SetClient(null);
            OverrideCard.SetClient(null);
            BudgetCard.SetClient(null);
            CpuCapCard.SetClient(null);
            TestsCard.SetClient(null);
            AutoTuneCard.SetClient(null);
            HistoryCard.SetClient(null);
        }
    }

    /// <summary>A pushed system sample. One without a sample says nothing and changes nothing.</summary>
    internal void OnSystemTelemetry(SystemTelemetryEvent e)
    {
        if (e?.Sample is not { } sample) return;
        PowerCard.ApplyEvent(sample);
        BudgetCard.ObserveSystem(sample);
        TestsCard.ObserveSystem(sample);
        AutoTuneCard.ObserveSystem(sample);
        TuningCard.ObserveSystem(sample);
    }

    /// <summary>A pushed GPU sample, for the GPU it names.</summary>
    internal void OnTelemetry(TelemetryEvent e)
    {
        if (e?.Gpu is null) return;
        foreach (var gpu in Gpus)
        {
            if (gpu.Id != e.Gpu) continue;
            gpu.ApplySample(e.Sample);
            if (ReferenceEquals(gpu, SelectedGpu))
            {
                PowerCard.SetGpuPower(gpu.PowerMw, gpu.State);
                HistoryCard.Observe(gpu.LatestSample);
            }

            TuningCard.ObserveLimit(gpu.Id, gpu.TempLimitMc);
            TuningCard.ObserveSample(gpu.Id, gpu.LatestSample);
            TestsCard.ObserveSample(gpu.Id, gpu.LatestSample);
            AutoTuneCard.ObserveSample(gpu.Id, gpu.LatestSample);
            return;
        }
    }
}
