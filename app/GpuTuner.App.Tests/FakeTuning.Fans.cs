using System.Text.Json.Nodes;

namespace GpuTuner.App.Tests;

/// <summary>
/// The fans of the fake service's first GPU: the control <c>fans</c> of the
/// <c>get_controls_fans</c> example, listed after the other controls once a test calls
/// <see cref="ServeFans"/> or <see cref="ServeFansExample"/>. An apply of <c>fans</c> is judged by
/// the service's rules as far as the window can see them, refused in the service's sentences
/// (gt-core's, as the slice A report gives them), and kept in the fans' part; a revert hands the
/// fans to the driver (automatic), as the service does whatever was there before.
/// </summary>
internal sealed partial class FakeTuning
{
    /// <summary>The field of the fans in a set of values, and the id of their control.</summary>
    public const string FansKey = "fans";

    /// <summary>The control <c>fans</c> of the <c>get_controls_fans</c> example, as it is there: fixed 60 % applied, two fans.</summary>
    public static JsonObject ExampleFans() =>
        FakeService.Example("get_controls_fans")["result"]!["controls"]![0]!.DeepClone().AsObject();

    /// <summary>
    /// Lists the fans after the other controls with nothing of this app's applied to them: both
    /// fans automatic (the driver's), and the card's range of the example, 30 to 100 %.
    /// </summary>
    public void ServeFans()
    {
        var control = ExampleFans();
        var fans = control[FansKey]!.AsObject();
        fans["setting"] = new JsonObject { ["mode"] = "automatic" };
        fans["applied"] = null;
        fans["commanded_percent"] = null;
        foreach (var fan in fans[FansKey]!.AsArray())
        {
            fan!["policy"] = "driver";
            fan["target_percent"] = null;
        }

        lock (_gate)
        {
            _limits.RemoveAll(c => c["id"]!.GetValue<string>() == FansKey);
            _limits.Add(control);
        }
    }

    /// <summary>
    /// Lists the fans exactly as the <c>get_controls_fans</c> example has them, and the tuning state
    /// the <c>apply_fans</c> example answers: fixed 60 % applied, automatic before.
    /// </summary>
    public void ServeFansExample()
    {
        lock (_gate)
        {
            _limits.RemoveAll(c => c["id"]!.GetValue<string>() == FansKey);
            _limits.Add(ExampleFans());
            _state = FakeService.Example("apply_fans")["result"]!["state"]!.DeepClone().AsObject();
        }
    }

    /// <summary>Changes the fans' part of the control (<c>guard_holds</c>, <c>not_given_back</c>, ...).</summary>
    public void FansPart(Action<JsonObject> change)
    {
        lock (_gate) change(FansControlLocked()![FansKey]!.AsObject());
    }

    /// <summary>
    /// Refuses <paramref name="setting"/> as the service would, in its sentence; null when it
    /// would apply it. The temperature limit a target is judged by is the one named in the same
    /// apply, else the one in force.
    /// </summary>
    private JsonNode? RefuseFansLocked(JsonObject control, JsonNode setting, JsonObject values)
    {
        if (control["state"]!.GetValue<string>() is "unavailable" or "read_only")
        {
            return Refusal("not_available", control["reason"]?.GetValue<string>() ?? "the fans cannot be changed here");
        }

        var min = Long(control["min"]!);
        var max = Long(control["max"]!);
        var limitC = (values[Limit] is { } named ? Long(named) : Long(_control["current"]!)) / 1000;
        switch (setting["mode"]?.GetValue<string>())
        {
            case "automatic" or "max":
                return null;
            case "fixed":
                var percent = Long(setting["percent"]!);
                return percent < min || percent > max
                    ? Refusal("out_of_range", $"a fixed speed of {percent} % is outside the {min} % to {max} % this GPU allows for its fans")
                    : null;
            case "target":
                var target = Long(setting["temp_mc"]!) / 1000;
                if (target < 40) return Refusal("out_of_range", $"a temperature target of {target} C is below 40 C");
                if (target > limitC - 10)
                {
                    return Refusal(
                        "out_of_range",
                        $"a temperature target of {target} C is above {limitC - 10} C: it must stay at least 10 C under the GPU temperature limit of {limitC} C");
                }

                return setting["floor_percent"] is { } floor && (Long(floor) < min || Long(floor) > max)
                    ? Refusal("out_of_range", $"a lowest speed of {Long(floor)} % is outside the {min} % to {max} % this GPU allows for its fans")
                    : null;
            case "curve":
                var points = setting["points"]!.AsArray();
                if (points.Count is < 2 or > 8) return Refusal("out_of_range", $"a fan curve needs 2 to 8 points, not {points.Count}");
                for (var i = 1; i < points.Count; i++)
                {
                    if (Long(points[i]!["temp_mc"]!) <= Long(points[i - 1]!["temp_mc"]!))
                    {
                        return Refusal("out_of_range", $"the temperatures of a fan curve must rise from point to point: point {i + 1} does not");
                    }

                    if (Long(points[i]!["percent"]!) < Long(points[i - 1]!["percent"]!))
                    {
                        return Refusal(
                            "out_of_range",
                            $"the speed of a fan curve may not fall as the temperature rises: point {i + 1} asks for " +
                            $"{Long(points[i]!["percent"]!)} %, below the {Long(points[i - 1]!["percent"]!)} % of point {i}");
                    }
                }

                return null;
            default:
                return Refusal("invalid_params", "unknown fan mode");
        }
    }

    /// <summary>The fans hold <paramref name="setting"/>, of this app's: what the service reads back after the write.</summary>
    private void ApplyFansLocked(JsonObject control, JsonNode setting)
    {
        var fans = control[FansKey]!.AsObject();
        var mode = setting["mode"]!.GetValue<string>();
        long? speed = mode switch
        {
            "fixed" => Long(setting["percent"]!),
            "max" => Long(control["max"]!),
            "target" => Long(control["max"]!),
            "curve" => Long(setting["points"]![0]!["percent"]!),
            _ => null,
        };
        fans["setting"] = speed is { } held && mode != "max" ? new JsonObject { ["mode"] = "fixed", ["percent"] = held } : setting.DeepClone();
        fans["applied"] = setting.DeepClone();
        fans["commanded_percent"] = mode == "automatic" ? null : speed;
        foreach (var fan in fans[FansKey]!.AsArray())
        {
            fan!["policy"] = mode == "automatic" ? "driver" : "manual";
            fan["target_percent"] = mode == "automatic" ? null : speed;
        }

        control["state"] = "available";
        control["note"] = null;
    }

    /// <summary>A put back hands the fans to the driver, whatever was there before.</summary>
    private void HandFansBackLocked()
    {
        if (FansControlLocked() is not { } control) return;
        var fans = control[FansKey]!.AsObject();
        fans["setting"] = new JsonObject { ["mode"] = "automatic" };
        fans["applied"] = null;
        fans["commanded_percent"] = null;
        fans["guard_holds"] = false;
        foreach (var fan in fans[FansKey]!.AsArray())
        {
            fan!["policy"] = "driver";
            fan["target_percent"] = null;
        }
    }

    private JsonObject? FansControlLocked() => _limits.FirstOrDefault(c => c["id"]!.GetValue<string>() == FansKey);
}
