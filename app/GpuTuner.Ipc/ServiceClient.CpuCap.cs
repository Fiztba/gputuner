namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Raised on a thread-pool thread for every "cpu_cap" event: the limits on the processor's
    /// frequency changed, were found changed, the battery guard holds a group or lets it go, or an
    /// incident happened to them, through this client, any other or the service itself. It
    /// carries the whole new state. Sent only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<CpuCapEvent>? CpuCapChanged;

    /// <summary>
    /// The limits on the processor's frequency as the service sees them: the groups of cores with
    /// the user's limit and the guard's hold on each, the active power plan and what it holds on
    /// mains, what a clear would put back, and the newest incident. Only reads; open to every
    /// client. Throws <see cref="OlderServiceException"/> when the installed service is older
    /// than this client and does not know the method; the connection stays usable.
    /// </summary>
    public Task<CpuCapResult> GetCpuCapAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, CpuCapResult>(Methods.GetCpuCap, new EmptyParams(), ct);

    /// <summary>
    /// Sets the user's limit of each group named in <paramref name="limits"/> (null: no limit), in
    /// the <c>limits</c> form of <c>set_cpu_cap</c>; a group not named is left as it is. The
    /// service stores the limits and applies them again when it starts. It only lowers: a limit
    /// above what the plan held before this app's first change is refused. Needs <c>tune</c>:
    /// throws <see cref="NotPermittedException"/> without it, and
    /// <see cref="ServiceErrorException"/> with the service's sentence when it refuses.
    /// </summary>
    public Task<CpuCapResult> SetCpuLimitsAsync(IReadOnlyList<CpuLimit> limits, CancellationToken ct = default) =>
        CallAsync<SetCpuLimitsParams, CpuCapResult>(Methods.SetCpuCap, new SetCpuLimitsParams(limits), ct);

    /// <summary>
    /// Takes every limit away (<c>clear_cpu_cap</c>): the plan holds its own values again and the
    /// stored limits are forgotten. A hold of the battery guard's stays until it ends. Needs
    /// <c>tune</c>, as <see cref="SetCpuLimitsAsync"/> does.
    /// </summary>
    public Task<CpuCapResult> ClearCpuCapAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, CpuCapResult>(Methods.ClearCpuCap, new EmptyParams(), ct);
}
