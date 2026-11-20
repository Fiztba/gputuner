using System.IO.Pipes;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The override side of the fake service: what a service that knows the power-ceiling
/// override would answer, in memory only, in the shapes of the examples in <c>schemas/</c>.
/// The first GPU of the <c>get_system</c> example starts with the <c>get_override</c> example
/// (another program's two values in its key); the second has no map. A write answers with its
/// example and makes that the GPU's state. A test stages a state with <see cref="State"/> and
/// may put an answer of its own in front with <see cref="Respond"/>. Nothing here touches the
/// registry or any hardware.
/// </summary>
internal sealed class FakeOverride
{
    public const string Gpu = "pci-10de-2860-0100";
    public const string OtherGpu = "pci-8086-a788-0002";

    private readonly object _gate = new();
    private readonly List<JsonNode> _requests = [];
    private JsonObject _state = Example(Methods.GetOverride);
    private bool _allow;

    /// <summary>The <c>state</c> of a schema example's answer.</summary>
    public static JsonObject Example(string method) =>
        FakeService.Example(method)["result"]!["state"]!.DeepClone().AsObject();

    /// <summary>
    /// Asked first for every request; an answer other than null is sent as it is, and the
    /// fake's own state is left alone. It may wait before it answers.
    /// </summary>
    public Func<JsonNode, Task<JsonNode?>>? Respond { get; set; }

    /// <summary>Replaces the first GPU's state.</summary>
    public void State(JsonObject state)
    {
        lock (_gate) _state = state;
    }

    /// <summary>Changes the first GPU's state.</summary>
    public void State(Action<JsonObject> change)
    {
        lock (_gate) change(_state);
    }

    /// <summary>The machine switch the fake reports.</summary>
    public bool Allow
    {
        get { lock (_gate) return _allow; }
        set { lock (_gate) _allow = value; }
    }

    public int Count(string method)
    {
        lock (_gate) return _requests.Count(r => r["method"]!.GetValue<string>() == method);
    }

    public List<JsonNode> Requests(string method)
    {
        lock (_gate) return _requests.Where(r => r["method"]!.GetValue<string>() == method).ToList();
    }

    /// <summary>Every method asked so far, in order.</summary>
    public List<string> Asked()
    {
        lock (_gate) return _requests.Select(r => r["method"]!.GetValue<string>()).ToList();
    }

    /// <summary>The <c>override</c> event the service would push for the first GPU's state as it is.</summary>
    public JsonNode Event()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.OverrideEvent,
                ["data"] = new JsonObject { ["state"] = _state.DeepClone() },
            };
        }
    }

    public static JsonNode Ok(JsonObject result) => new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = result };

    /// <summary>An error answer with the code and the service's sentence given.</summary>
    public static JsonNode Refusal(string code, string message)
    {
        var node = FakeService.Error(code);
        node["error"]!["message"] = message;
        return node;
    }

    /// <summary>The state of a GPU for which no image was given.</summary>
    public static JsonObject NoMap(string gpu)
    {
        var state = Example(Methods.GetOverride);
        state["gpu"] = gpu;
        state["image"] = null;
        state["map"] = null;
        state["no_map_reason"] = "no firmware image has been given for this GPU";
        state["key_values"] = new JsonArray();
        return state;
    }

    /// <summary>The answer function for <see cref="FakeService.ServeRequestsAsync"/>.</summary>
    public async Task<JsonNode?> AnswerAsync(JsonNode request)
    {
        lock (_gate) _requests.Add(request.DeepClone());
        if (Respond is { } respond && await respond(request) is { } own) return own;

        var method = request["method"]!.GetValue<string>();
        var gpu = request["params"]?["gpu"]?.GetValue<string>();
        lock (_gate)
        {
            switch (method)
            {
                case Methods.GetSettings:
                    return Ok(new JsonObject
                    {
                        ["settings"] = new JsonObject { ["adapter_rating_mw"] = null, ["allow_unvalidated_overrides"] = _allow },
                    });
                case Methods.SetAllowUnvalidatedOverrides:
                    _allow = request["params"]!["allow"]!.GetValue<bool>();
                    return Ok(new JsonObject
                    {
                        ["settings"] = new JsonObject { ["adapter_rating_mw"] = 330000, ["allow_unvalidated_overrides"] = _allow },
                    });
                case Methods.GetOverride:
                    return Ok(new JsonObject { ["state"] = gpu == Gpu ? _state.DeepClone() : NoMap(gpu ?? OtherGpu) });
                case Methods.ApplyOverride or Methods.KeepOverride or Methods.RemoveOverride or Methods.RemoveForeignOverride:
                    var answer = FakeService.Example(method);
                    // The apply example writes the proof; a request for ceilings writes ceilings.
                    if (method == Methods.ApplyOverride && request["params"]!["request"]!["proof"]!.GetValue<bool>() == false)
                    {
                        answer["result"]!["state"]!["own"]!["proof"] = false;
                    }

                    _state = answer["result"]!["state"]!.DeepClone().AsObject();
                    return answer;
                default:
                    return null; // The example answers.
            }
        }
    }
}

/// <summary>
/// The window's view model on a UI thread, connected through a real pipe to a fake service
/// that knows the override, with the page's questions, the window's rights and the restart as
/// administrator all given by the test. Nothing here reaches the real service, the registry or
/// any hardware, and nothing is ever started elevated.
/// </summary>
internal sealed class OverrideSession : IAsyncDisposable
{
    private readonly bool _ownsUi;

    private OverrideSession(UiThread? ui)
    {
        _ownsUi = ui is null;
        Ui = ui ?? new UiThread();
    }

    public FakeService Service { get; } = new();

    public FakeOverride Fake { get; } = new();

    public UiThread Ui { get; }

    public MainViewModel Window { get; private set; } = null!;

    public OverrideViewModel Page => Window.OverrideCard;

    /// <summary>Whether the window runs as administrator, as the page is told.</summary>
    public bool Elevated { get; set; }

    /// <summary>Every question the page asked, in order.</summary>
    public List<string> Questions { get; } = [];

    /// <summary>The answers to the questions, in order; "yes" once they run out.</summary>
    public Queue<bool> Answers { get; } = new();

    /// <summary>What "Restart as administrator" comes to; never a real restart.</summary>
    public ElevatedRestart RestartOutcome { get; set; } = ElevatedRestart.Declined;

    public int Restarts { get; private set; }

    public int Shutdowns { get; private set; }

    /// <summary>Every GPU the page asked the Tuning card to read again, in order.</summary>
    public List<string> TuningReads { get; } = [];

    /// <summary>The connection the window is on now (the latest one accepted).</summary>
    public NamedPipeServerStream Connection { get; private set; } = null!;

    public static async Task<OverrideSession> StartAsync(
        Action<OverrideSession>? stage = null, TimeSpan? callTimeout = null, UiThread? ui = null)
    {
        var session = new OverrideSession(ui);
        try
        {
            stage?.Invoke(session);
            session.Window = await session.Ui.Run(() =>
            {
                var window = new MainViewModel(session.Ui.Post, session.Service.PipeName);
                var page = window.OverrideCard;
                page.IsElevated = () => session.Elevated;
                page.Restart = () =>
                {
                    session.Restarts++;
                    return session.RestartOutcome;
                };
                page.Shutdown = () => session.Shutdowns++;
                page.Confirm = question =>
                {
                    session.Questions.Add(question);
                    return session.Answers.Count == 0 || session.Answers.Dequeue();
                };
                var tuning = page.ReadTuningAgain;
                page.ReadTuningAgain = gpu =>
                {
                    session.TuningReads.Add(gpu);
                    tuning?.Invoke(gpu);
                };
                if (callTimeout is { } timeout)
                {
                    page.CallTimeout = timeout;
                    page.WriteTimeout = timeout;
                }

                window.Start();
                return window;
            });
            await session.AcceptAsync();
            return session;
        }
        catch
        {
            await session.DisposeAsync();
            throw;
        }
    }

    /// <summary>Takes the window's next connection and waits until the page has read the selected GPU.</summary>
    public async Task AcceptAsync()
    {
        Connection = await Service.AcceptAsync();
        _ = FakeService.ServeRequestsAsync(Connection, Fake.AnswerAsync);
        await Ui.Until(() => Window.IsConnected, "the window is connected");
        await Settled();
    }

    /// <summary>Waits until the page has nothing of its own in flight.</summary>
    public async Task Settled()
    {
        await Ui.Until(() => Page.IsIdle, "the page has finished");
        await Ui.RunAsync(() => Page.Busy);
        await Ui.Until(() => Page.IsIdle, "the page has finished");
    }

    /// <summary>Runs one of the page's buttons on the UI thread and waits until it has finished.</summary>
    public async Task Press(Func<OverrideViewModel, Task> button)
    {
        await Ui.RunAsync(() => button(Page));
        await Settled();
    }

    public Task<T> Read<T>(Func<OverrideViewModel, T> read) => Ui.Run(() => read(Page));

    /// <summary>Types into the three boxes (null leaves one as it is).</summary>
    public Task Type(string? power = null, string? core = null, string? board = null) => Ui.Run(() =>
    {
        if (power is not null) Page.PowerInput.Text = power;
        if (core is not null) Page.CoreInput.Text = core;
        if (board is not null) Page.BoardInput.Text = board;
    });

    public Task PushEventAsync() => FakeService.PushAsync(Connection, Fake.Event());

    public async ValueTask DisposeAsync()
    {
        if (Window is not null) await Window.DisposeAsync();
        if (_ownsUi) Ui.Dispose();
        await Service.DisposeAsync();
    }
}
