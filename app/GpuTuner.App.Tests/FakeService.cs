using System.IO;
using System.IO.Pipes;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// A stand-in for the service on a pipe name of its own. It answers every request with the
/// example from <c>schemas/</c>, except where a test says otherwise. It always has an instance
/// listening, as the real service does, so the time a client takes to come back is the client's
/// own wait and not a wait for the name to appear.
/// </summary>
internal sealed class FakeService : IAsyncDisposable
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(15);
    private NamedPipeServerStream _listening;

    public FakeService()
    {
        PipeName = "GPUTuner2.Test." + Guid.NewGuid().ToString("N");
        _listening = Listen();
    }

    public string PipeName { get; }

    private NamedPipeServerStream Listen() => new(
        PipeName, PipeDirection.InOut, NamedPipeServerStream.MaxAllowedServerInstances,
        PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

    /// <summary>Waits for the next client and puts up a new listening instance at once.</summary>
    public async Task<NamedPipeServerStream> AcceptAsync()
    {
        var connection = _listening;
        await connection.WaitForConnectionAsync().WaitAsync(Patience);
        _listening = Listen();
        return connection;
    }

    /// <summary>The example answer for <paramref name="method"/> from the schemas folder.</summary>
    public static JsonNode Example(string method) => JsonNode.Parse(
        File.ReadAllText(Path.Combine(RepositoryFolder("schemas"), method + ".response.json")))!;

    /// <summary>
    /// An error answer: the <c>error.&lt;code&gt;.response.json</c> example when there is one,
    /// otherwise the general example with its code replaced.
    /// </summary>
    public static JsonNode Error(string code)
    {
        var schemas = RepositoryFolder("schemas");
        var own = Path.Combine(schemas, $"error.{code}.response.json");
        var node = JsonNode.Parse(
            File.ReadAllText(File.Exists(own) ? own : Path.Combine(schemas, "error.response.json")))!;
        node["error"]!["code"] = code;
        return node;
    }

    /// <summary>
    /// Answers requests on <paramref name="connection"/> until the client closes it; returns the
    /// methods asked, in order. <paramref name="answer"/> may return its own answer for a method,
    /// or null for the example. With <paramref name="closeAfter"/> the fake closes the connection
    /// itself once it has answered that method (and the client has read the answer).
    /// </summary>
    public static Task<List<string>> ServeAsync(
        NamedPipeServerStream connection, Func<string, JsonNode?>? answer = null, string? closeAfter = null) =>
        ServeRequestsAsync(
            connection,
            answer is null
                ? null
                : request => Task.FromResult(answer(request["method"]!.GetValue<string>())),
            closeAfter);

    /// <summary>
    /// <see cref="ServeAsync"/> for a fake that needs to see the whole request (which GPU, which
    /// values) or to take its time: <paramref name="answer"/> gets the request and may wait
    /// before it returns its answer, or null for the example. <paramref name="closeWhen"/> is
    /// asked after each answer, with the methods asked so far, whether the fake should close
    /// the connection now; it is asked too when an answer could not be written because the
    /// connection had already ended (its answer does not matter then: the connection is over).
    /// </summary>
    public static async Task<List<string>> ServeRequestsAsync(
        NamedPipeServerStream connection,
        Func<JsonNode, Task<JsonNode?>>? answer,
        string? closeAfter = null,
        Func<IReadOnlyList<string>, bool>? closeWhen = null)
    {
        var asked = new List<string>();
        try
        {
            while (true)
            {
                byte[]? frame;
                try
                {
                    frame = await Framing.ReadFrameAsync(connection).WaitAsync(Patience);
                }
                catch (Exception ex) when (ex is IOException or ObjectDisposedException)
                {
                    break; // The client closed its end, or a test closed this one.
                }

                if (frame is null) break;
                var request = JsonNode.Parse(frame)!;
                var method = request["method"]!.GetValue<string>();
                asked.Add(method);

                var reply = (answer is null ? null : await answer(request)) ?? Example(method);
                // The fake hangs up instead of answering, as a service that drops the connection does.
                if (ReferenceEquals(reply, Hangup)) break;
                reply["id"] = request["id"]!.GetValue<ulong>();
                try
                {
                    await WriteAsync(connection, reply);
                }
                catch (Exception ex) when (ex is IOException or ObjectDisposedException)
                {
                    // The connection was closed before the answer was written. What the request
                    // did stands, as at the service, and the connection is over: a fake that ends
                    // something when it drops the connection after an answer is told now.
                    closeWhen?.Invoke(asked);
                    break;
                }

                if (method == closeAfter || closeWhen?.Invoke(asked) == true)
                {
                    await Task.Run(connection.WaitForPipeDrain).WaitAsync(Patience);
                    break;
                }
            }
        }
        finally
        {
            await connection.DisposeAsync();
        }

        return asked;
    }

    /// <summary>
    /// An answer function's way of saying "close the connection without answering": the
    /// request was read, and its answer never comes.
    /// </summary>
    public static JsonNode Hangup { get; } = new JsonObject { ["hangup"] = true };

    /// <summary>The example of the pushed event <paramref name="name"/> from the schemas folder.</summary>
    public static JsonNode EventExample(string name) => JsonNode.Parse(
        File.ReadAllText(Path.Combine(RepositoryFolder("schemas"), name + ".event.json")))!;

    /// <summary>
    /// Pushes an event on a connection that <see cref="ServeAsync"/> is answering. An answer and
    /// an event never interleave on the pipe: each is written whole.
    /// </summary>
    public static Task PushAsync(NamedPipeServerStream connection, JsonNode message) =>
        WriteAsync(connection, message);

    private static readonly ConditionalWeakTable<Stream, SemaphoreSlim> WriteLocks = new();

    private static async Task WriteAsync(Stream connection, JsonNode message)
    {
        var gate = WriteLocks.GetValue(connection, _ => new SemaphoreSlim(1, 1));
        await gate.WaitAsync().WaitAsync(Patience);
        try
        {
            await Framing.WriteFrameAsync(connection, Encoding.UTF8.GetBytes(message.ToJsonString()));
        }
        finally
        {
            gate.Release();
        }
    }

    /// <summary>Finds <paramref name="name"/> (a folder of the repository) above the test binaries.</summary>
    public static string RepositoryFolder(string name)
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir is not null; dir = dir.Parent)
        {
            var candidate = Path.Combine(dir.FullName, name);
            if (Directory.Exists(candidate) && File.Exists(Path.Combine(dir.FullName, "Cargo.toml")))
            {
                return candidate;
            }
        }

        throw new DirectoryNotFoundException($"Could not find '{name}' above the test binaries.");
    }

    public async ValueTask DisposeAsync() => await _listening.DisposeAsync();
}
