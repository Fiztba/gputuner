using System.Text.Json;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>How an attempt to read the stored profiles ended.</summary>
internal enum ProfilesLoadKind
{
    /// <summary>The service answered: the whole list is known.</summary>
    Loaded,

    /// <summary>The installed service is older than this window and does not know profiles.</summary>
    OlderService,

    /// <summary>The service answered with a refusal, or with something this window cannot read.</summary>
    Unreadable,
}

/// <summary>
/// One complete answer about the stored profiles: the whole list, of every GPU model, or the
/// reason there is none. The profile section of the Tuning card shows nothing else: an answer
/// is read in full and then replaces the one before it, so the section never holds half of one
/// list and half of another. <see cref="Problem"/> is a sentence, set only when
/// <see cref="Kind"/> is <see cref="ProfilesLoadKind.Unreadable"/>.
/// </summary>
internal sealed class ProfilesLoad
{
    private readonly string _wire;

    private ProfilesLoad(ProfilesLoadKind kind, IReadOnlyList<Profile> profiles, string? problem)
    {
        Kind = kind;
        Profiles = profiles;
        Problem = problem;
        _wire = JsonSerializer.Serialize(profiles, JsonOptions.Wire);
    }

    public static ProfilesLoad OlderService { get; } = new(ProfilesLoadKind.OlderService, [], null);

    public ProfilesLoadKind Kind { get; }

    /// <summary>Every stored profile in the service's order; empty unless <see cref="Kind"/> is Loaded.</summary>
    public IReadOnlyList<Profile> Profiles { get; }

    public string? Problem { get; }

    public static ProfilesLoad Unreadable(string problem) => new(ProfilesLoadKind.Unreadable, [], problem);

    /// <summary>
    /// The answer for a list the service sent. A list that is missing, that has an entry
    /// without an id, a name, a GPU model or values, or in which two entries share an id, is
    /// not shown in part: it is an answer this window cannot read.
    /// </summary>
    public static ProfilesLoad From(IReadOnlyList<Profile>? profiles)
    {
        if (profiles is null || profiles.Any(p => p is not { IsComplete: true })
            || profiles.Select(p => p.Id).Distinct(StringComparer.Ordinal).Count() != profiles.Count)
        {
            return Unreadable(TuningViewModel.UnreadableProfiles);
        }

        return new ProfilesLoad(ProfilesLoadKind.Loaded, profiles.ToList(), null);
    }

    /// <summary>The profile with this id, or null when the list has none or is not known.</summary>
    public Profile? Find(string? id) =>
        id is null ? null : Profiles.FirstOrDefault(p => string.Equals(p.Id, id, StringComparison.Ordinal));

    /// <summary>
    /// The profiles made for the GPU model <paramref name="model"/>, in the service's order.
    /// A profile is matched by all of its PCI ids, as the service matches it; a GPU without PCI
    /// ids has none.
    /// </summary>
    public IEnumerable<Profile> For(PciIds? model) =>
        model is null ? [] : Profiles.Where(p => p.GpuModel == model);

    /// <summary>
    /// True when <paramref name="other"/> says the same in every field, values of a newer
    /// service included: the two would go out on the wire as the same text.
    /// </summary>
    public bool SameAs(ProfilesLoad? other) =>
        other is not null && Kind == other.Kind
        && string.Equals(Problem, other.Problem, StringComparison.Ordinal)
        && string.Equals(_wire, other._wire, StringComparison.Ordinal);
}
