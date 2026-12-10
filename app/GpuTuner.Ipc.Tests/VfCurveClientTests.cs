using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The V/F curve on the wire: the control <c>vf_curve</c> with its curve's part, and
/// <c>vf_curve</c> in a set of values, points or a shape, and what is applied, points with the
/// shape they were made from, against the examples in <c>schemas/</c>. Nothing here reaches a
/// real service or any hardware.
/// </summary>
public sealed class VfCurveClientTests
{
    private static JsonNode Example(string name) =>
        JsonNode.Parse(File.ReadAllText(Path.Combine(SchemaRoundTripTests.SchemaDirectory(), name + ".json")))!;

    private static T Read<T>(JsonNode node) => node.Deserialize<T>(JsonOptions.Wire)!;

    private static VfOffsets Four(params long[] offsets) => VfOffsets.Of(offsets.Select((offset, i) => new VfOffset(i + 1, offset)));

    [Fact]
    public void TheControlIsReadWithEveryPartOfItsCurve()
    {
        var controls = Read<GetControlsResult>(Example("get_controls_vf_curve.response")["result"]!);
        var control = Assert.Single(controls.Controls);
        Assert.Equal(ControlId.VfCurve, control.Id);
        Assert.Equal(CapabilityState.Available, control.State);
        // A curve of five points has the step 1 MHz (fewer than 16 frequencies show no step).
        Assert.Equal((ControlUnits.Kilohertz, -1000000L, 1000000L, 1000L), (control.Unit, control.Min, control.Max, control.Step));
        // A curve is no number.
        Assert.Null(control.Current);
        Assert.Null(control.Applied);
        Assert.Null(control.Fans);

        var curve = control.VfCurve!;
        Assert.Equal(0, curve.GraphicsClockOffsetKhz);
        Assert.Equal([1L, 2, 3, 4], curve.Offsets!.Points.Select(p => p.Index));
        Assert.All(curve.Offsets.Points, p => Assert.Equal(45000, p.OffsetKhz));
        // Applied as points: the points, and no shape.
        Assert.Equal(VfSetting.OfPoints(curve.Offsets), curve.Applied);
        Assert.Null(curve.Applied!.Shape);
        Assert.Equal(5, curve.Points!.Count);
        Assert.Equal(new VfPointNow(0, 450000, 210000, null, false), curve.Points[0]);
        Assert.Equal(new VfPointNow(4, 490000, 285000, 45000, true), curve.Points[4]);
        // The offsets are an offset of +45 MHz on that curve.
        Assert.Equal(VfShape.Offset(45000), VfShapes.ShapeOf(curve.Points, curve.Offsets, control.Step!.Value));
        Assert.Equal(VfShape.Offset(45000), curve.Name(control.Step.Value));
    }

    [Fact]
    public void AnAppliedShapeIsReadAsThePointsWrittenWithTheShapeBesideThem()
    {
        var control = Assert.Single(Read<GetControlsResult>(Example("get_controls_vf_curve_shape.response")["result"]!).Controls);
        var curve = control.VfCurve!;
        // In force: points only.
        Assert.Equal(Four(45000, 45000, 30000, 0), curve.Offsets);
        // Applied: the points written, and the shape they were made from, its limit the taken point's voltage.
        Assert.Equal(Four(45000, 45000, 30000, 0), curve.Applied!.Offsets);
        Assert.Equal(new VfShapeSetting(45000, 470000), curve.Applied.Shape);
        Assert.True(curve.Applied.IsBoth);
        Assert.Equal(VfSetting.OfShape(new VfShapeSetting(45000, 470000)), curve.Applied.Asked());
        // The port makes the same points from the same curve and step; the name is the shape.
        Assert.Equal(curve.Applied, VfShapes.MakeShape(curve.Points, new VfShapeSetting(45000, 470000), control.Step!.Value));
        Assert.Equal(VfShape.Limit(45000, 470000), curve.Name(control.Step.Value));
        Assert.Equal("offset +45 MHz, voltage limit 470 mV", curve.Applied.Text());

        // The apply's answer holds the same; what was before is points only.
        var state = Read<ApplyResult>(Example("apply_vf_curve_shape.response")["result"]!).State;
        Assert.Equal(curve.Applied, state.Applied!.VfCurve);
        Assert.Equal((false, true), (state.Before!.VfCurve!.IsBoth, state.Before.VfCurve.Offsets!.IsOwn));
    }

    [Fact]
    public void AnotherControlHasNoCurveAndWritesNone()
    {
        var controls = Read<GetControlsResult>(Example("get_controls.response")["result"]!);
        Assert.All(controls.Controls, c => Assert.Null(c.VfCurve));
        var written = JsonSerializer.Serialize(controls.Controls[0], JsonOptions.Wire);
        Assert.DoesNotContain("vf_curve", written, StringComparison.Ordinal);
    }

    [Fact]
    public void TheOffsetsAreASetOfValuesOfTheirOwn()
    {
        var apply = Read<ApplyParams>(Example("apply_vf_curve.request")["params"]!);
        var setting = apply.Values!.VfCurve!;
        Assert.Equal(4, setting.Points!.Count);
        Assert.Null(setting.Shape);
        Assert.False(apply.Values.IsEmpty);
        Assert.False(apply.Values.HasOther);
        Assert.Null(apply.Values.GpuTempLimitMc);

        // Made in the window, they go out as the example has them.
        var made = new TuningValues { VfCurve = VfSetting.OfPoints(Four(45000, 45000, 45000, 45000)) };
        Assert.Equal(
            Example("apply_vf_curve.request")["params"]!["values"]!.ToJsonString(),
            JsonSerializer.Serialize(made, JsonOptions.Wire));

        // A profile holds them as they are.
        var profile = Read<PutProfileParams>(Example("put_profile_vf_curve.request")["params"]!);
        Assert.Equal([0L, 0, 30000, 30000], profile.Profile.Values.VfCurve!.Points!.Select(p => p.OffsetKhz));
    }

    [Fact]
    public void AShapeIsASetOfValuesOfItsOwnAndAProfileHoldsItAsAsked()
    {
        var apply = Read<ApplyParams>(Example("apply_vf_curve_shape.request")["params"]!);
        var setting = apply.Values!.VfCurve!;
        Assert.Null(setting.Points);
        Assert.Equal(new VfShapeSetting(45000, 470000), setting.Shape);

        // Made in the window, it goes out as the example has it: the shape, no points.
        var made = new TuningValues { VfCurve = VfSetting.OfShape(new VfShapeSetting(45000, 470000)) };
        Assert.Equal(
            Example("apply_vf_curve_shape.request")["params"]!["values"]!.ToJsonString(),
            JsonSerializer.Serialize(made, JsonOptions.Wire));

        // A profile holds the shape alone.
        var profile = Read<PutProfileParams>(Example("put_profile_vf_curve_shape.request")["params"]!);
        Assert.Equal(VfSetting.OfShape(new VfShapeSetting(45000, 470000)), profile.Profile.Values.VfCurve);
    }

    [Fact]
    public void AShapeWithoutALimitReadsWithTheLimitNullOrLeftOutAndIsWrittenWithNull()
    {
        var plain = VfSetting.OfShape(new VfShapeSetting(45000, null));
        Assert.Equal("{\"shape\":{\"offset_khz\":45000,\"limit_uv\":null}}", plain.Wire());
        Assert.Equal(plain, JsonSerializer.Deserialize<VfSetting>("{\"shape\":{\"offset_khz\":45000}}", JsonOptions.Wire));
        Assert.Equal(plain, JsonSerializer.Deserialize<VfSetting>("{\"shape\":{\"offset_khz\":45000,\"limit_uv\":null}}", JsonOptions.Wire));
        Assert.Equal(VfShape.Offset(45000), plain.Shape!.Shape());
        Assert.Equal(VfShape.Own, new VfShapeSetting(0, null).Shape());
        Assert.Equal(VfShape.Limit(0, 900000), new VfShapeSetting(0, 900000).Shape());
        // What was applied from a shape: points first, then the shape, as the service writes it.
        var made = VfSetting.Made(VfOffsets.Of([new VfOffset(1, 15000)]), new VfShapeSetting(45000, 900000));
        Assert.Equal(
            "{\"points\":[{\"index\":1,\"offset_khz\":15000}],\"shape\":{\"offset_khz\":45000,\"limit_uv\":900000}}",
            made.Wire());
    }

    [Fact]
    public void TwoSetsOfOffsetsAreEqualWhenTheyGoOutTheSame()
    {
        var a = VfOffsets.Of([new VfOffset(1, 15000), new VfOffset(2, 0)]);
        var b = VfOffsets.Of([new VfOffset(1, 15000), new VfOffset(2, 0)]);
        Assert.Equal(a, b);
        Assert.Equal(a.GetHashCode(), b.GetHashCode());
        Assert.NotEqual(a, VfOffsets.Of([new VfOffset(1, 15000), new VfOffset(2, 1000)]));
        Assert.Equal("{\"points\":[{\"index\":1,\"offset_khz\":15000},{\"index\":2,\"offset_khz\":0}]}", a.Wire());
        Assert.Equal((false, 1), (a.IsOwn, a.Changed));
        Assert.True(VfOffsets.Of([new VfOffset(1, 0)]).IsOwn);
        // Values that differ only in their curve are not equal.
        var own = VfSetting.OfPoints(VfOffsets.Of([new VfOffset(1, 0)]));
        Assert.NotEqual(new TuningValues { VfCurve = VfSetting.OfPoints(a) }, new TuningValues { VfCurve = own });
        Assert.Equal(new TuningValues { VfCurve = VfSetting.OfPoints(a) }, new TuningValues { VfCurve = VfSetting.OfPoints(b) });
        // Points and a shape are two settings, and so are a shape asked and the same shape applied.
        var shape = VfSetting.OfShape(new VfShapeSetting(15000, null));
        Assert.NotEqual(VfSetting.OfPoints(a), shape);
        Assert.NotEqual(shape, VfSetting.Made(a, new VfShapeSetting(15000, null)));
        Assert.Equal(shape, VfSetting.Made(a, new VfShapeSetting(15000, null)).Asked());
        Assert.Equal(shape.GetHashCode(), VfSetting.OfShape(new VfShapeSetting(15000, null)).GetHashCode());
    }

    [Fact]
    public void TheGraphicsClockOffsetIsHeldAndANullOneIsWrittenAsNull()
    {
        var node = Example("get_controls_vf_curve.response")["result"]!["controls"]![0]!["vf_curve"]!.DeepClone();
        node["graphics_clock_offset_khz"] = -15000;
        node["offsets"] = null;
        node["applied"] = null;
        var curve = Read<VfCurveInfo>(node);
        Assert.Equal(-15000, curve.GraphicsClockOffsetKhz);
        Assert.Null(curve.Offsets);
        var written = JsonNode.Parse(curve.Wire())!;
        Assert.True(JsonNode.DeepEquals(node, written), written.ToJsonString());
    }
}
