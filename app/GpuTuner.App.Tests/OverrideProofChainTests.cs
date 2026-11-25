using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// "Run the whole proof now" against the fake service: write, reload, wait; when the proof has
/// passed, remove, reload, wait until the state is <c>none</c>. Each place the chain can stop,
/// a step whose connection is lost before its answer, and the line per step. The fake only
/// answers; nothing here reaches the real service, the registry or any hardware.
/// </summary>
public sealed class OverrideProofChainTests
{
    private static async Task<OverrideSession> Start(Action<OverrideSession> stage)
    {
        var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            // No other program's values in the key, as the remove example has it.
            s.Fake.State(OverrideReloadTests.Closed("none"));
            s.Fake.RemoveLeavesPending = true;
            stage(s);
        });
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.ProofPlan());
        session.KeepServing();
        session.Picks.Enqueue(LoadChoice.Now);
        return session;
    }

    private static List<string> Steps(OverrideSession session) => session.Fake.Asked()
        .Where(m => m is Methods.ApplyOverride or Methods.RemoveOverride or Methods.ReloadDriver)
        .ToList();

    private const string Written = "1. Written to the driver's settings: the proof, which raises nothing.";

    private const string Passed = "2. Reload of the graphics driver: the proof passed.";

    [Fact]
    public async Task TheWholeProofRunsToItsEndWithALinePerStep()
    {
        await using var session = await Start(s =>
        {
            s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
            s.Fake.Outcomes.Enqueue(OverrideReloadTests.Closed("none"));
        });

        await session.Press(p => p.RunProofAsync());

        Assert.Equal(OverridePageTests.ProofChoiceText, Assert.Single(session.Questions));
        Assert.Equal(
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.ReloadDriver],
            Steps(session));
        // The proof as the wire example has it; every later step names the GPU.
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"gpu\":\"pci-10de-2860-0100\",\"request\":{\"proof\":true}}"),
            Assert.Single(session.Fake.Requests(Methods.ApplyOverride))["params"]));
        Assert.All(
            session.Fake.Requests(Methods.ReloadDriver).Concat(session.Fake.Requests(Methods.RemoveOverride)),
            r => Assert.True(JsonNode.DeepEquals(JsonNode.Parse("{\"gpu\":\"pci-10de-2860-0100\"}"), r["params"])));
        // Two reloads, two dropped connections: the window came back twice by itself.
        Assert.Equal(3, session.Connections);
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                [
                    Written, Passed, "3. Removal of the value: removal pending.",
                    "4. Reload of the graphics driver: the driver reports the factory value again.",
                ],
                page.StepLines);
            Assert.Equal(
                "The proof is done: it passed, and once it was removed the driver reports the factory value again.",
                page.PlanMessage);
            Assert.False(page.PlanMessageIsError);
            Assert.Equal("GPUTuner has written no override on this GPU.", page.StateText);
            Assert.False(page.CarriesReload);
            Assert.True(page.CanRunProof);
        });
    }

    [Fact]
    public async Task WhileTheChainRunsEveryStepShowsAsItHappensAndNothingElseCanBePressed()
    {
        await using var session = await Start(s => s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial")));
        await session.Ui.Run(() => session.Page.ReloadPoll = TimeSpan.FromHours(1));
        // The second reload waits for an event that the test pushes.
        session.Fake.Outcomes.Enqueue(null);

        var pressing = session.Ui.RunAsync(() => session.Page.RunProofAsync());
        await session.Ui.Until(() => session.Page.StepLines.Count == 4, "the chain is at its last step");
        await session.Ui.Until(() => session.Window.IsConnected && session.Page.HasReloadStateLine, "the window is back");
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                [Written, Passed, "3. Removal of the value: removal pending.", "4. Reload of the graphics driver: under way."],
                page.StepLines);
            Assert.Equal(OverrideViewModel.ReloadingLine, page.PlanMessage);
            Assert.False(page.CanRunProof);
            Assert.False(page.CanRemove);
            Assert.False(page.CanToggleAllow);
            Assert.True(page.CarriesReload);
        });

        session.Fake.State(OverrideReloadTests.Closed("none"));
        await session.PushEventAsync();
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));
        Assert.Equal(4, (await session.Read(p => p.StepLines)).Count);
        Assert.False(await session.Read(p => p.PlanMessageIsError));
    }

    public static TheoryData<string, string[], string[], string> Stops() => new()
    {
        {
            "the first reload ends ineffective",
            [Methods.ApplyOverride, Methods.ReloadDriver],
            [Written, "2. Reload of the graphics driver: closed as ineffective."],
            "What came of the reload: closed as ineffective. The maximum the values set did not move, so the override " +
            "does not work on this machine; the service deleted the values. The proof stopped at step 2: that step did " +
            "not end as it should. The override is now closed as ineffective. The service has already deleted the " +
            "value; where the driver still reports it, a restart of Windows brings the factory value back."
        },
        {
            "Windows asks for a restart at the first reload",
            [Methods.ApplyOverride, Methods.ReloadDriver],
            [Written, "2. Reload of the graphics driver: Windows asks for a restart of Windows."],
            "Windows answered that it cannot restart the display adapter now: this machine needs a restart of Windows " +
            "for the driver to load again. Nothing else was done, and the override stays written, and not loaded by " +
            "the driver. The proof stopped at step 2: that step did not end as it should. The override is now " +
            "written, and not loaded by the driver. Remove... on this page takes the value away."
        },
        {
            "the removal is refused",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride],
            [Written, Passed, "3. Removal of the value: refused."],
            "Not removed. The journal cannot be written. The proof stopped at step 3: that step did not end as it " +
            "should. The override is now in force, on trial. Remove... on this page takes the value away."
        },
        {
            "the removal leaves nothing pending",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride],
            [Written, Passed, "3. Removal of the value: not there."],
            "The proof stopped at step 3: that step did not end as it should. The override is now not there. Nothing " +
            "of GPUTuner's is left to take away."
        },
        {
            "the second reload leaves the removal pending",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.ReloadDriver],
            [Written, Passed, "3. Removal of the value: removal pending.", "4. Reload of the graphics driver: removal pending."],
            "What came of the reload: still waiting. The driver loaded again but still reports the values that were " +
            "deleted, so the removal is still pending. The proof stopped at step 4: that step did not end as it " +
            "should. The override is now removal pending. The value is deleted; the driver lets go of it when it " +
            "loads again: Reload the graphics driver now... on this page, or a restart of Windows."
        },
    };

    [Theory]
    [MemberData(nameof(Stops))]
    public async Task TheChainStopsWhereAStepDoesNotEndAsItShouldAndSaysWhatHolds(
        string where, string[] sent, string[] steps, string line)
    {
        await using var session = await Start(s =>
        {
            switch (where)
            {
                case "the first reload ends ineffective":
                    s.Fake.Outcomes.Enqueue(OverrideReloadTests.Closed("ineffective"));
                    break;
                case "Windows asks for a restart at the first reload":
                    s.Fake.ReloadAnswer = "windows_restart_needed";
                    break;
                case "the removal is refused":
                    s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
                    break;
                case "the removal leaves nothing pending":
                    s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
                    s.Fake.RemoveLeavesPending = false;
                    break;
                default:
                    s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
                    s.Fake.Outcomes.Enqueue(OverrideReloadTests.Closed("removal_pending"));
                    break;
            }
        });
        if (where == "the removal is refused")
        {
            session.Fake.Respond = request => Task.FromResult(request["method"]!.GetValue<string>() switch
            {
                Methods.PlanOverride => OverridePageTests.ProofPlan(),
                Methods.RemoveOverride => FakeOverride.Refusal("not_available", "the journal cannot be written"),
                _ => null,
            });
        }

        await session.Press(p => p.RunProofAsync());

        Assert.Equal(sent, Steps(session));
        await session.Ui.Run(() =>
        {
            Assert.Equal(steps, session.Page.StepLines);
            Assert.Equal(line, session.Page.PlanMessage);
            Assert.True(session.Page.PlanMessageIsError);
            Assert.False(session.Page.CarriesReload);
            Assert.True(session.Window.IsConnected);
        });
    }

    [Fact]
    public async Task ARemovalWhoseConnectionIsLostBeforeItsAnswerIsSentAgainOnTheNextConnection()
    {
        await using var session = await Start(s =>
        {
            s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
            s.Fake.Outcomes.Enqueue(OverrideReloadTests.Closed("none"));
            s.Fake.HangUpOnce.Add(Methods.RemoveOverride);
        });

        await session.Press(p => p.RunProofAsync());

        Assert.Equal(
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.RemoveOverride, Methods.ReloadDriver],
            Steps(session));
        Assert.Equal(4, session.Connections);
        Assert.Equal(
            "The proof is done: it passed, and once it was removed the driver reports the factory value again.",
            await session.Read(p => p.PlanMessage));
    }

    [Fact]
    public async Task ASecondReloadWhoseAnswerIsLostIsNotSentTwice()
    {
        await using var session = await Start(s =>
        {
            s.Fake.Outcomes.Enqueue(OverrideReloadTests.Proof("on_trial"));
            s.Fake.Outcomes.Enqueue(OverrideReloadTests.Closed("none"));
        });
        // Lose the answer of the second reload only: the first is answered as usual.
        session.Fake.Respond = request =>
        {
            var method = request["method"]!.GetValue<string>();
            if (method == Methods.RemoveOverride)
            {
                session.Fake.LoseAnswerOnce.Add(Methods.ReloadDriver);
                session.Fake.ReadsUnderWay = 3;
            }

            return Task.FromResult(method == Methods.PlanOverride ? OverridePageTests.ProofPlan() : null);
        };

        await session.Press(p => p.RunProofAsync());

        Assert.Equal(
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.ReloadDriver],
            Steps(session));
        Assert.Equal(
            "The proof is done: it passed, and once it was removed the driver reports the factory value again.",
            await session.Read(p => p.PlanMessage));
    }

    [Fact]
    public async Task CancelSendsNothing()
    {
        await using var session = await Start(_ => { });
        session.Picks.Clear();
        session.Picks.Enqueue(LoadChoice.Cancel);

        await session.Press(p => p.RunProofAsync());

        Assert.Empty(Steps(session));
        Assert.Equal("Nothing was written: you chose not to go on.", await session.Read(p => p.PlanMessage));
        Assert.Empty(await session.Read(p => p.StepLines));
    }
}
