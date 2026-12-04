using System.IO.Pipes;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// The budget side of the fake service, with the CPU limits: what a service that knows them would
/// answer, in memory only, in the shapes of the examples in <c>schemas/</c>. It starts with the
/// <c>get_budget</c> example (nothing stored) and the <c>get_cpu_cap</c> example (three groups, no
/// limit). A change answers with the state afterwards and makes that the state. A test stages a
/// state with <see cref="State"/> or <see cref="Cap(JsonObject)"/> and may put an answer of its own
/// in front with <see cref="Respond"/>. Nothing here switches a real budget, sets a real limit,
/// runs a calibration or touches any hardware.
/// </summary>
internal sealed class FakeBudget
{
    private readonly object _gate = new();
    private readonly List<JsonNode> _requests = [];
    private JsonObject _state = Example(Methods.GetBudget);
    private JsonObject _cap = CapExample();

    /// <summary>The <c>get_cpu_cap</c> example's state: three groups, no limit, no hold, no incident.</summary>
    public static JsonObject CapExample() =>
        FakeService.Example(Methods.GetCpuCap)["result"]!["state"]!.DeepClone().AsObject();

    /// <summary>The <c>get_cpu_cap_held</c> example's state: limits on two groups, the guard holding two.</summary>
    public static JsonObject CapHeld() =>
        FakeService.Example("get_cpu_cap_held")["result"]!["state"]!.DeepClone().AsObject();

    /// <summary>The state of the <c>cpu_cap</c> event's example: limits of 3000 MHz, after the incident <c>dropped</c>.</summary>
    public static JsonObject CapEventExample() =>
        FakeService.EventExample(Protocol.CpuCapEvent)["data"]!["state"]!.DeepClone().AsObject();

    /// <summary>Replaces the CPU limits' state that <c>get_cpu_cap</c> answers.</summary>
    public void Cap(JsonObject state)
    {
        lock (_gate) _cap = state;
    }

    /// <summary>Changes the CPU limits' state.</summary>
    public void Cap(Action<JsonObject> change)
    {
        lock (_gate) change(_cap);
    }

    /// <summary>A copy of the CPU limits' state as it is.</summary>
    public JsonObject CurrentCap()
    {
        lock (_gate) return _cap.DeepClone().AsObject();
    }

    /// <summary>The <c>cpu_cap</c> event the service would push for the limits' state as it is.</summary>
    public JsonNode CapEvent()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.CpuCapEvent,
                ["data"] = new JsonObject { ["state"] = _cap.DeepClone() },
            };
        }
    }

    /// <summary>The <c>state</c> of a schema example's answer, by its file's name before ".response.json".</summary>
    public static JsonObject Example(string name) =>
        FakeService.Example(name)["result"]!["state"]!.DeepClone().AsObject();

    /// <summary>The state of the <c>budget</c> event's example: off, with everything stored.</summary>
    public static JsonObject Ready() =>
        FakeService.EventExample(Protocol.BudgetEvent)["data"]!["state"]!.DeepClone().AsObject();

    /// <summary>The state of the <c>set_budget_enabled</c> example: on and watching.</summary>
    public static JsonObject Watching() => Example(Methods.SetBudgetEnabled);

    public static JsonObject SteppingDown() => Example("get_budget_stepping_down");

    public static JsonObject Holding() => Example("get_budget_holding");

    public static JsonObject Rising() => Example("get_budget_rising");

    public static JsonObject CannotWatch() => Example("get_budget_cannot_watch");

    public static JsonObject Drain() => Example("get_budget_drain");

    /// <summary>A state as an older service sends it: with the clamp, a guard "not_watching", no total.</summary>
    public static JsonObject Older(bool enabled = false)
    {
        var state = Ready();
        state.Remove("measured");
        state["enabled"] = enabled;
        state["clamp"] = new JsonObject { ["status"] = enabled ? "holding" : "off", ["standing_cap_mhz"] = 2400 };
        state["guard"]!["status"] = enabled ? "not_watching" : "off";
        return state;
    }

    /// <summary>
    /// Asked first for every request; an answer other than null is sent as it is, and the fake's
    /// own state is left alone. It may wait before it answers.
    /// </summary>
    public Func<JsonNode, Task<JsonNode?>>? Respond { get; set; }

    /// <summary>Replaces the state.</summary>
    public void State(JsonObject state)
    {
        lock (_gate) _state = state;
    }

    /// <summary>Changes the state.</summary>
    public void State(Action<JsonObject> change)
    {
        lock (_gate) change(_state);
    }

    /// <summary>A copy of the state as it is.</summary>
    public JsonObject Current()
    {
        lock (_gate) return _state.DeepClone().AsObject();
    }

    public int Count(string method)
    {
        lock (_gate) return _requests.Count(r => r["method"]!.GetValue<string>() == method);
    }

    public List<JsonNode> Requests(string method)
    {
        lock (_gate) return _requests.Where(r => r["method"]!.GetValue<string>() == method).ToList();
    }

    /// <summary>The <c>budget</c> event the service would push for the state as it is.</summary>
    public JsonNode Event()
    {
        lock (_gate)
        {
            return new JsonObject
            {
                ["event"] = Protocol.BudgetEvent,
                ["data"] = new JsonObject { ["state"] = _state.DeepClone() },
            };
        }
    }

    public static JsonNode Ok(JsonObject state) =>
        new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = new JsonObject { ["state"] = state } };

    /// <summary>An error answer with the code and the service's sentence given.</summary>
    public static JsonNode Refusal(string code, string message)
    {
        var node = FakeService.Error(code);
        node["error"]!["message"] = message;
        return node;
    }

    /// <summary>The answer function for <see cref="FakeService.ServeRequestsAsync"/>.</summary>
    public async Task<JsonNode?> AnswerAsync(JsonNode request)
    {
        var method = request["method"]!.GetValue<string>();
        lock (_gate) _requests.Add(request.DeepClone());
        if (Respond is { } respond && await respond(request) is { } own) return own;
        return Answer(method, request["params"]);
    }

    /// <summary>
    /// Puts the limit in use right after a change, as the service would: the user's own limit,
    /// else the rating; and the measured total's limit with it. The fake's own bookkeeping.
    /// </summary>
    private void KeepLimitInUse()
    {
        long? Read(JsonNode? node) => node?.GetValue<long>();
        var inUse = Read(_state["total_draw_limit_mw"]) ?? Read(_state["adapter_rating_mw"]);
        _state["limit_in_use_mw"] = inUse;
        if (_state["measured"] is JsonObject measured) measured["limit_mw"] = inUse;
    }

    private JsonNode? Answer(string method, JsonNode? parameters)
    {
        lock (_gate)
        {
            switch (method)
            {
                case Methods.GetBudget:
                    return Ok(_state.DeepClone().AsObject());
                case Methods.GetCpuCap:
                    return Ok(_cap.DeepClone().AsObject());
                case Methods.SetCpuCap:
                    // The limits form: each class named gets its limit (null: none).
                    foreach (var limit in parameters!["limits"]!.AsArray())
                    {
                        var cls = limit!["class"]!.GetValue<int>();
                        var group = _cap["groups"]!.AsArray().First(g => g!["class"]!.GetValue<int>() == cls)!;
                        group["limit_mhz"] = limit["mhz"]?.DeepClone();
                    }

                    _cap["status"] = _cap["groups"]!.AsArray().Any(g => g!["limit_mhz"] is not null) ? "applied" : "none";
                    return Ok(_cap.DeepClone().AsObject());
                case Methods.ClearCpuCap:
                    foreach (var group in _cap["groups"]!.AsArray()) group!["limit_mhz"] = null;
                    _cap["status"] = "none";
                    return Ok(_cap.DeepClone().AsObject());
                case Methods.SetBudgetEnabled:
                    var on = parameters!["enabled"]!.GetValue<bool>();
                    _state["enabled"] = on;
                    var guard = _state["guard"]!.AsObject();
                    guard["status"] = on ? "watching" : "off";
                    guard["hold"] = null;
                    return Ok(_state.DeepClone().AsObject());
                case Methods.SetTotalDrawLimit:
                    _state["total_draw_limit_mw"] = parameters!["mw"]?.DeepClone();
                    KeepLimitInUse();
                    return Ok(_state.DeepClone().AsObject());
                case Methods.SetSystemReserve:
                    _state["reserve"] = parameters!["mw"] is { } mw
                        ? new JsonObject
                        {
                            ["mw"] = mw.DeepClone(),
                            ["origin"] = "entered",
                            ["at_unix_s"] = 1762790700,
                            ["idle_mw"] = null,
                            ["loaded_mw"] = null,
                            ["gpu_uncounted"] = false,
                        }
                        : null;
                    return Ok(_state.DeepClone().AsObject());
                case Methods.StartCalibration:
                    _state["calibration"] = new JsonObject
                    {
                        ["step"] = parameters!["step"]!.GetValue<string>(),
                        ["phase"] = "idle",
                        ["started_at_unix_s"] = 1762790600,
                        ["ends_at_unix_s"] = 1762790690,
                    };
                    return Ok(_state.DeepClone().AsObject());
                case Methods.CancelCalibration:
                    _state["calibration"] = null;
                    _state["last_calibration"] = Example(Methods.CancelCalibration)["last_calibration"]!.DeepClone();
                    return Ok(_state.DeepClone().AsObject());
                default:
                    return null; // The example answers.
            }
        }
    }
}

/// <summary>
/// The window's view model on a UI thread, connected through a real pipe to a fake service that
/// knows the adapter budget, with the page's questions and its clock given by the test. Nothing
/// here reaches the real service or any hardware, and nothing is ever switched on for real.
/// </summary>
internal sealed class BudgetSession : IAsyncDisposable
{
    private readonly bool _ownsUi;

    private BudgetSession(UiThread? ui)
    {
        _ownsUi = ui is null;
        Ui = ui ?? new UiThread();
    }

    public FakeService Service { get; } = new();

    public FakeBudget Fake { get; } = new();

    public UiThread Ui { get; }

    public MainViewModel Window { get; private set; } = null!;

    public BudgetViewModel Page => Window.BudgetCard;

    /// <summary>The CPU limits, which the Limits page shows and the budget page names the guard's holds by.</summary>
    public CpuCapViewModel Cap => Window.CpuCapCard;

    /// <summary>Every question the page asked, in order.</summary>
    public List<Question> Questions { get; } = [];

    /// <summary>The answers to the questions, in order; "go on" once they run out.</summary>
    public Queue<bool> Answers { get; } = new();

    /// <summary>The time on the page's clock, which only the test moves.</summary>
    public DateTimeOffset Clock
    {
        get => new(Interlocked.Read(ref _clockTicks), TimeSpan.Zero);
        set => Interlocked.Exchange(ref _clockTicks, value.UtcTicks);
    }

    private long _clockTicks = DateTimeOffset.FromUnixTimeSeconds(1762790620).UtcTicks;

    /// <summary>The connection the window is on now.</summary>
    public NamedPipeServerStream Connection { get; private set; } = null!;

    public static async Task<BudgetSession> StartAsync(
        Action<BudgetSession>? stage = null, TimeSpan? callTimeout = null, UiThread? ui = null)
    {
        var session = new BudgetSession(ui);
        try
        {
            stage?.Invoke(session);
            session.Window = await session.Ui.Run(() =>
            {
                var window = new MainViewModel(session.Ui.Post, session.Service.PipeName);
                var page = window.BudgetCard;
                page.Ask = question =>
                {
                    session.Questions.Add(question);
                    return session.Answers.Count == 0 || session.Answers.Dequeue() ? Answer.Go : Answer.Cancel;
                };
                page.Now = () => session.Clock;
                if (callTimeout is { } timeout)
                {
                    page.CallTimeout = timeout;
                    page.WriteTimeout = timeout;
                }

                window.Start();
                return window;
            });
            session.Connection = await session.Service.AcceptAsync();
            _ = FakeService.ServeRequestsAsync(session.Connection, session.Fake.AnswerAsync);
            await session.Ui.Until(() => session.Window.IsConnected, "the window is connected");
            await session.Settled();
            await session.Ui.Until(() => session.Page.State is not null || session.Page.StatusLine.Length > 0, "the budget is read");
            return session;
        }
        catch
        {
            await session.DisposeAsync();
            throw;
        }
    }

    /// <summary>
    /// Takes the window's next connection, after the one before ended, and waits until the window
    /// is connected on it and the page has read again.
    /// </summary>
    public async Task ReconnectAsync()
    {
        Connection = await Service.AcceptAsync();
        _ = FakeService.ServeRequestsAsync(Connection, Fake.AnswerAsync);
        await Ui.Until(() => Window.IsConnected, "the window is connected again");
        await Settled();
    }

    /// <summary>Waits until the page has nothing of its own in flight.</summary>
    public async Task Settled()
    {
        await Ui.Until(() => Page.IsIdle && Cap.IsIdle, "the page has finished");
        await Ui.RunAsync(() => Page.Busy);
        await Ui.RunAsync(() => Cap.Busy);
        await Ui.Until(() => Page.IsIdle && Cap.IsIdle, "the page has finished");
    }

    /// <summary>Runs one of the page's buttons on the UI thread and waits until it has finished.</summary>
    public async Task Press(Func<BudgetViewModel, Task> button)
    {
        await Ui.RunAsync(() => button(Page));
        await Settled();
    }

    public Task<T> Read<T>(Func<BudgetViewModel, T> read) => Ui.Run(() => read(Page));

    /// <summary>Pushes the <c>budget</c> event of <paramref name="state"/> and waits until the page shows it.</summary>
    public async Task PushAsync(JsonObject state)
    {
        Fake.State(state);
        var expected = state.ToJsonString();
        await FakeService.PushAsync(Connection, Fake.Event());
        await Ui.Until(
            () => Page.State is { } shown
                  && System.Text.Json.JsonSerializer.Serialize(shown, JsonOptions.Wire) is { } now
                  && JsonNode.DeepEquals(JsonNode.Parse(now), JsonNode.Parse(expected)),
            "the event is shown");
    }

    /// <summary>Pushes the <c>cpu_cap</c> event of <paramref name="state"/> and waits until the block shows it.</summary>
    public async Task PushCapAsync(JsonObject state)
    {
        Fake.Cap(state);
        var expected = state.ToJsonString();
        await FakeService.PushAsync(Connection, Fake.CapEvent());
        await Ui.Until(
            () => Cap.State is { } shown
                  && System.Text.Json.JsonSerializer.Serialize(shown, JsonOptions.Wire) is { } now
                  && JsonNode.DeepEquals(JsonNode.Parse(now), JsonNode.Parse(expected)),
            "the cpu_cap event is shown");
    }

    public async ValueTask DisposeAsync()
    {
        if (Window is not null) await Window.DisposeAsync();
        if (_ownsUi) Ui.Dispose();
        await Service.DisposeAsync();
    }
}
