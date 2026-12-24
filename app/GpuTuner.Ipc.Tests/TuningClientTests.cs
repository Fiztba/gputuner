using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The tuning methods and the <c>tuning</c> event of <see cref="ServiceClient"/>, against a
/// pipe the test serves itself. Nothing here reaches a real service or any hardware.
/// </summary>
public sealed class TuningClientTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    internal static JsonNode Example(string name) => JsonNode.Parse(ServiceClientTests.Schema(name))!;

    /// <summary>Reads the next request, checks it against the schema example, and answers it.</summary>
    internal static async Task<JsonNode> AnswerAsync(Stream server, string requestExample, JsonNode reply)
    {
        var request = await ServiceClientTests.Receive(server);
        var expected = Example(requestExample);
        Assert.Equal(expected["method"]!.GetValue<string>(), request["method"]!.GetValue<string>());
        Assert.True(
            JsonNode.DeepEquals(expected["params"], request["params"]),
            $"Sent {request["params"]!.ToJsonString()}, the example is {expected["params"]!.ToJsonString()}.");
        reply["id"] = request["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        return request;
    }

    [Fact]
    public async Task GetControlsSendsTheGpuAndReadsEveryField()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetControlsAsync(Gpu);
        await AnswerAsync(server, "get_controls.request.json", Example("get_controls.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal(Gpu, result.Gpu);
        Assert.Equal(
            [
                ControlId.GpuTempLimit,
                ControlId.PowerLimit,
                ControlId.CoreRailCurrentLimit,
                ControlId.PlatformEnvelope,
                ControlId.MemClockOffset,
            ],
            result.Controls.Select(c => c.Id));

        var limit = result.Controls[0];
        Assert.Equal(CapabilityState.Unverified, limit.State);
        Assert.Equal(ControlUnits.MillidegreesC, limit.Unit);
        Assert.Equal(75000, limit.Min);
        Assert.Equal(87000, limit.Max);
        Assert.Equal(1000, limit.Step);
        Assert.Equal(87000, limit.Current);
        Assert.Null(limit.Applied);
        Assert.True(limit.ReduceOnly);
        Assert.Null(limit.Reason);
        Assert.Contains("the first change is a test", limit.Note);

        // The power limit can be set within the machine's own range, in whole watts.
        var power = result.Controls[1];
        Assert.Equal(CapabilityState.Unverified, power.State);
        Assert.Equal(ControlUnits.Milliwatts, power.Unit);
        Assert.Equal(35000, power.Min);
        Assert.Equal(140000, power.Max);
        Assert.Equal(1000, power.Step);
        Assert.Equal(115000, power.Current);
        Assert.Null(power.Applied);
        Assert.False(power.ReduceOnly);
        // With a raised ceiling in force, an elevated caller may go above the factory maximum,
        // up to the ceiling. Every other control has none.
        Assert.Equal(150000, power.Ceiling);
        Assert.Null(limit.Ceiling);

        // A current limit comes in milliamperes. Its lowest value is the machine's own and
        // need not lie on the step.
        var rail = result.Controls[2];
        Assert.Equal(CapabilityState.Available, rail.State);
        Assert.Equal(ControlUnits.Milliamperes, rail.Unit);
        Assert.Equal(1, rail.Min);
        Assert.Equal(120000, rail.Max);
        Assert.Equal(100, rail.Step);
        Assert.Equal(120000, rail.Current);
        Assert.Null(rail.Applied);
        Assert.False(rail.ReduceOnly);
        Assert.Null(rail.Reason);
        Assert.Null(rail.Note);

        // A control that cannot be used has a reason and no numbers: null, never zero.
        var budget = result.Controls[3];
        Assert.Equal(CapabilityState.Unavailable, budget.State);
        Assert.Equal(ControlUnits.Milliwatts, budget.Unit);
        Assert.Contains("no platform power controller", budget.Reason);
        Assert.Null(budget.Min);
        Assert.Null(budget.Max);
        Assert.Null(budget.Step);
        Assert.Null(budget.Current);
        Assert.Null(budget.Applied);
        Assert.False(budget.ReduceOnly);
        Assert.Null(budget.Note);
    }

    [Fact]
    public async Task ApplySendsOnlyTheValuesThatAreSetAndReadsTheNewState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ApplyAsync(Gpu, new TuningValues { GpuTempLimitMc = 80000 });
        var request = await AnswerAsync(server, "apply.request.json", Example("apply.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal(
            "{\"gpu\":\"pci-10de-2860-0100\",\"values\":{\"gpu_temp_limit_mc\":80000}}",
            request["params"]!.ToJsonString());
        Assert.Equal(Gpu, result.State.Gpu);
        Assert.Equal(TuningStatus.Applied, result.State.Status);
        Assert.Equal(80000, result.State.Applied!.GpuTempLimitMc);
        Assert.Equal(87000, result.State.Before!.GpuTempLimitMc);
        Assert.Equal(1762790401, result.State.AppliedAtUnixS);
        Assert.Equal(TuningSource.Manual, result.State.Source);
        Assert.Null(result.State.LastIncident);
        Assert.Equal([ControlId.GpuTempLimit], result.FirstConfirmed);

        // A control that is not set is left out, not sent as null: the service would read a
        // null as "no value" today, but a missing field is the documented form.
        Assert.Equal("{}", JsonSerializer.Serialize(new TuningValues(), JsonOptions.Wire));
        Assert.True(new TuningValues().IsEmpty);
        Assert.False(result.State.Applied.IsEmpty);
        await Assert.ThrowsAsync<ArgumentNullException>(() => client.ApplyAsync(Gpu, null!));
    }

    [Fact]
    public async Task RevertAndGetTuningStateReadWhatWasPutBackAndTheLastIncident()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var revert = client.RevertAsync(Gpu);
        await AnswerAsync(server, "revert.request.json", Example("revert.response.json"));
        var reverted = await revert.WaitAsync(Patience);
        Assert.Equal(TuningStatus.None, reverted.State.Status);
        Assert.Null(reverted.State.Applied);
        Assert.Null(reverted.State.Before);
        Assert.Null(reverted.State.AppliedAtUnixS);
        Assert.Null(reverted.State.Source);
        Assert.Equal(87000, reverted.Restored!.GpuTempLimitMc);

        var state = client.GetTuningStateAsync(Gpu);
        await AnswerAsync(server, "get_tuning_state.request.json", Example("get_tuning_state.response.json"));
        var read = (await state.WaitAsync(Patience)).State;
        Assert.Equal(TuningStatus.None, read.Status);
        Assert.Equal(1762790000, read.LastIncident!.AtUnixS);
        Assert.Equal(TuningIncidentKind.Dropped, read.LastIncident.Kind);
        Assert.Contains("the driver was reset or another program changed it", read.LastIncident.Detail);

        // With nothing applied a revert restores nothing, written as null or as no values.
        var nothing = Example("revert.response.json")["result"]!;
        nothing["restored"] = null;
        Assert.Null(nothing.Deserialize<RevertResult>(JsonOptions.Wire)!.Restored);
        nothing["restored"] = new JsonObject();
        Assert.True(nothing.Deserialize<RevertResult>(JsonOptions.Wire)!.Restored!.IsEmpty);
    }

    [Fact]
    public async Task TheTuningEventIsRaisedApartFromTelemetryAndABadOneIsSkipped()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var telemetry = 0;
        var seen = new List<TuningEvent>();
        var second = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TelemetryReceived += (_, _) => Interlocked.Increment(ref telemetry);
        client.SystemTelemetryReceived += (_, _) => Interlocked.Increment(ref telemetry);
        client.TuningChanged += (_, e) =>
        {
            lock (seen) seen.Add(e);
            if (e.State.Status == TuningStatus.None) second.TrySetResult();
        };

        await ServiceClientTests.Send(server, Example("tuning.event.json"));
        var unreadable = Example("tuning.event.json");
        unreadable["data"]!["state"] = null;                   // skipped: names no GPU state
        await ServiceClientTests.Send(server, unreadable);
        var wrongShape = Example("tuning.event.json");
        wrongShape["data"]!["state"]!["status"] = 3;            // skipped: not a status
        await ServiceClientTests.Send(server, wrongShape);
        var later = Example("tuning.event.json");
        later["data"]!["state"] = Example("get_tuning_state.response.json")["result"]!["state"]!.DeepClone();
        await ServiceClientTests.Send(server, later);

        await second.Task.WaitAsync(Patience);
        Assert.Equal(2, seen.Count);
        Assert.Equal(Gpu, seen[0].State.Gpu);
        Assert.Equal(TuningStatus.Applied, seen[0].State.Status);
        Assert.Equal(80000, seen[0].State.Applied!.GpuTempLimitMc);
        Assert.Equal(TuningIncidentKind.Dropped, seen[1].State.LastIncident!.Kind);
        Assert.Equal(0, telemetry);
        Assert.Equal(2, client.SkippedEvents);
        Assert.True(client.IsConnected);
    }

    [Theory]
    [InlineData("error.out_of_range.response.json", ErrorCode.OutOfRange)]
    [InlineData("error.not_available.response.json", ErrorCode.NotAvailable)]
    [InlineData("error.readback_mismatch.response.json", ErrorCode.ReadbackMismatch)]
    [InlineData("error.gpu_mismatch.response.json", ErrorCode.GpuMismatch)]
    public async Task EachTuningRefusalReachesTheCallerWithItsCodeAndTheServicesSentence(
        string schema, ErrorCode code)
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var apply = client.ApplyAsync(Gpu, new TuningValues { GpuTempLimitMc = 80000 });
        await AnswerAsync(server, "apply.request.json", Example(schema));
        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => apply.WaitAsync(Patience));
        Assert.Equal(code, ex.Code);
        Assert.Equal("apply", ex.Method);
        Assert.Equal(Example(schema)["error"]!["message"]!.GetValue<string>(), ex.Message);

        var revert = client.RevertAsync(Gpu);
        await AnswerAsync(server, "revert.request.json", Example(schema));
        ex = await Assert.ThrowsAsync<ServiceErrorException>(() => revert.WaitAsync(Patience));
        Assert.Equal(code, ex.Code);
        Assert.Equal("revert", ex.Method);

        // A refusal is an answer: the connection is still good for the next call.
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task ARefusalForWantOfRightsIsNotPermitted()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        denied["error"]!["message"] = "changing hardware values needs a member of the Administrators group";
        var apply = client.ApplyAsync(Gpu, new TuningValues { GpuTempLimitMc = 80000 });
        await AnswerAsync(server, "apply.request.json", denied);

        var ex = await Assert.ThrowsAsync<NotPermittedException>(() => apply.WaitAsync(Patience));
        Assert.Equal("apply", ex.Method);
        Assert.Contains("Administrators", ex.Message);
    }

    [Fact]
    public async Task AnOlderServiceIsADistinctOutcomeThatLeavesTheConnectionUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var calls = new (string Request, Func<Task> Call)[]
        {
            ("get_controls.request.json", () => client.GetControlsAsync(Gpu)),
            ("get_tuning_state.request.json", () => client.GetTuningStateAsync(Gpu)),
            ("apply.request.json", () => client.ApplyAsync(Gpu, new TuningValues { GpuTempLimitMc = 80000 })),
            ("revert.request.json", () => client.RevertAsync(Gpu)),
        };
        foreach (var (requestExample, start) in calls)
        {
            var call = start();
            // What a service that predates the method answers: unknown_method.
            var request = await AnswerAsync(server, requestExample, Example("error.response.json"));

            var ex = await Assert.ThrowsAsync<OlderServiceException>(() => call.WaitAsync(Patience));
            Assert.Equal(ErrorCode.UnknownMethod, ex.Code);
            Assert.Equal(request["method"]!.GetValue<string>(), ex.Method);
            Assert.True(client.IsConnected);
        }

        // Everything the older service does know still works on the same connection.
        var hello = client.HelloAsync("test");
        var asked = await ServiceClientTests.Receive(server);
        var reply = Example("hello.response.json");
        reply["id"] = asked["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        Assert.Equal("0.1.0", (await hello.WaitAsync(Patience)).ServiceVersion);

        // The type follows the wire code alone, and no other code produces it.
        Assert.IsType<OlderServiceException>(ServiceErrorException.Create("x", ErrorCode.UnknownMethod, "y"));
        foreach (var code in Enum.GetValues<ErrorCode>())
        {
            if (code == ErrorCode.UnknownMethod) continue;
            Assert.IsNotType<OlderServiceException>(ServiceErrorException.Create("x", code, "y"));
        }
    }

    [Fact]
    public void WhatANewerServiceAddsReadsAsOtherAndIsNotLost()
    {
        Assert.Equal(ControlId.Other, JsonSerializer.Deserialize<ControlId>("\"cpu_temp_limit\"", JsonOptions.Wire));
        Assert.Equal(
            ControlId.CoreRailCurrentLimit,
            JsonSerializer.Deserialize<ControlId>("\"core_rail_current_limit\"", JsonOptions.Wire));
        Assert.Equal(
            ControlId.InputCurrentLimit,
            JsonSerializer.Deserialize<ControlId>("\"input_current_limit\"", JsonOptions.Wire));
        Assert.Equal(
            ControlId.MemoryRailCurrentLimit,
            JsonSerializer.Deserialize<ControlId>("\"memory_rail_current_limit\"", JsonOptions.Wire));
        Assert.Equal(ControlId.MemClockOffset,
            JsonSerializer.Deserialize<ControlId>("\"mem_clock_offset\"", JsonOptions.Wire));
        Assert.Equal("\"vf_curve\"", JsonSerializer.Serialize(ControlId.VfCurve, JsonOptions.Wire));
        Assert.Equal("\"gpu_temp_limit\"", JsonSerializer.Serialize(ControlId.GpuTempLimit, JsonOptions.Wire));
        Assert.Equal(TuningStatus.Other, JsonSerializer.Deserialize<TuningStatus>("\"validating\"", JsonOptions.Wire));
        Assert.Equal(TuningStatus.Applied, JsonSerializer.Deserialize<TuningStatus>("\"applied\"", JsonOptions.Wire));
        Assert.Equal("\"none\"", JsonSerializer.Serialize(TuningStatus.None, JsonOptions.Wire));
        Assert.Equal(TuningSource.Other, JsonSerializer.Deserialize<TuningSource>("\"schedule\"", JsonOptions.Wire));
        Assert.Equal(TuningIncidentKind.Other,
            JsonSerializer.Deserialize<TuningIncidentKind>("\"kept_too_long\"", JsonOptions.Wire));
        // The kinds the service records today, by their wire names.
        foreach (var (wire, kind) in new[]
                 {
                     ("dropped", TuningIncidentKind.Dropped),
                     ("lost", TuningIncidentKind.Lost),
                     ("reverted_at_start", TuningIncidentKind.RevertedAtStart),
                     ("unresolved_at_start", TuningIncidentKind.UnresolvedAtStart),
                     ("apply_failed", TuningIncidentKind.ApplyFailed),
                     ("put_back_failed", TuningIncidentKind.PutBackFailed),
                 })
        {
            Assert.Equal(kind, JsonSerializer.Deserialize<TuningIncidentKind>($"\"{wire}\"", JsonOptions.Wire));
            Assert.Equal($"\"{wire}\"", JsonSerializer.Serialize(kind, JsonOptions.Wire));
        }

        // A state from a later slice: a status and a source this version does not know, a value
        // it does not know, and a field it has never heard of.
        var state = Example("apply.response.json")["result"]!["state"]!;
        state["status"] = "validating";
        state["source"] = "schedule";
        state["validation_run"] = "soak";
        state["applied"]!["memory_clock_offset_khz"] = 250000;
        var read = state.Deserialize<TuningState>(JsonOptions.Wire)!;
        Assert.Equal(TuningStatus.Other, read.Status);
        Assert.Equal(TuningSource.Other, read.Source);
        Assert.Null(read.Profile);
        Assert.Equal(80000, read.Applied!.GpuTempLimitMc);
        Assert.True(read.Applied.HasOther);
        Assert.False(read.Before!.HasOther);
        // The value it does not know goes back out unchanged.
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":80000,\"memory_clock_offset_khz\":250000}",
            JsonSerializer.Serialize(read.Applied, JsonOptions.Wire));

        // Values that name only controls this version does not know are not "nothing".
        var foreign = JsonSerializer.Deserialize<TuningValues>("{\"vf_curve_offsets_khz\":[0,-15000]}", JsonOptions.Wire)!;
        Assert.Null(foreign.GpuTempLimitMc);
        Assert.True(foreign.HasOther);
        Assert.False(foreign.IsEmpty);

        // A control's state has no catch-all: guessing whether a control may be written would
        // be worse than refusing the list.
        var controls = Example("get_controls.response.json")["result"]!;
        controls["controls"]![0]!["state"] = "brand_new";
        Assert.Throws<JsonException>(() => controls.Deserialize<GetControlsResult>(JsonOptions.Wire));
    }

    [Fact]
    public void AStateWithoutItsStatusAndAControlWithoutItsStateAreNotReadAtAll()
    {
        // Left out, a status would otherwise read as "none" (nothing applied) and a control's
        // state as "available": the first member of each. Neither may be made up.
        var state = Example("apply.response.json")["result"]!["state"]!;
        state.AsObject().Remove("status");
        Assert.Throws<JsonException>(() => state.Deserialize<TuningState>(JsonOptions.Wire));
        var answer = Example("get_tuning_state.response.json")["result"]!;
        answer["state"]!.AsObject().Remove("status");
        Assert.Throws<JsonException>(() => answer.Deserialize<GetTuningStateResult>(JsonOptions.Wire));

        var controls = Example("get_controls.response.json")["result"]!;
        controls["controls"]![0]!.AsObject().Remove("state");
        Assert.Throws<JsonException>(() => controls.Deserialize<GetControlsResult>(JsonOptions.Wire));

        // What may be left out still may: a control's reason and a state's profile.
        var whole = Example("get_controls.response.json")["result"]!.Deserialize<GetControlsResult>(JsonOptions.Wire)!;
        Assert.Null(whole.Controls[0].Reason);
        Assert.Null(Example("apply.response.json")["result"]!["state"]!.Deserialize<TuningState>(JsonOptions.Wire)!.Profile);
    }
}
