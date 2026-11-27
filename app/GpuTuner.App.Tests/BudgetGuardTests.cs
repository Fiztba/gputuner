using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The page's part "Drain guard" against the fake service, in every state the guard can be in:
/// what the page says, what can be pressed, and what is sent. Nothing here reaches the real
/// service; a learned limit is forgotten only in the fake's memory, and only through the button
/// with its question.
/// </summary>
public sealed class BudgetGuardTests
{
    private static Func<JsonNode, Task<JsonNode?>> Answer(string method, Func<JsonNode, JsonNode> reply) =>
        request => Task.FromResult(request["method"]!.GetValue<string>() == method ? reply(request) : null);

    private static JsonObject With(JsonObject state, Action<JsonObject> change)
    {
        change(state);
        return state;
    }

    /// <summary>The event example's learned limit: 285 W, from a draw of 263 W, by a second sag.</summary>
    private static JsonObject Learned(string proof = "second_sag") => new()
    {
        ["mw"] = 285000,
        ["at_unix_s"] = 1762790985,
        ["draw_mw"] = 263000,
        ["proof"] = proof,
    };

    /// <summary>On and holding (the set_budget_enabled example) with the guard as given.</summary>
    private static JsonObject HoldingWith(Action<JsonObject> guard) => With(FakeBudget.Holding(), s => guard(s["guard"]!.AsObject()));

    /// <summary>On and holding with the example's limit learned and in use.</summary>
    private static JsonObject HoldingLearned(string proof = "second_sag") => With(HoldingWith(g => g["learned"] = Learned(proof)), s =>
        s["limit_in_use_mw"] = 285000);

    private static BudgetState Parse(JsonObject state) =>
        System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

    private static string At(long unixS) => Format.LocalTime(unixS);

    [Fact]
    public async Task OffWithTheBudgetAndNothingLearnedSaysSoWithNoButton()
    {
        await using var session = await BudgetSession.StartAsync();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasGuard);
            Assert.Equal(BudgetViewModel.GuardHeading, page.GuardHeadingText);
            Assert.Equal(BudgetViewModel.GuardOff, page.GuardStatusLine);
            Assert.False(page.GuardStatusIsCaution);
            Assert.True(page.ShowGuardDetail);
            Assert.Equal([BudgetViewModel.NothingLearned], page.LearnedLines);
            Assert.False(page.HasLearned);
            Assert.False(page.CanForget);
            Assert.False(page.HasSag);
            Assert.False(page.HasNotLearned);
            Assert.DoesNotContain("limit learned", page.CardLine);
        });
    }

    [Fact]
    public async Task WatchingWithNothingLearnedSaysWhatItWatchesFor()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Settled()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Watching the battery while the machine runs on mains. If the battery has to help, the total draw " +
                "limit is lowered and kept.",
                page.GuardStatusLine);
            Assert.False(page.GuardStatusIsCaution);
            Assert.Equal([BudgetViewModel.NothingLearned], page.LearnedLines);
            Assert.False(page.CanForget);
            Assert.Empty(page.SagLines);
            Assert.Empty(page.NotLearnedLines);
            // Nothing learned: the limit and the allowance read as they always did.
            Assert.Equal("Total draw limit: 330.0 W, the adapter's rating (no lower limit is set).", page.LimitLine);
            Assert.Equal(
                "Allowance for the CPU and the GPUs: 299.0 W (the total draw limit of 330.0 W less the reserve of 31.0 W).",
                page.AllowanceLine);
            Assert.Equal("Adapter budget: on, every core held to 3200 MHz on mains.", page.CardLine);
        });
    }

    [Theory]
    [InlineData("discharging", "Proof: the battery was discharging on mains.")]
    [InlineData("charge_fell", "Proof: the battery's voltage sagged under load and its charge fell.")]
    [InlineData("second_sag", "Proof: the battery's voltage sagged under load twice within ten minutes.")]
    [InlineData("from_a_newer_service", "Proof: a proof this window does not know.")]
    public async Task ALearnedLimitSaysItsFigureWhenTheDrawAndTheProof(string proof, string proofLine)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(HoldingLearned(proof)));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                [
                    $"Learned limit: 285.0 W, learned {At(1762790985)}, when the CPU and the GPUs drew 263.0 W together.",
                    proofLine,
                    "While it stands, the adapter's rating of 330.0 W does not count: the limit in use is 285.0 W, the learned one.",
                ],
                page.LearnedLines);
            Assert.True(page.HasLearned);
            Assert.True(page.CanForget);
            Assert.Equal(BudgetViewModel.ForgetLabel, page.ForgetText);
            Assert.Equal("Total draw limit: 330.0 W, the adapter's rating (no lower limit is set); in use: 285.0 W, learned.", page.LimitLine);
            Assert.StartsWith(
                "Allowance for the CPU and the GPUs: 299.0 W (the limit in use of 285.0 W, learned by the drain guard, less",
                page.AllowanceLine);
            Assert.Equal("Adapter budget: on, every core held to 3200 MHz on mains; limit learned: 285.0 W.", page.CardLine);
        });
    }

    [Fact]
    public async Task ALearnedLimitBesideTheUsersOwnLimitNamesThatLimit()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(HoldingLearned(), state =>
            state["total_draw_limit_mw"] = 300000)));

        Assert.Equal(
            "While it stands, your own total draw limit of 300.0 W does not count: the limit in use is 285.0 W, the learned one.",
            (await session.Read(p => p.LearnedLines))[2]);
        Assert.Equal(
            "Total draw limit: 300.0 W, set by hand (the adapter's rating is 330.0 W); in use: 285.0 W, learned.",
            await session.Read(p => p.LimitLine));

        // A lower limit of the user's own is the one in use: the learned one is said, and nothing is added beside the limit.
        await session.PushAsync(With(HoldingLearned(), state =>
        {
            state["total_draw_limit_mw"] = 270000;
            state["limit_in_use_mw"] = 270000;
        }));
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "It does not lower the limit now: your own total draw limit of 270.0 W is no higher, and that is the limit in use.",
                page.LearnedLines[2]);
            Assert.Equal("Total draw limit: 270.0 W, set by hand (the adapter's rating is 330.0 W).", page.LimitLine);
            Assert.StartsWith("Allowance for the CPU and the GPUs: 299.0 W (the total draw limit of 270.0 W less", page.AllowanceLine);
            Assert.True(page.CanForget);
        });
    }

    [Fact]
    public async Task TrimmingWithASagThatLastsSaysTheCapHeldAndHowLong()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(HoldingWith(g =>
        {
            g["status"] = "trimming";
            g["last_sag"] = new JsonObject
            {
                ["at_unix_s"] = 1762790985,
                ["resting_mv"] = 16185,
                ["fall_mv"] = 207,
                ["draw_mw"] = 263000,
                ["trimmed_to_mhz"] = 3000,
                ["ended_at_unix_s"] = null,
            };
        }), state => state["clamp"]!["cap_mhz"] = 3000)));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Trimming: the battery's voltage sagged under load, so the guard holds every core to 3000 MHz, below the " +
                "standing cap of 3200 MHz. That lasts until the battery's voltage has been back for a minute; then the " +
                "standing cap is put back.",
                page.GuardStatusLine);
            Assert.True(page.GuardStatusIsCaution);
            Assert.Equal(
                [
                    $"Newest sag: {At(1762790985)}, 0.207 V under its resting value of 16.185 V, with the CPU and the GPUs " +
                    "drawing 263.0 W together.",
                    "The guard lowered the cap to 3000 MHz for it. It has not ended yet.",
                ],
                page.SagLines);
            Assert.Equal(BudgetViewModel.SagTeaches, page.SagNoteText);
            Assert.Equal(
                "A single sag teaches the guard nothing; a second within ten minutes, or the charge falling, does.",
                page.SagNoteText);
            // A sag alone learns nothing.
            Assert.Equal([BudgetViewModel.NothingLearned], page.LearnedLines);
            Assert.Contains(
                "Cap it holds: 3000 MHz on mains, trimmed below the standing cap of 3200 MHz because the draw went over the allowance all the same.",
                page.LiveLines);
        });
    }

    [Fact]
    public async Task TheEventsExampleShowsTheLearnedLimitASagThatEndedAndAProofNotLearnedFrom()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(BudgetViewModel.GuardOff, page.GuardStatusLine);
            Assert.True(page.HasLearned);
            Assert.True(page.CanForget);
            Assert.Equal("Proof: the battery's voltage sagged under load twice within ten minutes.", page.LearnedLines[1]);
            Assert.Equal(
                [
                    $"Newest sag: {At(1762790985)}, 0.207 V under its resting value of 16.185 V, with the CPU and the GPUs " +
                    "drawing 263.0 W together.",
                    $"The guard lowered the cap to 3000 MHz for it. It ended {At(1762791041)}.",
                ],
                page.SagLines);
            Assert.Equal(
                [
                    $"Newest proof not learned from: {At(1762780000)}, with the CPU and the GPUs drawing 61.0 W together: " +
                    "the battery was discharging on mains.",
                    "A battery that discharges on mains at a low draw is a weak charger or the firmware's own doing, not " +
                    "the limit, so nothing was learned from it.",
                ],
                page.NotLearnedLines);
            Assert.True(page.HasNotLearned);
        });
    }

    [Fact]
    public async Task ASagThatLoweredNothingSaysSo()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(HoldingWith(g => g["last_sag"] = new JsonObject
        {
            ["at_unix_s"] = 1762790985,
            ["resting_mv"] = 16200,
            ["fall_mv"] = 151,
            ["draw_mw"] = 240000,
            ["trimmed_to_mhz"] = null,
            ["ended_at_unix_s"] = 1762791000,
        })));

        Assert.Equal(
            [
                $"Newest sag: {At(1762790985)}, 0.151 V under its resting value of 16.200 V, with the CPU and the GPUs " +
                "drawing 240.0 W together.",
                $"Nothing was lowered for it. It ended {At(1762791000)}.",
            ],
            await session.Read(p => p.SagLines));
    }

    [Fact]
    public async Task AProofNotLearnedFromWithNothingLearnedIsShownOnItsOwn()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(HoldingWith(g => g["not_learned"] = new JsonObject
        {
            ["at_unix_s"] = 1762780000,
            ["draw_mw"] = 61000,
            ["proof"] = "charge_fell",
        })));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                $"Newest proof not learned from: {At(1762780000)}, with the CPU and the GPUs drawing 61.0 W together: " +
                "the battery's voltage sagged under load and its charge fell.",
                page.NotLearnedLines[0]);
            Assert.Equal(BudgetViewModel.WhyNotLearned, page.NotLearnedLines[1]);
            Assert.Equal([BudgetViewModel.NothingLearned], page.LearnedLines);
            Assert.False(page.HasSag);
            Assert.False(page.CanForget);
        });
    }

    [Theory]
    [InlineData("the machine runs on battery", "Not watching the battery now. The machine runs on battery.")]
    [InlineData("this machine reports neither a discharge nor the battery's voltage",
        "Not watching the battery now. This machine reports neither a discharge nor the battery's voltage.")]
    [InlineData(null, "Not watching the battery now. The service gave no reason.")]
    public async Task NotWatchingSaysTheServicesReason(string? reason, string expected)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(HoldingWith(g =>
        {
            g["status"] = "not_watching";
            g["reason"] = reason;
        })));

        Assert.Equal(expected, await session.Read(p => p.GuardStatusLine));
        Assert.False(await session.Read(p => p.GuardStatusIsCaution));
    }

    [Fact]
    public async Task AStateOfANewerServiceIsSaidAndNothingElseOfTheGuard()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Ready(), state =>
        {
            state["guard"]!["status"] = "from_a_newer_service";
            state["guard"]!["reason"] = "it does something new";
        })));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasGuard);
            Assert.Equal("The drain guard is in a state this window does not know.", page.GuardStatusLine);
            Assert.True(page.GuardStatusIsCaution);
            Assert.False(page.ShowGuardDetail);
            Assert.Empty(page.LearnedLines);
            Assert.False(page.HasLearned);
            Assert.False(page.CanForget);
            Assert.Empty(page.SagLines);
            Assert.Empty(page.NotLearnedLines);
        });

        // The button cannot be pressed for it either.
        await session.Press(p => p.ForgetAsync());
        Assert.Equal(0, session.Fake.Count(Methods.ForgetLearnedLimit));
        Assert.Empty(session.Questions);
    }

    [Fact]
    public async Task AnOlderServiceWithoutTheGuardShowsNoPartAndEverythingElseAsBefore()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Ready(), state =>
        {
            state.Remove("guard");
            state.Remove("limit_in_use_mw");
        })));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasState);
            Assert.False(page.HasGuard);
            Assert.Equal(string.Empty, page.GuardStatusLine);
            Assert.Empty(page.LearnedLines);
            Assert.False(page.CanForget);
            Assert.Empty(page.SagLines);
            Assert.Empty(page.NotLearnedLines);
            Assert.Equal("Total draw limit: 330.0 W, the adapter's rating (no lower limit is set).", page.LimitLine);
            Assert.Equal(
                "Allowance for the CPU and the GPUs: 254.0 W (the total draw limit of 330.0 W less the reserve of 31.0 W).",
                page.AllowanceLine);
            Assert.Equal("Adapter budget: off; switched on, it would hold every core to 2400 MHz.", page.CardLine);
        });
    }

    [Fact]
    public void TheForgetQuestionWithTheRatingSaysWhichLimitGoesAndWhichComes()
    {
        var question = BudgetViewModel.ForgetQuestion(Parse(FakeBudget.Ready()));

        Assert.Equal("Forget what was learned", question.Title);
        Assert.Equal("Forget", question.GoLabel);
        Assert.Equal("Cancel", question.CancelLabel);
        Assert.Equal(
            string.Join("\n\n",
                $"The limit the drain guard learned is forgotten: 285.0 W, learned {At(1762790985)}, when the CPU and the " +
                "GPUs drew 263.0 W together and the battery's voltage sagged under load twice within ten minutes.",
                "Afterwards the limit in use is the adapter's rating of 330.0 W. That is a higher limit than the learned " +
                "one: the CPU will be allowed more, and while the budget is on its standing cap rises with it.",
                "If the battery has to help again near the limit, the guard learns a limit again and keeps it."),
            question.Text);
    }

    [Fact]
    public void TheForgetQuestionWithTheUsersOwnLimitNamesIt()
    {
        var state = With(HoldingLearned("discharging"), s => s["total_draw_limit_mw"] = 300000);
        var question = BudgetViewModel.ForgetQuestion(Parse(state));

        Assert.Contains("when the CPU and the GPUs drew 263.0 W together and the battery was discharging on mains.", question.Text);
        Assert.Contains(
            "Afterwards the limit in use is your own total draw limit of 300.0 W. That is a higher limit than the learned " +
            "one: the CPU will be allowed more",
            question.Text);
        Assert.Contains("the guard learns a limit again", question.Text);

        // A limit of the user's own above the rating is never what comes: the rating is.
        var above = BudgetViewModel.ForgetQuestion(Parse(With(HoldingLearned(), s => s["total_draw_limit_mw"] = 350000)));
        Assert.Contains("Afterwards the limit in use is the adapter's rating of 330.0 W.", above.Text);

        // A limit of the user's own no higher than the learned one allows the CPU no more.
        var lower = BudgetViewModel.ForgetQuestion(Parse(With(HoldingLearned(), s => s["total_draw_limit_mw"] = 270000)));
        Assert.Contains(
            "Afterwards the limit in use is your own total draw limit of 270.0 W. That is no higher than the learned one, " +
            "so the CPU is allowed no more than now.",
            lower.Text);
    }

    [Fact]
    public async Task ForgettingAsksOnceSendsExactlyOneRequestAndThePageFollowsTheAnswer()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        // "Cancel": nothing is sent.
        session.Answers.Enqueue(false);
        await session.Press(p => p.ForgetAsync());
        var asked = Assert.Single(session.Questions);
        Assert.Equal("Forget what was learned", asked.Title);
        Assert.Equal(0, session.Fake.Count(Methods.ForgetLearnedLimit));
        Assert.Equal("Not forgotten. Nothing was sent.", await session.Read(p => p.GuardMessage));
        Assert.False(await session.Read(p => p.GuardMessageIsError));
        Assert.True(await session.Read(p => p.HasLearned));

        // "Forget": one request, and the answer is what the page shows.
        session.Fake.Respond = Answer(Methods.ForgetLearnedLimit, _ => FakeService.Example(Methods.ForgetLearnedLimit));
        await session.Press(p => p.ForgetAsync());
        Assert.Equal(2, session.Questions.Count);
        var sent = Assert.Single(session.Fake.Requests(Methods.ForgetLearnedLimit));
        Assert.Equal("{}", sent["params"]!.ToJsonString());
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Forgotten: the limit in use is 300.0 W.", page.GuardMessage);
            Assert.False(page.GuardMessageIsError);
            Assert.Equal(BudgetViewModel.SettlingOf(1762790860), page.GuardStatusLine);
            Assert.False(page.HasLearned);
            Assert.False(page.CanForget);
            Assert.Equal([BudgetViewModel.NothingLearned], page.LearnedLines);
            Assert.Equal("Total draw limit: 300.0 W, set by hand (the adapter's rating is 330.0 W).", page.LimitLine);
            Assert.Equal(
                "Allowance for the CPU and the GPUs: 269.0 W (the total draw limit of 300.0 W less the reserve of 31.0 W).",
                page.AllowanceLine);
            Assert.Equal("Adapter budget: on, every core held to 3200 MHz on mains.", page.CardLine);
        });

        // With nothing learned, pressing it anyway asks nothing and sends nothing.
        await session.Press(p => p.ForgetAsync());
        Assert.Equal(2, session.Questions.Count);
        Assert.Equal(1, session.Fake.Count(Methods.ForgetLearnedLimit));
    }

    [Fact]
    public async Task ARefusalToForgetIsShownInItsOwnSentenceAndChangesNothing()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.ForgetLearnedLimit, _ => FakeBudget.Refusal(
            "not_available", "the learned limit cannot be forgotten now: the budget's file cannot be written"));

        await session.Press(p => p.ForgetAsync());

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Not forgotten: The learned limit cannot be forgotten now: the budget's file cannot be written.",
                page.GuardMessage);
            Assert.True(page.GuardMessageIsError);
            Assert.True(page.HasLearned);
            Assert.True(page.CanForget);
            Assert.EndsWith("; in use: 285.0 W, learned.", page.LimitLine);
        });
        Assert.Equal(1, session.Fake.Count(Methods.ForgetLearnedLimit));

        // Without the configure level the page says who may.
        session.Fake.Respond = Answer(Methods.ForgetLearnedLimit, _ => FakeBudget.Refusal("access_denied", "access denied"));
        await session.Press(p => p.ForgetAsync());
        Assert.Equal(BudgetViewModel.NotPermitted, await session.Read(p => p.GuardMessage));
    }

    [Fact]
    public async Task ALimitLearnedWhileTheQuestionStoodOpenIsNotForgottenUnseen()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var newer = With(FakeBudget.Ready(), s => s["guard"]!["learned"] = With(Learned("charge_fell"), l =>
        {
            l["mw"] = 270000;
            l["at_unix_s"] = 1762791500;
        }));
        await session.Ui.Run(() => session.Page.Ask = question =>
        {
            session.Questions.Add(question);
            // While the question stands open, the service learns a lower limit.
            session.Page.OnBudgetEvent(Parse(newer));
            return true;
        });

        await session.Press(p => p.ForgetAsync());

        Assert.Equal(0, session.Fake.Count(Methods.ForgetLearnedLimit));
        Assert.StartsWith("Not forgotten: what was learned changed", await session.Read(p => p.GuardMessage));
        Assert.StartsWith("Learned limit: 270.0 W", (await session.Read(p => p.LearnedLines))[0]);
    }

    [Fact]
    public async Task NothingElseOnThePageForgetsTheLearnedLimit()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() => session.Page.LimitText = "300");
        await session.Press(p => p.SaveLimitAsync());
        await session.Press(p => p.UseRatingAsync());
        await session.Ui.Run(() => session.Page.ReserveText = "32");
        await session.Press(p => p.SaveReserveAsync());
        await session.Press(p => p.SwitchAsync());
        Assert.True(await session.Read(p => p.State!.Enabled));
        await session.Press(p => p.SwitchAsync());
        Assert.False(await session.Read(p => p.State!.Enabled));
        await session.Press(p => p.ReadAgainAsync());

        Assert.Equal(0, session.Fake.Count(Methods.ForgetLearnedLimit));
        Assert.True(await session.Read(p => p.HasLearned));
        Assert.Equal(285000, await session.Read(p => p.State!.Guard!.Learned!.Mw));
        // The only questions asked were switching on's.
        Assert.Equal(["Switch the adapter budget on"], session.Questions.Select(q => q.Title));
    }

    [Fact]
    public async Task ASettlingGuardSaysSoWithItsEndAndAnOlderServiceReadsAsWatching()
    {
        const long until = 1762790985;
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(HoldingWith(g =>
            g["settling_until_unix_s"] = until)));

        var expectedEnd = DateTimeOffset.FromUnixTimeSeconds(until).ToLocalTime()
            .ToString("HH:mm:ss", System.Globalization.CultureInfo.InvariantCulture);
        Assert.Equal(
            "Settling: the machine came onto mains, or a limit was learned or forgotten. For a minute the guard " +
            $"gathers the battery's resting voltage and judges nothing, until {expectedEnd}.",
            await session.Read(p => p.GuardStatusLine));
        Assert.False(await session.Read(p => p.GuardStatusIsCaution));

        // Its end, told by the service: watching.
        await session.PushAsync(FakeBudget.Settled());
        Assert.Equal(BudgetViewModel.Watching, await session.Read(p => p.GuardStatusLine));
        // Only a watching guard settles.
        await session.PushAsync(HoldingWith(g =>
        {
            g["status"] = "not_watching";
            g["reason"] = "the machine runs on battery";
            g["settling_until_unix_s"] = until;
        }));
        Assert.StartsWith("Not watching the battery now.", await session.Read(p => p.GuardStatusLine));
    }

    [Fact]
    public async Task ASettingAsideForTheBatteryIsOneSentenceAndACautionWhileItIsNotPutBack()
    {
        static JsonObject Aside(bool putBack, params string[] gpus) => new()
        {
            ["at_unix_s"] = 1762790900,
            ["gpus"] = new JsonArray(gpus.Select(g => (JsonNode)JsonValue.Create(g)!).ToArray()),
            ["put_back"] = putBack,
        };

        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Holding()));
        Assert.False(await session.Read(p => p.HasBatteryAside));
        Assert.Equal(string.Empty, await session.Read(p => p.BatteryAsideLine));

        await session.PushAsync(HoldingWith(g => g["battery_aside"] = Aside(false, "pci-10de-2860-0100")));
        Assert.Equal(
            $"On {At(1762790900)}, the drain guard had proof that the battery helps on mains while the CPU's cap was at " +
            "its floor already, so the safeguard set the limit above its factory maximum on the GPU pci-10de-2860-0100 " +
            "aside. Putting it back has failed so far and is tried again every time the service samples, so it may " +
            "still be in place.",
            await session.Read(p => p.BatteryAsideLine));
        Assert.True(await session.Read(p => p.HasBatteryAside));
        Assert.True(await session.Read(p => p.BatteryAsideIsCaution));

        await session.PushAsync(HoldingWith(g => g["battery_aside"] = Aside(true, "g0", "g1")));
        Assert.EndsWith(
            "so the safeguard set the limits above their factory maximum on the GPUs g0, g1 aside. They were put back.",
            await session.Read(p => p.BatteryAsideLine));
        Assert.False(await session.Read(p => p.BatteryAsideIsCaution));
    }

    [Theory]
    [InlineData("nothing_left", "Sustained CPU limit that would fit beside the GPUs' limits: none fits: nothing is left of the allowance beside those limits.")]
    [InlineData("limit_not_known", "Sustained CPU limit that would fit beside the GPUs' limits: not known: a GPU's power limit in force could not be read.")]
    [InlineData("allowance_not_known", "Sustained CPU limit that would fit beside the GPUs' limits: not known: the allowance is not known.")]
    [InlineData(null, "Sustained CPU limit that would fit beside the GPUs' limits: none can be given: nothing is left of the allowance beside those limits, or one of them is not known.")]
    public async Task NoSustainedLimitSaysWhyWhereTheServiceSays(string? why, string line)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Holding(), state =>
        {
            var clamp = state["clamp"]!.AsObject();
            clamp["fitting_sustained_mw"] = null;
            if (why is null) clamp.Remove("fitting_none");
            else clamp["fitting_none"] = why;
        })));

        Assert.Equal([line], await session.Read(p => p.AdviceLines));
    }
}
