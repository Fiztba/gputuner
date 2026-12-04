using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The window's one call of the CPU frequency cap, <c>get_cpu_cap</c>, and the <c>cpu_cap</c>
/// event, against the wire examples in <c>schemas/</c>, on a pipe the test serves itself.
/// Nothing here reaches a real service, and no cap is set or cleared anywhere.
/// </summary>
public sealed class CpuCapClientTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    private static JsonNode Example(string name) => TuningClientTests.Example(name);

    /// <summary>Answers the next request with <paramref name="reply"/>, whatever it asked; returns the request.</summary>
    private static async Task<JsonNode> Reply(Stream server, JsonNode reply)
    {
        var request = await ServiceClientTests.Receive(server);
        reply["id"] = request["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        return request;
    }

    [Fact]
    public async Task GetCpuCapSendsNoParamsAndReadsTheState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetCpuCapAsync();
        var request = await TuningClientTests.AnswerAsync(server, "get_cpu_cap.request.json", Example("get_cpu_cap.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal("{}", request["params"]!.ToJsonString());
        Assert.Equal(CpuCapStatus.None, state.Status);
        Assert.Equal("381b4222-f694-41f0-9685-ff5bb260df2e", state.Plan);
        Assert.Equal(new long[] { 0, 0, 0 }, state.MainsMhz);
        Assert.Null(state.AppliedMhz);
        Assert.Null(state.LastIncident);
        Assert.Empty(state.AbsentClasses!);
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotKnowTheMethodLeavesTheConnectionUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetCpuCapAsync();
        await TuningClientTests.AnswerAsync(server, "get_cpu_cap.request.json", Example("error.response.json"));

        var ex = await Assert.ThrowsAsync<OlderServiceException>(() => call.WaitAsync(Patience));
        Assert.Equal(Methods.GetCpuCap, ex.Method);
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task TheGroupsOfCoresAreReadWithTheUsersLimitAndTheGuardsHold()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetCpuCapAsync();
        await TuningClientTests.AnswerAsync(server, "get_cpu_cap.request.json", Example("get_cpu_cap_held.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.False(state.IsFromOlderService);
        var groups = state.Groups!;
        Assert.Equal([2, 1, 0], groups.Select(g => g.Class));
        Assert.Equal([CoreGroupKind.Performance, CoreGroupKind.Middle, CoreGroupKind.Efficiency], groups.Select(g => g.Kind));
        Assert.Equal(new CoreGroup(2, CoreGroupKind.Performance, 2, groups[0].LogicalProcessors, 4500, 2800, 2800, 0, 6000), groups[0]);
        Assert.Equal([new LogicalProcessor(0, 0), new LogicalProcessor(0, 1)], groups[0].LogicalProcessors!);
        Assert.Null(groups[1].LimitMhz);
        Assert.Equal(3200, groups[1].GuardMhz);
        Assert.Equal(3000, groups[2].LimitMhz);
        Assert.Null(groups[2].GuardMhz);
    }

    [Fact]
    public async Task SetCpuLimitsSendsEachClassWithNullForNoLimitAndReadsTheState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetCpuLimitsAsync([new CpuLimit(2, 4500), new CpuLimit(1, null), new CpuLimit(0, 3000)]);
        var request = await TuningClientTests.AnswerAsync(server, "set_cpu_limits.request.json", Example("set_cpu_limits.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal(Methods.SetCpuCap, request["method"]!.GetValue<string>());
        Assert.Equal(
            "{\"limits\":[{\"class\":2,\"mhz\":4500},{\"class\":1,\"mhz\":null},{\"class\":0,\"mhz\":3000}]}",
            request["params"]!.ToJsonString());
        Assert.Equal(CpuCapStatus.Applied, state.Status);
        Assert.Equal([4500L, null, 3000L], state.Groups!.Select(g => g.LimitMhz));
    }

    [Fact]
    public async Task ClearCpuCapSendsNoParamsAndARefusalKeepsTheConnection()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ClearCpuCapAsync();
        var request = await TuningClientTests.AnswerAsync(server, "clear_cpu_cap.request.json", Example("clear_cpu_cap.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;
        Assert.Equal(Methods.ClearCpuCap, request["method"]!.GetValue<string>());
        Assert.Equal("{}", request["params"]!.ToJsonString());
        Assert.All(state.Groups!, g => Assert.Null(g.LimitMhz));

        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        var again = client.SetCpuLimitsAsync([new CpuLimit(1, 3000)]);
        var sent = await Reply(server, denied);
        Assert.Equal("{\"limits\":[{\"class\":1,\"mhz\":3000}]}", sent["params"]!.ToJsonString());
        await Assert.ThrowsAsync<NotPermittedException>(() => again.WaitAsync(Patience));

        var refusal = Example("error.out_of_range.response.json");
        refusal["error"]!["message"] = "class 1 cannot be set above 2600 MHz: the plan held that before";
        var third = client.SetCpuLimitsAsync([new CpuLimit(1, 3000)]);
        await Reply(server, refusal);
        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => third.WaitAsync(Patience));
        Assert.Equal(ErrorCode.OutOfRange, ex.Code);
        Assert.Equal("class 1 cannot be set above 2600 MHz: the plan held that before", ex.Message);
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task TheCpuCapEventIsRaisedAndOneWithoutAStateIsSkippedWithTheConnectionKept()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var seen = new List<CpuCapEvent>();
        var second = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        client.CpuCapChanged += (_, e) =>
        {
            lock (seen) seen.Add(e);
            if (e.State!.Status == CpuCapStatus.Applied) second.TrySetResult();
        };

        await ServiceClientTests.Send(server, Example("cpu_cap.event.json"));
        var noState = Example("cpu_cap.event.json");
        noState["data"]!["state"] = null;                         // skipped: says nothing
        await ServiceClientTests.Send(server, noState);
        var applied = Example("cpu_cap.event.json");
        applied["data"]!["state"]!["status"] = "applied";
        applied["data"]!["state"]!["applied_mhz"] = 3000;
        await ServiceClientTests.Send(server, applied);

        await second.Task.WaitAsync(Patience);
        Assert.Equal(2, seen.Count);
        var dropped = seen[0].State!;
        Assert.Equal(CpuCapStatus.None, dropped.Status);
        Assert.Equal(new long[] { 2600, 2600, 2600 }, dropped.MainsMhz);
        Assert.Equal(CpuCapIncidentKind.Dropped, dropped.LastIncident!.Kind);
        Assert.Equal(1762790520, dropped.LastIncident.AtUnixS);
        Assert.Equal(3000, seen[1].State!.AppliedMhz);
        Assert.Equal(1, client.SkippedEvents);
        Assert.True(client.IsConnected);
        Assert.Equal("cpu_cap", Protocol.CpuCapEvent);
    }
}
