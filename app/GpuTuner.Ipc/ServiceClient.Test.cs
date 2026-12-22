namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Raised on a thread-pool thread for every "test" event: a test of a tune began, went on or
    /// ended. It carries the whole new state. Sent only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<TestEvent>? TestChanged;

    /// <summary>
    /// The test under way, if any, and the newest results. Only reads. Throws
    /// <see cref="OlderServiceException"/> when the installed service has no tests; the connection
    /// stays usable.
    /// </summary>
    public Task<TestStateResult> GetTestAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, TestStateResult>(Methods.GetTest, new EmptyParams(), ct);

    /// <summary>
    /// Has the test under way stopped, whoever runs it, and returns the state: the test ends a
    /// moment later. Needs <c>tune</c>; throws <see cref="ServiceErrorException"/> with
    /// <c>not_available</c> when none is under way.
    /// </summary>
    public Task<TestStateResult> CancelTestAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, TestStateResult>(Methods.CancelTest, new EmptyParams(), ct);
}
