using System.Globalization;
using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The V/F curve of the fake service's first GPU: the control <c>vf_curve</c> of the
/// <c>get_controls_vf_curve</c> example, listed second, after the temperature limit, as the service
/// lists it, once a test calls <see cref="ServeVfCurve"/> (with the development laptop's real
/// curve, its step and its range) or <see cref="ServeVfExample"/> (the example as it is). An apply
/// of <c>vf_curve</c> is judged by the service's rules as far as the window can see them (P63-A:
/// points or a shape, never both; a shape made into offsets from the curve as it is listed, with
/// the window's port of the shapes, which VfShapeTests hold to the Rust cases; every offset on the
/// control's step and in its range; a curve that does not fall), refused in the service's sentences
/// (gt-core's), and kept in the curve's part as the service reports what is applied: the points
/// written, with the shape they were made from. A revert writes back the offsets from before.
/// </summary>
internal sealed partial class FakeTuning
{
    /// <summary>The field of the V/F curve in a set of values, and the id of its control.</summary>
    public const string VfKey = "vf_curve";

    /// <summary>The step of the development laptop's curve, in kHz, as the service finds it.</summary>
    public const long LaptopStepKhz = 15000;

    /// <summary>
    /// The development laptop's real curve, the 127 points of local/analysis/vf/read.txt: index,
    /// voltage in uV, frequency in kHz; every offset 0, the first point fixed. The same list as
    /// GpuTuner.Ipc.Tests' VfShapeTests.RealCurve.
    /// </summary>
    internal static readonly long[][] RealCurve =
    [
        [0, 450000, 210000], [1, 460000, 210000], [2, 465000, 210000], [3, 470000, 255000], [4, 475000, 285000],
        [5, 485000, 330000], [6, 490000, 375000], [7, 495000, 420000], [8, 500000, 450000], [9, 510000, 495000],
        [10, 515000, 525000], [11, 520000, 570000], [12, 525000, 615000], [13, 535000, 645000], [14, 540000, 690000],
        [15, 545000, 720000], [16, 550000, 750000], [17, 560000, 795000], [18, 565000, 825000], [19, 570000, 870000],
        [20, 575000, 900000], [21, 585000, 945000], [22, 590000, 975000], [23, 595000, 1005000], [24, 600000, 1050000],
        [25, 610000, 1080000], [26, 615000, 1110000], [27, 620000, 1140000], [28, 625000, 1170000], [29, 635000, 1215000],
        [30, 640000, 1245000], [31, 645000, 1275000], [32, 650000, 1305000], [33, 660000, 1335000], [34, 665000, 1365000],
        [35, 670000, 1395000], [36, 675000, 1425000], [37, 685000, 1455000], [38, 690000, 1470000], [39, 695000, 1500000],
        [40, 700000, 1530000], [41, 710000, 1545000], [42, 715000, 1575000], [43, 720000, 1605000], [44, 725000, 1620000],
        [45, 735000, 1650000], [46, 740000, 1665000], [47, 745000, 1695000], [48, 750000, 1710000], [49, 760000, 1725000],
        [50, 765000, 1755000], [51, 770000, 1770000], [52, 775000, 1800000], [53, 785000, 1815000], [54, 790000, 1830000],
        [55, 795000, 1860000], [56, 800000, 1890000], [57, 810000, 1920000], [58, 815000, 1935000], [59, 820000, 1965000],
        [60, 825000, 1995000], [61, 835000, 2010000], [62, 840000, 2040000], [63, 845000, 2055000], [64, 850000, 2085000],
        [65, 860000, 2100000], [66, 865000, 2130000], [67, 870000, 2145000], [68, 875000, 2160000], [69, 885000, 2190000],
        [70, 890000, 2205000], [71, 895000, 2220000], [72, 900000, 2250000], [73, 910000, 2265000], [74, 915000, 2280000],
        [75, 920000, 2295000], [76, 925000, 2310000], [77, 935000, 2340000], [78, 940000, 2355000], [79, 945000, 2370000],
        [80, 950000, 2400000], [81, 960000, 2415000], [82, 965000, 2430000], [83, 970000, 2445000], [84, 975000, 2445000],
        [85, 985000, 2460000], [86, 990000, 2475000], [87, 995000, 2490000], [88, 1000000, 2505000], [89, 1010000, 2505000],
        [90, 1015000, 2520000], [91, 1020000, 2535000], [92, 1025000, 2535000], [93, 1035000, 2550000], [94, 1040000, 2550000],
        [95, 1045000, 2565000], [96, 1050000, 2565000], [97, 1060000, 2580000], [98, 1065000, 2580000], [99, 1070000, 2580000],
        [100, 1075000, 2595000], [101, 1085000, 2595000], [102, 1090000, 2595000], [103, 1095000, 2595000], [104, 1100000, 2595000],
        [105, 1110000, 2595000], [106, 1115000, 2595000], [107, 1120000, 2595000], [108, 1125000, 2595000], [109, 1135000, 2595000],
        [110, 1140000, 2595000], [111, 1145000, 2595000], [112, 1150000, 2595000], [113, 1160000, 2595000], [114, 1165000, 2595000],
        [115, 1170000, 2595000], [116, 1175000, 2595000], [117, 1185000, 2595000], [118, 1190000, 2595000], [119, 1195000, 2595000],
        [120, 1200000, 2595000], [121, 1210000, 2595000], [122, 1215000, 2595000], [123, 1220000, 2595000], [124, 1225000, 2595000],
        [125, 1235000, 2595000], [126, 1240000, 2595000],
    ];

    /// <summary>The control <c>vf_curve</c> of the <c>get_controls_vf_curve</c> example, as it is there: +45 MHz applied on four points.</summary>
    public static JsonObject ExampleVfCurve() =>
        FakeService.Example("get_controls_vf_curve")["result"]!["controls"]![0]!.DeepClone().AsObject();

    /// <summary>A set of offsets for every changeable point of the real curve, each <paramref name="offsetKhz"/> unless <paramref name="at"/> says otherwise.</summary>
    public static JsonObject RealOffsets(long offsetKhz = 0, Func<long, long, long>? at = null) => new()
    {
        ["points"] = new JsonArray(RealCurve.Where(p => p[0] != 0)
            .Select(p => (JsonNode)new JsonObject { ["index"] = p[0], ["offset_khz"] = at?.Invoke(p[0], offsetKhz) ?? offsetKhz })
            .ToArray()),
    };

    /// <summary>
    /// Lists the V/F curve second, after the temperature limit, with the laptop's real curve, every
    /// offset 0 and nothing of this app's applied, and the step <paramref name="stepKhz"/> with
    /// NVML's -1000 to +1000 MHz brought inward to it, as the service lists them: on the laptop 15
    /// MHz and -990 to +990 MHz; with a step of 1 MHz the whole range. <paramref name="change"/> may
    /// change the control before it is listed.
    /// </summary>
    public void ServeVfCurve(Action<JsonObject>? change = null, long stepKhz = LaptopStepKhz)
    {
        var control = ExampleVfCurve();
        control["step"] = stepKhz;
        control["min"] = -VfShapes.OffsetInSteps(1000000, stepKhz);
        control["max"] = VfShapes.OffsetInSteps(1000000, stepKhz);
        var part = control[VfKey]!.AsObject();
        part["offsets"] = RealOffsets();
        part["applied"] = null;
        part["points"] = new JsonArray(RealCurve.Select(p => (JsonNode)new JsonObject
        {
            ["index"] = p[0],
            ["voltage_uv"] = p[1],
            ["frequency_khz"] = p[2],
            ["offset_khz"] = p[0] == 0 ? null : 0,
            ["editable"] = p[0] != 0,
        }).ToArray());
        change?.Invoke(control);
        lock (_gate)
        {
            _limits.RemoveAll(c => c["id"]!.GetValue<string>() == VfKey);
            _limits.Insert(0, control);
        }
    }

    /// <summary>
    /// Lists the V/F curve exactly as the <c>get_controls_vf_curve</c> example has it, and the
    /// tuning state the <c>apply_vf_curve</c> example answers: +45 MHz applied on its four points.
    /// With <paramref name="shape"/>, the <c>_shape</c> examples instead: +45 MHz with a voltage
    /// limit of 470 mV, applied from that shape.
    /// </summary>
    public void ServeVfExample(bool shape = false)
    {
        var suffix = shape ? "_shape" : string.Empty;
        lock (_gate)
        {
            _limits.RemoveAll(c => c["id"]!.GetValue<string>() == VfKey);
            _limits.Insert(0, FakeService.Example("get_controls_vf_curve" + suffix)["result"]!["controls"]![0]!.DeepClone().AsObject());
            _state = FakeService.Example("apply_vf_curve" + suffix)["result"]!["state"]!.DeepClone().AsObject();
        }
    }

    /// <summary>Changes the curve's part of the control (<c>offsets</c>, <c>applied</c>, ...).</summary>
    public void VfPart(Action<JsonObject> change)
    {
        lock (_gate) change(VfControlLocked()![VfKey]!.AsObject());
    }

    /// <summary>
    /// Stages offsets another program set: the curve holds <paramref name="offsets"/>
    /// (<c>{"points":[...]}</c>), as read, and nothing of this app's is applied to it.
    /// </summary>
    public void SetVfElsewhere(JsonObject offsets)
    {
        lock (_gate)
        {
            var control = VfControlLocked()!;
            SetOffsetsLocked(control, offsets);
            control[VfKey]!["applied"] = null;
        }
    }

    /// <summary>
    /// Stages the GPU's own curve moving under the offsets in force (as the development laptop's
    /// did from one day to the next): every point's own frequency moves by what
    /// <paramref name="shift"/> gives for its voltage in uV; the offsets in force and what is
    /// applied stay as they are.
    /// </summary>
    public void ShiftOwnVf(Func<long, long> shift)
    {
        lock (_gate)
        {
            foreach (var point in VfControlLocked()![VfKey]!["points"]!.AsArray())
            {
                point!["frequency_khz"] = Long(point["frequency_khz"]!) + shift(Long(point["voltage_uv"]!));
            }
        }
    }

    /// <summary>The control's curve as the client reads it, for the window's port of the shapes.</summary>
    private static List<VfPointNow> CurveOf(JsonObject control) =>
        control[VfKey]!["points"]!.Deserialize<List<VfPointNow>>(JsonOptions.Wire)!;

    private static long StepOf(JsonObject control) => control["step"] is { } step && Long(step) > 0 ? Long(step) : 1000;

    /// <summary>
    /// What an apply of the setting <paramref name="setting"/> writes, as the service reports it
    /// applied: points as they are; a shape made into offsets from the curve as it is listed, with
    /// the shape beside them (its limit the voltage of the point taken, none at the top). Null when
    /// a shape cannot be made, with <paramref name="refusal"/> the service's answer.
    /// </summary>
    private static JsonObject? MadeVf(JsonObject control, JsonNode setting, out JsonNode? refusal)
    {
        refusal = null;
        var asked = setting.Deserialize<VfSetting>(JsonOptions.Wire)!;
        if (asked.IsBoth)
        {
            refusal = Refusal("out_of_range",
                "a V/F curve is asked for either as points or as a shape, and this one names both; send one of them");
            return null;
        }

        if (asked.Points is null && asked.Shape is null)
        {
            refusal = Refusal("invalid_params", "a V/F curve setting names its points (\"points\") or a shape (\"shape\")");
            return null;
        }

        if (asked.Shape is not { } shape) return setting.DeepClone().AsObject();
        try
        {
            return JsonSerializer.SerializeToNode(VfShapes.MakeShape(CurveOf(control), shape, StepOf(control)), JsonOptions.Wire)!.AsObject();
        }
        catch (VfShapeException e)
        {
            refusal = Refusal("out_of_range", $"the V/F curve cannot be set to {shape.Text()}: {e.Message}");
            return null;
        }
    }

    /// <summary>
    /// Refuses the setting <paramref name="setting"/> as the service would, in its sentence; null
    /// when it would apply it: points or a shape, not both; a shape that can be made from the
    /// curve; then every changeable point once each and in order, each offset on the control's
    /// step and inside the range, and a curve that does not fall among the changeable points.
    /// </summary>
    private static JsonNode? RefuseVfLocked(JsonObject control, JsonNode setting)
    {
        if (control["state"]!.GetValue<string>() is "unavailable" or "read_only")
        {
            return Refusal("not_available",
                control["reason"]?.GetValue<string>() ?? control["note"]?.GetValue<string>() ?? "the V/F curve cannot be changed here");
        }

        if (MadeVf(control, setting, out var refusal) is not { } offsets) return refusal;
        var points = control[VfKey]!["points"]!.AsArray().Where(p => p!["editable"]!.GetValue<bool>()).ToList();
        var named = offsets["points"]!.AsArray();
        var step = StepOf(control);
        if (named.Count != points.Count || named.Zip(points).Any(pair => Long(pair.First!["index"]!) != Long(pair.Second!["index"]!)))
        {
            return Refusal("out_of_range",
                $"a V/F curve names every point of this GPU's curve that can be changed, once each and in order " +
                $"({points.Count} points, {Long(points[0]!["index"]!)} to {Long(points[^1]!["index"]!)}); this one names {named.Count} points");
        }

        var min = Long(control["min"]!);
        var max = Long(control["max"]!);
        for (var i = 0; i < points.Count; i++)
        {
            var offset = Long(named[i]!["offset_khz"]!);
            var index = Long(points[i]!["index"]!);
            var mv = Mv(points[i]!);
            if (!VfShapes.IsOnStep(offset, step))
            {
                var under = VfShapes.OffsetInSteps(offset, step);
                return Refusal("out_of_range",
                    $"the V/F curve moves in steps of {Plain(step)} on this GPU: the offset of point {index} ({mv}), {Mhz(offset)}, " +
                    $"is not one (the nearest are {Mhz(under)} and {Mhz(under + step)})");
            }

            if (offset < min || offset > max)
            {
                return Refusal("out_of_range",
                    $"the offset of point {index} ({mv}), {Mhz(offset)}, is outside the {Mhz(min)} to {Mhz(max)} this GPU allows for the V/F curve");
            }

            if (i == 0) continue;
            var now = Long(points[i]!["frequency_khz"]!) + offset;
            var before = Long(points[i - 1]!["frequency_khz"]!) + Long(named[i - 1]!["offset_khz"]!);
            if (now < before)
            {
                return Refusal("out_of_range",
                    $"the V/F curve may not fall: point {index} ({mv}) would run at {Plain(now)}, below the {Plain(before)} " +
                    $"of point {Long(points[i - 1]!["index"]!)} ({Mv(points[i - 1]!)})");
            }
        }

        return null;
    }

    /// <summary>
    /// The curve holds what an apply of <paramref name="setting"/> writes, of this app's: what the
    /// service reads back after the write. Returns what is applied: the points written, with the
    /// shape they were made from where there was one.
    /// </summary>
    private static JsonObject ApplyVfLocked(JsonObject control, JsonNode setting)
    {
        var made = MadeVf(control, setting, out _)!;
        SetOffsetsLocked(control, made);
        control[VfKey]!["applied"] = made.DeepClone();
        control["state"] = "available";
        control["note"] = null;
        return made;
    }

    /// <summary>A put back writes the offsets from before, which hold nothing of this app's.</summary>
    private void PutVfBackLocked(JsonNode? offsets)
    {
        if (VfControlLocked() is not { } control) return;
        if (offsets is not null) SetOffsetsLocked(control, offsets);
        control[VfKey]!["applied"] = null;
    }

    /// <summary>The offsets in force, in the part and on each point.</summary>
    private static void SetOffsetsLocked(JsonObject control, JsonNode offsets)
    {
        var part = control[VfKey]!.AsObject();
        // In force: points only.
        part["offsets"] = new JsonObject { ["points"] = offsets["points"]!.DeepClone() };
        var byIndex = offsets["points"]!.AsArray().ToDictionary(p => Long(p!["index"]!), p => Long(p!["offset_khz"]!));
        foreach (var point in part["points"]!.AsArray())
        {
            if (byIndex.TryGetValue(Long(point!["index"]!), out var offset)) point["offset_khz"] = offset;
        }
    }

    private JsonObject? VfControlLocked() => _limits.FirstOrDefault(c => c["id"]!.GetValue<string>() == VfKey);

    private static string Mv(JsonNode point) =>
        (Long(point["voltage_uv"]!) / 1000m).ToString("0.###", CultureInfo.InvariantCulture) + " mV";

    private static string Plain(long khz) => (khz / 1000m).ToString("0.###", CultureInfo.InvariantCulture) + " MHz";
}
