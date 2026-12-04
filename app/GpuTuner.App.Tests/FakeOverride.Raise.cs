using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The fake's answers for the raise the Limits page begins (RaiseSequenceTests): with
/// <see cref="Auto"/> on, plan_override plans what a request asks for with the blockers a real
/// service would name (no proof passed, the switch off, a soft limit not acknowledged), and
/// apply_override, remove_override and each reload carry the state on as the service does: the
/// proof written, on trial, removed, back to <c>none</c> with the proof passed; ceilings written,
/// on trial. Memory only; nothing is written anywhere.
/// </summary>
internal sealed partial class FakeOverride
{
    /// <summary>When the fake carries the state on by itself; off, every test stages its own.</summary>
    public bool Auto { get; set; }

    /// <summary>The soft limits plan_override names for ceilings, in the service's words: (wire id, sentence).</summary>
    public List<(string Id, string Text)> PlanWarnings { get; } = [];

    /// <summary>Other blockers plan_override names for ceilings: (wire id, sentence).</summary>
    public List<(string Id, string Text)> PlanBlockers { get; } = [];

    /// <summary>The seconds Keep must wait after a raise's reload; null: none.</summary>
    public long? KeepWaitS { get; set; }

    /// <summary>
    /// A clean first GPU for a raise: the get_override example without another program's values,
    /// its map's factory maximums made the development laptop's (175 W, 189 A, 12.434 A) so that
    /// they agree with the controls of <see cref="RaiseSequenceTests.Laptop"/>.
    /// </summary>
    public static JsonObject Clean(bool proofPassed = false)
    {
        var state = Example(Methods.GetOverride);
        state["key_values"] = new JsonArray();
        state["image_read"] = new JsonObject { ["possible"] = true, ["reason"] = null };
        state["map"]!["key_effect"] = "no_values";
        foreach (var policy in state["map"]!["policies"]!.AsArray())
        {
            var factory = policy!["role"]!.GetValue<string>() switch
            {
                "total_board_power" => RaiseSequenceTests.PowerFactory,
                "core_rail" => RaiseSequenceTests.CoreFactory,
                "board_input_current" => RaiseSequenceTests.InputFactory,
                _ => (long?)null,
            };
            if (factory is not { } value) continue;
            policy["max"]!["factory"] = value;
            policy["max"]!["confirmed"] = true;
            if (policy["default"]?["factory"]?.GetValue<long>() > value) policy["default"]!["factory"] = value;
        }

        if (proofPassed) state["proof"] = ProofPassed();
        return state;
    }

    /// <summary>The proof of this app's in the state named, on the clean laptop; the proof record passed unless said.</summary>
    public static JsonObject ProofIn(string status, bool passed = true)
    {
        var state = Clean(proofPassed: passed && status != "written");
        state["status"] = status;
        var values = ValuesFor(state, ProofPowerMw, null, null);
        state["own"] = new JsonObject
        {
            ["proof"] = true, ["values"] = values, ["written_at_unix_s"] = 1763467200, ["restart_needed"] = status == "written",
        };
        state["key_values"] = KeyValuesOf(values);
        return state;
    }

    /// <summary>The clean laptop with nothing of this app's in the driver's settings, in the status named.</summary>
    public static JsonObject ClosedIn(string status, bool proofPassed = true)
    {
        var state = Clean(proofPassed);
        state["status"] = status;
        return state;
    }

    /// <summary>The proof's value: one watt below the factory power maximum.</summary>
    public const long ProofPowerMw = RaiseSequenceTests.PowerFactory - 1000;

    public static JsonObject ProofPassed() => new()
    {
        ["passed"] = true,
        ["at_unix_s"] = 1763470920,
        ["text"] = "The check after the driver loaded passed: the maximum of policy 2 (total board power) reads 174.0 W, as written (175.0 W in the firmware).",
    };

    /// <summary>A raise of this app's in force: <paramref name="status"/> with the given maximums (null leaves one out).</summary>
    public static JsonObject Raised(string status, long? powerMw, long? coreMa = null, long? inputMa = null, long? keepWaitS = null)
    {
        var state = Clean(proofPassed: true);
        state["status"] = status;
        var values = ValuesFor(state, powerMw, coreMa, inputMa);
        state["own"] = new JsonObject
        {
            ["proof"] = false, ["values"] = values, ["written_at_unix_s"] = 1763553600, ["restart_needed"] = false,
        };
        state["key_values"] = KeyValuesOf(values);
        state["check"] = new JsonObject { ["at_unix_s"] = 1763557320, ["passed"] = true, ["text"] = "The check after the driver loaded passed." };
        if (keepWaitS is { } wait) state["keep_possible_in_s"] = wait;
        return state;
    }

    private static readonly (string Field, string Role, string Unit, string Name)[] Ceilings =
    [
        ("power_ceiling_mw", "total_board_power", "milliwatt", "romOverride00"),
        ("core_rail_ceiling_ma", "core_rail", "milliampere", "romOverride01"),
        ("input_current_ceiling_ma", "board_input_current", "milliampere", "romOverride02"),
    ];

    private static JsonArray ValuesFor(JsonObject state, long? powerMw, long? coreMa, long? inputMa)
    {
        var values = new JsonArray();
        var asked = new[] { powerMw, coreMa, inputMa };
        for (var i = 0; i < Ceilings.Length; i++)
        {
            if (asked[i] is not { } value) continue;
            var (_, role, unit, name) = Ceilings[i];
            var policy = (state["map"]?["policies"]?.AsArray() ?? []).FirstOrDefault(p => p!["role"]!.GetValue<string>() == role);
            values.Add(new JsonObject
            {
                ["name"] = name,
                ["data_hex"] = "950625004a00",
                ["touches"] = new JsonObject
                {
                    ["policy"] = policy?["index"]?.GetValue<long>() ?? i,
                    ["role"] = role,
                    ["unit"] = unit,
                    ["field"] = "maximum",
                    ["factory"] = policy?["max"]?["factory"]?.GetValue<long>() ?? 0,
                },
                ["value"] = value,
            });
        }

        return values;
    }

    private static JsonArray KeyValuesOf(JsonArray values) => new(values.Select(v => (JsonNode)new JsonObject
    {
        ["name"] = v!["name"]!.DeepClone(),
        ["data_hex"] = v["data_hex"]!.DeepClone(),
        ["record"] = new JsonObject
        {
            ["version_hex"] = null,
            ["offset"] = 566260,
            ["value"] = v["value"]!.DeepClone(),
        },
        ["own"] = true,
        ["touches"] = v["touches"]!.DeepClone(),
    }).ToArray());

    private static bool ProofHasPassed(JsonObject state) => state["proof"]?["passed"]?.GetValue<bool>() == true;

    /// <summary>The answer of <paramref name="method"/> in <see cref="Auto"/>; null for the fake's ordinary one. With the gate held.</summary>
    private JsonNode? AutoAnswerLocked(string method, JsonNode request)
    {
        switch (method)
        {
            case Methods.PlanOverride:
                return Ok(new JsonObject { ["plan"] = PlanLocked(request["params"]!["request"]!) });
            case Methods.ApplyOverride:
            {
                var asked = request["params"]!["request"]!;
                var plan = PlanLocked(asked);
                if (plan["blockers"]!.AsArray().FirstOrDefault() is { } blocker)
                {
                    var code = blocker["id"]!.GetValue<string>() == "unacknowledged_warning" ? "unacknowledged_warning" : "invalid_params";
                    return Refusal(code, blocker["text"]!.GetValue<string>());
                }

                var state = _state.DeepClone().AsObject();
                state["status"] = "written";
                state.Remove("keep_possible_in_s");
                var values = plan["values"]!.DeepClone().AsArray();
                state["own"] = new JsonObject
                {
                    ["proof"] = asked["proof"]!.GetValue<bool>(), ["values"] = values,
                    ["written_at_unix_s"] = 1763467200, ["restart_needed"] = true,
                };
                state["key_values"] = KeyValuesOf(values);
                _state = state;
                return Ok(new JsonObject { ["state"] = _state.DeepClone() });
            }

            case Methods.RemoveOverride:
            {
                var state = _state.DeepClone().AsObject();
                var status = state["status"]!.GetValue<string>();
                state["status"] = status is "on_trial" or "kept" ? "removal_pending" : "none";
                state["own"] = null;
                state["key_values"] = new JsonArray();
                state.Remove("keep_possible_in_s");
                _state = state;
                return Ok(new JsonObject { ["state"] = _state.DeepClone(), ["left"] = new JsonArray() });
            }

            default:
                return null;
        }
    }

    /// <summary>The plan for <paramref name="asked"/> as the state stands. With the gate held.</summary>
    private JsonObject PlanLocked(JsonNode asked)
    {
        var proof = asked["proof"]?.GetValue<bool>() == true;
        var blockers = new JsonArray();
        var warnings = new JsonArray();
        JsonArray values;
        if (proof)
        {
            values = ValuesFor(_state, ProofPowerMw, null, null);
        }
        else
        {
            values = ValuesFor(
                _state, asked["power_ceiling_mw"]?.GetValue<long>(), asked["core_rail_ceiling_ma"]?.GetValue<long>(),
                asked["input_current_ceiling_ma"]?.GetValue<long>());
            var acknowledged = (asked["acknowledged"]?.AsArray() ?? []).Select(a => a!.GetValue<string>()).ToHashSet();
            foreach (var (id, text) in PlanBlockers) blockers.Add(new JsonObject { ["id"] = id, ["text"] = text });
            if (!ProofHasPassed(_state))
            {
                blockers.Add(new JsonObject { ["id"] = "proof_needed", ["text"] = "no proof has passed on this GPU model, firmware version and driver yet" });
            }

            if (!_allow)
            {
                blockers.Add(new JsonObject { ["id"] = "unvalidated_not_allowed", ["text"] = "raising a ceiling needs \"allow unvalidated overrides\" switched on for this machine" });
            }

            foreach (var (id, text) in PlanWarnings)
            {
                var ok = acknowledged.Contains(id);
                warnings.Add(new JsonObject { ["id"] = id, ["text"] = text, ["acknowledged"] = ok });
                if (!ok) blockers.Add(new JsonObject { ["id"] = "unacknowledged_warning", ["text"] = $"the request does not acknowledge the warning {id}" });
            }
        }

        return new JsonObject
        {
            ["gpu"] = Gpu, ["proof"] = proof, ["values"] = values, ["warnings"] = warnings, ["blockers"] = blockers,
        };
    }

    /// <summary>What a reload asked for now comes to, as the service would carry it on. With the gate held.</summary>
    private JsonObject? AutoOutcomeLocked()
    {
        var state = _state.DeepClone().AsObject();
        state.Remove("reload_begun_at_unix_s");
        switch (state["status"]!.GetValue<string>())
        {
            case "written":
                state["status"] = "on_trial";
                state["own"]!["restart_needed"] = false;
                if (state["own"]!["proof"]!.GetValue<bool>()) state["proof"] = ProofPassed();
                else if (KeepWaitS is { } wait) state["keep_possible_in_s"] = wait;
                state["check"] = new JsonObject { ["at_unix_s"] = 1763557320, ["passed"] = true, ["text"] = "The check after the driver loaded passed." };
                return state;
            case "removal_pending":
                state["status"] = "none";
                return state;
            default:
                return null;
        }
    }

    /// <summary>The first GPU's state as it stands now.</summary>
    public JsonObject Current()
    {
        lock (_gate) return _state.DeepClone().AsObject();
    }
}
