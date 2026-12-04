using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The power budget's six methods and its event against the wire examples in <c>schemas/</c>,
/// on a pipe the test serves itself. Nothing here reaches a real service, and nothing switches a
/// budget on or runs a calibration anywhere.
/// </summary>
public sealed class BudgetClientTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    private static JsonNode Example(string name) => TuningClientTests.Example(name);

    private static Task<JsonNode> AnswerAsync(Stream server, string requestExample, JsonNode reply) =>
        TuningClientTests.AnswerAsync(server, requestExample, reply);

    private static BudgetState Read(JsonNode state) =>
        System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

    [Fact]
    public async Task ANumbersFileThatCouldNotBeReadIsSaidAndAnOlderServiceSendsNothing()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var reply = Example("get_budget.response.json");
        reply["result"]!["state"]!["file_unread"] =
            "the budget's numbers' file, budget.json, could not be read: it is held by another program";
        var call = client.GetBudgetAsync();
        await AnswerAsync(server, "get_budget.request.json", reply);
        var state = (await call.WaitAsync(Patience)).State!;
        Assert.Equal(
            "the budget's numbers' file, budget.json, could not be read: it is held by another program",
            state.FileUnread);
        var written = JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(state, JsonOptions.Wire))!;
        Assert.Equal(reply["result"]!["state"]!["file_unread"]!.GetValue<string>(), written["file_unread"]!.GetValue<string>());

        // The examples carry no such field: null, and not written.
        call = client.GetBudgetAsync();
        await AnswerAsync(server, "get_budget.request.json", Example("get_budget.response.json"));
        var plain = (await call.WaitAsync(Patience)).State!;
        Assert.Null(plain.FileUnread);
        var again = JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(plain, JsonOptions.Wire))!.AsObject();
        Assert.False(again.ContainsKey("file_unread"));
        Assert.False(again.ContainsKey("clamp"));
        Assert.False(again.ContainsKey("measured"));
    }

    [Fact]
    public async Task GetBudgetSendsNoParamsAndReadsAStateWithNothingStored()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetBudgetAsync();
        var request = await AnswerAsync(server, "get_budget.request.json", Example("get_budget.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal("{}", request["params"]!.ToJsonString());
        Assert.False(state.Enabled);
        Assert.Null(state.AdapterRatingMw);
        Assert.Null(state.TotalDrawLimitMw);
        Assert.Null(state.LimitInUseMw);
        Assert.Null(state.Reserve);
        Assert.Null(state.Measured);
        Assert.Equal(["No adapter rating.", "No system reserve."], state.Missing!);
        Assert.Null(state.Calibration);
        Assert.Null(state.LastCalibration);
        Assert.Equal(new GuardState(GuardStatus.Off), state.Guard);
        Assert.False(state.IsFromOlderService);
    }

    [Fact]
    public async Task SetBudgetEnabledSendsTheSwitchAndReadsTheGuardWatchingAndTheTotal()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetBudgetEnabledAsync(true);
        await AnswerAsync(server, "set_budget_enabled.request.json", Example("set_budget_enabled.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.True(state.Enabled);
        Assert.Equal(330000, state.AdapterRatingMw);
        Assert.Equal(330000, state.LimitInUseMw);
        Assert.Equal(new Reserve(31000, ReserveOrigin.Measured, 1762790790, 24000, 31000, false), state.Reserve);
        var measured = state.Measured!;
        Assert.Equal(new MeasuredTotal(64100, 78500, 31000, 173600, 330000), measured);
        Assert.Equal(measured.TotalMw, measured.CpuMw + measured.GpusMw + measured.ReserveMw);
        Assert.Null(measured.GpusAtLimit);
        Assert.Null(state.Missing);
        Assert.Equal(GuardStatus.Watching, state.Guard!.Status);
        Assert.Equal(CalibrationStep.Reserve, state.LastCalibration!.Step);
        Assert.True(state.LastCalibration.Stored);
        Assert.StartsWith("the system reserve is 31.0 W", state.LastCalibration.Text);
    }

    [Fact]
    public async Task EachStateOfTheGuardIsReadWithItsHoldAndTheLastDrain()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        async Task<BudgetState> Get(string example)
        {
            var call = client.GetBudgetAsync();
            await AnswerAsync(server, "get_budget.request.json", Example(example));
            return (await call.WaitAsync(Patience)).State!;
        }

        var down = await Get("get_budget_stepping_down.response.json");
        Assert.Equal(GuardStatus.SteppingDown, down.Guard!.Status);
        Assert.Equal(new GuardHold(down.Guard.Hold!.Classes, 60, null), down.Guard.Hold);
        Assert.Equal([new ClassMhz(1, 4100, CoreGroupKind.Performance), new ClassMhz(0, 3400, CoreGroupKind.Efficiency)], down.Guard.Hold.Classes!);
        Assert.Equal(DrainSign.Sag, down.Guard.LastDrain!.Sign);
        Assert.Equal(296500, down.Guard.LastDrain.TotalMw);
        Assert.Equal(new Sag(1762791200, 16800, 420, 265500), down.Guard.LastSag);
        Assert.False(down.IsFromOlderService);

        var holding = await Get("get_budget_holding.response.json");
        Assert.Equal(GuardStatus.Holding, holding.Guard!.Status);
        Assert.Equal(1762791420, holding.Guard.Hold!.RisesAtUnixS);
        Assert.Equal(120, holding.Guard.Hold.StayS);
        Assert.Equal(1762791300, holding.Guard.LastSag!.EndedAtUnixS);

        var rising = await Get("get_budget_rising.response.json");
        Assert.Equal(GuardStatus.Rising, rising.Guard!.Status);
        Assert.Equal([new ClassMhz(1, 3600, CoreGroupKind.Performance), new ClassMhz(0, 2900, CoreGroupKind.Efficiency)], rising.Guard.Hold!.Classes!);

        var cannot = await Get("get_budget_cannot_watch.response.json");
        Assert.Equal(GuardStatus.CannotWatch, cannot.Guard!.Status);
        Assert.Equal("The machine runs on battery.", cannot.Guard.Reason);
        Assert.Null(cannot.Measured!.TotalMw);
        Assert.Null(cannot.Measured.GpusMw);
        Assert.Equal(["pci-10de-2860-0100"], cannot.Measured.GpusUnknown!);

        var drain = await Get("get_budget_drain.response.json");
        Assert.Equal(GuardStatus.Watching, drain.Guard!.Status);
        Assert.Equal(new LastDrain(1762791900, DrainSign.Discharging, 281000, drain.Guard.LastDrain!.Lowest), drain.Guard.LastDrain);
        Assert.Equal(["pci-10de-2860-0100"], drain.Measured!.GpusAtLimit!);
        Assert.Equal(new BatteryAside(1762791960, drain.Guard.BatteryAside!.Gpus, true), drain.Guard.BatteryAside);
        Assert.Equal(300000, drain.Measured.LimitMw);
    }

    [Fact]
    public async Task SetTotalDrawLimitSendsTheMilliwattsAndReadsTheLimitStored()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetTotalDrawLimitAsync(300000);
        await AnswerAsync(server, "set_total_draw_limit.request.json", Example("set_total_draw_limit.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal(300000, state.TotalDrawLimitMw);
        Assert.Equal(300000, state.LimitInUseMw);
        Assert.Equal(300000, state.Measured!.LimitMw);
        Assert.Equal(new GuardState(GuardStatus.Settling, SettlingUntilUnixS: 1762790860), state.Guard);
    }

    [Fact]
    public async Task UsingTheRatingAgainSendsANullLimit()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetTotalDrawLimitAsync(null);
        var request = await ServiceClientTests.Receive(server);
        Assert.Equal(Methods.SetTotalDrawLimit, request["method"]!.GetValue<string>());
        Assert.Equal("{\"mw\":null}", request["params"]!.ToJsonString());
        var reply = Example("set_total_draw_limit.response.json");
        reply["id"] = request["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        await call.WaitAsync(Patience);
    }

    [Fact]
    public async Task SetSystemReserveSendsTheMilliwattsAndReadsAnEnteredReserve()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetSystemReserveAsync(35000);
        await AnswerAsync(server, "set_system_reserve.request.json", Example("set_system_reserve.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal(new Reserve(35000, ReserveOrigin.Entered, 1762790700, null, null, false), state.Reserve);
        // Off, the total is still counted.
        Assert.False(state.Enabled);
        Assert.Equal(49000, state.Measured!.TotalMw);
    }

    [Fact]
    public async Task StartCalibrationSendsTheStepAndReadsTheRunUnderWay()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.StartCalibrationAsync(CalibrationStep.Reserve);
        await AnswerAsync(server, "start_calibration.request.json", Example("start_calibration.response.json"));
        var run = (await call.WaitAsync(Patience)).State!.Calibration!;

        Assert.Equal(new CalibrationRun(CalibrationStep.Reserve, CalibrationPhase.Idle, 1762790600, 1762790690), run);
    }

    [Fact]
    public async Task CancelCalibrationSendsNoParamsAndReadsTheOutcomeNotStored()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.CancelCalibrationAsync();
        var request = await AnswerAsync(server, "cancel_calibration.request.json", Example("cancel_calibration.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal("{}", request["params"]!.ToJsonString());
        Assert.Null(state.Calibration);
        Assert.Equal(
            new CalibrationOutcome(
                CalibrationStep.Reserve, 1762790620, false,
                "the calibration of the system reserve was cancelled after 20 s; nothing was stored"),
            state.LastCalibration);
    }

    [Fact]
    public void AStateFromAnOlderServiceWithoutTheGuardReadsAsNoLimitInUseAndNoGuard()
    {
        var state = Example("budget.event.json")["data"]!["state"]!.AsObject();
        state.Remove("limit_in_use_mw");
        state.Remove("guard");
        state.Remove("measured");

        var read = Read(state);

        Assert.Null(read.LimitInUseMw);
        Assert.Null(read.Guard);
        Assert.Null(read.Measured);
        Assert.True(read.IsFromOlderService);
    }

    [Fact]
    public void AStateWithAClampOrAnOldGuardStatusIsToldAsFromAnOlderService()
    {
        var withClamp = Example("budget.event.json")["data"]!["state"]!.AsObject();
        withClamp["clamp"] = new JsonObject { ["status"] = "off", ["standing_cap_mhz"] = 2400 };
        Assert.True(Read(withClamp).IsFromOlderService);

        foreach (var old in new[] { "not_watching", "trimming" })
        {
            var state = Example("budget.event.json")["data"]!["state"]!.AsObject();
            state["guard"]!["status"] = old;
            Assert.True(Read(state).IsFromOlderService);
        }

        Assert.False(Read(Example("budget.event.json")["data"]!["state"]!).IsFromOlderService);
    }

    [Fact]
    public void AGuardStatusOrADrainSignOfANewerServiceReadsAsOther()
    {
        var state = Example("get_budget_drain.response.json")["result"]!["state"]!.AsObject();
        state["guard"]!["status"] = "from_a_newer_service";
        state["guard"]!["last_drain"]!["sign"] = "something_new";

        var read = Read(state);

        Assert.Equal(GuardStatus.Other, read.Guard!.Status);
        Assert.Equal(DrainSign.Other, read.Guard.LastDrain!.Sign);
        Assert.False(read.IsFromOlderService);
    }

    [Fact]
    public async Task ARefusalComesBackAsTheServicesCodeAndSentenceWithTheConnectionKept()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var refusal = Example("error.not_available.response.json");
        refusal["error"]!["message"] = "No system reserve.";
        var call = client.SetBudgetEnabledAsync(true);
        await AnswerAsync(server, "set_budget_enabled.request.json", refusal);

        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => call.WaitAsync(Patience));
        Assert.Equal(ErrorCode.NotAvailable, ex.Code);
        Assert.Equal(Methods.SetBudgetEnabled, ex.Method);
        Assert.Equal("No system reserve.", ex.Message);
        Assert.True(client.IsConnected);

        // A refusal for want of the configure level is its own type.
        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        var limit = client.SetTotalDrawLimitAsync(300000);
        await AnswerAsync(server, "set_total_draw_limit.request.json", denied);
        await Assert.ThrowsAsync<NotPermittedException>(() => limit.WaitAsync(Patience));

        // So is a service that cannot store its numbers.
        var notElevated = client.SetBudgetEnabledAsync(true);
        await AnswerAsync(server, "set_budget_enabled.request.json", Example("error.service_not_elevated.response.json"));
        var stored = await Assert.ThrowsAsync<ServiceNotElevatedException>(() => notElevated.WaitAsync(Patience));
        Assert.Equal(Methods.SetBudgetEnabled, stored.Method);
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotKnowTheBudgetLeavesTheConnectionUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetBudgetAsync();
        await AnswerAsync(server, "get_budget.request.json", Example("error.response.json"));

        var ex = await Assert.ThrowsAsync<OlderServiceException>(() => call.WaitAsync(Patience));
        Assert.Equal(Methods.GetBudget, ex.Method);
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task TheBudgetEventIsRaisedAndOneWithoutAStateIsSkippedWithTheConnectionKept()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var seen = new List<BudgetEvent>();
        var second = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        client.BudgetChanged += (_, e) =>
        {
            lock (seen) seen.Add(e);
            if (e.State!.Enabled) second.TrySetResult();
        };

        await ServiceClientTests.Send(server, Example("budget.event.json"));
        var noState = Example("budget.event.json");
        noState["data"]!["state"] = null;                        // skipped: says nothing
        await ServiceClientTests.Send(server, noState);
        var wrongShape = Example("budget.event.json");
        wrongShape["data"]!["state"]!["enabled"] = "yes";        // skipped: not a switch
        await ServiceClientTests.Send(server, wrongShape);
        var later = Example("budget.event.json");
        later["data"]!["state"] = Example("get_budget_holding.response.json")["result"]!["state"]!.DeepClone();
        await ServiceClientTests.Send(server, later);

        await second.Task.WaitAsync(Patience);
        Assert.Equal(2, seen.Count);
        var off = seen[0].State!;
        Assert.False(off.Enabled);
        Assert.Equal(new MeasuredTotal(11200, 0, 31000, 42200, 330000), off.Measured);
        Assert.Equal(330000, off.LimitInUseMw);
        Assert.Equal(new GuardState(GuardStatus.Off), off.Guard);
        Assert.Equal(GuardStatus.Holding, seen[1].State!.Guard!.Status);
        Assert.Equal(2, client.SkippedEvents);
        Assert.True(client.IsConnected);
        Assert.Equal("budget", Protocol.BudgetEvent);
    }
}
