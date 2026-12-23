using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class MainViewModel
{
    /// <summary>
    /// Everything a new session shows, read in full before any of it is shown. A call that fails
    /// part-way (the service is still starting, has no free connection, or stops answering)
    /// therefore leaves the view exactly as it was, never half filled.
    /// </summary>
    private sealed record SessionData(
        HelloResult Hello,
        SystemInfo System,
        IReadOnlyList<BaselineOutcome> Baselines,
        GetTelemetryResult Snapshot,
        MachineSettings? Settings,
        BatteryAssistStats? AssistHistory,
        SubscribeResult Subscription,
        IReadOnlyDictionary<string, TuningLoad> Tuning,
        ProfilesLoad Profiles);

    /// <summary>One GPU's baseline, or the service's reason for refusing it.</summary>
    private sealed record BaselineOutcome(Baseline? Baseline, string? Error);

    /// <summary>
    /// Makes every call a new session needs and changes nothing in the view. <c>starting</c> and
    /// <c>busy</c> from any of them end the attempt (the caller waits and connects again). Any
    /// other refusal of a baseline, the settings or the history only leaves that part unknown:
    /// an older service, for example, does not have the last two. The same goes for tuning: a
    /// service that does not know it, or refuses it, costs the Tuning card and nothing else;
    /// and one that knows tuning but not profiles costs the card's profile section only.
    /// </summary>
    private static async Task<SessionData> ReadSessionAsync(ServiceClient client, CancellationToken ct)
    {
        var hello = await WithTimeoutAsync(
            t => client.HelloAsync("GPUTuner window", t), "hello", CallTimeout, ct);
        var system = await WithTimeoutAsync(
            t => client.GetSystemAsync(t), "get_system", CallTimeout, ct);

        var baselines = new List<BaselineOutcome>();
        foreach (var gpu in system.Gpus ?? [])
        {
            try
            {
                var id = gpu.Identity.Id;
                baselines.Add(new BaselineOutcome((await WithTimeoutAsync(
                    t => client.GetBaselineAsync(id, t), "get_baseline", CallTimeout, ct)).Baseline, null));
            }
            catch (ServiceErrorException ex) when (!IsComeBackLater(ex))
            {
                baselines.Add(new BaselineOutcome(null, ex.Message));
            }
        }

        var snapshot = await WithTimeoutAsync(
            t => client.GetTelemetryAsync(null, t), "get_telemetry", CallTimeout, ct);

        MachineSettings? settings = null;
        try
        {
            settings = (await WithTimeoutAsync(
                t => client.GetSettingsAsync(t), "get_settings", CallTimeout, ct)).Settings;
        }
        catch (ServiceErrorException ex) when (!IsComeBackLater(ex))
        {
            // Stays null: the stored rating is not known.
        }

        BatteryAssistStats? assistHistory = null;
        try
        {
            assistHistory = (await WithTimeoutAsync(
                t => client.GetSystemHistoryAsync(null, null, t), "get_system_history", CallTimeout, ct))
                .BatteryAssist;
        }
        catch (ServiceErrorException ex) when (!IsComeBackLater(ex))
        {
            // Stays null: the share then counts only readings since this window connected.
        }

        var subscription = await WithTimeoutAsync(
            t => client.SubscribeAsync(null, t), "subscribe", CallTimeout, ct);

        // Read after subscribing: from here on a change to what is applied arrives as an event,
        // so nothing can change unseen between this read and the first event.
        var tuning = new Dictionary<string, TuningLoad>(StringComparer.Ordinal);
        var older = false;
        foreach (var gpu in system.Gpus ?? [])
        {
            var id = gpu.Identity.Id;
            // A service that does not know the methods for one GPU does not know them for any.
            var load = older
                ? TuningLoad.OlderService
                : await TuningViewModel.ReadAsync(client, id, CallTimeout, ct);
            older = load.Kind == TuningLoadKind.OlderService;
            tuning[id] = load;
        }

        // The stored profiles, also after subscribing: a change to them arrives as an event
        // from here on. A service that does not know tuning does not know profiles either,
        // and is not asked.
        var profiles = older
            ? ProfilesLoad.OlderService
            : await TuningViewModel.ReadProfilesAsync(client, CallTimeout, ct);

        return new SessionData(
            hello, system, baselines, snapshot, settings, assistHistory, subscription, tuning, profiles);
    }

    /// <summary>Replaces what the view shows with one complete answer. Makes no call.</summary>
    private void Show(SessionData data)
    {
        PowerCard.Reset();
        PowerCard.ApplyCapabilities(data.System.SystemCapabilities);
        // A profile belongs to a GPU model: the card finds each GPU's profiles by its PCI ids.
        var models = new Dictionary<string, PciIds?>(StringComparer.Ordinal);
        foreach (var gpu in data.System.Gpus ?? []) models[gpu.Identity.Id] = gpu.Identity.Pci;
        TuningCard.ShowSession(data.Tuning, data.Profiles, models);
        // The capability lists give the reasons the card shows for what a GPU does not have.
        PowerLimitsCard.ShowSession(data.System.Gpus ?? []);
        // The budget page says where the machine gives no reading of the CPU package's draw.
        BudgetCard.ShowSession(data.System.SystemCapabilities);

        var previous = SelectedGpu?.Id;
        Gpus.Clear();
        foreach (var gpu in data.System.Gpus ?? []) Gpus.Add(new GpuViewModel(gpu));
        SelectedGpu = Gpus.FirstOrDefault(g => g.Id == previous) ?? Gpus.FirstOrDefault();

        // The safety warning is per hardware; re-check now that the service has identified it.
        HardwareIdentified?.Invoke(this, HardwareKey.From(data.System));

        // Baselines were read in the order of the GPU list.
        for (var i = 0; i < Gpus.Count && i < data.Baselines.Count; i++)
        {
            if (data.Baselines[i].Error is { } error) Gpus[i].ApplyBaselineError(error);
            else Gpus[i].ApplyBaseline(data.Baselines[i].Baseline);
        }

        foreach (var entry in data.Snapshot.Gpus ?? [])
            Gpus.FirstOrDefault(g => g.Id == entry.Gpu)?.ApplySample(entry.Sample);
        foreach (var gpu in Gpus)
        {
            TuningCard.ObserveLimit(gpu.Id, gpu.TempLimitMc);
            TuningCard.ObserveSample(gpu.Id, gpu.LatestSample);
            TestsCard.ObserveSample(gpu.Id, gpu.LatestSample);
            AutoTuneCard.ObserveSample(gpu.Id, gpu.LatestSample);
        }
        PowerCard.SetGpuPower(SelectedGpu?.PowerMw, SelectedGpu?.State ?? GpuState.Awake);
        PowerCard.ShowSample(data.Snapshot.System);
        BudgetCard.ObserveSystem(data.Snapshot.System);
        TestsCard.ObserveSystem(data.Snapshot.System);
        AutoTuneCard.ObserveSystem(data.Snapshot.System);
        TuningCard.ObserveSystem(data.Snapshot.System);
        PowerCard.ApplySettings(data.Settings);
        PowerCard.SeedHistory(data.AssistHistory);
    }
}
