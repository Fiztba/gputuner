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
internal sealed partial class FakeOverride
{
    public const string Gpu = "pci-10de-2860-0100";
    public const string OtherGpu = "pci-8086-a788-0002";

    /// <summary>When the fake's reloads begin, as the reload_driver example has it.</summary>
    public const long ReloadBegun = 1763467204;

    /// <summary>When the fake says it took a firmware image whose last piece it received.</summary>
    public const long ImageTaken = 1763640000;

    private readonly object _gate = new();
    private readonly List<JsonNode> _requests = [];
    private JsonObject _state = Example(Methods.GetOverride);
    private bool _allow;
    private JsonObject? _outcome;
    private int _readsLeft;
    private bool _dropDue;

    /// <summary>What reload_driver answers: <c>restarting</c>, or <c>windows_restart_needed</c> (then nothing changes).</summary>
    public string ReloadAnswer { get; set; } = "restarting";

    /// <summary>
    /// The state each reload that answers <c>restarting</c> comes back with, in order. A reload
    /// with none left, or with null, stays under way.
    /// </summary>
    public Queue<JsonObject?> Outcomes { get; } = new();

    /// <summary>Whether the fake drops the connection after it has answered <c>restarting</c>, as the service does.</summary>
    public bool DropOnReload { get; set; } = true;

    /// <summary>How many reads of the first GPU after the drop still say the reload is under way before its outcome shows.</summary>
    public int ReadsUnderWay { get; set; }

    /// <summary>Whether remove_override leaves the removal pending (the driver had loaded the values) instead of the example's <c>none</c>.</summary>
    public bool RemoveLeavesPending { get; set; }

    /// <summary>Methods whose next request is read and never answered: the connection is dropped. Nothing is done for it.</summary>
    public HashSet<string> HangUpOnce { get; } = [];

    /// <summary>Methods whose next request is carried out, and then the connection is dropped before the answer.</summary>
    public HashSet<string> LoseAnswerOnce { get; } = [];

    /// <summary>
    /// When set, a reload_driver is carried out at once and its answer is written only once this
    /// task has completed: a test can end the connection in between, as a client that gave up
    /// or a connection that broke would.
    /// </summary>
    public Task? ReloadAnswerHeld { get; set; }

    /// <summary>When the fake last dropped a connection after a reload, on <see cref="System.Diagnostics.Stopwatch"/>'s clock.</summary>
    public long DroppedAt { get; private set; }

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

    /// <summary>
    /// The state of a GPU for which no image was given, from a service that does not say whether
    /// it can read one (the example's own <c>image_read</c> is about the values in its key).
    /// </summary>
    public static JsonObject NoMap(string gpu)
    {
        var state = Example(Methods.GetOverride);
        state["gpu"] = gpu;
        state["image"] = null;
        state["map"] = null;
        state["no_map_reason"] = "no firmware image has been given for this GPU";
        state["key_values"] = new JsonArray();
        state.Remove("image_read");
        return state;
    }

    /// <summary>
    /// The state of a GPU for which no image is held, from a service that knows the read from the
    /// driver: <paramref name="possible"/> says whether it may be asked for, <paramref name="reason"/> why not.
    /// </summary>
    public static JsonObject NoImage(string gpu, bool possible, string? reason = null)
    {
        var state = NoMap(gpu);
        state["image_read"] = new JsonObject { ["possible"] = possible, ["reason"] = possible ? null : reason };
        return state;
    }

    /// <summary>The size of the image the fake "reads from the driver", as the development laptop's was.</summary>
    public const long DriverImageBytes = 666624;

    /// <summary>The hash of the image the fake "reads from the driver".</summary>
    public const string DriverImageSha256 = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";

    /// <summary>
    /// read_firmware_image as the service answers it, called with the gate held: while a map is
    /// held nothing is read; otherwise the first GPU's state takes an image "from the driver" and
    /// the put_firmware_image example's map. Nothing is read from anything.
    /// </summary>
    private JsonNode ReadImage(string? gpu)
    {
        if (gpu != Gpu) return Refusal("not_found", "no GPU with that id");
        if (_state["map"] is not null) return Ok(new JsonObject { ["read"] = false, ["state"] = _state.DeepClone() });
        _state = _state.DeepClone().AsObject();
        _state["image"] = new JsonObject
        {
            ["sha256"] = DriverImageSha256,
            ["bytes"] = DriverImageBytes,
            ["stored"] = true,
            ["taken_at_unix_s"] = ImageTaken,
            ["source"] = "driver",
        };
        _state["map"] = Example(Methods.PutFirmwareImage)["map"]!.DeepClone();
        _state["no_map_reason"] = null;
        return Ok(new JsonObject { ["read"] = true, ["state"] = _state.DeepClone() });
    }

    /// <summary>A state with the given status, made from a schema example's.</summary>
    public static JsonObject WithStatus(string example, string status, bool? proof = null)
    {
        var state = Example(example);
        state["status"] = status;
        if (proof is { } value && state["own"] is JsonObject own) own["proof"] = value;
        return state;
    }

    /// <summary>
    /// Asked after each answer on a connection: true once, after a reload answered
    /// <c>restarting</c>, so that the connection is dropped, as the service drops every client
    /// when the adapter is back. The reload's outcome shows from then on, after
    /// <see cref="ReadsUnderWay"/> reads. Asked too when the reload's answer could not be
    /// written because the connection had ended first: the service's reload ends whether or
    /// not its answer reached the client, and so does the fake's.
    /// </summary>
    public bool CloseNow(IReadOnlyList<string> asked)
    {
        lock (_gate)
        {
            if (asked.Count == 0 || asked[^1] != Methods.ReloadDriver || !_dropDue) return false;
            _dropDue = false;
            if (_readsLeft == 0) Settle();
            DroppedAt = System.Diagnostics.Stopwatch.GetTimestamp();
            return true;
        }
    }

    /// <summary>The reload under way ends at its outcome, if it has one.</summary>
    private void Settle()
    {
        if (_outcome is null) return;
        _state = _outcome;
        _outcome = null;
    }

    /// <summary>
    /// One piece of a firmware image: the answer says how much has been received, and with the
    /// last piece the first GPU's state takes the image and the put_firmware_image example's map.
    /// Called with the gate held.
    /// </summary>
    private JsonNode TakePiece(JsonNode parameters)
    {
        var total = parameters["total_bytes"]!.GetValue<long>();
        var received = parameters["offset"]!.GetValue<long>() + parameters["data_hex"]!.GetValue<string>().Length / 2;
        JsonNode? state = null;
        if (received >= total)
        {
            _state = _state.DeepClone().AsObject();
            _state["image"] = new JsonObject
            {
                ["sha256"] = parameters["sha256"]!.GetValue<string>(),
                ["bytes"] = total,
                ["stored"] = true,
                ["taken_at_unix_s"] = ImageTaken,
            };
            _state["map"] = Example(Methods.PutFirmwareImage)["map"]!.DeepClone();
            _state["no_map_reason"] = null;
            state = _state.DeepClone();
        }

        return Ok(new JsonObject { ["received_bytes"] = received, ["total_bytes"] = total, ["state"] = state });
    }

    /// <summary>The answer function for <see cref="FakeService.ServeRequestsAsync"/>.</summary>
    public async Task<JsonNode?> AnswerAsync(JsonNode request)
    {
        var method = request["method"]!.GetValue<string>();
        bool loseAnswer;
        lock (_gate)
        {
            _requests.Add(request.DeepClone());
            if (HangUpOnce.Remove(method)) return FakeService.Hangup;
            loseAnswer = LoseAnswerOnce.Remove(method);
        }

        if (Respond is { } respond && await respond(request) is { } own) return loseAnswer ? FakeService.Hangup : own;
        var answer = Answer(method, request);
        if (method == Methods.ReloadDriver && ReloadAnswerHeld is { } held) await held;
        if (!loseAnswer) return answer;
        lock (_gate)
        {
            // The work was done, and the connection goes before its answer: the drop that
            // follows a reload has happened.
            if (method == Methods.ReloadDriver && _dropDue)
            {
                _dropDue = false;
                if (_readsLeft == 0) Settle();
            }
        }

        return FakeService.Hangup;
    }

    private JsonNode? Answer(string method, JsonNode request)
    {
        var gpu = request["params"]?["gpu"]?.GetValue<string>();
        lock (_gate)
        {
            if (Auto && gpu == Gpu && AutoAnswerLocked(method, request) is { } auto) return auto;
            switch (method)
            {
                case Methods.ReloadDriver:
                    if (ReloadAnswer == "restarting")
                    {
                        _state = _state.DeepClone().AsObject();
                        _state["reload_begun_at_unix_s"] = ReloadBegun;
                        _outcome = Outcomes.Count > 0 ? Outcomes.Dequeue() : Auto ? AutoOutcomeLocked() : null;
                        _readsLeft = ReadsUnderWay;
                        _dropDue = DropOnReload;
                    }

                    return Ok(new JsonObject { ["state"] = _state.DeepClone(), ["answer"] = ReloadAnswer });
                case Methods.GetOverride when gpu == Gpu && _outcome is not null && !_dropDue:
                    if (_readsLeft == 0) Settle();
                    else _readsLeft--;
                    return Ok(new JsonObject { ["state"] = _state.DeepClone() });
                case Methods.RemoveOverride when RemoveLeavesPending:
                    var pending = FakeService.Example(method);
                    pending["result"]!["state"]!["status"] = "removal_pending";
                    _state = pending["result"]!["state"]!.DeepClone().AsObject();
                    return pending;
                case Methods.PutFirmwareImage:
                    return TakePiece(request["params"]!);
                case Methods.ReadFirmwareImage:
                    return ReadImage(gpu);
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
    public List<Question> Questions { get; } = [];

    /// <summary>The answers to the questions with one button that goes on, in order; "go on" once they run out.</summary>
    public Queue<bool> Answers { get; } = new();

    /// <summary>Every question with two buttons that go on (the removal), in order; it is in <see cref="Questions"/> too.</summary>
    public List<Question> Choices { get; } = [];

    /// <summary>
    /// The answers to the removal, in order; "Remove at restart" once they run out, which is the
    /// way the page went before it could reload the driver.
    /// </summary>
    public Queue<Answer> Picks { get; } = new();

    /// <summary>Every question before a firmware image is replaced, in order; it is in <see cref="Questions"/> too.</summary>
    public List<Question> GoOnQuestions { get; } = [];

    /// <summary>The path the file chooser answers; null: the user chose no file. No real dialog is ever opened.</summary>
    public string? ChosenFile { get; set; }

    /// <summary>The title of every file chooser the page opened, in order.</summary>
    public List<string> ChooserTitles { get; } = [];

    /// <summary>The page's file chooser: it answers <see cref="ChosenFile"/>.</summary>
    private sealed class FakeChooser(OverrideSession session) : IImageFileChooser
    {
        public string? ChooseFile(string title)
        {
            session.ChooserTitles.Add(title);
            return session.ChosenFile;
        }
    }

    /// <summary>The time on the page's clock, while <see cref="UseClock"/> has given it this one.</summary>
    public DateTimeOffset Clock
    {
        get => new(Interlocked.Read(ref _clockTicks), TimeSpan.Zero);
        set => Interlocked.Exchange(ref _clockTicks, value.UtcTicks);
    }

    private long _clockTicks = new DateTimeOffset(2026, 11, 25, 12, 0, 0, TimeSpan.Zero).UtcTicks;
    private Task? _serving;
    private int _stopped;

    /// <summary>How many connections the fake has taken.</summary>
    public int Connections { get; private set; }

    /// <summary>When the fake took each connection, on <see cref="System.Diagnostics.Stopwatch"/>'s clock.</summary>
    public List<long> AcceptedAt { get; } = [];

    /// <summary>Every question before a raise the Limits page asked, in order.</summary>
    public List<Question> RaiseQuestions { get; } = [];

    /// <summary>The answer to every question before a raise: "Raise and reload" unless a test says otherwise.</summary>
    public bool RaiseAnswer { get; set; } = true;

    /// <summary>Every question Apply asked before a limit above its factory maximum, within a raise in force.</summary>
    public List<Question> AboveQuestions { get; } = [];

    /// <summary>The answer to it: "Apply" unless a test says otherwise.</summary>
    public bool AboveAnswer { get; set; } = true;

    public TuningViewModel Tuning => Window.TuningCard;

    /// <summary>
    /// Every wait the page began before it reads again for Keep, in order, each with what ends it:
    /// it ends only when a test says so (lock the list to read it).
    /// </summary>
    public List<(TimeSpan Delay, TaskCompletionSource Ends)> KeepDelays { get; } = [];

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
                // The Limits page begins a raise; it has the same rights and its one question is the test's.
                window.TuningCard.IsElevated = () => session.Elevated;
                window.TuningCard.AskRaise = question =>
                {
                    session.RaiseQuestions.Add(question);
                    return session.RaiseAnswer ? Answer.Go : Answer.Cancel;
                };
                window.TuningCard.AskAbove = question =>
                {
                    session.AboveQuestions.Add(question);
                    return session.AboveAnswer ? Answer.Go : Answer.Cancel;
                };
                page.Ask = question =>
                {
                    session.Questions.Add(question);
                    if (question.HasOther)
                    {
                        session.Choices.Add(question);
                        return session.Picks.Count == 0 ? Answer.Other : session.Picks.Dequeue();
                    }

                    if (question.Title == OverrideViewModel.ReplaceTitle) session.GoOnQuestions.Add(question);
                    return session.Answers.Count == 0 || session.Answers.Dequeue() ? Answer.Go : Answer.Cancel;
                };
                page.FileChooser = new FakeChooser(session);
                page.KeepDelay = delay =>
                {
                    var ends = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                    lock (session.KeepDelays) session.KeepDelays.Add((delay, ends));
                    return ends.Task;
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
        Take(await Service.AcceptAsync());
        await Ui.Until(() => Window.IsConnected, "the window is connected");
        await Settled();
    }

    private void Take(NamedPipeServerStream connection)
    {
        lock (AcceptedAt)
        {
            Connection = connection;
            Connections++;
            AcceptedAt.Add(System.Diagnostics.Stopwatch.GetTimestamp());
        }

        _ = FakeService.ServeRequestsAsync(connection, AnswerAsync, closeWhen: Fake.CloseNow);
    }

    /// <summary>
    /// The tuning side, when a test gives one (the raise on the Limits page): every tuning and
    /// profile request goes to it, and the ceilings its controls report follow a raise of the
    /// override's in force, as the service's do. Without it the examples answer.
    /// </summary>
    public FakeTuning? TuningFake { get; set; }

    private static readonly string[] TuningMethods =
    [
        Methods.GetControls, Methods.GetTuningState, Methods.Apply, Methods.Revert,
        Methods.ListProfiles, Methods.PutProfile, Methods.DeleteProfile, Methods.Keep,
    ];

    private static readonly (string Role, string Control)[] RoleControls =
    [
        ("total_board_power", "power_limit"), ("core_rail", "core_rail_current_limit"), ("board_input_current", "input_current_limit"),
    ];

    private Task<JsonNode?> AnswerAsync(JsonNode request)
    {
        var method = request["method"]!.GetValue<string>();
        if (TuningFake is not { } tuning || !TuningMethods.Contains(method)) return Fake.AnswerAsync(request);
        if (method == Methods.GetControls)
        {
            var state = Fake.Current();
            var raised = state["status"]?.GetValue<string>() is "on_trial" or "kept" && state["own"]?["proof"]?.GetValue<bool>() == false;
            foreach (var (role, control) in RoleControls)
            {
                var value = raised
                    ? state["own"]!["values"]!.AsArray().FirstOrDefault(v => v!["touches"]?["role"]?.GetValue<string>() == role)?["value"]?.GetValue<long>()
                    : null;
                try
                {
                    tuning.LimitControl(control, c => c["ceiling"] = value);
                }
                catch (InvalidOperationException)
                {
                    // The fake lists no such control.
                }
            }
        }

        return tuning.AnswerAsync(request);
    }

    /// <summary>
    /// From now on the fake takes every connection the window makes and serves it, as the
    /// service does after it has dropped its clients. Without it a test takes each one itself.
    /// </summary>
    public void KeepServing()
    {
        _serving ??= Task.Run(async () =>
        {
            while (Volatile.Read(ref _stopped) == 0)
            {
                try
                {
                    Take(await Service.AcceptAsync());
                }
                catch (TimeoutException)
                {
                    // Nobody connected for a while; keep listening.
                }
                catch (Exception)
                {
                    return; // The fake service was disposed.
                }
            }
        });
    }

    /// <summary>Gives the page this session's <see cref="Clock"/>, which only the test moves.</summary>
    public Task UseClock() => Ui.Run(() => Page.Now = () => Clock);

    /// <summary>Seconds between two of <see cref="System.Diagnostics.Stopwatch"/>'s timestamps.</summary>
    public static TimeSpan Between(long from, long to) =>
        TimeSpan.FromSeconds((to - from) / (double)System.Diagnostics.Stopwatch.Frequency);

    /// <summary>
    /// The longest a button of the page may take in a test. A reload's end is waited for up to
    /// <see cref="OverrideViewModel.ReloadLimit"/> on the page's clock; a test must not sit on
    /// that in real time, so a press still running after this is ended (see <see cref="WithinPatience"/>).
    /// </summary>
    private static readonly TimeSpan PressPatience = TimeSpan.FromSeconds(30);

    /// <summary>Waits until the page has nothing of its own in flight.</summary>
    public async Task Settled()
    {
        await Ui.Until(() => Page.IsIdle, "the page has finished");
        await WithinPatience(Ui.RunAsync(() => Page.Busy));
        await Ui.Until(() => Page.IsIdle, "the page has finished");
    }

    /// <summary>Runs one of the page's buttons on the UI thread and waits until it has finished.</summary>
    public async Task Press(Func<OverrideViewModel, Task> button)
    {
        await WithinPatience(Ui.RunAsync(() => button(Page)));
        await Settled();
    }

    /// <summary>
    /// Waits for <paramref name="pressed"/> for up to <see cref="PressPatience"/>. Past that the
    /// page is waiting on its own limits (the ninety seconds of a reload, the ten of a step):
    /// its clock is moved past both, so that it gives up at its next look instead of ninety real
    /// seconds later, and the test fails with what the fake was asked.
    /// </summary>
    private async Task WithinPatience(Task pressed)
    {
        if (await Task.WhenAny(pressed, Task.Delay(PressPatience)) == pressed)
        {
            await pressed;
            return;
        }

        await Ui.Run(() =>
        {
            var now = Page.Now;
            var past = OverrideViewModel.ReloadLimit + OverrideViewModel.StepRetryLimit;
            Page.Now = () => now() + past;
        });
        try
        {
            await pressed.WaitAsync(TimeSpan.FromSeconds(15));
        }
        catch (TimeoutException)
        {
            // Said below either way.
        }

        var said = await Read(p => string.Join(" | ", p.StepLines) + " | " + p.PlanMessage + " | " + p.ReloadMessage);
        // The override's requests and each new connection, in order.
        var asked = Fake.Asked().Where(m => m == Methods.Hello || m == Methods.ReloadDriver || m.Contains("override", StringComparison.Ordinal));
        Xunit.Assert.Fail(
            $"The page was still busy after {PressPatience.TotalSeconds:0} seconds. Connections: {Connections}. " +
            $"Asked: {string.Join(", ", asked)}. Said: {said}");
    }

    public Task<T> Read<T>(Func<OverrideViewModel, T> read) => Ui.Run(() => read(Page));

    public Task PushEventAsync() => FakeService.PushAsync(Connection, Fake.Event());

    public async ValueTask DisposeAsync()
    {
        Interlocked.Exchange(ref _stopped, 1);
        if (Window is not null) await Window.DisposeAsync();
        if (_ownsUi) Ui.Dispose();
        await Service.DisposeAsync();
        if (_serving is not null)
        {
            try { await _serving.WaitAsync(TimeSpan.FromSeconds(5)); }
            catch (TimeoutException) { }
        }
    }
}
