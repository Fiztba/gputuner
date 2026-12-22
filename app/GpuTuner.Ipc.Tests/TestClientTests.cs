using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>The tests of a tune, as the client reads them from the wire examples.</summary>
public sealed class TestClientTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private static JsonNode Example(string name) =>
        JsonNode.Parse(File.ReadAllText(Path.Combine(SchemaRoundTripTests.SchemaDirectory(), name)))!;

    [Fact]
    public void AProfileCarriesItsResultAndOneWithoutHasNone()
    {
        Profile Read(string name) => Example(name)["result"]!["profiles"]![0]!.Deserialize<Profile>(JsonOptions.Wire)!;
        var tested = Read("list_profiles_tested.response.json");
        Assert.Equal(TestOutcome.Passed, tested.Tests!.Stability!.Outcome);
        Assert.Equal("621.47", tested.Tests.Stability.DriverVersion);
        Assert.Null(Read("list_profiles.response.json").Tests);
    }

    [Fact]
    public void AWordOfANewerServiceIsReadAsOther()
    {
        var state = Example("get_test.response.json")["result"]!["state"]!;
        state["run"]!["kind"] = "soak";
        state["results"]![0]!["result"]!["outcome"] = "undecided";
        var read = state.Deserialize<TestState>(JsonOptions.Wire)!;
        Assert.Equal(TestKind.Other, read.Run!.Kind);
        Assert.Equal(TestOutcome.Other, read.Results[0].Result.Outcome);
    }

    [Fact]
    public async Task TheTestEventIsRaisedAndOneWithoutAStateIsSkipped()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;
        var seen = new TaskCompletionSource<TestEvent>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TestChanged += (_, e) => seen.TrySetResult(e);

        var noState = Example("test.event.json");
        noState["data"]!["state"] = null;
        await ServiceClientTests.Send(server, noState);
        await ServiceClientTests.Send(server, Example("test.event.json"));

        var run = (await seen.Task.WaitAsync(Patience)).State!.Run!;
        Assert.Equal((1200, 80, true), (run.Seconds, run.LastedS, run.Stopping));
        Assert.Equal(1, client.SkippedEvents);
        Assert.True(client.IsConnected);
        Assert.Equal("test", Protocol.TestEvent);
    }
}
