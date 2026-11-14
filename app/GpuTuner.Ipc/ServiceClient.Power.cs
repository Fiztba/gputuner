namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// What decides one GPU's power limit: the driver's power policies, the platform
    /// controller's values, the power limit in force with where it was read, and the limit the
    /// driver enforces. Only reads; each call makes the service read the driver afresh, so it
    /// is meant to be asked for, not polled. Throws <see cref="OlderServiceException"/> when the
    /// installed service is older than this client and does not know the method; the
    /// connection stays usable.
    /// </summary>
    public Task<GetPowerPoliciesResult> GetPowerPoliciesAsync(string gpu, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        return CallAsync<GetPowerPoliciesParams, GetPowerPoliciesResult>(
            Methods.GetPowerPolicies, new GetPowerPoliciesParams(gpu), ct);
    }
}
