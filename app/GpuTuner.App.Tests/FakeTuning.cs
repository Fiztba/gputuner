using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The tuning side of the fake service: what a service that knows the tuning methods would
/// answer. The first GPU of the <c>get_system</c> example has the temperature-limit control of
/// the <c>get_controls</c> example; the second GPU has no controls. Apply and revert happen in
/// memory only, in the shapes of the examples in <c>schemas/</c>. A test stages a state with
/// <see cref="Control"/> and <see cref="State"/>, and may put an answer of its own in front
/// with <see cref="Respond"/>. The stored profiles and what the service does with them are in
/// FakeTuning.Profiles.cs.
/// </summary>
internal sealed partial class FakeTuning
{
    public const string Gpu = "pci-10de-2860-0100";
    public const string OtherGpu = "pci-8086-a788-0002";
    private const string Limit = "gpu_temp_limit_mc";

    private readonly object _gate = new();
    private readonly List<JsonNode> _requests = [];
    private readonly JsonObject _control;
    private readonly JsonObject _powerLimit;
    private JsonObject _state;

    public FakeTuning()
    {
        var controls = FakeService.Example(Methods.GetControls)["result"]!["controls"]!.AsArray();
        _control = controls[0]!.DeepClone().AsObject();
        _powerLimit = controls[1]!.DeepClone().AsObject();
        _state = NothingApplied(Gpu);
    }

    /// <summary>
    /// Asked first for every request; an answer other than null is sent as it is, and the
    /// fake's own state is left alone. It may wait before it answers.
    /// </summary>
    public Func<JsonNode, Task<JsonNode?>>? Respond { get; set; }

    /// <summary>Changes the temperature-limit control the fake reports.</summary>
    public void Control(Action<JsonObject> change)
    {
        lock (_gate) change(_control);
    }

    /// <summary>Changes the tuning state the fake reports for the first GPU.</summary>
    public void State(Action<JsonObject> change)
    {
        lock (_gate) change(_state);
    }

    /// <summary>How many requests for <paramref name="method"/> arrived so far.</summary>
    public int Count(string method)
    {
        lock (_gate) return _requests.Count(r => r["method"]!.GetValue<string>() == method);
    }

    /// <summary>The requests for <paramref name="method"/> so far, oldest first.</summary>
    public List<JsonNode> Requests(string method)
    {
        lock (_gate) return _requests.Where(r => r["method"]!.GetValue<string>() == method).ToList();
    }

    /// <summary>The <c>tuning</c> event the service would push for the first GPU's state as it is.</summary>
    public JsonNode Event()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.TuningEvent,
                ["data"] = new JsonObject { ["state"] = _state.DeepClone() },
            };
        }
    }

    /// <summary>
    /// Stages an apply made by someone else (another client, or the CLI): the hardware holds
    /// <paramref name="valueMc"/> and the journal says this app put it there.
    /// </summary>
    public void ApplyElsewhere(long valueMc)
    {
        lock (_gate)
        {
            TakeOffTrialLocked();
            ApplyLocked(valueMc);
        }
    }

    /// <summary>
    /// Stages what the service finds when the driver was reset: the hardware is back at the
    /// value from before, nothing is applied, and the incident is recorded.
    /// </summary>
    public void DropApplied()
    {
        lock (_gate)
        {
            var before = _state["before"]?[Limit]?.GetValue<long>();
            var incident = FakeService.Example(Methods.GetTuningState)["result"]!["state"]!["last_incident"]!;
            // Values dropped while their profile was on trial make it failed; a kept one stays kept.
            if (AppliedProfileLocked() is { } dropped && dropped["state"]!.GetValue<string>() == "on_trial")
            {
                dropped["state"] = "failed";
                dropped["state_detail"] = DroppedOnTrial;
            }

            _state = NothingApplied(Gpu);
            _state["last_incident"] = incident.DeepClone();
            _control["applied"] = null;
            if (before is { } value) _control["current"] = value;
        }
    }

    /// <summary>The answer function for <see cref="FakeService.ServeRequestsAsync"/>.</summary>
    public async Task<JsonNode?> AnswerAsync(JsonNode request)
    {
        lock (_gate) _requests.Add(request.DeepClone());
        if (Respond is { } respond && await respond(request) is { } own) return own;

        var method = request["method"]!.GetValue<string>();
        if (method is Methods.ListProfiles or Methods.PutProfile or Methods.DeleteProfile or Methods.Keep)
        {
            lock (_gate) return AnswerAboutProfilesLocked(method, request["params"]!);
        }

        if (method is not (Methods.GetControls or Methods.GetTuningState or Methods.Apply or Methods.Revert))
        {
            return null; // Not about tuning: the example answers.
        }

        var gpu = request["params"]!["gpu"]!.GetValue<string>();
        lock (_gate)
        {
            // The apply method with a profile id in place of values.
            if (method == Methods.Apply && request["params"]!["profile"] is { } profile)
            {
                return ApplyProfileLocked(gpu, profile.GetValue<string>());
            }

            if (gpu == OtherGpu) return AnswerForGpuWithoutControls(method);
            if (gpu != Gpu) return FakeService.Error("invalid_params");
            switch (method)
            {
                case Methods.GetControls:
                    return Ok(new JsonObject
                    {
                        ["gpu"] = Gpu,
                        ["controls"] = new JsonArray(_control.DeepClone(), _powerLimit.DeepClone()),
                    });
                case Methods.GetTuningState:
                    return Ok(new JsonObject { ["state"] = _state.DeepClone() });
                case Methods.Apply:
                    var value = request["params"]!["values"]![Limit]!.GetValue<long>();
                    if (value < _control["min"]!.GetValue<long>() || value > _control["max"]!.GetValue<long>())
                    {
                        return FakeService.Error("out_of_range");
                    }

                    // Values named by hand take the place of a profile's: one on trial is untested again.
                    TakeOffTrialLocked();
                    var first = ApplyLocked(value);
                    return Ok(new JsonObject
                    {
                        ["state"] = _state.DeepClone(),
                        ["first_confirmed"] = first ? new JsonArray("gpu_temp_limit") : new JsonArray(),
                    });
                default:
                    var restored = _state["before"]?.DeepClone();
                    if (restored is not null)
                    {
                        TakeOffTrialLocked();
                        _control["current"] = restored[Limit]!.GetValue<long>();
                        _control["applied"] = null;
                        var incident = _state["last_incident"]?.DeepClone();
                        _state = NothingApplied(Gpu);
                        _state["last_incident"] = incident;
                    }

                    return Ok(new JsonObject { ["state"] = _state.DeepClone(), ["restored"] = restored });
            }
        }
    }

    /// <summary>True when this apply confirmed the control for the first time.</summary>
    private bool ApplyLocked(long valueMc)
    {
        var first = _control["state"]!.GetValue<string>() == "unverified";
        // A revert always goes back to what was there before this app's first change.
        var before = _state["before"]?[Limit]?.GetValue<long>() ?? _control["current"]!.GetValue<long>();
        var incident = _state["last_incident"]?.DeepClone();
        _state = FakeService.Example(Methods.Apply)["result"]!["state"]!.DeepClone().AsObject();
        _state["applied"] = new JsonObject { [Limit] = valueMc };
        _state["before"] = new JsonObject { [Limit] = before };
        _state["last_incident"] = incident;
        _control["current"] = valueMc;
        _control["applied"] = valueMc;
        _control["state"] = "available";
        _control["note"] = null;
        return first;
    }

    private static JsonNode AnswerForGpuWithoutControls(string method) => method switch
    {
        Methods.GetControls => Ok(new JsonObject { ["gpu"] = OtherGpu, ["controls"] = new JsonArray() }),
        Methods.GetTuningState => Ok(new JsonObject { ["state"] = NothingApplied(OtherGpu) }),
        _ => FakeService.Error("not_available"),
    };

    private static JsonObject NothingApplied(string gpu)
    {
        var state = FakeService.Example(Methods.Revert)["result"]!["state"]!.DeepClone().AsObject();
        state["gpu"] = gpu;
        return state;
    }

    private static JsonNode Ok(JsonObject result) =>
        new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = result };
}
