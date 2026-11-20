using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// A capability id this version does not know costs that entry's meaning, not the whole
/// answer: it reads as <see cref="CapabilityId.Other"/>, keeps its wire name, and is written
/// back unchanged. Known ids behave as before.
/// </summary>
public sealed class CapabilityIdTests
{
    private static JsonNode SystemWithANewCapability()
    {
        var system = TuningClientTests.Example("get_system.response.json")["result"]!;
        system["gpus"]![0]!["capabilities"]!.AsArray().Insert(1, new JsonObject
        {
            ["id"] = "fan_curve_override",
            ["state"] = "unavailable",
            ["reason"] = "not on this machine",
            ["since"] = "a field a newer service adds",
        });
        system["system_capabilities"]!.AsArray().Add(new JsonObject { ["id"] = "dock_power", ["state"] = "read_only" });
        return system;
    }

    [Fact]
    public void AnAnswerWithAnUnknownIdAmongKnownOnesIsRead()
    {
        var system = SystemWithANewCapability().Deserialize<SystemInfo>(JsonOptions.Wire)!;

        var listed = system.Gpus[0].Capabilities;
        Assert.Equal(CapabilityId.Identity, listed[0].Id);
        Assert.Equal(CapabilityId.Other, listed[1].Id);
        Assert.Equal("fan_curve_override", listed[1].WireId);
        Assert.Equal(CapabilityState.Unavailable, listed[1].State);
        Assert.Equal("not on this machine", listed[1].Reason);
        Assert.Equal(CapabilityId.PowerDraw, listed[2].Id);
        Assert.Contains(listed, c => c.Id == CapabilityId.PowerCeilingOverride);
        Assert.Equal("dock_power", system.SystemCapabilities[^1].WireId);
    }

    [Fact]
    public void TheUnknownIdIsWrittenBackUnchanged()
    {
        var original = SystemWithANewCapability();
        var read = original.Deserialize<SystemInfo>(JsonOptions.Wire)!;

        var written = JsonNode.Parse(JsonSerializer.Serialize(read, JsonOptions.Wire))!;

        // The field the newer service added is not kept; everything else is as it came.
        original["gpus"]![0]!["capabilities"]![1]!.AsObject().Remove("since");
        Assert.True(JsonNode.DeepEquals(original, written), written.ToJsonString());
    }

    [Fact]
    public void KnownIdsBehaveAsBefore()
    {
        var read = JsonSerializer.Deserialize<Capability>(
            "{\"id\":\"power_draw\",\"state\":\"available\"}", JsonOptions.Wire)!;
        Assert.Equal(new Capability(CapabilityId.PowerDraw, CapabilityState.Available), read);
        Assert.Equal("power_draw", read.WireId);
        Assert.Null(read.Reason);
        Assert.Equal(
            "{\"id\":\"temp_hotspot\",\"state\":\"unavailable\",\"reason\":\"no sensor\"}",
            JsonSerializer.Serialize(
                new Capability(CapabilityId.TempHotspot, CapabilityState.Unavailable) { Reason = "no sensor" },
                JsonOptions.Wire));
        // A wire name set on a known id is not kept: the id says what it is.
        Assert.Equal("power_draw", (read with { WireId = "something" }).WireId);
    }

    [Theory]
    [InlineData("{\"id\":\"power_draw\"}")]
    [InlineData("{\"state\":\"available\"}")]
    [InlineData("{\"id\":\"power_draw\",\"state\":\"brand_new\"}")]
    [InlineData("{\"id\":3,\"state\":\"available\"}")]
    [InlineData("[\"power_draw\"]")]
    public void AnEntryWithoutAnIdOrAStateThisVersionKnowsIsNotRead(string json) =>
        Assert.Throws<JsonException>(() => JsonSerializer.Deserialize<Capability>(json, JsonOptions.Wire));
}
