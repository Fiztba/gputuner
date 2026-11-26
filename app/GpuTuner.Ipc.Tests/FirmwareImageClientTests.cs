using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// <c>put_firmware_image</c> through <see cref="ServiceClient"/>: one piece against the wire
/// examples, and a whole image sent in pieces against a pipe the test serves itself. Every
/// image here is made of bytes in memory; no file is read or written, and nothing reaches a
/// real service.
/// </summary>
public sealed class FirmwareImageClientTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private static JsonNode Example(string name) => TuningClientTests.Example(name);

    /// <summary>Collects every report at once, on the thread that reports it, in order.</summary>
    private sealed class Reports : IProgress<long>
    {
        public List<long> Seen { get; } = [];

        public void Report(long value)
        {
            lock (Seen) Seen.Add(value);
        }
    }

    /// <summary>An image of <paramref name="length"/> bytes that differ from piece to piece and end in the example's four.</summary>
    private static byte[] Image(int length)
    {
        var bytes = new byte[length];
        for (var i = 0; i < length; i++) bytes[i] = (byte)(i * 7 + i / 4096);
        if (length >= 4) new byte[] { 0x00, 0x11, 0xaa, 0x55 }.CopyTo(bytes, length - 4);
        return bytes;
    }

    /// <summary>The answer to a piece: what has been received so far, and the state only once all of it has.</summary>
    private static JsonNode PieceAnswer(JsonNode request)
    {
        var parameters = request["params"]!;
        var total = parameters["total_bytes"]!.GetValue<long>();
        var received = parameters["offset"]!.GetValue<long>() + parameters["data_hex"]!.GetValue<string>().Length / 2;
        var answer = Example("put_firmware_image.response.json");
        answer["id"] = request["id"]!.GetValue<ulong>();
        answer["result"]!["received_bytes"] = received;
        answer["result"]!["total_bytes"] = total;
        if (received < total)
        {
            answer["result"]!["state"] = null;
        }
        else
        {
            answer["result"]!["state"]!["image"]!["bytes"] = total;
            answer["result"]!["state"]!["image"]!["sha256"] = parameters["sha256"]!.GetValue<string>();
        }

        return answer;
    }

    [Fact]
    public async Task OnePieceIsSentAsTheExampleHasItAndItsAnswerReadsTheState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.PutFirmwareImageAsync(new PutFirmwareImageParams(
            Gpu, 262148, 262144, "0011aa55", "5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d"));
        await TuningClientTests.AnswerAsync(
            server, "put_firmware_image.request.json", Example("put_firmware_image.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal(262148, result.ReceivedBytes);
        Assert.Equal(262148, result.TotalBytes);
        var state = result.State!;
        Assert.Equal(Gpu, state.Gpu);
        Assert.Equal(262148, state.Image!.Bytes);
        Assert.True(state.Image.Stored);
        Assert.Equal(1762790400, state.Image.TakenAtUnixS);
        Assert.Equal("95.06.25.00.4A", state.Map!.FirmwareVersion);
        Assert.Equal(KeyEffect.NoValues, state.Map.KeyEffect);
        Assert.Equal("put_firmware_image", Methods.PutFirmwareImage);
    }

    [Fact]
    public void TheHexadecimalAndTheHashAreLowerCaseAsTheExampleWritesThem()
    {
        Assert.Equal("0011aa55", ServiceClient.LowerHex([0x00, 0x11, 0xaa, 0x55]));
        Assert.Equal(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ServiceClient.Sha256Hex("abc"u8));
        Assert.Equal(2 * 1024 * 1024, Protocol.FirmwareImageMaxBytes);
        Assert.Equal(256 * 1024, Protocol.FirmwarePieceMaxBytes);
    }

    [Fact]
    public async Task AnImageThatFitsOnePieceIsSentWholeAndTheAnswersStateIsReturned()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var image = Image(1000);
        var reports = new Reports();
        var sending = client.SendFirmwareImageAsync(Gpu, image, reports);
        var request = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(server, PieceAnswer(request));
        var state = await sending.WaitAsync(Patience);

        Assert.Equal(Methods.PutFirmwareImage, request["method"]!.GetValue<string>());
        var expected = new JsonObject
        {
            ["gpu"] = Gpu,
            ["total_bytes"] = 1000,
            ["offset"] = 0,
            ["data_hex"] = ServiceClient.LowerHex(image),
            ["sha256"] = ServiceClient.Sha256Hex(image),
        };
        Assert.True(JsonNode.DeepEquals(expected, request["params"]), request["params"]!.ToJsonString());
        Assert.Equal(1000, state!.Image!.Bytes);
        Assert.Equal(ServiceClient.Sha256Hex(image), state.Image.Sha256);
        Assert.Equal([1000L], reports.Seen);
    }

    [Fact]
    public async Task ALongerImageGoesInPiecesInOrderWithTheirOffsetsAndTheWholeFilesSizeAndHash()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        // Two whole pieces and the example's last four bytes.
        var image = Image(2 * Protocol.FirmwarePieceMaxBytes + 4);
        var sha256 = ServiceClient.Sha256Hex(image);
        var reports = new Reports();
        var sending = client.SendFirmwareImageAsync(Gpu, image, reports);
        var requests = new List<JsonNode>();
        for (var i = 0; i < 3; i++)
        {
            var request = await ServiceClientTests.Receive(server);
            requests.Add(request);
            await ServiceClientTests.Send(server, PieceAnswer(request));
        }

        var state = await sending.WaitAsync(Patience);

        Assert.All(requests, r => Assert.Equal(Methods.PutFirmwareImage, r["method"]!.GetValue<string>()));
        Assert.Equal([0L, 262144L, 524288L], requests.Select(r => r["params"]!["offset"]!.GetValue<long>()));
        Assert.Equal(
            [2 * 262144, 2 * 262144, 8],
            requests.Select(r => r["params"]!["data_hex"]!.GetValue<string>().Length));
        Assert.All(requests, r =>
        {
            Assert.Equal(Gpu, r["params"]!["gpu"]!.GetValue<string>());
            Assert.Equal(image.Length, r["params"]!["total_bytes"]!.GetValue<long>());
            Assert.Equal(sha256, r["params"]!["sha256"]!.GetValue<string>());
        });
        // The pieces put together are the file, in lower-case hexadecimal.
        var hex = string.Concat(requests.Select(r => r["params"]!["data_hex"]!.GetValue<string>()));
        Assert.Equal(ServiceClient.LowerHex(image), hex);
        Assert.Equal(hex.ToLowerInvariant(), hex);
        // The last piece reads as the example's, but for the offset and the size of this file.
        Assert.Equal("0011aa55", requests[2]["params"]!["data_hex"]!.GetValue<string>());
        Assert.Equal([262144L, 524288L, 524292L], reports.Seen);
        Assert.Equal(524292, state!.Image!.Bytes);
        Assert.Equal(sha256, state.Image.Sha256);
    }

    [Fact]
    public async Task ARefusalInTheMiddleIsThrownAndNothingMoreIsSent()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var image = Image(3 * Protocol.FirmwarePieceMaxBytes);
        var reports = new Reports();
        var sending = client.SendFirmwareImageAsync(Gpu, image, reports);
        var first = await ServiceClientTests.Receive(server);
        await ServiceClientTests.Send(server, PieceAnswer(first));
        var second = await ServiceClientTests.Receive(server);
        var refusal = Example("error.response.json");
        refusal["id"] = second["id"]!.GetValue<ulong>();
        refusal["error"]!["code"] = "invalid_params";
        refusal["error"]!["message"] = "the piece starts at 262144 but 0 bytes have been received";
        await ServiceClientTests.Send(server, refusal);

        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => sending.WaitAsync(Patience));
        Assert.Equal(ErrorCode.InvalidParams, ex.Code);
        Assert.Equal(Methods.PutFirmwareImage, ex.Method);
        Assert.Equal("the piece starts at 262144 but 0 bytes have been received", ex.Message);
        Assert.Equal([262144L], reports.Seen);
        Assert.Equal(262144L, second["params"]!["offset"]!.GetValue<long>());

        // The next thing on the wire is the next call, not a third piece.
        var read = client.GetOverrideAsync(Gpu);
        var next = await ServiceClientTests.Receive(server);
        Assert.Equal(Methods.GetOverride, next["method"]!.GetValue<string>());
        var reply = Example("get_override.response.json");
        reply["id"] = next["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        await read.WaitAsync(Patience);
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task WithoutTheOverrideLevelOrFromAnOlderServiceTheFirstPieceIsRefusedAndNoOtherIsSent()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        denied["error"]!["message"] = "this needs an elevated administrator";
        var sending = client.SendFirmwareImageAsync(Gpu, Image(2 * Protocol.FirmwarePieceMaxBytes));
        var asked = await ServiceClientTests.Receive(server);
        denied["id"] = asked["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, denied);
        Assert.Equal(
            Methods.PutFirmwareImage,
            (await Assert.ThrowsAsync<NotPermittedException>(() => sending.WaitAsync(Patience))).Method);

        var older = client.SendFirmwareImageAsync(Gpu, Image(10));
        asked = await ServiceClientTests.Receive(server);
        Assert.Equal(Methods.PutFirmwareImage, asked["method"]!.GetValue<string>());
        var unknown = Example("error.response.json");
        unknown["id"] = asked["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, unknown);
        await Assert.ThrowsAsync<OlderServiceException>(() => older.WaitAsync(Patience));
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task AnEmptyOrTooLongImageIsRefusedBeforeAnythingIsSent()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        await Assert.ThrowsAsync<ArgumentException>(() => client.SendFirmwareImageAsync(Gpu, Array.Empty<byte>()));
        await Assert.ThrowsAsync<ArgumentException>(
            () => client.SendFirmwareImageAsync(Gpu, new byte[Protocol.FirmwareImageMaxBytes + 1]));
        await Assert.ThrowsAsync<ArgumentNullException>(() => client.SendFirmwareImageAsync(null!, Image(4)));
        await Assert.ThrowsAsync<ArgumentNullException>(() => client.PutFirmwareImageAsync(null!));

        // Nothing went out: the first request the server sees is this one.
        var read = client.GetOverrideAsync(Gpu);
        var next = await ServiceClientTests.Receive(server);
        Assert.Equal(Methods.GetOverride, next["method"]!.GetValue<string>());
        var reply = Example("get_override.response.json");
        reply["id"] = next["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        await read.WaitAsync(Patience);
    }

    [Fact]
    public async Task AnImageOfTheLargestSizeGoesInEightWholePieces()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var image = Image(Protocol.FirmwareImageMaxBytes);
        var sending = client.SendFirmwareImageAsync(Gpu, image);
        var offsets = new List<long>();
        for (var i = 0; i < 8; i++)
        {
            var request = await ServiceClientTests.Receive(server);
            offsets.Add(request["params"]!["offset"]!.GetValue<long>());
            Assert.Equal(2 * Protocol.FirmwarePieceMaxBytes, request["params"]!["data_hex"]!.GetValue<string>().Length);
            await ServiceClientTests.Send(server, PieceAnswer(request));
        }

        var state = await sending.WaitAsync(Patience);
        Assert.Equal(Enumerable.Range(0, 8).Select(i => (long)i * Protocol.FirmwarePieceMaxBytes), offsets);
        Assert.Equal(Protocol.FirmwareImageMaxBytes, state!.Image!.Bytes);
    }
}
