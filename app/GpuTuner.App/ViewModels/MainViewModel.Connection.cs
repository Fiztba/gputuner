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
            catch (Exception ex) when (ex is IOException or ServiceErrorException or TimeoutException
                                           or System.Text.Json.JsonException or ObjectDisposedException)
            {
                ShowDisconnected("The connection to the GPUTuner service was lost: " + ex.Message);
            }

            try { await Task.Delay(RetryInterval, ct); }
            catch (OperationCanceledException) { return; }
        }
    }

    private void ShowDisconnected(string reason)
    {
        _client = null;
        NotRunningReason = reason;
        Status = reason;
        IsConnected = false;
    }

    private async Task SessionAsync(ServiceClient client, CancellationToken ct)
    {
        var lost = new TaskCompletionSource<Exception>(TaskCreationOptions.RunContinuationsAsynchronously);
        EventHandler<Exception> onLost = (_, ex) => lost.TrySetResult(ex);
        EventHandler<TelemetryEvent> onTelemetry = (_, e) => _postToUi(() => OnTelemetry(e));
        client.Disconnected += onLost;
        client.TelemetryReceived += onTelemetry;
        try
        {
            var hello = await client.HelloAsync("GPUTuner window", ct);
            var system = await client.GetSystemAsync(ct);

            var previous = SelectedGpu?.Id;
            Gpus.Clear();
            foreach (var gpu in system.Gpus) Gpus.Add(new GpuViewModel(gpu));
            SelectedGpu = Gpus.FirstOrDefault(g => g.Id == previous) ?? Gpus.FirstOrDefault();

            foreach (var gpu in Gpus)
            {
                try
                {
                    gpu.ApplyBaseline((await client.GetBaselineAsync(gpu.Id, ct)).Baseline);
                }
                catch (ServiceErrorException ex)
                {
                    gpu.ApplyBaselineError(ex.Message);
                }
            }

            var snapshot = await client.GetTelemetryAsync(null, ct);
            foreach (var entry in snapshot.Gpus)
                Gpus.FirstOrDefault(g => g.Id == entry.Gpu)?.ApplySample(entry.Sample);

            var subscription = await client.SubscribeAsync(null, ct);

            _client = client;
            ServiceVersion = hello.Build is null
                ? hello.ServiceVersion
                : $"{hello.ServiceVersion} ({hello.Build})";
            Status = $"Connected to service {ServiceVersion}. Updating every {subscription.IntervalMs} ms.";
            IsConnected = true;
            Raise(nameof(HasNoGpus));

            var cause = await lost.Task.WaitAsync(ct);
            ShowDisconnected("The connection to the GPUTuner service was lost: " + cause.Message);
        }
        finally
        {
            client.Disconnected -= onLost;
            client.TelemetryReceived -= onTelemetry;
            _client = null;
        }
    }

    private void OnTelemetry(TelemetryEvent e)
    {
        foreach (var gpu in Gpus)
        {
            if (gpu.Id != e.Gpu) continue;
            gpu.ApplySample(e.Sample);
            return;
        }
    }
}
