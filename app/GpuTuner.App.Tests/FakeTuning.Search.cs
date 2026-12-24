using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The fake's auto-tuner: <c>get_search</c>, <c>cancel_search</c>, <c>discard_search</c> and the
/// <c>search</c> event over one state a test stages. Unless <see cref="ServeSearch"/> was called the
/// fake is a service that knows none.
/// </summary>
internal sealed partial class FakeTuning
{
    /// <summary>The name of the profile the service makes of what a search found.</summary>
    public const string AutoTuned = "Auto-tuned";

    /// <summary>The same for a search for less power.</summary>
    public const string AutoTunedQuiet = "Auto-tuned quiet";

    /// <summary>The same for a search for the memory clock.</summary>
    public const string AutoTunedMemory = "Auto-tuned memory";

    private JsonObject? _search;

    /// <summary>The whole curve raised by <paramref name="offsetKhz"/>, as a search tries it, with the limits one for less power gives it.</summary>
    public static JsonObject Raised(long offsetKhz, long? limitUv = null, long? powerLimitMw = null)
    {
        var values = new JsonObject
        {
            [VfKey] = JsonSerializer.SerializeToNode(VfSetting.OfShape(new VfShapeSetting(offsetKhz, limitUv)), JsonOptions.Wire),
        };
        if (powerLimitMw is { } limit) values["power_limit_mw"] = limit;
        return values;
    }

    /// <summary>The memory clock raised by <paramref name="offsetKhz"/>, as a search for it tries it.</summary>
    public static JsonObject MemoryRaised(long offsetKhz) => new() { [MemClockOffsetKey] = offsetKhz };

    /// <summary>Knows searches from here on; none was run yet.</summary>
    public void ServeSearch()
    {
        lock (_gate) _search = new JsonObject { ["run"] = null, ["left"] = null, ["last"] = null };
    }

    /// <summary>
    /// A search under way at <paramref name="stage"/>, on the first GPU or on <paramref name="gpu"/>,
    /// which has gone on for <paramref name="lastedS"/> seconds at <paramref name="now"/>.
    /// </summary>
    public void SearchRuns(
        long now, string stage, long offsetKhz, long? heldKhz, long lastedS, long leftS, string gpu = Gpu, bool stopping = false,
        string goal = "faster", long? powerLimitMw = null, int? memoryGain = null)
    {
        lock (_gate)
        {
            var run = new JsonObject
            {
                ["id"] = 9,
                ["gpu"] = gpu,
                ["goal"] = goal,
                ["stage"] = stage,
                ["offset_khz"] = offsetKhz,
                ["held_khz"] = heldKhz,
                ["failures"] = new JsonArray(),
                ["started_at_unix_s"] = now - lastedS,
                ["left_s"] = leftS,
                ["stopping"] = stopping,
            };
            if (powerLimitMw is { } limit) run["power_limit_mw"] = limit;
            if (memoryGain is { } gain) run["memory_gain_hundredths"] = gain;
            _search!["run"] = run;
            _search["left"] = null;
        }
    }

    /// <summary>
    /// What the service has when the machine went down under a search at <paramref name="offsetKhz"/>, or the
    /// user <paramref name="stopped"/> it there.
    /// </summary>
    public void SearchWasCutShort(long offsetKhz, string goal = "faster", bool stopped = false)
    {
        lock (_gate)
        {
            _search!["run"] = null;
            _search["left"] = new JsonObject { ["gpu"] = Gpu, ["goal"] = goal, ["offset_khz"] = offsetKhz, ["stopped"] = stopped };
        }
    }

    /// <summary>The search ended with nothing found; a user's own stop leaves no result (null).</summary>
    public void SearchEnded(long atUnixS, string? outcome, string detail = "", string goal = "faster")
    {
        lock (_gate)
        {
            _search!["run"] = null;
            _search["last"] = outcome is null ? null : SearchResultOf(atUnixS, outcome, detail, goal);
        }
    }

    /// <summary>
    /// The search found <paramref name="offsetKhz"/>: a profile holds it, tested and compared, which
    /// is applied and on trial. With <paramref name="failedBefore"/>, that value had failed ten hours
    /// before. Returns the profile's id.
    /// </summary>
    public string SearchFound(long now, long offsetKhz, long? failedBefore = null, bool compared = true) =>
        Found(now, AutoTuned, offsetKhz, Raised(offsetKhz), compared ? Compared(now - 5, (232, false), (655, true), 128_300, 87_000) : null, "faster", failedBefore);

    /// <summary>The same of a search for less power: as fast as before, with a voltage limit and a power limit.</summary>
    public string QuietFound(long now, long offsetKhz, long powerMw, bool compared = true) =>
        Found(now, AutoTunedQuiet, offsetKhz, Raised(offsetKhz, 905_000, powerMw), compared ? Compared(now - 1300, (20, false), (10, false), powerMw, 84_000) : null, "quieter");

    /// <summary>The same of a search for the memory clock.</summary>
    public string MemoryFound(long now, long offsetKhz, long? failedBefore = null) =>
        Found(now, AutoTunedMemory, offsetKhz, MemoryRaised(offsetKhz),
            Compared(now - 5, (-42, true), (6, false), 142_300, 87_600, memory: (546, true)), "memory", failedBefore);

    private string Found(
        long now, string name, long offsetKhz, JsonObject values, JsonObject? comparison, string goal, long? failedBefore = null)
    {
        var id = AddProfile(name, values);
        if (_tests is not null)
        {
            Tested(Pass(now - 400), profile: name);
            if (comparison is not null) Tested(comparison, profile: name);
        }

        ApplyProfileElsewhere(name);
        lock (_gate)
        {
            _state["applied_at_unix_s"] = now - 1300;
            var last = SearchResultOf(now, "found", "it held for 20 min", goal);
            last["offset_khz"] = offsetKhz;
            last["profile"] = id;
            if (failedBefore is { } lower)
            {
                last["failed_before"] = new JsonObject { ["offset_khz"] = lower, ["after_s"] = 511, ["at_unix_s"] = now - (10 * 3600) };
            }

            _search!["run"] = null;
            _search["last"] = last;
        }

        return id;
    }

    private static JsonObject SearchResultOf(long atUnixS, string outcome, string detail, string goal) => new()
    {
        ["gpu"] = Gpu,
        ["goal"] = goal,
        ["outcome"] = outcome,
        ["detail"] = detail,
        ["at_unix_s"] = atUnixS,
        ["offset_khz"] = null,
        ["profile"] = null,
        ["failures"] = new JsonArray(),
    };

    /// <summary>The <c>search</c> event the service would push for the state as it is.</summary>
    public JsonNode SearchEvent()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.SearchEvent,
                ["data"] = new JsonObject { ["state"] = _search!.DeepClone() },
            };
        }
    }

    private JsonNode AnswerAboutSearchLocked(string method)
    {
        if (_search is null) return FakeService.Error("unknown_method");
        if (method == Methods.CancelSearch)
        {
            if (_search["run"] is not JsonObject run) return FakeService.Error("not_available");
            run["stopping"] = true;
        }

        if (method == Methods.DiscardSearch) _search["left"] = null;
        return Ok(new JsonObject { ["state"] = _search.DeepClone() });
    }
}
