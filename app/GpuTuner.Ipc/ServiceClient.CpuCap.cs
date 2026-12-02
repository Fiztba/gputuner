namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Raised on a thread-pool thread for every "cpu_cap" event: the cap on the processor's
    /// frequency changed, was found changed, or an incident happened to it, through this client,
    /// any other, the adapter budget or the service itself. It carries the whole new state. Sent
    /// only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<CpuCapEvent>? CpuCapChanged;

    /// <summary>
    /// The cap on the processor's frequency as the service sees it: whether the service has one
    /// applied, the active power plan and what it holds on mains, what a clear would put back,
    /// the newest incident and the classes this Windows has no setting for. Only reads; open to
    /// every client. Throws <see cref="OlderServiceException"/> when the installed service is
    /// older than this client and does not know the method; the connection stays usable.
    /// </summary>
    /// <remarks>
    /// The window only reads the cap: <c>set_cpu_cap</c> and <c>clear_cpu_cap</c> are the command
    /// line's (the budget's page sets no cap by hand), and this client has no call for them.
    /// </remarks>
    public Task<CpuCapResult> GetCpuCapAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, CpuCapResult>(Methods.GetCpuCap, new EmptyParams(), ct);
}
