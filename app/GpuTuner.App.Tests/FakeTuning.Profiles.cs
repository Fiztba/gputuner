using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The profile side of the fake service: a list of profiles kept in memory, in the shapes of
/// the examples in <c>schemas/</c>, and the contract's rules as far as the window can see
/// them: a name is 1 to 64 characters and unique within a GPU model; applying a profile that
/// is not kept puts it on trial and keeping makes it kept; a profile that is applied cannot be
/// deleted; at most one profile per model is applied at start. A test stages profiles with
/// <see cref="AddProfile"/> and <see cref="Profile"/>. The fake pushes no event by itself: a
/// test sends <see cref="ProfilesEvent"/> when it wants one.
/// </summary>
internal sealed partial class FakeTuning
{
    public const string DroppedOnTrial =
        "the values were dropped while this profile was on trial: the driver was reset or " +
        "another program changed them";

    private const int MostProfiles = 64;
    private const int LongestName = 64;

    private readonly List<JsonObject> _profiles = [];
    private ulong _nextProfile = 0x51b0c3d9e8f7a602;

    /// <summary>The PCI ids of the first GPU of the <c>get_system</c> example.</summary>
    private static JsonNode Model => FakeService.Example(Methods.ListProfiles)["result"]!["profiles"]![0]!["gpu_model"]!;

    /// <summary>The PCI ids of the second GPU, which reports no subsystem and no revision.</summary>
    private static JsonNode OtherModel => new JsonObject
    {
        ["vendor_id"] = 32902,
        ["device_id"] = 42888,
        ["subsystem_vendor_id"] = null,
        ["subsystem_device_id"] = null,
        ["revision_id"] = null,
    };

    /// <summary>
    /// Stages a stored profile that sets the temperature limit, for the first GPU's model or,
    /// with <paramref name="otherModel"/>, for the second GPU's. Returns its id.
    /// </summary>
    public string AddProfile(
        string name, long limitMc, string state = "untested", bool applyAtStart = false,
        string? detail = null, bool otherModel = false)
    {
        lock (_gate)
        {
            var profile = NewProfileLocked(
                name, otherModel ? OtherModel : Model, new JsonObject { [Limit] = limitMc });
            profile["state"] = state;
            profile["state_detail"] = detail;
            profile["automatic"] = Marks(applyAtStart, applyAtStart);
            return profile["id"]!.GetValue<string>();
        }
    }

    /// <summary>
    /// Stages a stored profile for the first GPU's model with any values, by their wire names,
    /// and the service's judgement whether it may be applied at start. Returns its id.
    /// </summary>
    public string AddProfile(
        string name, JsonObject values, string state = "untested", bool applyAtStart = false,
        bool canApplyAtStart = false, string? detail = null)
    {
        lock (_gate)
        {
            var profile = NewProfileLocked(name, Model, values);
            profile["state"] = state;
            profile["state_detail"] = detail;
            profile["automatic"] = Marks(applyAtStart, applyAtStart);
            profile["can_apply_automatically"] = canApplyAtStart;
            return profile["id"]!.GetValue<string>();
        }
    }

    /// <summary>Changes the stored profile named <paramref name="name"/>.</summary>
    public void Profile(string name, Action<JsonObject> change)
    {
        lock (_gate) change(_profiles.Single(p => p["name"]!.GetValue<string>() == name));
    }

    /// <summary>Removes a stored profile, as another client's delete would.</summary>
    public void RemoveProfile(string name)
    {
        lock (_gate) _profiles.RemoveAll(p => p["name"]!.GetValue<string>() == name);
    }

    /// <summary>The names of the stored profiles, in the service's order.</summary>
    public List<string> ProfileNames()
    {
        lock (_gate) return _profiles.Select(p => p["name"]!.GetValue<string>()).ToList();
    }

    /// <summary>A copy of the stored profile named <paramref name="name"/>; null when there is none.</summary>
    public JsonObject? Stored(string name)
    {
        lock (_gate)
        {
            return _profiles.FirstOrDefault(p => p["name"]!.GetValue<string>() == name)?.DeepClone().AsObject();
        }
    }

    /// <summary>The <c>profiles</c> event the service would push for the list as it is.</summary>
    public JsonNode ProfilesEvent()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.ProfilesEvent,
                ["data"] = new JsonObject { ["profiles"] = ListLocked() },
            };
        }
    }

    /// <summary>
    /// Stages an apply of a stored profile made by someone else: another client, or, with
    /// <paramref name="atStartUp"/>, the service itself when it started.
    /// </summary>
    public void ApplyProfileElsewhere(string name, bool atStartUp = false)
    {
        lock (_gate)
        {
            var profile = _profiles.Single(p => p["name"]!.GetValue<string>() == name);
            ApplyProfileLocked(Gpu, profile["id"]!.GetValue<string>());
            if (atStartUp) _state["source"] = "start_up";
        }
    }

    private static JsonObject Marks(bool mains, bool battery) => new() { ["mains"] = mains, ["battery"] = battery };

    /// <summary>Marks the stored profile <paramref name="name"/> for each power source, as another client would.</summary>
    public void MarkElsewhere(string name, bool mains, bool battery)
    {
        lock (_gate) _profiles.Single(p => p["name"]!.GetValue<string>() == name)["automatic"] = Marks(mains, battery);
    }

    private JsonArray ListLocked() => new(_profiles.Select(p => p.DeepClone()).ToArray());

    private JsonObject NewProfileLocked(string name, JsonNode model, JsonNode values)
    {
        var profile = FakeService.Example(Methods.PutProfile)["result"]!["profile"]!.DeepClone().AsObject();
        profile["id"] = $"p-{_nextProfile++:x16}";
        profile["name"] = name;
        profile["gpu_model"] = model.DeepClone();
        profile["values"] = values.DeepClone();
        profile["can_apply_automatically"] = CanApplyAtStart(values);
        _profiles.Add(profile);
        return profile;
    }

    /// <summary>Only a lower temperature limit is of the kind that cannot make the GPU unstable.</summary>
    private static bool CanApplyAtStart(JsonNode values) =>
        values.AsObject().Count == 1 && values[Limit] is not null;

    private JsonObject? FindLocked(string? id) =>
        _profiles.FirstOrDefault(p => p["id"]!.GetValue<string>() == id);

    /// <summary>The profile whose values the journal says are applied on the first GPU, if any.</summary>
    private JsonObject? AppliedProfileLocked() =>
        _state["status"]!.GetValue<string>() == "applied" ? FindLocked(_state["profile"]?.GetValue<string>()) : null;

    /// <summary>What was applied from a profile is taken away on purpose: on trial becomes untested.</summary>
    private void TakeOffTrialLocked()
    {
        if (AppliedProfileLocked() is { } profile && profile["state"]!.GetValue<string>() == "on_trial")
        {
            profile["state"] = "untested";
        }
    }

    private static JsonNode Refusal(string code, string message)
    {
        var refusal = FakeService.Error(code);
        refusal["error"]!["message"] = message;
        return refusal;
    }

    private static JsonNode NotFound(string? id) => Refusal("not_found", $"there is no profile with the id {id}");

    private JsonNode AnswerAboutProfilesLocked(string method, JsonNode parameters)
    {
        switch (method)
        {
            case Methods.ListProfiles:
                return Ok(new JsonObject { ["profiles"] = ListLocked() });
            case Methods.PutProfile:
                return PutLocked(parameters["profile"]!);
            case Methods.DeleteProfile:
                var id = parameters["id"]!.GetValue<string>();
                if (FindLocked(id) is not { } doomed) return NotFound(id);
                if (ReferenceEquals(AppliedProfileLocked(), doomed))
                {
                    return Refusal(
                        "not_available",
                        $"the profile {doomed["name"]!.GetValue<string>()} is applied; put it back before deleting it");
                }

                _profiles.Remove(doomed);
                return Ok(new JsonObject { ["deleted"] = true });
            default:
                if (parameters["gpu"]!.GetValue<string>() != Gpu || AppliedProfileLocked() is not { } kept)
                {
                    return Refusal("not_available", "no profile is applied to this GPU, so there is nothing to keep");
                }

                kept["state"] = "kept";
                kept["state_detail"] = null;
                return Ok(new JsonObject { ["profile"] = kept.DeepClone(), ["state"] = _state.DeepClone() });
        }
    }

    private JsonNode PutLocked(JsonNode draft)
    {
        var id = draft["id"]?.GetValue<string>();
        var name = draft["name"]!.GetValue<string>().Trim();
        var values = draft["values"]!;
        var marks = draft["automatic"]!;
        bool Marked(string supply) => marks[supply]!.GetValue<bool>();
        var atStart = Marked("mains") || Marked("battery");
        JsonObject? stored = null;
        JsonNode model;
        if (id is not null)
        {
            stored = FindLocked(id);
            if (stored is null) return NotFound(id);
            model = stored["gpu_model"]!;
        }
        else
        {
            switch (draft["gpu"]?.GetValue<string>())
            {
                case Gpu: model = Model; break;
                case OtherGpu: model = OtherModel; break;
                default: return Refusal("invalid_params", "a new profile needs the GPU whose model it is for");
            }
        }

        // The sentences of the name rules are the service's own.
        if (name.Length == 0) return Refusal("invalid_params", "a profile needs a name");
        if (name.Length > LongestName)
        {
            return Refusal(
                "invalid_params",
                $"the name is {name.Length} characters long; a profile's name may have at most {LongestName}");
        }

        if (_profiles.Any(p => !ReferenceEquals(p, stored) && JsonNode.DeepEquals(p["gpu_model"], model)
                               && string.Equals(p["name"]!.GetValue<string>(), name, StringComparison.OrdinalIgnoreCase)))
        {
            return Refusal("invalid_params", $"this GPU model already has a profile named {name}");
        }

        if (stored is null && _profiles.Count >= MostProfiles)
        {
            return Refusal("invalid_params", $"there are already {MostProfiles} profiles; delete one before saving another");
        }

        if (values[Limit] is { } given && Long(given) is var limit
            && (limit < Long(_control["min"]!) || limit > Long(_control["max"]!)))
        {
            return FakeService.Error("out_of_range");
        }

        // Values that come back as they are stored keep the judgement that was staged for them.
        var sameValues = stored is not null && JsonNode.DeepEquals(stored["values"], values);
        var allowedAtStart = sameValues ? stored!["can_apply_automatically"]!.GetValue<bool>() : CanApplyAtStart(values);
        if (atStart && !allowedAtStart)
        {
            return Refusal("invalid_params", "only values that cannot make the GPU unstable may be applied at start");
        }

        if (stored is null)
        {
            stored = NewProfileLocked(name, model, values);
        }
        else
        {
            // Changed values make a profile untested again; a new name or mark does not.
            if (!sameValues)
            {
                stored["values"] = values.DeepClone();
                stored["can_apply_automatically"] = allowedAtStart;
                stored["state"] = "untested";
                stored["state_detail"] = null;
            }

            stored["name"] = name;
        }

        // At most one profile per GPU model has the mark for a power source.
        foreach (var other in _profiles.Where(p => JsonNode.DeepEquals(p["gpu_model"], model)))
        {
            foreach (var supply in new[] { "mains", "battery" }.Where(Marked)) other["automatic"]![supply] = false;
        }

        stored["automatic"] = marks.DeepClone();
        return Ok(new JsonObject { ["profile"] = stored.DeepClone() });
    }

    private JsonNode ApplyProfileLocked(string gpu, string id)
    {
        if (FindLocked(id) is not { } profile) return NotFound(id);
        if (gpu != Gpu || !JsonNode.DeepEquals(profile["gpu_model"], Model)) return FakeService.Error("gpu_mismatch");
        var values = profile["values"]!.AsObject();
        if (RefuseLocked(values) is { } refusal) return refusal;

        // Another profile's values make way; if it was on trial it is untested again.
        if (!ReferenceEquals(AppliedProfileLocked(), profile)) TakeOffTrialLocked();
        var first = ApplyLocked(values);
        _state["source"] = "profile";
        _state["profile"] = id;
        if (profile["state"]!.GetValue<string>() != "kept")
        {
            profile["state"] = "on_trial";
            profile["state_detail"] = null;
        }

        profile["last_applied_at_unix_s"] = _state["applied_at_unix_s"]!.DeepClone();
        return Ok(new JsonObject
        {
            ["state"] = _state.DeepClone(),
            ["first_confirmed"] = new JsonArray(first.Select(c => (JsonNode)c).ToArray()),
        });
    }
}
