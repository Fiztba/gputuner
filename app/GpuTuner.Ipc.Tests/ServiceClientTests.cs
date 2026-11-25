using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

public sealed class ServiceClientTests
{
    internal static string UniquePipe() => "GPUTuner2.Test." + Guid.NewGuid().ToString("N");

    internal static string Schema(string name) =>
        File.ReadAllText(Path.Combine(SchemaRoundTripTests.SchemaDirectory(), name));

    internal static Task Send(Stream stream, JsonNode node) =>
        Framing.WriteFrameAsync(stream, Encoding.UTF8.GetBytes(node.ToJsonString()));

    internal static async Task<JsonNode> Receive(Stream stream) =>
        JsonNode.Parse((await Framing.ReadFrameAsync(stream))!)!;

    internal static async Task<(ServiceClient Client, NamedPipeServerStream Server)> ConnectPair()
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

        var ex = await Assert.ThrowsAnyAsync<ServiceErrorException>(() => call);
        Assert.Equal(ErrorCode.UnknownMethod, ex.Code);
        Assert.Equal("get_baseline", ex.Method);
        Assert.Contains("unknown method", ex.Message);
        // unknown_method has its own type: the service is older than this client.
        Assert.IsType<OlderServiceException>(ex);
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
    public async Task SystemTelemetryEventIsRaisedApartFromGpuTelemetry()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var gpuEvents = 0;
        var seen = new TaskCompletionSource<SystemTelemetryEvent>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TelemetryReceived += (_, _) => Interlocked.Increment(ref gpuEvents);
        client.SystemTelemetryReceived += (_, e) => seen.TrySetResult(e);
        await Send(server, JsonNode.Parse(Schema("system_telemetry.event.json"))!);

        var sample = (await seen.Task.WaitAsync(TimeSpan.FromSeconds(5))).Sample;
        Assert.Equal(1762790401000, sample.TimestampMs);
        Assert.True(sample.OnAc);
        Assert.True(sample.Discharging);
        Assert.Equal(-18250, sample.BatteryRateMw);
        Assert.True(sample.BatteryAssist);
        Assert.Equal(0, gpuEvents);
        Assert.Equal(0, client.SkippedEvents);
    }

    [Fact]
    public async Task NotPermittedIsADistinctExceptionType()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetAdapterRatingAsync(330000);
        var request = await Receive(server);
        Assert.Equal("set_adapter_rating", request["method"]!.GetValue<string>());
        Assert.Equal(330000, request["params"]!["rating_mw"]!.GetValue<int>());
        var error = JsonNode.Parse(Schema("error.response.json"))!;
        error["id"] = request["id"]!.GetValue<int>();
        error["error"]!["code"] = "access_denied";
        error["error"]!["message"] = "changing machine settings needs an administrator";
        await Send(server, error);

        var ex = await Assert.ThrowsAsync<NotPermittedException>(() => call);
        Assert.Equal(ErrorCode.AccessDenied, ex.Code);
        Assert.Equal("set_adapter_rating", ex.Method);
        Assert.Contains("administrator", ex.Message);

        // Any other refusal stays the plain error type, so the two can be told apart.
        var refused = client.SetAdapterRatingAsync(1);
        request = await Receive(server);
        error["id"] = request["id"]!.GetValue<int>();
        error["error"]!["code"] = "invalid_params";
        await Send(server, error);
        var plain = await Assert.ThrowsAsync<ServiceErrorException>(() => refused);
        Assert.IsNotType<NotPermittedException>(plain);
        Assert.Equal(ErrorCode.InvalidParams, plain.Code);
    }

    [Fact]
    public async Task AServiceWithoutAdministratorRightsIsADistinctExceptionType()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetAdapterRatingAsync(330000);
        var request = await Receive(server);
        var error = JsonNode.Parse(Schema("error.service_not_elevated.response.json"))!;
        Assert.Equal("service_not_elevated", error["error"]!["code"]!.GetValue<string>());
        error["id"] = request["id"]!.GetValue<int>();
        await Send(server, error);

        var ex = await Assert.ThrowsAsync<ServiceNotElevatedException>(() => call);
        Assert.Equal(ErrorCode.ServiceNotElevated, ex.Code);
        Assert.Equal("set_adapter_rating", ex.Method);
        Assert.Contains("administrator rights", ex.Message);
        Assert.IsNotType<NotPermittedException>(ServiceErrorException.Create("x", ex.Code, "y"));
        Assert.Equal(
            "\"service_not_elevated\"",
            JsonSerializer.Serialize(ErrorCode.ServiceNotElevated, JsonOptions.Wire));
    }

    [Theory]
    [InlineData("error.starting.response.json", ErrorCode.Starting, "finding the hardware")]
    [InlineData("error.busy.response.json", ErrorCode.Busy, "client slot")]
    public async Task StartingAndBusyReachTheCallerWithTheirCode(string schema, ErrorCode code, string text)
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetSystemAsync();
        var request = await Receive(server);
        var error = JsonNode.Parse(Schema(schema))!;
        error["id"] = request["id"]!.GetValue<int>();
        await Send(server, error);

        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => call);
        Assert.Equal(code, ex.Code);
        Assert.Equal("get_system", ex.Method);
        Assert.Contains(text, ex.Message);
        // Neither ends the connection by itself: the same call can simply be made again.
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task ClearingTheAdapterRatingSendsAnExplicitNull()
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var clear = client.SetAdapterRatingAsync(null);
        var request = await Receive(server);
        // The service refuses a request that leaves rating_mw out, so null must be written.
        Assert.Equal("{\"rating_mw\":null}", request["params"]!.ToJsonString());
        var reply = JsonNode.Parse(Schema("get_settings.response.json"))!;
        reply["id"] = request["id"]!.GetValue<int>();
        await Send(server, reply);
        Assert.Null((await clear).Settings.AdapterRatingMw);

        var history = client.GetSystemHistoryAsync(sinceMs: 5, maxSamples: 10);
        request = await Receive(server);
        Assert.Equal("get_system_history", request["method"]!.GetValue<string>());
        Assert.Equal("{\"since_ms\":5,\"max_samples\":10}", request["params"]!.ToJsonString());
        reply = JsonNode.Parse(Schema("get_system_history.response.json"))!;
        reply["id"] = request["id"]!.GetValue<int>();
        await Send(server, reply);
        var result = await history;
        Assert.Equal(3, result.Samples.Count);
        Assert.Null(result.Samples[2].BatteryAssist);
        Assert.Null(result.Samples[2].BatteryRateMw);
        Assert.Equal(0.5, result.BatteryAssist.AssistShare);
        Assert.Null(new BatteryAssistStats(0, 0).AssistShare);
    }

    [Fact]
    public void SystemFieldsAreReadAndDefaultWhenAnOlderServiceOmitsThem()
    {
        var system = JsonNode.Parse(Schema("get_system.response.json"))!["result"]!;
        var info = system.Deserialize<SystemInfo>(JsonOptions.Wire)!;
        Assert.Equal(
            [CapabilityId.BatteryTelemetry, CapabilityId.AdapterBudget, CapabilityId.CpuPower],
            info.SystemCapabilities.Select(c => c.Id));
        // The states the service really emits for a machine with a battery and an energy
        // meter: all read-only.
        Assert.All(info.SystemCapabilities, c => Assert.Equal(CapabilityState.ReadOnly, c.State));

        var report = JsonNode.Parse(Schema("get_report.response.json"))!["result"]!["report"]!;
        var listed = report["system_capabilities"].Deserialize<List<Capability>>(JsonOptions.Wire)!;
        Assert.Equal(
            [CapabilityId.BatteryTelemetry, CapabilityId.AdapterBudget, CapabilityId.CpuPower],
            listed.Select(c => c.Id));
        Assert.All(listed, c => Assert.Equal(CapabilityState.ReadOnly, c.State));

        system.AsObject().Remove("system_capabilities");
        Assert.Empty(system.Deserialize<SystemInfo>(JsonOptions.Wire)!.SystemCapabilities);

        var telemetry = JsonNode.Parse(Schema("get_telemetry.response.json"))!["result"]!;
        Assert.True(telemetry.Deserialize<GetTelemetryResult>(JsonOptions.Wire)!.System!.BatteryAssist);
        telemetry.AsObject().Remove("system");
        Assert.Null(telemetry.Deserialize<GetTelemetryResult>(JsonOptions.Wire)!.System);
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
        Assert.Equal(LimiterReason.BoardLimit,
            JsonSerializer.Deserialize<LimiterReason>("\"board_limit\"", JsonOptions.Wire));
        Assert.Equal(LimiterReason.VoltageReliability,
            JsonSerializer.Deserialize<LimiterReason>("\"voltage_reliability\"", JsonOptions.Wire));
        Assert.Equal("\"board_limit\"", JsonSerializer.Serialize(LimiterReason.BoardLimit, JsonOptions.Wire));
        var history = JsonNode.Parse(Schema("get_history.response.json"))!["result"]!
            .Deserialize<GetHistoryResult>(JsonOptions.Wire)!;
        Assert.Contains(history.Samples, s => s.Limiter is { RawMask: 0x600 } limiter
            && limiter.Reasons.SequenceEqual([LimiterReason.VoltageReliability, LimiterReason.BoardLimit]));
        // No catch-all member: stays strict rather than guessing a state.
        Assert.Throws<JsonException>(
            () => JsonSerializer.Deserialize<CapabilityState>("\"brand_new\"", JsonOptions.Wire));
        Assert.Throws<JsonException>(() => JsonSerializer.Deserialize<LimiterReason>("3", JsonOptions.Wire));
    }
}
