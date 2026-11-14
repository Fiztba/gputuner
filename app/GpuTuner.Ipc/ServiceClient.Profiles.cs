namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Every stored profile, of every GPU model. Only reads. Like the four methods below it
    /// throws <see cref="OlderServiceException"/> when the installed service is older than this
    /// client and does not know profiles; the connection stays usable.
    /// </summary>
    public Task<ListProfilesResult> ListProfilesAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, ListProfilesResult>(Methods.ListProfiles, new EmptyParams(), ct);

    /// <summary>
    /// Asks the service to store <paramref name="profile"/>: as a new profile when its id is
    /// null, otherwise in place of the profile with that id. It changes only the service's own
    /// stored list; nothing is written to hardware. Throws <see cref="NotPermittedException"/>
    /// when this Windows user may not tune, and <see cref="ServiceErrorException"/> with
    /// <c>invalid_params</c> (the name is empty, too long or already used, or the profile is
    /// marked "apply at start" with values that do not allow it), <c>out_of_range</c> (a value
    /// is outside what the GPU allows now), <c>gpu_mismatch</c> (the GPU named is not of the
    /// profile's model), <c>not_found</c> (no profile has that id) or <c>not_available</c>
    /// (the service has nowhere to store profiles).
    /// </summary>
    public Task<PutProfileResult> PutProfileAsync(ProfileDraft profile, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(profile);
        return CallAsync<PutProfileParams, PutProfileResult>(
            Methods.PutProfile, new PutProfileParams(profile), ct);
    }

    /// <summary>
    /// Asks the service to remove the profile with this id from its stored list. Nothing is
    /// written to hardware. Throws <see cref="NotPermittedException"/> when this Windows user
    /// may not tune, and <see cref="ServiceErrorException"/> with <c>not_found</c> (no profile
    /// has that id) or <c>not_available</c> (that profile is applied, or the service has
    /// nowhere to store profiles).
    /// </summary>
    public Task<DeleteProfileResult> DeleteProfileAsync(string id, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(id);
        return CallAsync<DeleteProfileParams, DeleteProfileResult>(
            Methods.DeleteProfile, new DeleteProfileParams(id), ct);
    }

    /// <summary>
    /// Asks the service to apply the stored profile <paramref name="profileId"/> on one GPU:
    /// the <c>apply</c> method with a profile id in place of values. The service validates,
    /// journals, writes and reads back exactly as for <see cref="ApplyAsync"/>, and throws the
    /// same; in addition <c>gpu_mismatch</c> when the profile was made for another GPU model
    /// and <c>not_found</c> when no profile has that id.
    /// </summary>
    public Task<ApplyResult> ApplyProfileAsync(string gpu, string profileId, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(profileId);
        return CallAsync<ApplyParams, ApplyResult>(
            Methods.Apply, new ApplyParams(gpu, Profile: profileId), ct);
    }

    /// <summary>
    /// Asks the service to mark the profile that is applied on one GPU as kept: the user has
    /// used it and confirms it. Nothing is written to hardware. Throws
    /// <see cref="NotPermittedException"/> when this Windows user may not tune, and
    /// <see cref="ServiceErrorException"/> with <c>not_available</c> when no profile is applied
    /// on that GPU.
    /// </summary>
    public Task<KeepResult> KeepAsync(string gpu, CancellationToken ct = default) =>
        CallAsync<KeepParams, KeepResult>(Methods.Keep, new KeepParams(gpu), ct);
}
