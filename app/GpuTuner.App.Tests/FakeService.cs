using System.IO;
using System.IO.Pipes;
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
    public static async Task<List<string>> ServeAsync(
        NamedPipeServerStream connection, Func<string, JsonNode?>? answer = null, string? closeAfter = null)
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
                catch (IOException)
                {
                    break; // The client closed its end.
                }

                if (frame is null) break;
                var request = JsonNode.Parse(frame)!;
                var method = request["method"]!.GetValue<string>();
                asked.Add(method);

                var reply = answer?.Invoke(method) ?? Example(method);
                reply["id"] = request["id"]!.GetValue<ulong>();
                await Framing.WriteFrameAsync(connection, Encoding.UTF8.GetBytes(reply.ToJsonString()));
                if (method == closeAfter)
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
