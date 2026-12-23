using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The fake's tests of a tune: <c>get_test</c>, <c>cancel_test</c> and the <c>test</c> event over
/// one state a test stages. Unless <see cref="ServeTests"/> was called the fake is a service that
/// knows no tests, as every one before 2026-12-21.
/// </summary>
internal sealed partial class FakeTuning
{
    /// <summary>The versions of the first GPU's driver and firmware in the <c>get_system</c> example.</summary>
    public const string Driver = "566.14";

    public const string Firmware = "95.06.25.00.4A";

    private JsonObject? _tests;

    /// <summary>Knows tests from here on; none was run yet.</summary>
    public void ServeTests()
    {
        lock (_gate) _tests = new JsonObject { ["run"] = null, ["results"] = new JsonArray() };
    }

    /// <summary>A result as the wire has it, of the first GPU's driver and firmware.</summary>
    public static JsonObject Result(string outcome, string detail, long atUnixS, string driver = Driver, string firmware = Firmware) => new()
    {
        ["kind"] = "stability",
        ["outcome"] = outcome,
        ["detail"] = detail,
        ["at_unix_s"] = atUnixS,
        ["driver_version"] = driver,
        ["vbios_version"] = firmware,
        ["load_version"] = "0.1.0",
        ["figures"] = new JsonObject
        {
            ["lasted_s"] = 600,
            ["checks"] = 4251657520,
            ["memory_bytes"] = 12806520832,
            ["voltage_min_uv"] = 720000,
            ["voltage_max_uv"] = 940000,
            ["power_avg_mw"] = 130197,
            ["power_peak_mw"] = 150334,
            ["core_temp_peak_mc"] = 90000,
            ["hotspot_temp_peak_mc"] = 106000,
        },
    };

    /// <summary>
    /// A comparison that ran to its end, by default the first real one ("Test +30", 2026-12-21): no
    /// difference at full load, where the temperature limited both sides, and a higher top clock.
    /// </summary>
    public static JsonObject Compared(
        long atUnixS, (int Hundredths, bool Clear)? full = null, (int Hundredths, bool Clear)? narrow = null,
        long powerTuneMw = 138103, long coreTuneMc = 87375, bool settled = true, bool heat = true, (int Hundredths, bool Clear)? memory = null)
    {
        static JsonObject Of((int Hundredths, bool Clear) of) => new() { ["hundredths"] = of.Hundredths, ["clear"] = of.Clear };
        var result = Result("measured", "at full load no difference to the GPU's own settings was measured", atUnixS);
        result["kind"] = "comparison";
        result["comparison"] = new JsonObject
        {
            ["full"] = Of(full ?? (19, false)),
            ["narrow"] = Of(narrow ?? (135, true)),
            ["memory"] = Of(memory ?? (3, false)),
            ["power_own_mw"] = 142178,
            ["power_tune_mw"] = powerTuneMw,
            ["core_temp_own_mc"] = 87590,
            ["core_temp_tune_mc"] = coreTuneMc,
            ["warm_up_s"] = 210,
            ["settled"] = settled,
            ["heat_limited"] = heat,
        };
        return result;
    }

    /// <summary>A pass, ended at <paramref name="atUnixS"/>, with how its end was when that is known.</summary>
    public static JsonObject Pass(long atUnixS, string driver = Driver, string firmware = Firmware, JsonObject? ending = null)
    {
        var result = Result("passed", "every answer was right for 10 min", atUnixS, driver, firmware);
        if (ending is not null) result["figures"]!["ending"] = ending;
        return result;
    }

    /// <summary>
    /// The last two minutes of a stability test, by default of the development laptop's
    /// (2026-12-21): 140 W, held by the temperature.
    /// </summary>
    public static JsonObject Ending(
        long powerMw = 139_800, string? by = "thermal", long? raisedMw = null, bool? settled = true, bool battery = false) => new()
    {
        ["settled"] = settled,
        ["full_power_mw"] = powerMw,
        ["limited_by"] = by,
        ["raised_power_limit_mw"] = raisedMw,
        ["core_temp_mc"] = 84_500,
        ["hotspot_temp_mc"] = 97_300,
        ["memory_temp_mc"] = null,
        ["battery_helped"] = battery,
    };

    /// <summary>
    /// Records <paramref name="result"/>, as the service does when a test ends: of the first GPU's
    /// own settings, of <paramref name="values"/>, or of the stored profile named
    /// <paramref name="profile"/>, which then holds it too.
    /// </summary>
    public void Tested(JsonObject result, JsonObject? values = null, string? profile = null)
    {
        lock (_gate)
        {
            var stored = profile is null ? null : _profiles.Single(p => p["name"]!.GetValue<string>() == profile);
            if (stored is not null)
            {
                values = stored["values"]!.DeepClone().AsObject();
                var outcome = result["outcome"]!.GetValue<string>();
                if (outcome != "not_finished")
                {
                    // A comparison that found a wrong answer is kept as the stability test's.
                    var tests = stored["tests"] as JsonObject ?? [];
                    tests[outcome == "measured" ? "comparison" : "stability"] = result.DeepClone();
                    stored["tests"] = tests.DeepClone();
                    if (outcome != "measured") stored["can_apply_automatically"] = outcome == "passed";
                }
            }

            _tests!["run"] = null;
            _tests["results"]!.AsArray().Add(new JsonObject
            {
                ["gpu"] = Gpu,
                ["profile"] = stored?["id"]?.DeepClone(),
                ["values"] = values?.DeepClone(),
                ["result"] = result.DeepClone(),
            });
        }
    }

    /// <summary>A test under way for <paramref name="lastedS"/> seconds, on the first GPU or on <paramref name="gpu"/>.</summary>
    /// <remarks>
    /// A comparison runs its warm-up, or its piece <paramref name="piece"/>. A stability test goes on
    /// after ten minutes, for at most ten more.
    /// </remarks>
    public void TestRuns(long lastedS, string gpu = Gpu, bool stopping = false, string kind = "stability", int? piece = null)
    {
        lock (_gate)
        {
            var seconds = kind == "stability" ? 1200 : 460;
            var due = kind == "stability" && lastedS < 600 ? 600 : seconds;
            _tests!["run"] = new JsonObject
            {
                ["id"] = 7,
                ["gpu"] = gpu,
                ["kind"] = kind,
                ["profile"] = null,
                ["values"] = null,
                ["started_at_unix_s"] = 1762790401,
                ["seconds"] = seconds,
                ["lasted_s"] = lastedS,
                ["left_s"] = piece is { } at ? (9 - at) * 18 : due - lastedS,
                ["at_most"] = piece is null && due == seconds,
                ["phase"] = "heavy",
                ["checks"] = 1550000000,
                ["stopping"] = stopping,
            };
            if (piece is { } number) _tests["run"]!["piece"] = number;
        }
    }

    /// <summary>The test under way is gone, and nothing is kept of it: the user stopped it.</summary>
    public void TestStopped()
    {
        lock (_gate) _tests!["run"] = null;
    }

    /// <summary>The <c>test</c> event the service would push for the state as it is.</summary>
    public JsonNode TestEvent()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.TestEvent,
                ["data"] = new JsonObject { ["state"] = _tests!.DeepClone() },
            };
        }
    }

    private JsonNode AnswerAboutTestsLocked(string method)
    {
        if (_tests is null) return FakeService.Error("unknown_method");
        if (method == Methods.CancelTest)
        {
            if (_tests["run"] is not JsonObject run) return FakeService.Error("not_available");
            run["stopping"] = true;
        }

        return Ok(new JsonObject { ["state"] = _tests.DeepClone() });
    }
}
