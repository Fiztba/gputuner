using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The tuning side of the fake service: what a service that knows the tuning methods would
/// answer. The first GPU of the <c>get_system</c> example has the temperature-limit control of
/// the <c>get_controls</c> example and, once a test calls <see cref="ServeLimits"/>, the other
/// controls of that example after it; the second GPU has no controls. Apply and revert happen
/// in memory only, in the shapes of the examples in <c>schemas/</c>, with the service's rules
/// as far as the window can see them: an apply keeps what was applied before to a control it
/// does not name, a value above a control's factory maximum is taken only up to its ceiling
/// and only from a client with the <c>override</c> level (<see cref="OverrideLevel"/>), and a
/// revert puts back everything. A test stages a state with <see cref="Control"/>,
/// <see cref="LimitControl"/> and <see cref="State"/>, and may put an answer of its own in front with
/// <see cref="Respond"/>. The stored profiles are in FakeTuning.Profiles.cs.
/// </summary>
internal sealed partial class FakeTuning
{
    public const string Gpu = "pci-10de-2860-0100";
    public const string OtherGpu = "pci-8086-a788-0002";
    private const string Limit = "gpu_temp_limit_mc";

    private readonly object _gate = new();
    private readonly List<JsonNode> _requests = [];
    private readonly JsonObject _control;
    private readonly List<JsonObject> _limits = [];
    private readonly List<JsonObject> _exampleLimits = [];
    private JsonObject _state;

    public FakeTuning()
    {
        var controls = FakeService.Example(Methods.GetControls)["result"]!["controls"]!.AsArray();
        _control = controls[0]!.DeepClone().AsObject();
        _exampleLimits.AddRange(controls.Skip(1).Select(c => c!.DeepClone().AsObject()));
        _state = NothingApplied(Gpu);
    }

    /// <summary>
    /// Asked first for every request; an answer other than null is sent as it is, and the
    /// fake's own state is left alone. It may wait before it answers.
    /// </summary>
    public Func<JsonNode, Task<JsonNode?>>? Respond { get; set; }

    /// <summary>True when the window's client holds the <c>override</c> level: it may apply above a factory maximum.</summary>
    public bool OverrideLevel { get; set; }

    /// <summary>
    /// The first GPU's override state get_override answers; null (the default): the read is
    /// refused, so that the override's state is not known.
    /// </summary>
    public JsonObject? OverrideState { get; set; }

    /// <summary>The power-limit control of the <c>get_controls</c> example: a ceiling of 150 W above a factory maximum of 140 W.</summary>
    public static JsonObject ExamplePowerLimit() =>
        FakeService.Example(Methods.GetControls)["result"]!["controls"]![1]!.DeepClone().AsObject();

    /// <summary>Lists the other controls of the <c>get_controls</c> example after the temperature limit, in its order.</summary>
    public void ServeLimits()
    {
        lock (_gate)
        {
            _limits.Clear();
            _limits.AddRange(_exampleLimits.Select(c => c.DeepClone().AsObject()));
        }
    }

    /// <summary>
    /// The controls the second GPU lists; none unless a test gives some. They are only shown:
    /// the fake applies nothing to that GPU.
    /// </summary>
    public JsonArray? OtherGpuControls { get; set; }

    /// <summary>Lists one more control after the others, as a newer or another service would.</summary>
    public void AddControl(JsonObject control)
    {
        lock (_gate) _limits.Add(control);
    }

    /// <summary>Takes the control <paramref name="id"/> off the list, as an older service would not send it.</summary>
    public void RemoveControl(string id)
    {
        lock (_gate) _limits.RemoveAll(c => c["id"]!.GetValue<string>() == id);
    }

    /// <summary>Changes the temperature-limit control the fake reports.</summary>
    public void Control(Action<JsonObject> change)
    {
        lock (_gate) change(_control);
    }

    /// <summary>Changes the control <paramref name="id"/> (wire id, such as <c>power_limit</c>) the fake reports.</summary>
    public void LimitControl(string id, Action<JsonObject> change)
    {
        lock (_gate) change(_limits.Single(c => c["id"]!.GetValue<string>() == id));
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
    public void ApplyElsewhere(long valueMc) => ApplyElsewhere(new JsonObject { [Limit] = valueMc });

    /// <summary>The same for any set of values, by their wire names.</summary>
    public void ApplyElsewhere(JsonObject values)
    {
        lock (_gate)
        {
            TakeOffTrialLocked();
            ApplyLocked(values);
        }
    }

    /// <summary>
    /// Stages what the service finds when the driver was reset: the hardware is back at the
    /// values from before, nothing is applied, and the incident is recorded.
    /// </summary>
    public void DropApplied()
    {
        lock (_gate)
        {
            var before = _state["before"]?.DeepClone().AsObject();
            var incident = FakeService.Example(Methods.GetTuningState)["result"]!["state"]!["last_incident"]!;
            // Values dropped while their profile was on trial make it failed; a kept one stays kept.
            if (AppliedProfileLocked() is { } dropped && dropped["state"]!.GetValue<string>() == "on_trial")
            {
                dropped["state"] = "failed";
                dropped["state_detail"] = DroppedOnTrial;
            }

            _state = NothingApplied(Gpu);
            _state["last_incident"] = incident.DeepClone();
            PutBackLocked(before);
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

        if (method is Methods.GetTest or Methods.CancelTest)
        {
            lock (_gate) return AnswerAboutTestsLocked(method);
        }

        if (method is Methods.GetSearch or Methods.CancelSearch or Methods.DiscardSearch)
        {
            lock (_gate) return AnswerAboutSearchLocked(method);
        }

        // The override's state decides how far the Limits page's sliders reach above factory
        // (TuningViewModel.Raise.cs). Unless a test stages one, the read is refused: the state is
        // not known, and the sliders reach what the controls report, as before the raise
        // folded into the Limits page.
        if (method == Methods.GetOverride)
        {
            lock (_gate)
            {
                if (OverrideState is { } staged && request["params"]?["gpu"]?.GetValue<string>() == Gpu)
                {
                    return Ok(new JsonObject { ["state"] = staged.DeepClone() });
                }
            }

            return FakeService.Error("not_found");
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

            if (gpu == OtherGpu && method == Methods.GetControls && OtherGpuControls is { } other)
            {
                return Ok(new JsonObject { ["gpu"] = OtherGpu, ["controls"] = other.DeepClone() });
            }

            if (gpu == OtherGpu) return AnswerForGpuWithoutControls(method);
            if (gpu != Gpu) return FakeService.Error("invalid_params");
            switch (method)
            {
                case Methods.GetControls:
                    var controls = new JsonArray(_control.DeepClone());
                    foreach (var limit in _limits) controls.Add(limit.DeepClone());
                    return Ok(new JsonObject { ["gpu"] = Gpu, ["controls"] = controls });
                case Methods.GetTuningState:
                    return Ok(new JsonObject { ["state"] = _state.DeepClone() });
                case Methods.Apply:
                    var values = request["params"]!["values"]!.AsObject();
                    if (RefuseLocked(values) is { } refusal) return refusal;
                    // Values named by hand take the place of a profile's: one on trial is untested again.
                    TakeOffTrialLocked();
                    var first = ApplyLocked(values);
                    return Ok(new JsonObject
                    {
                        ["state"] = _state.DeepClone(),
                        ["first_confirmed"] = new JsonArray(first.Select(id => (JsonNode)id).ToArray()),
                    });
                default:
                    var restored = _state["before"]?.DeepClone();
                    // The service reports the fans as handed to the driver: what it wrote, not what was there.
                    if (restored is JsonObject named && named.ContainsKey(FansKey)) named[FansKey] = new JsonObject { ["mode"] = "automatic" };
                    if (restored is not null)
                    {
                        TakeOffTrialLocked();
                        var incident = _state["last_incident"]?.DeepClone();
                        _state = NothingApplied(Gpu);
                        _state["last_incident"] = incident;
                        PutBackLocked(restored.AsObject());
                    }

                    return Ok(new JsonObject { ["state"] = _state.DeepClone(), ["restored"] = restored });
            }
        }
    }

    /// <summary>The control a field of a set of values belongs to: <c>power_limit_mw</c> is <c>power_limit</c>'s.</summary>
    private JsonObject? ControlOfLocked(string key)
    {
        if (key == FansKey) return FansControlLocked();
        if (key == VfKey) return VfControlLocked();
        var id = key == MemClockOffsetKey ? "mem_clock_offset" : key[..key.LastIndexOf('_')];
        return id == "gpu_temp_limit" ? _control : _limits.FirstOrDefault(c => c["id"]!.GetValue<string>() == id);
    }

    /// <summary>
    /// The service's refusal of <paramref name="values"/>, or null when it would apply them: a
    /// control it does not list, a value outside the range (up to the ceiling when one is above
    /// the factory maximum), or a value above the factory maximum without the override level.
    /// The memory clock offset has no ceiling, and a value of it that is not a whole multiple of
    /// its step is refused too.
    /// </summary>
    private JsonNode? RefuseLocked(JsonObject values)
    {
        foreach (var (key, node) in values)
        {
            if (ControlOfLocked(key) is not { } control || control["max"] is null)
            {
                return Refusal("not_available", $"{key} cannot be changed here");
            }

            if (key == FansKey)
            {
                if (RefuseFansLocked(control, node!, values) is { } fansRefusal) return fansRefusal;
                continue;
            }

            if (key == VfKey)
            {
                if (RefuseVfLocked(control, node!) is { } vfRefusal) return vfRefusal;
                continue;
            }

            var value = Long(node!);
            var max = Long(control["max"]!);
            var top = (control["ceiling"] is { } high ? Long(high) : (long?)null) is { } ceiling && ceiling > max ? ceiling : max;
            if (key == MemClockOffsetKey)
            {
                // The offset in the service's own sentences (gt-core, control.rs), in signed MHz.
                var min = Long(control["min"]!);
                if (value < min || value > max)
                {
                    return Refusal("out_of_range",
                        $"{Mhz(value)} is outside the {Mhz(min)} to {Mhz(max)} this GPU allows for the memory clock offset");
                }

                if (control["step"] is { } stepNode && Long(stepNode) is var step && step > 0 && value % step != 0)
                {
                    return Refusal("invalid_params",
                        $"{Mhz(value)} is not a whole multiple of {step / 1000} MHz, the step of the memory clock offset");
                }

                continue;
            }

            if (value < Long(control["min"]!) || value > top) return FakeService.Error("out_of_range");
            if (value > max && !OverrideLevel)
            {
                return Refusal(
                    "access_denied",
                    "nothing was applied: a limit above the factory maximum needs an elevated administrator");
            }
        }

        return null;
    }

    /// <summary>
    /// Applies <paramref name="values"/> on top of what is applied, as the service's journal does,
    /// and returns the ids of the controls confirmed for the first time.
    /// </summary>
    private List<string> ApplyLocked(JsonObject values)
    {
        var first = new List<string>();
        var wasApplied = _state["status"]!.GetValue<string>() == "applied";
        var applied = wasApplied ? _state["applied"]?.DeepClone().AsObject() ?? [] : [];
        // A revert always goes back to what was there before this app's first change.
        var before = wasApplied ? _state["before"]?.DeepClone().AsObject() ?? [] : [];
        foreach (var (key, node) in values)
        {
            var control = ControlOfLocked(key)!;
            if (control["state"]!.GetValue<string>() == "unverified") first.Add(control["id"]!.GetValue<string>());
            if (key == FansKey)
            {
                // The journal records what the fans held; a put back hands them to the driver all the same.
                if (!before.ContainsKey(key)) before[key] = control[FansKey]?["setting"]?.DeepClone() ?? new JsonObject { ["mode"] = "automatic" };
                applied[key] = node!.DeepClone();
                ApplyFansLocked(control, node!);
                continue;
            }

            if (key == VfKey)
            {
                // The journal records the offsets in force before; a put back writes them again.
                // What is applied is the points written, with the shape they were made from.
                if (!before.ContainsKey(key)) before[key] = control[VfKey]?["offsets"]?.DeepClone();
                applied[key] = ApplyVfLocked(control, node!).DeepClone();
                continue;
            }

            var value = Long(node!);
            if (!before.ContainsKey(key)) before[key] = control["current"]?.DeepClone();
            applied[key] = value;
            control["current"] = value;
            control["applied"] = value;
            control["state"] = "available";
            control["note"] = null;
        }

        var incident = _state["last_incident"]?.DeepClone();
        _state = FakeService.Example(Methods.Apply)["result"]!["state"]!.DeepClone().AsObject();
        _state["applied"] = applied;
        _state["before"] = before;
        _state["last_incident"] = incident;
        return first;
    }

    /// <summary>Writes <paramref name="before"/> back to the controls, which then hold nothing of this app's.</summary>
    private void PutBackLocked(JsonObject? before)
    {
        foreach (var control in _limits.Prepend(_control)) control["applied"] = null;
        HandFansBackLocked();
        PutVfBackLocked(before?[VfKey]);
        foreach (var (key, node) in before ?? [])
        {
            if (key is FansKey or VfKey) continue;
            if (ControlOfLocked(key) is { } control && node is not null) control["current"] = Long(node);
        }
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

    /// <summary>The field of the memory clock offset in a set of values.</summary>
    public const string MemClockOffsetKey = "memory_clock_offset_khz";

    /// <summary>A value of kHz in signed MHz, as the service writes it in its sentences.</summary>
    private static string Mhz(long khz) => VfShapes.OffsetText(khz);

    /// <summary>A whole number of a node, whether it was read from the wire or put there by a test.</summary>
    private static long Long(JsonNode node) => long.Parse(node.ToJsonString(), System.Globalization.CultureInfo.InvariantCulture);

    private static JsonNode Ok(JsonObject result) =>
        new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = result };
}
