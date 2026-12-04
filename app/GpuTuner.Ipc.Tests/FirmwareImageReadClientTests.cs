using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// <c>read_firmware_image</c> through <see cref="ServiceClient"/>, and the two fields it brings
/// into the override's state (<c>image_read</c>, and <c>source</c> in its <c>image</c>), against a
/// pipe the test serves itself with answers made from the <c>get_override</c> example. Nothing
/// reaches a real service, and nothing is read from any GPU.
/// </summary>
public sealed class FirmwareImageReadClientTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    /// <summary>The <c>get_override</c> example's state, with the new fields as a service that knows them sends them.</summary>
    private static JsonObject StateWith(string? source, bool possible, string? reason)
    {
        var state = TuningClientTests.Example("get_override.response.json")["result"]!["state"]!.DeepClone().AsObject();
        if (source is not null) state["image"]!["source"] = source;
        state["image_read"] = new JsonObject { ["possible"] = possible, ["reason"] = reason };
        return state;
    }

    private static JsonNode Answer(JsonNode request, JsonNode result) => new JsonObject
    {
        ["id"] = request["id"]!.GetValue<ulong>(),
        ["ok"] = true,
        ["result"] = result,
    };

    private static JsonNode Refusal(JsonNode request, string code, string message)
    {
        var refusal = TuningClientTests.Example("error.response.json");
        refusal["id"] = request["id"]!.GetValue<ulong>();
        refusal["error"]!["code"] = code;
        refusal["error"]!["message"] = message;
        return refusal;
    }

    [Fact]
    public async Task TheRequestNamesTheGpuAndAReadAnswerCarriesTheImageFromTheDriver()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ReadFirmwareImageAsync(Gpu);
        var request = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(
            server, Answer(request, new JsonObject { ["read"] = true, ["state"] = StateWith("driver", true, null) }));
        var result = await call.WaitAsync(Patience);

        Assert.Equal("read_firmware_image", Methods.ReadFirmwareImage);
        Assert.Equal(Methods.ReadFirmwareImage, request["method"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(new JsonObject { ["gpu"] = Gpu }, request["params"]), request["params"]!.ToJsonString());
        Assert.True(result.Read);
        Assert.Equal(Gpu, result.State!.Gpu);
        Assert.Equal(ImageSource.Driver, result.State.Image!.Source);
        Assert.Equal(ImageSource.Driver, result.State.Image.SourceOrFile);
        Assert.Equal(new ImageReadState(true, null), result.State.ImageRead);
        Assert.True(result.State.ImageReadPossible);
    }

    [Fact]
    public async Task AnAnswerThatReadNothingSaysSoAndCarriesTheStateAsItIs()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ReadFirmwareImageAsync(Gpu);
        var request = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(
            server, Answer(request, new JsonObject { ["read"] = false, ["state"] = StateWith("file", true, null) }));
        var result = await call.WaitAsync(Patience);

        Assert.False(result.Read);
        Assert.Equal(ImageSource.File, result.State!.Image!.Source);
        Assert.Equal(262148, result.State.Image.Bytes);
    }

    [Fact]
    public async Task ARefusalAFailureNoRightsAndAnOlderServiceAreThrownAndTheConnectionStays()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        const string Sentence = "the driver's settings hold override values, so the image the driver has may not be the factory one";
        var refused = client.ReadFirmwareImageAsync(Gpu);
        var request = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(server, Refusal(request, "invalid_params", Sentence));
        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => refused.WaitAsync(Patience));
        Assert.Equal(ErrorCode.InvalidParams, ex.Code);
        Assert.Equal(Methods.ReadFirmwareImage, ex.Method);
        Assert.Equal(Sentence, ex.Message);

        var failed = client.ReadFirmwareImageAsync(Gpu);
        request = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(server, Refusal(request, "not_available", "the driver did not hand the image over"));
        Assert.Equal(
            ErrorCode.NotAvailable, (await Assert.ThrowsAsync<ServiceErrorException>(() => failed.WaitAsync(Patience))).Code);

        var denied = client.ReadFirmwareImageAsync(Gpu);
        request = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(server, Refusal(request, "access_denied", "this needs an elevated administrator"));
        Assert.Equal(
            Methods.ReadFirmwareImage, (await Assert.ThrowsAsync<NotPermittedException>(() => denied.WaitAsync(Patience))).Method);

        // An older service answers as it does to every method it does not know.
        var older = client.ReadFirmwareImageAsync(Gpu);
        request = await ServiceClientTests.Receive(server);
        var unknown = TuningClientTests.Example("error.response.json");
        unknown["id"] = request["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, unknown);
        await Assert.ThrowsAsync<OlderServiceException>(() => older.WaitAsync(Patience));
        Assert.True(client.IsConnected);

        await Assert.ThrowsAsync<ArgumentNullException>(() => client.ReadFirmwareImageAsync(null!));
    }

    [Fact]
    public void AStateFromAnOlderServiceReadsAsNotPossibleAndFromAFileAndIsWrittenBackWithoutTheFields()
    {
        var example = TuningClientTests.Example("get_override.response.json")["result"]!["state"]!.DeepClone().AsObject();
        example.Remove("image_read");
        example["image"]!.AsObject().Remove("source");

        var state = example.Deserialize<OverrideState>(JsonOptions.Wire)!;

        Assert.Null(state.ImageRead);
        Assert.False(state.ImageReadPossible);
        Assert.Null(state.Image!.Source);
        Assert.Equal(ImageSource.File, state.Image.SourceOrFile);
        var written = JsonNode.Parse(JsonSerializer.Serialize(state, JsonOptions.Wire))!;
        Assert.True(JsonNode.DeepEquals(example, written), written.ToJsonString());
    }

    [Fact]
    public void ASourceANewerServiceAddedReadsAsOtherAndAReasonIsKept()
    {
        var example = StateWith("vendor_tool", false, "the driver key holds override values another program wrote");

        var state = example.Deserialize<OverrideState>(JsonOptions.Wire)!;

        Assert.Equal(ImageSource.Other, state.Image!.Source);
        Assert.False(state.ImageReadPossible);
        Assert.Equal("the driver key holds override values another program wrote", state.ImageRead!.Reason);

        // The fields as a service that knows them writes them.
        var known = StateWith("driver", false, "the GPU's backend cannot read its firmware image");
        var written = JsonNode.Parse(JsonSerializer.Serialize(known.Deserialize<OverrideState>(JsonOptions.Wire), JsonOptions.Wire))!;
        Assert.True(JsonNode.DeepEquals(known, written), written.ToJsonString());
        Assert.Equal("\"driver\"", JsonSerializer.Serialize(ImageSource.Driver, JsonOptions.Wire));
        Assert.Equal("\"file\"", JsonSerializer.Serialize(ImageSource.File, JsonOptions.Wire));
    }
}
