using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The adapter power budget's six methods and its event against the wire examples in
/// <c>schemas/</c>, on a pipe the test serves itself. Nothing here reaches a real service, and
/// nothing switches a budget on or runs a calibration anywhere.
/// </summary>
public sealed class BudgetClientTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    private static JsonNode Example(string name) => TuningClientTests.Example(name);

    private static Task<JsonNode> AnswerAsync(Stream server, string requestExample, JsonNode reply) =>
        TuningClientTests.AnswerAsync(server, requestExample, reply);

    /// <summary>The curve every example with one carries, as (cap, draw) pairs.</summary>
    private static readonly (long, long)[] ExampleCurve =
    [
        (1000, 26000), (1500, 34000), (2000, 47000), (2500, 66000),
        (3000, 87000), (3500, 120000), (4000, 152000), (4500, 153000),
    ];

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

        // The examples carry no such field, as an older service sends none: null, and not written.
        call = client.GetBudgetAsync();
        await AnswerAsync(server, "get_budget.request.json", Example("get_budget.response.json"));
        var older = (await call.WaitAsync(Patience)).State!;
        Assert.Null(older.FileUnread);
        var again = JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(older, JsonOptions.Wire))!.AsObject();
        Assert.False(again.ContainsKey("file_unread"));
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
        Assert.Equal(ClampStatus.Off, state.Clamp!.Status);
        Assert.Null(state.Clamp.StandingCapMhz);
        Assert.Null(state.Reserve);
        Assert.Null(state.CpuMinimum);
        Assert.Empty(state.CpuCurve!);
        Assert.Equal(15, state.CurveMarginPercent);
        Assert.Null(state.CurveRiseEndMhz);
        Assert.Null(state.Calibration);
        Assert.Null(state.LastCalibration);
    }

    [Fact]
    public async Task SetBudgetEnabledSendsTheSwitchAndReadsTheClampHolding()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.SetBudgetEnabledAsync(true);
        await AnswerAsync(server, "set_budget_enabled.request.json", Example("set_budget_enabled.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.True(state.Enabled);
        Assert.Equal(330000, state.AdapterRatingMw);
        Assert.Equal(26400, state.FloorDrawSeenMw);
        var clamp = state.Clamp!;
        Assert.Equal(ClampStatus.Holding, clamp.Status);
        Assert.Null(clamp.Reason);
        Assert.Equal(299000, clamp.AllowanceMw);
        Assert.Equal(118000, clamp.CpuMw);
        Assert.Equal(172000, clamp.GpusMw);
        Assert.Equal(3200, clamp.CapMhz);
        Assert.Null(clamp.OverByMw);
        Assert.Equal(124000, clamp.FittingSustainedMw);
        Assert.Equal(175000, clamp.GpuLimitsMw);
        Assert.Equal(124000, clamp.CpuShareMw);
        Assert.Equal(3200, clamp.StandingCapMhz);
        Assert.Equal(new Reserve(31000, ReserveOrigin.Measured, 1762790790, 24000, 31000, false), state.Reserve);
        Assert.Equal(new CpuMinimum(26000, 1762790500, 1000, 153000), state.CpuMinimum);
        Assert.Equal(ExampleCurve, state.CpuCurve!.Select(p => (p.CapMhz, p.Mw)));
        Assert.Equal(15, state.CurveMarginPercent);
        Assert.Equal(4000, state.CurveRiseEndMhz);
        Assert.Equal(CalibrationStep.Reserve, state.LastCalibration!.Step);
        Assert.True(state.LastCalibration.Stored);
        Assert.StartsWith("the system reserve is 31.0 W", state.LastCalibration.Text);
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
        Assert.Equal(269000, state.Clamp!.AllowanceMw);
        Assert.Equal(94000, state.Clamp.CpuShareMw);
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
        // Off, with no curve: the would-hold figures are there, the standing cap is not.
        Assert.Equal(ClampStatus.Off, state.Clamp!.Status);
        Assert.Equal(120000, state.Clamp.CpuShareMw);
        Assert.Null(state.Clamp.StandingCapMhz);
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
        Assert.Null(run.CapMhz);
        Assert.Null(run.LastPoint);
    }

    [Fact]
    public async Task TheCurvesStepGoesOnTheWireAsCpuMinimum()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.StartCalibrationAsync(CalibrationStep.CpuMinimum);
        var request = await ServiceClientTests.Receive(server);
        Assert.Equal("{\"step\":\"cpu_minimum\"}", request["params"]!.ToJsonString());
        var reply = Example("start_calibration.response.json");
        reply["result"]!["state"]!["calibration"] = new JsonObject
        {
            ["step"] = "cpu_minimum",
            ["phase"] = "loaded",
            ["started_at_unix_s"] = 1762790600,
            ["ends_at_unix_s"] = 1762790782,
            ["cap_mhz"] = 1500,
            ["last_point"] = new JsonObject { ["cap_mhz"] = 1000, ["mw"] = 24600 },
        };
        reply["id"] = request["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);

        var run = (await call.WaitAsync(Patience)).State!.Calibration!;
        Assert.Equal(CalibrationStep.CpuMinimum, run.Step);
        Assert.Equal(1500, run.CapMhz);
        Assert.Equal(new CurvePoint(1000, 24600), run.LastPoint);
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
    public async Task ForgetLearnedLimitSendsNoParamsAndReadsTheGuardWatchingWithNothingLearned()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ForgetLearnedLimitAsync();
        var request = await AnswerAsync(server, "forget_learned_limit.request.json", Example("forget_learned_limit.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal(Methods.ForgetLearnedLimit, request["method"]!.GetValue<string>());
        Assert.Equal("{}", request["params"]!.ToJsonString());
        Assert.True(state.Enabled);
        Assert.Equal(300000, state.TotalDrawLimitMw);
        // The limit in use is the user's own again; the would-hold figures follow it.
        Assert.Equal(300000, state.LimitInUseMw);
        Assert.Equal(269000, state.Clamp!.AllowanceMw);
        Assert.Equal(3200, state.Clamp.StandingCapMhz);
        Assert.Equal(new GuardState(GuardStatus.Watching, SettlingUntilUnixS: 1762790860), state.Guard);
    }

    [Fact]
    public async Task ARefusalToForgetComesBackAsTheServicesCodeAndSentenceWithTheConnectionKept()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var refusal = Example("error.service_not_elevated.response.json");
        var call = client.ForgetLearnedLimitAsync();
        await AnswerAsync(server, "forget_learned_limit.request.json", refusal);
        var ex = await Assert.ThrowsAsync<ServiceNotElevatedException>(() => call.WaitAsync(Patience));
        Assert.Equal(Methods.ForgetLearnedLimit, ex.Method);
        Assert.True(client.IsConnected);

        var other = Example("error.not_available.response.json");
        other["error"]!["message"] = "the learned limit cannot be forgotten now: the budget's file cannot be written";
        var again = client.ForgetLearnedLimitAsync();
        await AnswerAsync(server, "forget_learned_limit.request.json", other);
        var refused = await Assert.ThrowsAsync<ServiceErrorException>(() => again.WaitAsync(Patience));
        Assert.Equal(ErrorCode.NotAvailable, refused.Code);
        Assert.Equal("the learned limit cannot be forgotten now: the budget's file cannot be written", refused.Message);

        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        var third = client.ForgetLearnedLimitAsync();
        await AnswerAsync(server, "forget_learned_limit.request.json", denied);
        await Assert.ThrowsAsync<NotPermittedException>(() => third.WaitAsync(Patience));
        Assert.True(client.IsConnected);
    }

    [Fact]
    public void AStateFromAnOlderServiceWithoutTheGuardReadsAsNoLimitInUseAndNoGuard()
    {
        var state = Example("budget.event.json")["data"]!["state"]!.AsObject();
        state.Remove("limit_in_use_mw");
        state.Remove("guard");

        var read = System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

        Assert.Null(read.LimitInUseMw);
        Assert.Null(read.Guard);
    }

    [Fact]
    public void AGuardStatusOrAProofOfANewerServiceReadsAsOther()
    {
        var state = Example("budget.event.json")["data"]!["state"]!.AsObject();
        state["guard"]!["status"] = "from_a_newer_service";
        state["guard"]!["learned"]!["proof"] = "something_new";

        var read = System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

        Assert.Equal(GuardStatus.Other, read.Guard!.Status);
        Assert.Equal(GuardProof.Other, read.Guard.Learned!.Proof);
    }

    [Fact]
    public async Task ARefusalComesBackAsTheServicesCodeAndSentenceWithTheConnectionKept()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var refusal = Example("error.not_available.response.json");
        refusal["error"]!["message"] = "the budget cannot be switched on: the CPU's curve is not measured";
        var call = client.SetBudgetEnabledAsync(true);
        await AnswerAsync(server, "set_budget_enabled.request.json", refusal);

        var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => call.WaitAsync(Patience));
        Assert.Equal(ErrorCode.NotAvailable, ex.Code);
        Assert.Equal(Methods.SetBudgetEnabled, ex.Method);
        Assert.Equal("the budget cannot be switched on: the CPU's curve is not measured", ex.Message);
        Assert.True(client.IsConnected);

        // A refusal for want of the configure level is its own type.
        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        var limit = client.SetTotalDrawLimitAsync(300000);
        await AnswerAsync(server, "set_total_draw_limit.request.json", denied);
        await Assert.ThrowsAsync<NotPermittedException>(() => limit.WaitAsync(Patience));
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
    public void AStateFromAnOlderServiceWithoutTheNewFieldsReadsAsNoMarginAndNoLastRise()
    {
        var state = Example("get_budget.response.json")["result"]!["state"]!.AsObject();
        state.Remove("curve_margin_percent");
        state.Remove("curve_rise_end_mhz");
        state["clamp"]!.AsObject().Remove("standing_cap_mhz");
        state["clamp"]!.AsObject().Remove("cpu_share_mw");
        state["clamp"]!.AsObject().Remove("gpu_limits_mw");

        var read = System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

        Assert.Equal(0, read.CurveMarginPercent);
        Assert.Null(read.CurveRiseEndMhz);
        Assert.Null(read.Clamp!.StandingCapMhz);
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
        later["data"]!["state"] = Example("set_budget_enabled.response.json")["result"]!["state"]!.DeepClone();
        await ServiceClientTests.Send(server, later);

        await second.Task.WaitAsync(Patience);
        Assert.Equal(2, seen.Count);
        // Off, with what would hold if it were switched on, worked from the learned limit.
        var off = seen[0].State!;
        Assert.False(off.Enabled);
        Assert.Equal(ClampStatus.Off, off.Clamp!.Status);
        Assert.Null(off.Clamp.CapMhz);
        Assert.Equal(2400, off.Clamp.StandingCapMhz);
        Assert.Equal(79000, off.Clamp.FittingSustainedMw);
        Assert.Equal(254000, off.Clamp.AllowanceMw);
        Assert.Equal(285000, off.LimitInUseMw);
        var guard = off.Guard!;
        Assert.Equal(GuardStatus.Off, guard.Status);
        Assert.Null(guard.Reason);
        Assert.Equal(new LearnedLimit(285000, 1762790985, 263000, GuardProof.SecondSag), guard.Learned);
        Assert.Equal(new Sag(1762790985, 16185, 207, 263000, 3000, 1762791041), guard.LastSag);
        Assert.Equal(new NotLearned(1762780000, 61000, GuardProof.Discharging), guard.NotLearned);
        Assert.True(seen[1].State!.Enabled);
        Assert.Equal(2, client.SkippedEvents);
        Assert.True(client.IsConnected);
        Assert.Equal("budget", Protocol.BudgetEvent);
    }
}
