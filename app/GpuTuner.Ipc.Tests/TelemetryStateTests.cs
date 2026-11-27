using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// A GPU's state in its sample ("The idle GPU" in the contract): each state and each reason
/// that keeps a GPU awake reads as itself; a sample without them, as an older service sends
/// it, reads as awake with nothing named; a state or a reason this version does not know reads
/// as <c>Other</c> and the rest of the sample reads as before.
/// </summary>
public sealed class TelemetryStateTests
{
    /// <summary>The wire example of the telemetry event, its sample changed by <paramref name="change"/>.</summary>
    private static TelemetryEvent Read(Action<JsonObject> change)
    {
        var node = JsonNode.Parse(ServiceClientTests.Schema("telemetry.event.json"))!;
        change(node["data"]!["sample"]!.AsObject());
        return node.Deserialize<EventMessage<TelemetryEvent>>(JsonOptions.Wire)!.Data!;
    }

    /// <summary>A sample that is not awake has no readings: every reading null, as the service sends it.</summary>
    private static void WithoutReadings(JsonObject sample)
    {
        foreach (var name in sample.Select(p => p.Key).ToList())
        {
            if (name is "timestamp_ms" or "late" or "state" or "kept_awake_by") continue;
            sample[name] = null;
        }
    }

    [Fact]
    public void TheWireExampleIsAwakeWithNothingNamed()
    {
        var e = Read(_ => { });

        Assert.Equal(GpuState.Awake, e.Sample.State);
        Assert.Null(e.Sample.KeptAwakeBy);
        Assert.Equal(113100, e.Sample.PowerMw);
    }

    [Theory]
    [InlineData("awake", GpuState.Awake)]
    [InlineData("resting", GpuState.Resting)]
    [InlineData("powered_down", GpuState.PoweredDown)]
    public void EachStateReadsAsItself(string wire, GpuState state)
    {
        var e = Read(sample =>
        {
            sample["state"] = wire;
            if (state != GpuState.Awake) WithoutReadings(sample);
        });

        Assert.Equal(state, e.Sample.State);
        Assert.Null(e.Sample.KeptAwakeBy);
        Assert.Equal(1762790401000, e.Sample.TimestampMs);
        if (state == GpuState.Awake)
        {
            Assert.Equal(113100, e.Sample.PowerMw);
        }
        else
        {
            Assert.Null(e.Sample.PowerMw);
            Assert.Null(e.Sample.CoreTempMc);
            Assert.Null(e.Sample.GpuUtilPercent);
            Assert.Null(e.Sample.Fans);
            Assert.Null(e.Sample.Limiter);
        }
    }

    [Theory]
    [InlineData("applied", KeepsAwake.Applied)]
    [InlineData("override", KeepsAwake.Override)]
    [InlineData("start_up_apply", KeepsAwake.StartUpApply)]
    [InlineData("budget", KeepsAwake.Budget)]
    [InlineData("calibration", KeepsAwake.Calibration)]
    public void EachReasonReadsAsItself(string wire, KeepsAwake reason)
    {
        var e = Read(sample => sample["kept_awake_by"] = wire);

        Assert.Equal(GpuState.Awake, e.Sample.State);
        Assert.Equal(reason, e.Sample.KeptAwakeBy);
        Assert.Equal(113100, e.Sample.PowerMw);
    }

    [Fact]
    public void ASampleWithoutTheFieldsReadsAsAwakeWithNothingNamed()
    {
        var e = Read(sample =>
        {
            sample.Remove("state");
            sample.Remove("kept_awake_by");
        });

        Assert.Equal(GpuState.Awake, e.Sample.State);
        Assert.Null(e.Sample.KeptAwakeBy);
        Assert.Equal(113100, e.Sample.PowerMw);
        Assert.Equal(97, e.Sample.GpuUtilPercent);
    }

    [Fact]
    public void AnOlderServicesSnapshotReadsAsAwake()
    {
        var node = JsonNode.Parse(ServiceClientTests.Schema("get_telemetry.response.json"))!;
        foreach (var gpu in node["result"]!["gpus"]!.AsArray())
        {
            gpu!["sample"]!.AsObject().Remove("state");
            gpu["sample"]!.AsObject().Remove("kept_awake_by");
        }

        var result = node.Deserialize<Response<GetTelemetryResult>>(JsonOptions.Wire)!.Result!;

        Assert.All(result.Gpus!, g => Assert.Equal(GpuState.Awake, g.Sample!.State));
        Assert.All(result.Gpus!, g => Assert.Null(g.Sample!.KeptAwakeBy));
    }

    [Fact]
    public void AStateThisVersionDoesNotKnowReadsAsOtherAndBreaksNothing()
    {
        var e = Read(sample =>
        {
            sample["state"] = "hibernating";
            WithoutReadings(sample);
        });

        Assert.Equal(GpuState.Other, e.Sample.State);
        Assert.Equal("pci-10de-2860-0100", e.Gpu);
        Assert.Equal(1762790401000, e.Sample.TimestampMs);
        Assert.Null(e.Sample.PowerMw);
    }

    [Fact]
    public void AReasonThisVersionDoesNotKnowReadsAsOtherAndBreaksNothing()
    {
        var e = Read(sample => sample["kept_awake_by"] = "fan_curve");

        Assert.Equal(GpuState.Awake, e.Sample.State);
        Assert.Equal(KeepsAwake.Other, e.Sample.KeptAwakeBy);
        Assert.Equal(113100, e.Sample.PowerMw);
        Assert.Equal(2, e.Sample.Fans!.Count);
    }

    [Fact]
    public async Task AnEventWithAStateThisVersionDoesNotKnowIsDeliveredNotSkipped()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var seen = new TaskCompletionSource<TelemetryEvent>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TelemetryReceived += (_, e) => seen.TrySetResult(e);
        var node = JsonNode.Parse(ServiceClientTests.Schema("telemetry.event.json"))!;
        node["data"]!["sample"]!["state"] = "hibernating";
        node["data"]!["sample"]!["kept_awake_by"] = "fan_curve";
        await ServiceClientTests.Send(server, node);

        var received = await seen.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal(GpuState.Other, received.Sample.State);
        Assert.Equal(KeepsAwake.Other, received.Sample.KeptAwakeBy);
        Assert.Equal(0, client.SkippedEvents);
        Assert.True(client.IsConnected);
    }

    [Theory]
    [InlineData(GpuState.Awake, "awake")]
    [InlineData(GpuState.Resting, "resting")]
    [InlineData(GpuState.PoweredDown, "powered_down")]
    public void EachStateIsWrittenAsTheServiceWritesIt(GpuState state, string wire) =>
        Assert.Equal($"\"{wire}\"", JsonSerializer.Serialize(state, JsonOptions.Wire));

    [Theory]
    [InlineData(KeepsAwake.Applied, "applied")]
    [InlineData(KeepsAwake.Override, "override")]
    [InlineData(KeepsAwake.StartUpApply, "start_up_apply")]
    [InlineData(KeepsAwake.Budget, "budget")]
    [InlineData(KeepsAwake.Calibration, "calibration")]
    public void EachReasonIsWrittenAsTheServiceWritesIt(KeepsAwake reason, string wire) =>
        Assert.Equal($"\"{wire}\"", JsonSerializer.Serialize(reason, JsonOptions.Wire));
}
