using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;
using static GpuTuner.Ipc.Tests.ServiceClientTests;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// A reply whose request is known but whose body cannot be read: it fails that request, at
/// once and with a reason, and nothing else. Before, the request was taken out of the waiting
/// list, the read of <c>ok</c> or <c>result</c> threw, the connection ended, and that one request
/// was never completed.
/// </summary>
public sealed class ReplyShapeTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    public static TheoryData<string, string> Malformed => new()
    {
        { "no ok", "{\"result\":{\"report\":{}}}" },
        { "ok is not true or false", "{\"ok\":\"yes\",\"result\":{\"report\":{}}}" },
        { "ok without a result", "{\"ok\":true}" },
        { "an error that is not an object", "{\"ok\":false,\"error\":\"broken\"}" },
        { "a refusal without its error", "{\"ok\":false}" },
    };

    [Theory]
    [MemberData(nameof(Malformed))]
    public async Task AReplyThatCannotBeReadFailsItsRequestAndNothingElse(string what, string body)
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var report = client.GetReportAsync();
        var first = await Receive(server);
        var settings = client.GetSettingsAsync();
        var second = await Receive(server);

        var reply = JsonNode.Parse(body)!;
        reply["id"] = first["id"]!.GetValue<int>();
        await Send(server, reply);

        // The request is completed, with the failure, not left waiting.
        var ex = await Assert.ThrowsAsync<ServiceDisconnectedException>(() => report.WaitAsync(Patience));
        Assert.IsType<JsonException>(ex.InnerException);
        Assert.Contains("get_report", ex.Message);
        Assert.True(client.IsConnected, what);

        // The other request still gets its own answer on the same connection.
        var answer = JsonNode.Parse(Schema("get_settings.response.json"))!;
        answer["id"] = second["id"]!.GetValue<int>();
        await Send(server, answer);
        Assert.NotNull((await settings.WaitAsync(Patience)).Settings);
        Assert.True(client.IsConnected);
    }

    [Theory]
    [InlineData("{}")]
    [InlineData("{\"settings\":null}")]
    public async Task ARatingAnswerWithoutItsSettingsFailsItsRequestAndNothingElse(string result)
    {
        var (client, server) = await ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var rating = client.SetAdapterRatingAsync(300_000);
        var request = await Receive(server);
        await Send(server, new JsonObject
        {
            ["id"] = request["id"]!.GetValue<int>(),
            ["ok"] = true,
            ["result"] = JsonNode.Parse(result),
        });

        // An answer that does not say what is stored is one this version cannot read, as a reply
        // without "ok" or "result" is; the window then says so, and does not read it as stored.
        var ex = await Assert.ThrowsAsync<ServiceDisconnectedException>(() => rating.WaitAsync(Patience));
        Assert.IsType<JsonException>(ex.InnerException);
        Assert.Contains("set_adapter_rating", ex.Message);
        Assert.True(client.IsConnected);

        // With its settings the same answer is read.
        var again = client.SetAdapterRatingAsync(300_000);
        var second = await Receive(server);
        var answer = JsonNode.Parse(Schema("set_adapter_rating.response.json"))!;
        answer["id"] = second["id"]!.GetValue<int>();
        await Send(server, answer);
        Assert.NotNull((await again.WaitAsync(Patience)).Settings);
    }
}
