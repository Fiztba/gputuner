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
    public void TheWindowHasNoCallThatSetsOrClearsTheCap()
    {
        var calls = typeof(ServiceClient).GetMethods().Select(m => m.Name).ToList();
        Assert.Contains(nameof(ServiceClient.GetCpuCapAsync), calls);
        Assert.DoesNotContain(calls, name => name.Contains("SetCpuCap", StringComparison.Ordinal));
        Assert.DoesNotContain(calls, name => name.Contains("ClearCpuCap", StringComparison.Ordinal));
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
