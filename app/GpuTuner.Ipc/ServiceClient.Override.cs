namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// The power-ceiling override's state on one GPU: what this app has done, the firmware
    /// image and its map of factory values, what is in the GPU's driver key and whose it is,
    /// the check after a driver load and the proof's record. Only reads. Like every method
    /// below it throws <see cref="OlderServiceException"/> when the installed service is older
    /// than this client and does not know the method; the connection stays usable.
    /// </summary>
    public Task<GetOverrideResult> GetOverrideAsync(string gpu, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        return CallAsync<GetOverrideParams, GetOverrideResult>(
            Methods.GetOverride, new GetOverrideParams(gpu), ct);
    }

    /// <summary>
    /// What <paramref name="request"/> would write on one GPU, every soft limit it passes and
    /// everything that stands in the way. Writes nothing; anyone may ask. Throws
    /// <see cref="ServiceErrorException"/> with <c>invalid_params</c> or <c>out_of_range</c>
    /// for a request the service cannot plan at all.
    /// </summary>
    public Task<PlanOverrideResult> PlanOverrideAsync(
        string gpu, OverrideRequest request, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        ArgumentNullException.ThrowIfNull(request);
        return CallAsync<PlanOverrideParams, PlanOverrideResult>(
            Methods.PlanOverride, new PlanOverrideParams(gpu, request), ct);
    }

    /// <summary>
    /// Asks the service to write <paramref name="request"/> to the GPU's driver key: the proof,
    /// or raised ceilings, with the soft limits the user acknowledged named. Nothing changes for
    /// the GPU until Windows is restarted. Throws <see cref="NotPermittedException"/> for a
    /// client without the <c>override</c> level, and <see cref="ServiceErrorException"/> with
    /// <c>no_map</c>, <c>foreign_values</c>, <c>proof_needed</c>, <c>restart_needed</c>,
    /// <c>unacknowledged_warning</c> (the message is the warning), <c>invalid_params</c>,
    /// <c>out_of_range</c> or <c>not_available</c>; in each of those cases nothing was written.
    /// </summary>
    public Task<ApplyOverrideResult> ApplyOverrideAsync(
        string gpu, OverrideRequest request, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        ArgumentNullException.ThrowIfNull(request);
        return CallAsync<ApplyOverrideParams, ApplyOverrideResult>(
            Methods.ApplyOverride, new ApplyOverrideParams(gpu, request), ct);
    }

    /// <summary>
    /// Asks the service to keep the override that is on trial on one GPU. Nothing is written to
    /// the driver key. Throws <see cref="NotPermittedException"/> for a client without the
    /// <c>override</c> level, and <see cref="ServiceErrorException"/> when nothing can be kept
    /// (the proof cannot be kept; nothing is on trial).
    /// </summary>
    public Task<KeepOverrideResult> KeepOverrideAsync(string gpu, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        return CallAsync<KeepOverrideParams, KeepOverrideResult>(
            Methods.KeepOverride, new KeepOverrideParams(gpu), ct);
    }

    /// <summary>
    /// Asks the service to delete this app's override values on one GPU, after putting back an
    /// applied limit above the factory maximum. Values somebody else changed are left alone and
    /// named in the answer. Throws as <see cref="KeepOverrideAsync"/> does.
    /// </summary>
    public Task<RemoveOverrideResult> RemoveOverrideAsync(string gpu, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        return CallAsync<RemoveOverrideParams, RemoveOverrideResult>(
            Methods.RemoveOverride, new RemoveOverrideParams(gpu), ct);
    }

    /// <summary>
    /// Asks the service to save the override values another program wrote on one GPU to a file
    /// in its data folder, and then to delete them. Throws as <see cref="KeepOverrideAsync"/>
    /// does.
    /// </summary>
    public Task<RemoveForeignOverrideResult> RemoveForeignOverrideAsync(string gpu, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        return CallAsync<RemoveForeignOverrideParams, RemoveForeignOverrideResult>(
            Methods.RemoveForeignOverride, new RemoveForeignOverrideParams(gpu), ct);
    }

    /// <summary>
    /// Asks the service to reload the graphics driver of one GPU: it restarts the GPU's display
    /// adapter, so that the driver loads the override written to its key, or lets go of one that
    /// was removed. Allowed while the override is <c>written</c> or <c>removal_pending</c>. The
    /// answer comes as soon as Windows has answered the restart (<c>restarting</c>, or
    /// <c>windows_restart_needed</c> when Windows could not stop the adapter and nothing
    /// changed), before the driver has loaded again; what came of it is in the override's state
    /// afterwards. Every connection, this one too, is ended a few seconds later, when the
    /// service takes a new engine into use. Throws <see cref="NotPermittedException"/> for a
    /// client without the <c>override</c> level, and <see cref="ServiceErrorException"/> with
    /// <c>not_available</c>, <c>unavailable</c>, <c>gpu_mismatch</c> or <c>internal</c> when it
    /// refuses; in each of those cases nothing was restarted.
    /// </summary>
    public Task<ReloadDriverResult> ReloadDriverAsync(string gpu, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        return CallAsync<ReloadDriverParams, ReloadDriverResult>(
            Methods.ReloadDriver, new ReloadDriverParams(gpu), ct);
    }

    /// <summary>
    /// Switches the machine setting "allow unvalidated overrides" on or off and returns the
    /// settings afterwards. It changes only the service's own settings file. Throws
    /// <see cref="NotPermittedException"/> for a client without the <c>override</c> level and
    /// <see cref="ServiceNotElevatedException"/> when the service cannot store settings.
    /// </summary>
    public Task<SetAllowUnvalidatedOverridesResult> SetAllowUnvalidatedOverridesAsync(
        bool allow, CancellationToken ct = default) =>
        CallAsync<SetAllowUnvalidatedOverridesParams, SetAllowUnvalidatedOverridesResult>(
            Methods.SetAllowUnvalidatedOverrides, new SetAllowUnvalidatedOverridesParams(allow), ct);
}
