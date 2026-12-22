using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// A named set of values for one GPU model, as the service stores it. <see cref="GpuModel"/>
/// is the PCI ids of the model it was made for; the service never applies it to another.
/// <see cref="CanApplyAutomatically"/> is the service's judgement that every value in it is of the
/// kind that cannot make the GPU unstable, or that its newest stability test was passed, which is
/// what a mark in <see cref="Automatic"/> needs. <see cref="Tests"/> is null when it has no test result.
/// <see cref="StateDetail"/> is the service's sentence about the state, for example why a
/// profile failed; null when it has none. The three times are null when the service gives
/// none, never zero. The state and the two "automatic" answers have no value that could stand
/// for "not said", so a profile without one of them is not read at all.
/// </summary>
public sealed record Profile(
    string Id,
    string Name,
    PciIds GpuModel,
    TuningValues Values,
    [property: JsonRequired] Automatic Automatic,
    [property: JsonRequired] bool CanApplyAutomatically,
    [property: JsonRequired] ProfileState State,
    string? StateDetail,
    long? CreatedAtUnixS,
    long? UpdatedAtUnixS,
    long? LastAppliedAtUnixS,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] ProfileTests? Tests = null)
{
    /// <summary>
    /// True when the service gave everything a profile cannot be listed or sent back without:
    /// its id, its name, the GPU model it is for, its values and its marks. The serializer does not
    /// insist on any of them, so a list is checked with this before it is used.
    /// </summary>
    [JsonIgnore]
    public bool IsComplete => Id is not null && Name is not null && GpuModel is not null && Values is not null && Automatic is not null;
}

/// <summary>
/// What <c>put_profile</c> is asked to store. With <see cref="Id"/> null the service makes a
/// new profile for the model of <see cref="Gpu"/> and gives it an id; with an id it changes
/// that profile, and <see cref="Gpu"/> may then be null. Both are always written, as null
/// where there is none. The service takes the values as they are sent: values that differ
/// from the stored ones make the profile untested again, so a change of the name or of
/// <see cref="Automatic"/> sends back the values it read.
/// </summary>
public sealed record ProfileDraft(string? Id, string Name, string? Gpu, TuningValues Values, Automatic Automatic);

/// <summary>
/// When the service applies a profile by itself: at its start and ten seconds after the PC was
/// plugged in or unplugged, one mark for each. At most one profile of a GPU's model has a mark.
/// </summary>
public sealed record Automatic([property: JsonRequired] bool Mains, [property: JsonRequired] bool Battery)
{
    public static Automatic None { get; } = new(false, false);

    public static Automatic Both { get; } = new(true, true);

    [JsonIgnore]
    public bool Any => Mains || Battery;
}

/// <summary>Every stored profile, of every GPU model, in the service's order.</summary>
public sealed record ListProfilesResult(IReadOnlyList<Profile> Profiles);

public sealed record PutProfileParams(ProfileDraft Profile);

/// <summary>The profile as the service stored it, with its id and state.</summary>
public sealed record PutProfileResult(Profile Profile);

public sealed record DeleteProfileParams(string Id);

public sealed record DeleteProfileResult(bool Deleted);

public sealed record KeepParams(string Gpu);

/// <summary>The profile that is now kept, and what is applied on the GPU it is applied to.</summary>
public sealed record KeepResult(Profile Profile, TuningState State);

/// <summary>Payload of the pushed <c>profiles</c> event: the whole list as it is now.</summary>
public sealed record ProfilesEvent(IReadOnlyList<Profile> Profiles);
