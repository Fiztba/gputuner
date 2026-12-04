using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The tests of the page "Beyond factory limits" whose behaviour still runs, now inside the raise
/// that Apply above factory begins on the Limits page: the proof's chain and each place it stops,
/// each outcome of the raise's own write and reload, a question whose GPU, connection or state
/// changed while it stood open, answers about another GPU, unreadable plans, the service's
/// refusals, an answer that never comes, an older service and a GPU without the override. Each
/// asserts what the line under the buttons says and that nothing later was sent: no second
/// apply_override and no apply of the limits. Every call goes to the fake: nothing here reloads a
/// driver, writes a registry value or raises a limit.
/// </summary>
public sealed class RaiseRestoredTests
{
    private const string Written = "1. Written to the driver's settings: the proof, which raises nothing.";

    private const string Passed = "2. Reload of the graphics driver: the proof passed.";

    private const string Done =
        "The proof is done: it passed, and once it was removed the driver reports the factory value again.";

    private const string RemoveThere = "Remove the raise... under Details, The raise, takes the value away.";

    /// <summary>The first raise on the laptop: the switch already on, no proof passed yet.</summary>
    private static Task<OverrideSession> StartProof(Action<OverrideSession>? more = null) =>
        RaiseSequenceTests.StartAsync(more: more, allow: true);

    /// <summary>A later raise: the proof passed and the switch on.</summary>
    private static Task<OverrideSession> StartLater(Action<OverrideSession>? more = null, TimeSpan? callTimeout = null) =>
        RaiseSequenceTests.StartAsync(more: more, proofPassed: true, allow: true, callTimeout: callTimeout);

    /// <summary>The power limit moved to 250 W and Apply pressed; returns when the raise has ended.</summary>
    private static async Task RaiseTo250(OverrideSession s)
    {
        await RaiseSequenceTests.Shown(s);
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        await RaiseSequenceTests.Apply(s);
    }

    private static List<string> Steps(OverrideSession s) => s.Fake.Asked()
        .Where(m => m is Methods.ApplyOverride or Methods.RemoveOverride or Methods.ReloadDriver)
        .ToList();

    /// <summary>Nothing after the place it stopped: no raise written and no limit applied.</summary>
    private static void NothingLater(OverrideSession s, int applies = 1)
    {
        Assert.Equal(applies, s.Fake.Count(Methods.ApplyOverride));
        Assert.Equal(0, s.TuningFake!.Count(Methods.Apply));
    }

    private static async Task<(string Text, bool IsError)> Outcome(OverrideSession s) =>
        await s.Ui.Run(() => (s.Tuning.OutcomeText, s.Tuning.OutcomeIsError));

    // OverrideProofChainTests, through the sequence.

    [Fact]
    public async Task TheWholeProofRunsToItsEndWithALinePerStep()
    {
        await using var s = await StartProof();

        await RaiseTo250(s);

        Assert.Equal(
            [
                Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.ReloadDriver,
                Methods.ApplyOverride, Methods.ReloadDriver,
            ],
            Steps(s));
        // The proof as the wire example has it; every later step names the GPU.
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"gpu\":\"pci-10de-2860-0100\",\"request\":{\"proof\":true}}"),
            s.Fake.Requests(Methods.ApplyOverride)[0]["params"]));
        Assert.All(
            s.Fake.Requests(Methods.ReloadDriver).Concat(s.Fake.Requests(Methods.RemoveOverride)),
            r => Assert.True(JsonNode.DeepEquals(JsonNode.Parse("{\"gpu\":\"pci-10de-2860-0100\"}"), r["params"])));
        // Three reloads, three dropped connections: the window came back each time by itself.
        Assert.Equal(4, s.Connections);
        Assert.Single(s.TuningFake!.Requests(Methods.Apply));
        await s.Ui.Run(() =>
        {
            // The proof's steps stand under Details, The raise.
            Assert.Equal(
                [
                    Written, Passed, "3. Removal of the value: removal pending.",
                    "4. Reload of the graphics driver: the driver reports the factory value again.",
                ],
                s.Page.StepLines);
            Assert.False(s.Page.CarriesReload);
            Assert.False(s.Tuning.OutcomeIsError);
            Assert.Equal("Maximums raised to 262 W, 283.0 A and 18.7 A.", s.Tuning.TrialTitle);
        });
    }

    [Fact]
    public async Task WhileTheChainRunsEveryStepShowsAsItHappensAndNothingElseCanBePressed()
    {
        await using var s = await StartProof(x =>
        {
            x.Fake.Outcomes.Enqueue(FakeOverride.ProofIn("on_trial"));
            // The second reload stays under way until the test pushes the event.
            x.Fake.Outcomes.Enqueue(null);
        });
        await s.Ui.Run(() => s.Page.ReloadPoll = TimeSpan.FromHours(1));
        await RaiseSequenceTests.Shown(s);
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        s.KeepServing();
        _ = s.Ui.RunAsync(() => s.Tuning.ApplyAsync());

        await s.Ui.Until(() => s.Page.StepLines.Count == 4, "the chain is at its last step");
        await s.Ui.Until(() => s.Window.IsConnected && s.Page.HasReloadStateLine, "the window is back");
        await s.Ui.Run(() =>
        {
            Assert.Equal(
                [Written, Passed, "3. Removal of the value: removal pending.", "4. Reload of the graphics driver: under way."],
                s.Page.StepLines);
            Assert.Equal(TuningViewModel.ProvingLine(2), s.Tuning.OutcomeText);
            Assert.False(s.Tuning.CanApply);
            Assert.False(s.Tuning.CanPutBack);
            Assert.False(s.Page.CanRemove);
            Assert.False(s.Page.CanToggleAllow);
            Assert.True(s.Page.CarriesReload);
        });
        Assert.Equal(1, s.Fake.Count(Methods.ApplyOverride));

        s.Fake.State(FakeOverride.ClosedIn("none"));
        await s.PushEventAsync();
        await s.Ui.RunAsync(() => s.Tuning.Raising);
        await s.Ui.Until(() => s.Tuning.Phase == RaisePhase.Idle && !s.Tuning.IsCalling, "the raise has ended");
        await s.Settled();
        Assert.Equal(4, (await s.Read(p => p.StepLines)).Count);
        Assert.False((await Outcome(s)).IsError);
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
            "written, and not loaded by the driver. " + RemoveThere
        },
        {
            "the removal is refused",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride],
            [Written, Passed, "3. Removal of the value: refused."],
            "Not removed. The journal cannot be written. The proof stopped at step 3: that step did not end as it " +
            "should. The override is now in force, on trial. " + RemoveThere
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
            "loads again: Reload the graphics driver now... under Details, The raise, or a restart of Windows."
        },
    };

    [Theory]
    [MemberData(nameof(Stops))]
    public async Task TheChainStopsWhereAStepDoesNotEndAsItShouldAndSaysWhatHolds(
        string where, string[] sent, string[] steps, string line)
    {
        await using var s = await StartProof(x =>
        {
            switch (where)
            {
                case "the first reload ends ineffective":
                    x.Fake.Outcomes.Enqueue(FakeOverride.ClosedIn("ineffective", proofPassed: false));
                    break;
                case "Windows asks for a restart at the first reload":
                    x.Fake.ReloadAnswer = "windows_restart_needed";
                    break;
                case "the removal is refused":
                    x.Fake.Respond = request => Task.FromResult<JsonNode?>(
                        request["method"]!.GetValue<string>() == Methods.RemoveOverride
                            ? FakeOverride.Refusal("not_available", "the journal cannot be written")
                            : null);
                    break;
                case "the removal leaves nothing pending":
                    x.Fake.Respond = request =>
                    {
                        if (request["method"]!.GetValue<string>() != Methods.RemoveOverride) return Task.FromResult<JsonNode?>(null);
                        var none = FakeOverride.ClosedIn("none");
                        x.Fake.State(none);
                        return Task.FromResult<JsonNode?>(FakeOverride.Ok(new JsonObject { ["state"] = none.DeepClone(), ["left"] = new JsonArray() }));
                    };
                    break;
                default:
                    x.Fake.Outcomes.Enqueue(FakeOverride.ProofIn("on_trial"));
                    x.Fake.Outcomes.Enqueue(FakeOverride.ClosedIn("removal_pending"));
                    break;
            }
        });

        await RaiseTo250(s);

        Assert.Equal(sent, Steps(s));
        NothingLater(s);
        var (text, isError) = await Outcome(s);
        Assert.Equal(line, text);
        Assert.True(isError);
        await s.Ui.Run(() =>
        {
            Assert.Equal(steps, s.Page.StepLines);
            Assert.False(s.Page.CarriesReload);
            Assert.True(s.Window.IsConnected);
        });
    }

    [Fact]
    public async Task ARemovalWhoseConnectionIsLostBeforeItsAnswerIsSentAgainOnTheNextConnection()
    {
        await using var s = await StartProof(x => x.Fake.HangUpOnce.Add(Methods.RemoveOverride));

        await RaiseTo250(s);

        Assert.Equal(
            [
                Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.RemoveOverride,
                Methods.ReloadDriver, Methods.ApplyOverride, Methods.ReloadDriver,
            ],
            Steps(s));
        // The proof's value removed on the next connection; the raise and the limits each sent once.
        Assert.Single(s.TuningFake!.Requests(Methods.Apply));
        Assert.False((await Outcome(s)).IsError);
    }

    [Fact]
    public async Task ASecondReloadWhoseAnswerIsLostIsNotSentTwice()
    {
        await using var s = await StartProof();
        // Lose the answer of the proof's second reload only: the first is answered as usual.
        s.Fake.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() == Methods.RemoveOverride && s.Fake.Count(Methods.RemoveOverride) == 1)
            {
                s.Fake.LoseAnswerOnce.Add(Methods.ReloadDriver);
                s.Fake.ReadsUnderWay = 3;
            }

            return Task.FromResult<JsonNode?>(null);
        };

        await RaiseTo250(s);

        Assert.Equal(
            [
                Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.ReloadDriver,
                Methods.ApplyOverride, Methods.ReloadDriver,
            ],
            Steps(s));
        Assert.Single(s.TuningFake!.Requests(Methods.Apply));
        Assert.Equal(4, (await s.Read(p => p.StepLines)).Count);
    }

    [Fact]
    public async Task AProofWhoseCheckFailsStopsTheRaiseAndTheSlidersNoLongerReachAbove()
    {
        // The state after the first reload: the proof failed, and the service removed its value.
        var failed = FakeOverride.ClosedIn("ineffective", proofPassed: false);
        failed["proof"] = new JsonObject
        {
            ["passed"] = false, ["at_unix_s"] = 1763470920,
            ["text"] = "The check after the driver loaded failed: the maximum of policy 2 (total board power) did not move.",
        };
        await using var s = await StartProof(x => x.Fake.Outcomes.Enqueue(failed));

        await RaiseTo250(s);

        Assert.Equal([Methods.ApplyOverride, Methods.ReloadDriver], Steps(s));
        NothingLater(s);
        var (text, isError) = await Outcome(s);
        Assert.True(isError);
        Assert.StartsWith("What came of the reload: closed as ineffective.", text, StringComparison.Ordinal);
        await s.Ui.Until(
            () => RaiseSequenceTests.Row(s, ControlId.PowerLimit).SliderMaximum == RaiseSequenceTests.PowerFactory,
            "the power slider ends at the maximum in force");
        await s.Ui.Run(() =>
        {
            Assert.Equal(RaiseSequenceTests.CoreFactory, RaiseSequenceTests.Row(s, ControlId.CoreRailCurrentLimit).SliderMaximum);
            Assert.Equal(RaiseSequenceTests.InputFactory, RaiseSequenceTests.Row(s, ControlId.InputCurrentLimit).SliderMaximum);
        });
    }

    // OverrideReloadTests.WriteAndReloadNowEndsInEachOutcomeWithItsLine, for the raise's own write and reload.

    public static TheoryData<string, string> RaiseOutcomes() => new()
    {
        { "on_trial", string.Empty },
        { "kept", "What came of the reload: the override is in force, and kept." },
        {
            "ineffective",
            "What came of the reload: closed as ineffective. The maximum the values set did not move, so the " +
            "override does not work on this machine; the service deleted the values."
        },
        {
            "unexpected",
            "What came of the reload: closed as unexpected. The driver reported a change that was not planned; the " +
            "service deleted the values and reloaded the driver once more."
        },
        {
            "reload_failed",
            "What came of the reload: closed as reload failed. The display adapter did not come back as it should; " +
            "the service deleted the values and restarted the adapter once more. If the screen or the GPU is still " +
            "not as it was, restart Windows."
        },
        {
            "written",
            "What came of the reload: still waiting. The driver loaded again but reports the factory values, so the " +
            "override is written and not in force."
        },
    };

    private static JsonObject RaiseOutcome(string status)
    {
        switch (status)
        {
            case "on_trial":
            case "kept":
                return FakeOverride.Raised(status, RaiseSequenceTests.PowerEnd, RaiseSequenceTests.CoreEnd, RaiseSequenceTests.InputEnd);
            case "written":
            {
                var state = FakeOverride.Raised("written", RaiseSequenceTests.PowerEnd, RaiseSequenceTests.CoreEnd, RaiseSequenceTests.InputEnd);
                state["own"]!["restart_needed"] = true;
                return state;
            }

            default:
                return FakeOverride.ClosedIn(status);
        }
    }

    [Theory]
    [MemberData(nameof(RaiseOutcomes))]
    public async Task TheRaisesWriteAndReloadEndInEachOutcomeAndOnlyOnTrialGoesOn(string status, string line)
    {
        await using var s = await StartLater(x => x.Fake.Outcomes.Enqueue(RaiseOutcome(status)));

        await RaiseTo250(s);

        Assert.Equal([Methods.ApplyOverride, Methods.ReloadDriver], Steps(s));
        Assert.Equal(1, s.Fake.Count(Methods.ApplyOverride));
        // The service dropped the connection after its answer, and the window came back by itself.
        Assert.Equal(2, s.Connections);
        var (text, isError) = await Outcome(s);
        if (status == "on_trial")
        {
            Assert.Single(s.TuningFake!.Requests(Methods.Apply));
            Assert.False(isError);
        }
        else
        {
            Assert.Equal(0, s.TuningFake!.Count(Methods.Apply));
            Assert.Equal(line, text);
        }

        await s.Ui.Run(() =>
        {
            Assert.False(s.Page.CarriesReload);
            Assert.False(s.Page.HasReloadStateLine);
            Assert.True(s.Window.IsConnected);
            Assert.Equal(status == "written", s.Page.ShowReload);
            Assert.False(s.Page.IsOld);
        });
    }

    // OverrideSelectionTests and OverridePageTests, through the sequence.

    [Fact]
    public async Task ARaiseWhoseGpuChangedWhileTheQuestionWasOpenSendsNothing()
    {
        await using var s = await StartLater();
        await RaiseSequenceTests.Shown(s);
        await s.Ui.Run(() => s.Tuning.AskRaise = _ =>
        {
            s.Window.SelectedGpu = s.Window.Gpus[1];
            return Answer.Go;
        });
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        s.KeepServing();
        await s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        await s.Ui.RunAsync(() => s.Tuning.Raising);
        await s.Settled();

        NothingLater(s, applies: 0);
        Assert.Empty(Steps(s));
        // The line belongs to the GPU it was about.
        await s.Ui.Run(() => s.Window.SelectedGpu = s.Window.Gpus[0]);
        await s.Ui.Until(() => s.Tuning.OutcomeText == TuningViewModel.ChangedWhileAsked, "the line is back with its GPU");
    }

    [Fact]
    public async Task ARaiseWhoseConnectionWentWhileTheQuestionWasOpenSendsNothing()
    {
        await using var s = await StartLater();
        await RaiseSequenceTests.Shown(s);
        await s.Ui.Run(() => s.Tuning.AskRaise = _ =>
        {
            s.Page.SetClient(null);
            return Answer.Go;
        });
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);

        await RaiseSequenceTests.Apply(s);

        NothingLater(s, applies: 0);
        Assert.Empty(Steps(s));
        var (text, isError) = await Outcome(s);
        Assert.Equal(TuningViewModel.ChangedWhileAsked, text);
        Assert.True(isError);
    }

    [Fact]
    public async Task ARaiseStillGoesToTheGpuItWasCheckedFor()
    {
        await using var s = await StartLater();

        await RaiseTo250(s);

        var apply = Assert.Single(s.Fake.Requests(Methods.ApplyOverride));
        Assert.Equal(FakeOverride.Gpu, apply["params"]!["gpu"]!.GetValue<string>());
        Assert.Equal(RaiseSequenceTests.PowerEnd, apply["params"]!["request"]!["power_ceiling_mw"]!.GetValue<long>());
        // Planned twice, the second time immediately before the write, with the same request.
        var plans = s.Fake.Requests(Methods.PlanOverride);
        Assert.Equal(2, plans.Count);
        Assert.True(JsonNode.DeepEquals(plans[0]["params"], plans[1]["params"]));
    }

    [Fact]
    public async Task APlanAboutAnotherGpuIsRefusedAndNothingIsAsked()
    {
        await using var s = await StartLater(x => x.Fake.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.PlanOverride) return Task.FromResult<JsonNode?>(null);
            var answer = OverridePageTests.PlanWithOnlyWarnings();
            answer["result"]!["plan"]!["gpu"] = FakeOverride.OtherGpu;
            return Task.FromResult<JsonNode?>(answer);
        });

        await RaiseTo250(s);

        Assert.Empty(s.RaiseQuestions);
        NothingLater(s, applies: 0);
        var (text, isError) = await Outcome(s);
        Assert.Equal("The service answered about a different GPU than the one it was asked about.", text);
        Assert.True(isError);
    }

    [Fact]
    public async Task APlanThatCannotBeReadIsSaidAndNothingIsAsked()
    {
        await using var s = await StartLater(x => x.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.PlanOverride ? FakeOverride.Ok(new JsonObject { ["plan"] = null }) : null));

        await RaiseTo250(s);

        Assert.Empty(s.RaiseQuestions);
        NothingLater(s, applies: 0);
        var (text, isError) = await Outcome(s);
        Assert.Equal(OverrideViewModel.UnreadableResult, text);
        Assert.True(isError);
    }

    [Fact]
    public async Task TheServicesOwnRefusalOfAPlanIsSaidInItsSentence()
    {
        await using var s = await StartLater(x => x.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.PlanOverride
                ? FakeOverride.Refusal("out_of_range", "a power ceiling of 262 W is not a number this app plans")
                : null));

        await RaiseTo250(s);

        Assert.Empty(s.RaiseQuestions);
        NothingLater(s, applies: 0);
        Assert.Equal("Not checked. A power ceiling of 262 W is not a number this app plans.", (await Outcome(s)).Text);
    }

    [Theory]
    [InlineData("no_map")]
    [InlineData("foreign_values")]
    [InlineData("proof_needed")]
    [InlineData("restart_needed")]
    [InlineData("invalid_params")]
    [InlineData("out_of_range")]
    [InlineData("not_available")]
    [InlineData("unacknowledged_warning")]
    public async Task EachRefusalOfTheRaisesWriteIsSaidInTheServicesSentence(string code)
    {
        await using var s = await StartLater(x => x.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.ApplyOverride
                ? FakeOverride.Refusal(code, "the service's own reason for " + code)
                : null));

        await RaiseTo250(s);

        Assert.Equal([Methods.ApplyOverride], Steps(s));
        NothingLater(s);
        var (text, isError) = await Outcome(s);
        Assert.Equal("Not written. The service's own reason for " + code + ".", text);
        Assert.True(isError);
        Assert.True(await s.Ui.Run(() => s.Window.IsConnected));
    }

    [Fact]
    public async Task NotPermittedIsSaidAsNeedsAdministrator()
    {
        await using var s = await StartLater(x => x.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.ApplyOverride
                ? FakeOverride.Refusal("access_denied", "this needs an elevated administrator")
                : null));

        await RaiseTo250(s);

        NothingLater(s);
        Assert.Equal("Needs administrator: This needs an elevated administrator.", (await Outcome(s)).Text);
    }

    [Fact]
    public async Task AWriteThatGoesUnansweredSaysTheOutcomeIsNotKnownAndDropsTheConnection()
    {
        await using var s = await StartLater(
            x => x.Fake.Respond = async request => request["method"]!.GetValue<string>() == Methods.ApplyOverride
                ? await Task.Delay(TimeSpan.FromSeconds(3)).ContinueWith(_ => (JsonNode?)null)
                : null,
            callTimeout: TimeSpan.FromMilliseconds(400));
        await RaiseSequenceTests.Shown(s);
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        s.KeepServing();
        await s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        await s.Ui.RunAsync(() => s.Tuning.Raising);

        Assert.Equal([Methods.ApplyOverride], Steps(s));
        NothingLater(s);
        var (text, isError) = await Outcome(s);
        Assert.Equal(
            "The GPUTuner service did not answer in time, so it is not known whether the values were " +
            "written to the driver's settings. Reconnecting to read what holds.",
            text);
        Assert.True(isError);
    }

    [Fact]
    public async Task AProofWithSomethingInItsWayIsNotWritten()
    {
        await using var s = await StartProof(x => x.Fake.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.PlanOverride
                || request["params"]!["request"]!["proof"]!.GetValue<bool>() != true)
            {
                return Task.FromResult<JsonNode?>(null);
            }

            var plan = OverridePageTests.ProofPlan();
            plan["result"]!["plan"]!["blockers"]!.AsArray().Add(new JsonObject
            {
                ["id"] = "foreign_values",
                ["text"] = "the GPU's driver key holds 2 override values that GPUTuner did not write",
            });
            return Task.FromResult<JsonNode?>(plan);
        });

        await RaiseTo250(s);

        Assert.Single(s.RaiseQuestions);
        NothingLater(s, applies: 0);
        Assert.Equal(
            "The proof cannot be written: the GPU's driver key holds 2 override values that GPUTuner did not write.",
            (await Outcome(s)).Text);
    }

    [Fact]
    public async Task ASoftLimitNamedOnlyAfterTheQuestionStopsBeforeTheWrite()
    {
        await using var s = await StartLater();
        await RaiseSequenceTests.Shown(s);
        await s.Ui.Run(() => s.Tuning.AskRaise = _ =>
        {
            s.Fake.PlanWarnings.Add(("far_above_factory", "a power ceiling of 262.0 W is 1.5 times the factory maximum"));
            return Answer.Go;
        });
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);

        await RaiseSequenceTests.Apply(s);

        Assert.Equal(2, s.Fake.Count(Methods.PlanOverride));
        NothingLater(s, applies: 0);
        Assert.Equal(TuningViewModel.PlanChangedStop, (await Outcome(s)).Text);
    }

    [Fact]
    public async Task ABlockerNamedOnlyAfterTheQuestionStopsBeforeTheWrite()
    {
        await using var s = await StartLater();
        await RaiseSequenceTests.Shown(s);
        await s.Ui.Run(() => s.Tuning.AskRaise = _ =>
        {
            s.Fake.PlanBlockers.Add(("foreign_values", "the GPU's driver key holds 2 override values that GPUTuner did not write"));
            return Answer.Go;
        });
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);

        await RaiseSequenceTests.Apply(s);

        NothingLater(s, applies: 0);
        Assert.Equal(
            "Not raised: the GPU's driver key holds 2 override values that GPUTuner did not write.",
            (await Outcome(s)).Text);
    }

    [Fact]
    public async Task TheSwitchIsSetOnlyWhenThePlanNamesItsBlocker()
    {
        // The window's settings say off; the plan does not name the blocker: nothing is switched.
        await using var s = await StartLater(x =>
        {
            x.Fake.Respond = request => Task.FromResult<JsonNode?>(
                request["method"]!.GetValue<string>() == Methods.GetSettings
                    ? FakeOverride.Ok(new JsonObject
                    {
                        ["settings"] = new JsonObject { ["adapter_rating_mw"] = null, ["allow_unvalidated_overrides"] = false },
                    })
                    : null);
        });

        await RaiseTo250(s);

        Assert.Equal(0, s.Fake.Count(Methods.SetAllowUnvalidatedOverrides));
        Assert.Single(s.TuningFake!.Requests(Methods.Apply));
    }

    [Fact]
    public async Task WithoutAConnectionTheRaiseSaysSoAndSendsNothing()
    {
        await using var s = await StartLater();
        await RaiseSequenceTests.Shown(s);
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        await s.Ui.Run(() => s.Page.SetClient(null));

        await s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        await s.Ui.RunAsync(() => s.Tuning.Raising);

        Assert.Equal(0, s.Fake.Count(Methods.PlanOverride));
        NothingLater(s, applies: 0);
        Assert.Equal(OverrideViewModel.NotConnected, (await Outcome(s)).Text);
    }

    [Fact]
    public async Task AnOlderServiceLeavesTheSlidersAtTheMaximumAndDetailsWithOneLine()
    {
        await using var s = await StartLater(x => x.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.GetOverride ? FakeService.Error("unknown_method") : null));
        await s.Ui.Until(() => s.Page.StatusLine == OverrideViewModel.OlderService, "the older service is said");
        await s.Ui.Until(() => s.Tuning.Limits.Count >= 3 && !s.Tuning.IsCalling, "the limits are read");
        await s.Ui.Run(() =>
        {
            Assert.Equal(RaiseSequenceTests.PowerFactory, RaiseSequenceTests.Row(s, ControlId.PowerLimit).SliderMaximum);
            Assert.True(s.Page.ShowRaisePart);
            Assert.False(s.Page.HasState);
            Assert.False(s.Tuning.HasObstacle);
            // The rest of the window works as before.
            Assert.True(s.Window.IsConnected);
        });
        Assert.Equal(0, s.Fake.Count(Methods.PlanOverride));
    }

    [Fact]
    public async Task AGpuWithoutTheOverrideShowsNothingOfIt()
    {
        await using var s = await StartLater(x => x.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.GetOverride
                ? FakeOverride.Refusal("not_available", "the override is not available on this GPU")
                : null));
        await s.Ui.Until(() => s.Tuning.Limits.Count >= 3 && !s.Tuning.IsCalling && s.Page.IsIdle, "the limits are read");
        await s.Ui.Run(() =>
        {
            Assert.False(s.Page.ShowRaisePart);
            Assert.False(s.Page.HasStatusLine);
            Assert.Equal(RaiseSequenceTests.PowerFactory, RaiseSequenceTests.Row(s, ControlId.PowerLimit).SliderMaximum);
        });
    }

    [Fact]
    public async Task AnOlderServiceWithoutTheForeignRemovalCostsThatButtonOnly()
    {
        await using var s = await RaiseSequenceTests.StartAsync(state: FakeOverride.Example(Methods.GetOverride), more: x =>
            x.Fake.Respond = request => Task.FromResult<JsonNode?>(
                request["method"]!.GetValue<string>() == Methods.RemoveForeignOverride ? FakeService.Error("unknown_method") : null));
        await RaiseSequenceTests.Shown(s);

        await s.Press(p => p.RemoveForeignAsync());

        await s.Ui.Run(() =>
        {
            Assert.True(s.Page.ShowForeignOlder);
            Assert.Equal(
                "The installed service is older than this window and cannot remove another program's values. " +
                "Run gputuner service install again from an administrator terminal.",
                s.Page.ForeignOlderText);
            Assert.False(s.Page.CanRemoveForeign);
            Assert.False(s.Page.HasForeignMessage);
            Assert.True(s.Page.HasState);
            Assert.False(s.Page.HasStatusLine);
            Assert.True(s.Page.ShowKeyPart);
        });
    }
}
