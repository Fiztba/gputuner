namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Raised on a thread-pool thread for every "search" event: a search of the auto-tuner began,
    /// took a step or ended. It carries the whole new state. Sent only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<SearchEvent>? SearchChanged;

    /// <summary>
    /// The search under way, one that was cut short, and how the last one ended. Only reads. Throws
    /// <see cref="OlderServiceException"/> when the installed service has no auto-tuner; the
    /// connection stays usable.
    /// </summary>
    public Task<SearchStateResult> GetSearchAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, SearchStateResult>(Methods.GetSearch, new EmptyParams(), ct);

    /// <summary>
    /// Has the search under way stopped, whoever runs it, and returns the state: it ends a moment
    /// later. Needs <c>tune</c>; throws <see cref="ServiceErrorException"/> with
    /// <c>not_available</c> when none is under way.
    /// </summary>
    public Task<SearchStateResult> CancelSearchAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, SearchStateResult>(Methods.CancelSearch, new EmptyParams(), ct);

    /// <summary>Forgets a search that was cut short, and how the last one ended. Needs <c>tune</c>.</summary>
    public Task<SearchStateResult> DiscardSearchAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, SearchStateResult>(Methods.DiscardSearch, new EmptyParams(), ct);
}
