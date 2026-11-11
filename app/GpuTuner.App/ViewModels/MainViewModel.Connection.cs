using System.IO;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class MainViewModel
{
    // Awaits here deliberately keep the captured (UI) context so state changes land on the UI thread.
    private async Task RunAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try
            {
                var connect = await ServiceClient.ConnectAsync(cancellationToken: ct);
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
            catch (TimeoutException ex)
            {
                ShowDisconnected(ex.Message);
            }
            // Deliberately broad: an unexpected failure must never end the retry loop silently.
            catch (Exception ex)
            {
                ShowDisconnected("The connection to the GPUTuner service was lost: " + ex.Message);
            }

            try { await Task.Delay(RetryInterval, ct); }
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
        Status = $"Connected to service {ServiceVersion}, but no readings have arrived for " +
                 $"{StaleAfter(intervalMs).TotalSeconds:0} seconds. The values shown are stale.";
    }

    private void ShowDisconnected(string reason)
    {
        _client = null;
        PowerCard.SetClient(null);
        NotRunningReason = reason;
        Status = reason;
        IsConnected = false;
    }

    private async Task SessionAsync(ServiceClient client, CancellationToken ct)
    {
        var lost = new TaskCompletionSource<Exception>(TaskCreationOptions.RunContinuationsAsynchronously);
        EventHandler<Exception> onLost = (_, ex) => lost.TrySetResult(ex);
        EventHandler<TelemetryEvent> onTelemetry = (_, e) =>
        {
            Interlocked.Exchange(ref _lastEventTicks, Environment.TickCount64);
            _postToUi(() => OnTelemetry(e));
        };
        EventHandler<SystemTelemetryEvent> onSystemTelemetry = (_, e) =>
            _postToUi(() => PowerCard.ApplyEvent(e.Sample));
        client.Disconnected += onLost;
        client.TelemetryReceived += onTelemetry;
        client.SystemTelemetryReceived += onSystemTelemetry;
        try
        {
            var hello = await WithTimeoutAsync(
                t => client.HelloAsync("GPUTuner window", t), "hello", CallTimeout, ct);
            var system = await WithTimeoutAsync(
                t => client.GetSystemAsync(t), "get_system", CallTimeout, ct);

            PowerCard.Reset();
            PowerCard.ApplyCapabilities(system.SystemCapabilities);

            var previous = SelectedGpu?.Id;
            Gpus.Clear();
            foreach (var gpu in system.Gpus ?? []) Gpus.Add(new GpuViewModel(gpu));
            SelectedGpu = Gpus.FirstOrDefault(g => g.Id == previous) ?? Gpus.FirstOrDefault();

            // The safety warning is per hardware; re-check now that the service has identified it.
            HardwareIdentified?.Invoke(this, HardwareKey.From(system));

            foreach (var gpu in Gpus)
            {
                try
                {
                    var id = gpu.Id;
                    gpu.ApplyBaseline((await WithTimeoutAsync(
                        t => client.GetBaselineAsync(id, t), "get_baseline", CallTimeout, ct)).Baseline);
                }
                catch (ServiceErrorException ex)
                {
                    gpu.ApplyBaselineError(ex.Message);
                }
            }

            var snapshot = await WithTimeoutAsync(
                t => client.GetTelemetryAsync(null, t), "get_telemetry", CallTimeout, ct);
            foreach (var entry in snapshot.Gpus ?? [])
                Gpus.FirstOrDefault(g => g.Id == entry.Gpu)?.ApplySample(entry.Sample);
            PowerCard.SetGpuPower(SelectedGpu?.PowerMw);
            PowerCard.ShowSample(snapshot.System);
            await LoadPowerCardAsync(client, ct);

            var subscription = await WithTimeoutAsync(
                t => client.SubscribeAsync(null, t), "subscribe", CallTimeout, ct);

            _client = client;
            // A rating call that goes unanswered ends this session like any lost connection;
            // the next one reads the stored rating again.
            PowerCard.SetClient(client, ex => lost.TrySetResult(ex));
            ServiceVersion = hello.Build is null
                ? hello.ServiceVersion
                : $"{hello.ServiceVersion} ({hello.Build})";
            Status = $"Connected to service {ServiceVersion}. Updating every {subscription.IntervalMs} ms.";
            IsConnected = true;
            Raise(nameof(HasNoGpus));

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
                else if (!silent && stale) Status = connectedStatus;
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
            _client = null;
            PowerCard.SetClient(null);
        }
    }

    /// <summary>
    /// Stored rating and battery-assist history. A service that refuses either (an older one, for
    /// example) leaves that part of the card at "not known" instead of ending the session.
    /// </summary>
    private async Task LoadPowerCardAsync(ServiceClient client, CancellationToken ct)
    {
        try
        {
            PowerCard.ApplySettings((await WithTimeoutAsync(
                t => client.GetSettingsAsync(t), "get_settings", CallTimeout, ct)).Settings);
        }
        catch (ServiceErrorException)
        {
            PowerCard.ApplySettings(null);
        }

        try
        {
            PowerCard.SeedHistory((await WithTimeoutAsync(
                t => client.GetSystemHistoryAsync(null, null, t), "get_system_history", CallTimeout, ct))
                .BatteryAssist);
        }
        catch (ServiceErrorException)
        {
            PowerCard.SeedHistory(null);
        }
    }

    private void OnTelemetry(TelemetryEvent e)
    {
        foreach (var gpu in Gpus)
        {
            if (gpu.Id != e.Gpu) continue;
            gpu.ApplySample(e.Sample);
            if (ReferenceEquals(gpu, SelectedGpu)) PowerCard.SetGpuPower(gpu.PowerMw);
            return;
        }
    }
}
