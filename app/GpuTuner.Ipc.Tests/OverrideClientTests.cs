using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The power-ceiling override's methods and the <c>override</c> event of
/// <see cref="ServiceClient"/>, against a pipe the test serves itself. Nothing here reaches a
/// real service, the registry or any hardware.
/// </summary>
public sealed class OverrideClientTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    private static JsonNode Example(string name) => TuningClientTests.Example(name);

    private static Task<JsonNode> AnswerAsync(Stream server, string requestExample, JsonNode reply) =>
        TuningClientTests.AnswerAsync(server, requestExample, reply);

    [Fact]
    public async Task GetOverrideSendsTheGpuAndReadsTheMapAndTheKey()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetOverrideAsync(Gpu);
        await AnswerAsync(server, "get_override.request.json", Example("get_override.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal(Gpu, state.Gpu);
        Assert.Equal(OverrideStatus.None, state.Status);
        Assert.Equal(262148, state.Image!.Bytes);
        Assert.Equal("95.06.25.00.4A", state.Map!.FirmwareVersion);
        Assert.Equal(KeyEffect.InEffect, state.Map.KeyEffect);
        Assert.Equal(
            [PowerPolicyRole.TotalBoardPower, PowerPolicyRole.BoardInputCurrent, PowerPolicyRole.CoreRail],
            state.Map.Policies!.Select(p => p.Role));
        Assert.False(state.Map.Policies![0].Max.Confirmed);
        Assert.Equal(140000, state.Map.Policies![0].Max.Factory);
        Assert.Equal(["romOverride00", "romOverride01"], state.KeyValues!.Select(v => v.Name));
        Assert.All(state.KeyValues!, v => Assert.False(v.Own));
        Assert.Equal(MapFieldKind.Maximum, state.KeyValues![0].Touches!.Field);
        Assert.Null(state.KeyValues![1].Touches);
        Assert.Null(state.Own);
    }

    [Fact]
    public async Task PlanOverrideSendsTheRequestAsTheExampleHasItAndReadsThePlan()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var request = new OverrideRequest
        {
            PowerCeilingMw = 230000,
            CoreRailCeilingMa = 250000,
            Acknowledged = [OverrideWarningId.FarAboveFactory],
        };
        var call = client.PlanOverrideAsync(Gpu, request);
        await AnswerAsync(server, "plan_override.request.json", Example("plan_override.response.json"));
        var plan = (await call.WaitAsync(Patience)).Plan!;

        Assert.False(plan.Proof);
        Assert.Equal([230000L, 250000L], plan.Values!.Select(v => v.Value));
        Assert.Equal(
            [OverrideWarningId.FarAboveFactory, OverrideWarningId.AdapterRating, OverrideWarningId.CurrentBeyondProportion],
            plan.Warnings!.Select(w => w.Id));
        Assert.Equal([true, false, false], plan.Warnings!.Select(w => w.Acknowledged));
        Assert.Equal(
            [
                PlanBlockerId.ForeignValues, PlanBlockerId.UnconfirmedField, PlanBlockerId.ProofNeeded,
                PlanBlockerId.UnvalidatedNotAllowed, PlanBlockerId.UnacknowledgedWarning,
                PlanBlockerId.UnacknowledgedWarning,
            ],
            plan.Blockers!.Select(b => b.Id));
    }

    [Fact]
    public async Task ApplyOverrideSendsTheProofAndReadsWhatWasWritten()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ApplyOverrideAsync(Gpu, new OverrideRequest { Proof = true });
        await AnswerAsync(server, "apply_override.request.json", Example("apply_override.response.json"));
        var state = (await call.WaitAsync(Patience)).State!;

        Assert.Equal(OverrideStatus.Written, state.Status);
        Assert.True(state.Own!.Proof);
        Assert.True(state.Own.RestartNeeded);
        Assert.Equal(139000, Assert.Single(state.Own.Values!).Value);
        Assert.True(Assert.Single(state.KeyValues!).Own);
    }

    [Fact]
    public async Task KeepRemoveRemoveForeignAndTheSwitchSendWhatTheExamplesHaveAndReadTheirAnswers()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var keep = client.KeepOverrideAsync(Gpu);
        await AnswerAsync(server, "keep_override.request.json", Example("keep_override.response.json"));
        var kept = (await keep.WaitAsync(Patience)).State!;
        Assert.Equal(OverrideStatus.Kept, kept.Status);
        Assert.True(kept.Check!.Passed);
        Assert.True(kept.Proof!.Passed);
        Assert.Equal(140000, kept.Check.EnforcedLimitMw);

        var remove = client.RemoveOverrideAsync(Gpu);
        await AnswerAsync(server, "remove_override.request.json", Example("remove_override.response.json"));
        var removed = await remove.WaitAsync(Patience);
        Assert.Equal(OverrideStatus.None, removed.State!.Status);
        Assert.Empty(removed.Left!);
        Assert.Equal(KeyEffect.NoValues, removed.State.Map!.KeyEffect);

        var foreign = client.RemoveForeignOverrideAsync(Gpu);
        await AnswerAsync(
            server, "remove_foreign_override.request.json", Example("remove_foreign_override.response.json"));
        var cleared = await foreign.WaitAsync(Patience);
        Assert.Equal(["romOverride00", "romOverride01"], cleared.Removed!.Select(v => v.Name));
        Assert.Equal("saved-overrides-1763640000000.json", cleared.SavedAs);
        Assert.Empty(cleared.State!.KeyValues!);
        // The driver may still hold them: the answer and the state say so, and the state is the
        // pending removal a reload lets go of.
        Assert.True(cleared.LoadNeeded);
        Assert.Equal(OverrideStatus.RemovalPending, cleared.State.Status);
        var named = cleared.State.ForeignRemoved!;
        Assert.Equal(["romOverride00", "romOverride01"], named.Names!);
        Assert.True(named.LoadNeeded);
        Assert.Null(named.AfterLoad);

        var allow = client.SetAllowUnvalidatedOverridesAsync(true);
        await AnswerAsync(
            server, "set_allow_unvalidated_overrides.request.json",
            Example("set_allow_unvalidated_overrides.response.json"));
        var settings = (await allow.WaitAsync(Patience)).Settings!;
        Assert.True(settings.AllowUnvalidatedOverrides);
        Assert.Equal(330000, settings.AdapterRatingMw);
    }

    [Fact]
    public async Task EachRefusalReachesTheCallerWithItsCodeAndTheServicesSentence()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        foreach (var code in new[]
                 {
                     "no_map", "foreign_values", "proof_needed", "restart_needed", "unacknowledged_warning",
                     "invalid_params", "out_of_range", "not_available",
                 })
        {
            var refusal = Example("error.response.json");
            refusal["error"]!["code"] = code;
            refusal["error"]!["message"] = "the service's own sentence about " + code;
            var apply = client.ApplyOverrideAsync(Gpu, new OverrideRequest { Proof = true });
            await AnswerAsync(server, "apply_override.request.json", refusal);

            var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => apply.WaitAsync(Patience));
            Assert.Equal(JsonSerializer.Deserialize<ErrorCode>($"\"{code}\"", JsonOptions.Wire), ex.Code);
            Assert.Equal(Methods.ApplyOverride, ex.Method);
            Assert.Equal("the service's own sentence about " + code, ex.Message);
            Assert.True(client.IsConnected);
        }

        // Without the override level: a type of its own, for every method that needs it.
        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        denied["error"]!["message"] = "this needs an elevated administrator";
        var keep = client.KeepOverrideAsync(Gpu);
        await AnswerAsync(server, "keep_override.request.json", denied.DeepClone());
        Assert.Equal(
            Methods.KeepOverride,
            (await Assert.ThrowsAsync<NotPermittedException>(() => keep.WaitAsync(Patience))).Method);
        var allow = client.SetAllowUnvalidatedOverridesAsync(true);
        await AnswerAsync(server, "set_allow_unvalidated_overrides.request.json", denied.DeepClone());
        await Assert.ThrowsAsync<NotPermittedException>(() => allow.WaitAsync(Patience));
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotKnowAMethodLeavesTheConnectionUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var calls = new (string Request, Func<Task> Call)[]
        {
            ("get_override.request.json", () => client.GetOverrideAsync(Gpu)),
            ("apply_override.request.json", () => client.ApplyOverrideAsync(Gpu, new OverrideRequest { Proof = true })),
            ("keep_override.request.json", () => client.KeepOverrideAsync(Gpu)),
            ("remove_override.request.json", () => client.RemoveOverrideAsync(Gpu)),
            ("remove_foreign_override.request.json", () => client.RemoveForeignOverrideAsync(Gpu)),
            ("set_allow_unvalidated_overrides.request.json", () => client.SetAllowUnvalidatedOverridesAsync(true)),
        };
        foreach (var (requestExample, start) in calls)
        {
            var call = start();
            var request = await AnswerAsync(server, requestExample, Example("error.response.json"));
            var ex = await Assert.ThrowsAsync<OlderServiceException>(() => call.WaitAsync(Patience));
            Assert.Equal(request["method"]!.GetValue<string>(), ex.Method);
            Assert.True(client.IsConnected);
        }

        var plan = client.PlanOverrideAsync(Gpu, new OverrideRequest { PowerCeilingMw = 230000 });
        var asked = await ServiceClientTests.Receive(server);
        Assert.Equal(Methods.PlanOverride, asked["method"]!.GetValue<string>());
        var reply = Example("error.response.json");
        reply["id"] = asked["id"]!.GetValue<ulong>();
        await ServiceClientTests.Send(server, reply);
        await Assert.ThrowsAsync<OlderServiceException>(() => plan.WaitAsync(Patience));
        Assert.True(client.IsConnected);
    }

    [Fact]
    public async Task ReloadDriverSendsTheGpuAsTheExampleHasItAndReadsWindowsAnswerAndTheState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ReloadDriverAsync(Gpu);
        await AnswerAsync(server, "reload_driver.request.json", Example("reload_driver.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal(ReloadAnswer.Restarting, result.Answer);
        Assert.Equal(Gpu, result.State!.Gpu);
        Assert.Equal(OverrideStatus.Written, result.State.Status);
        Assert.Equal(1763467204, result.State.ReloadBegunAtUnixS);
        Assert.True(result.State.Own!.Proof);

        // Windows could not stop the adapter: nothing changed, and no reload is under way.
        var needed = Example("reload_driver.response.json");
        needed["result"]!["answer"] = "windows_restart_needed";
        needed["result"]!["state"]!.AsObject().Remove("reload_begun_at_unix_s");
        var again = client.ReloadDriverAsync(Gpu);
        await AnswerAsync(server, "reload_driver.request.json", needed);
        var stays = await again.WaitAsync(Patience);
        Assert.Equal(ReloadAnswer.WindowsRestartNeeded, stays.Answer);
        Assert.Null(stays.State!.ReloadBegunAtUnixS);

        // An answer a newer service added reads as Other.
        var newer = Example("reload_driver.response.json");
        newer["result"]!["answer"] = "something_newer";
        var third = client.ReloadDriverAsync(Gpu);
        await AnswerAsync(server, "reload_driver.request.json", newer);
        Assert.Equal(ReloadAnswer.Other, (await third.WaitAsync(Patience)).Answer);
        Assert.True(client.IsConnected);
        Assert.Equal("reload_driver", Methods.ReloadDriver);
    }

    [Fact]
    public async Task EachRefusalOfAReloadReachesTheCallerAndAnOlderServiceLeavesTheConnectionUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        foreach (var code in new[] { "not_available", "unavailable", "gpu_mismatch", "internal" })
        {
            var refusal = Example("error.response.json");
            refusal["error"]!["code"] = code;
            refusal["error"]!["message"] = "the service's own sentence about " + code;
            var reload = client.ReloadDriverAsync(Gpu);
            await AnswerAsync(server, "reload_driver.request.json", refusal);

            var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => reload.WaitAsync(Patience));
            Assert.Equal(JsonSerializer.Deserialize<ErrorCode>($"\"{code}\"", JsonOptions.Wire), ex.Code);
            Assert.Equal(Methods.ReloadDriver, ex.Method);
            Assert.Equal("the service's own sentence about " + code, ex.Message);
            Assert.True(client.IsConnected);
        }

        var denied = Example("error.response.json");
        denied["error"]!["code"] = "access_denied";
        denied["error"]!["message"] = "this needs an elevated administrator";
        var notPermitted = client.ReloadDriverAsync(Gpu);
        await AnswerAsync(server, "reload_driver.request.json", denied);
        Assert.Equal(
            Methods.ReloadDriver,
            (await Assert.ThrowsAsync<NotPermittedException>(() => notPermitted.WaitAsync(Patience))).Method);

        var older = client.ReloadDriverAsync(Gpu);
        await AnswerAsync(server, "reload_driver.request.json", Example("error.response.json"));
        Assert.Equal(
            Methods.ReloadDriver,
            (await Assert.ThrowsAsync<OlderServiceException>(() => older.WaitAsync(Patience))).Method);
        Assert.True(client.IsConnected);
        await Assert.ThrowsAsync<ArgumentNullException>(() => client.ReloadDriverAsync(null!));
    }

    [Fact]
    public async Task AReloadWhoseConnectionEndsBeforeItsAnswerIsALostConnection()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;

        var call = client.ReloadDriverAsync(Gpu);
        var asked = await ServiceClientTests.Receive(server);
        Assert.Equal(Methods.ReloadDriver, asked["method"]!.GetValue<string>());
        await server.DisposeAsync();

        await Assert.ThrowsAsync<ServiceDisconnectedException>(() => call.WaitAsync(Patience));
        Assert.False(client.IsConnected);
    }

    [Fact]
    public async Task TheOverrideEventIsRaisedAndAnUnreadableOneIsSkippedWithTheConnectionKept()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var tuning = 0;
        var seen = new List<OverrideEvent>();
        var second = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TuningChanged += (_, _) => Interlocked.Increment(ref tuning);
        client.OverrideChanged += (_, e) =>
        {
            lock (seen) seen.Add(e);
            if (e.State!.Status == OverrideStatus.Written) second.TrySetResult();
        };

        await ServiceClientTests.Send(server, Example("override.event.json"));
        var noState = Example("override.event.json");
        noState["data"]!["state"] = null;                        // skipped: names no GPU state
        await ServiceClientTests.Send(server, noState);
        var noGpu = Example("override.event.json");
        noGpu["data"]!["state"]!.AsObject().Remove("gpu");       // skipped: cannot be routed
        await ServiceClientTests.Send(server, noGpu);
        var wrongShape = Example("override.event.json");
        wrongShape["data"]!["state"]!["status"] = 7;             // skipped: not a status
        await ServiceClientTests.Send(server, wrongShape);
        var later = Example("override.event.json");
        later["data"]!["state"] = Example("apply_override.response.json")["result"]!["state"]!.DeepClone();
        await ServiceClientTests.Send(server, later);

        await second.Task.WaitAsync(Patience);
        Assert.Equal(2, seen.Count);
        Assert.Equal(Gpu, seen[0].State!.Gpu);
        Assert.Equal(OverrideStatus.Kept, seen[0].State!.Status);
        Assert.Equal(OverrideStatus.Written, seen[1].State!.Status);
        Assert.Equal(0, tuning);
        Assert.Equal(3, client.SkippedEvents);
        Assert.True(client.IsConnected);
        Assert.Equal("override", Protocol.OverrideEvent);
    }

    [Fact]
    public void TheStateSaysWhenKeepBecomesPossibleInsideTheTwoMinutesAfterAReload()
    {
        var guarded = Example("override_reload_guard.event.json")["data"]!.Deserialize<OverrideEvent>(JsonOptions.Wire)!;
        Assert.Equal(OverrideStatus.OnTrial, guarded.State!.Status);
        Assert.Equal(115, guarded.State.KeepPossibleInS);
        var kept = Example("override.event.json")["data"]!.Deserialize<OverrideEvent>(JsonOptions.Wire)!;
        Assert.Null(kept.State!.KeepPossibleInS);
        // Left out of the wire while nothing is waited for.
        Assert.DoesNotContain("keep_possible_in_s", JsonSerializer.Serialize(kept.State, JsonOptions.Wire));
        Assert.Contains("\"keep_possible_in_s\":115", JsonSerializer.Serialize(guarded.State, JsonOptions.Wire));
    }

    [Fact]
    public void AStatusAWarningOrABlockerOfANewerServiceReadsAsOther()
    {
        Assert.Equal(OverrideStatus.Other, JsonSerializer.Deserialize<OverrideStatus>("\"newer\"", JsonOptions.Wire));
        Assert.Equal(OverrideStatus.Unknown, JsonSerializer.Deserialize<OverrideStatus>("\"unknown\"", JsonOptions.Wire));
        Assert.Equal(
            OverrideWarningId.Other, JsonSerializer.Deserialize<OverrideWarningId>("\"newer\"", JsonOptions.Wire));
        Assert.Equal(PlanBlockerId.Other, JsonSerializer.Deserialize<PlanBlockerId>("\"newer\"", JsonOptions.Wire));
    }

    [Fact]
    public void An_older_services_foreign_removal_has_no_load_and_names_no_removal()
    {
        var reply = Example("remove_foreign_override.response.json")["result"]!.AsObject();
        reply.Remove("load_needed");
        reply["state"]!.AsObject().Remove("foreign_removed");
        var older = JsonSerializer.Deserialize<RemoveForeignOverrideResult>(reply.ToJsonString(), JsonOptions.Wire)!;
        Assert.Null(older.LoadNeeded);
        Assert.Null(older.State!.ForeignRemoved);
        // And what a newer service found after the driver loaded again is read as it is.
        var state = Example("remove_foreign_override.response.json")["result"]!["state"]!.AsObject();
        state["foreign_removed"]!["after_load"] = JsonNode.Parse("{\"at_factory\": false, \"text\": \"no map\"}");
        var read = JsonSerializer.Deserialize<OverrideState>(state.ToJsonString(), JsonOptions.Wire)!;
        Assert.Equal(new ForeignAfterLoad(false, "no map"), read.ForeignRemoved!.AfterLoad);
    }
}
