using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

public sealed class ServiceClientTests
{
    private static string UniquePipe() => "GPUTuner2.Test." + Guid.NewGuid().ToString("N");

    private static string Schema(string name) =>
        File.ReadAllText(Path.Combine(SchemaRoundTripTests.SchemaDirectory(), name));

    private static Task Send(Stream stream, JsonNode node) =>
        Framing.WriteFrameAsync(stream, Encoding.UTF8.GetBytes(node.ToJsonString()));

    private static async Task<JsonNode> Receive(Stream stream) =>
        JsonNode.Parse((await Framing.ReadFrameAsync(stream))!)!;

    private static async Task<(ServiceClient Client, NamedPipeServerStream Server)> ConnectPair()
    {
        var name = UniquePipe();
        var server = new NamedPipeServerStream(
            name, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
        var accept = server.WaitForConnectionAsync();
        var result = await ServiceClient.ConnectAsync(TimeSpan.FromSeconds(5), name);
        await accept;
        Assert.True(result.ServiceRunning);
        return (result.Client!, server);
    }

    [Fact]
    public async Task MissingServiceIsAResultNotAnException()
    {
        var result = await ServiceClient.ConnectAsync(TimeSpan.FromMilliseconds(200), UniquePipe());

        Assert.False(result.ServiceRunning);
        Assert.Null(result.Client);
        Assert.False(string.IsNullOrWhiteSpace(result.Reason));
    }

    [Fact]
    public async Task IdsIncrementAndResponsesMatchById()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var hello = client.HelloAsync("test");
        var first = await Receive(server);
        var unsubscribe = client.UnsubscribeAsync();
        var second = await Receive(server);
        Assert.Equal(1, first["id"]!.GetValue<int>());
        Assert.Equal("hello", first["method"]!.GetValue<string>());
        Assert.Equal(2, second["id"]!.GetValue<int>());
        Assert.Equal("{}", second["params"]!.ToJsonString());

        // Answer out of order: each caller must still get its own result.
        var late = JsonNode.Parse(Schema("unsubscribe.response.json"))!;
        late["id"] = 2;
        await Send(server, late);
        var early = JsonNode.Parse(Schema("hello.response.json"))!;
        early["id"] = 1;
        await Send(server, early);

        Assert.True((await unsubscribe).WasSubscribed);
        Assert.Equal("0.1.0", (await hello).ServiceVersion);
    }

    [Fact]
    public async Task ServiceErrorBecomesTypedException()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetBaselineAsync("pci-0000");
        var request = await Receive(server);
        var error = JsonNode.Parse(Schema("error.response.json"))!;
        error["id"] = request["id"]!.GetValue<int>();
        await Send(server, error);

        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => call);
        Assert.Equal(ErrorCode.UnknownMethod, ex.Code);
        Assert.Equal("get_baseline", ex.Method);
        Assert.Contains("unknown method", ex.Message);
    }

    [Fact]
    public async Task TelemetryEventIsRaisedAndDisconnectFailsPendingCalls()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;

        var seen = new TaskCompletionSource<TelemetryEvent>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TelemetryReceived += (_, e) => seen.TrySetResult(e);
        await Send(server, JsonNode.Parse(Schema("telemetry.event.json"))!);
        var received = await seen.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal("pci-10de-2860-0100", received.Gpu);
        Assert.Equal(1762790401000, received.Sample.TimestampMs);

        var pending = client.GetReportAsync();
        await Receive(server);
        await server.DisposeAsync();

        await Assert.ThrowsAsync<ServiceDisconnectedException>(() => pending.WaitAsync(TimeSpan.FromSeconds(5)));
        Assert.False(client.IsConnected);
    }

    [Fact]
    public async Task BadEventOrThrowingHandlerIsSkippedWithoutDroppingTheConnection()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var calls = 0;
        var seen = new TaskCompletionSource<TelemetryEvent>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TelemetryReceived += (_, e) =>
        {
            if (Interlocked.Increment(ref calls) == 1) throw new InvalidOperationException("handler bug");
            seen.TrySetResult(e);
        };

        var unreadable = JsonNode.Parse(Schema("telemetry.event.json"))!;
        unreadable["data"] = "not an object";
        await Send(server, unreadable);                                    // skipped: unreadable
        await Send(server, JsonNode.Parse(Schema("telemetry.event.json"))!); // skipped: handler throws
        await Send(server, JsonNode.Parse(Schema("telemetry.event.json"))!);

        var received = await seen.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal("pci-10de-2860-0100", received.Gpu);
        Assert.True(client.IsConnected);
        Assert.Equal(2, client.SkippedEvents);
    }

    [Fact]
    public void UnknownEnumStringsReadAsTheCatchAllMember()
    {
        Assert.Equal(LimiterReason.Other,
            JsonSerializer.Deserialize<LimiterReason>("\"some_future_reason\"", JsonOptions.Wire));
        Assert.Equal(LimiterReason.ThermalHardware,
            JsonSerializer.Deserialize<LimiterReason>("\"thermal_hardware\"", JsonOptions.Wire));
        Assert.Equal(Provenance.Unknown,
            JsonSerializer.Deserialize<Provenance>("\"brand_new\"", JsonOptions.Wire));
        Assert.Equal("\"power_brake\"", JsonSerializer.Serialize(LimiterReason.PowerBrake, JsonOptions.Wire));
        // No catch-all member: stays strict rather than guessing a state.
        Assert.Throws<JsonException>(
            () => JsonSerializer.Deserialize<CapabilityState>("\"brand_new\"", JsonOptions.Wire));
        Assert.Throws<JsonException>(() => JsonSerializer.Deserialize<LimiterReason>("3", JsonOptions.Wire));
    }
}
