using System.IO;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The "Adapter budget" page's view model against the fake service, in every state the page can
/// show: what it says, what can be pressed, and what is sent. Nothing here reaches the real
/// service; nothing is switched on or measured anywhere but in the fake's memory.
/// </summary>
public sealed class BudgetPageTests
{
    private static Func<JsonNode, Task<JsonNode?>> Answer(string method, Func<JsonNode, JsonNode> reply) =>
        request => Task.FromResult(request["method"]!.GetValue<string>() == method ? reply(request) : null);

    private static JsonObject With(JsonObject state, Action<JsonObject> change)
    {
        change(state);
        return state;
    }

    [Fact]
    public async Task OffWithThingsMissingSaysWhatEachNeedsAndCannotBeSwitchedOn()
    {
        await using var session = await BudgetSession.StartAsync();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasState);
            Assert.False(page.HasStatusLine);
            Assert.Equal("Off.", page.StateText);
            Assert.True(page.HasMissing);
            Assert.Equal(
                [BudgetViewModel.NeedsRating, BudgetViewModel.NeedsReserve, BudgetViewModel.NeedsCurve],
                page.MissingLines);
            Assert.Equal("Switch on...", page.SwitchText);
            Assert.False(page.CanSwitch);
            Assert.True(page.CanMeasure);
            Assert.False(page.CanUseRating);
            Assert.Equal("Total draw limit: not known until the adapter's rating is stored.", page.LimitLine);
            Assert.Equal("System reserve: not stored. Measure it on battery, or enter it.", page.ReserveLine);
            Assert.Equal("CPU's curve: not measured. Measure it on mains.", page.CurveLine);
            Assert.False(page.HasCurve);
            Assert.True(page.ShowNoCurve);
            Assert.Equal(BudgetViewModel.NoCurve, page.NoCurveText);
            Assert.Equal("Clamp: off. The budget is switched off and holds nothing down.", page.ClampStatusLine);
            Assert.Empty(page.LiveLines);
            Assert.Empty(page.AdviceLines);
            Assert.Equal("Adapter budget: off; it still needs numbers that are missing.", page.CardLine);
        });

        // Pressing it anyway sends nothing and asks nothing.
        await session.Press(p => p.SwitchAsync());
        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Empty(session.Questions);
    }

    [Fact]
    public async Task ANumbersFileTheServiceCouldNotReadIsSaidInPlaceOfOffAndNothingCanBeChanged()
    {
        const string why = "the budget's numbers' file, budget.json, could not be read: it is held by another program";
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(state => state["file_unread"] = why));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasState);
            Assert.Equal(
                "Not known: the budget's numbers' file, budget.json, could not be read: it is held by another " +
                "program. The numbers stored in the file are not lost: the service reads the file again by itself " +
                "every few seconds and shows them here once it can. Until then nothing can be switched, entered " +
                "or measured, so do not enter or measure them again.",
                page.StateText);
            Assert.True(page.StateIsCaution);
            Assert.False(page.HasMissing);
            Assert.False(page.CanSwitch);
            Assert.False(page.CanMeasure);
            Assert.False(page.CanEditReserve);
            Assert.False(page.CanEditLimit);
            Assert.Equal("Total draw limit: not known while the budget's numbers cannot be read.", page.LimitLine);
            Assert.Equal("System reserve: not known while the budget's numbers cannot be read.", page.ReserveLine);
            Assert.Equal("CPU's curve: not known while the budget's numbers cannot be read.", page.CurveLine);
            Assert.Equal("Clamp: not known while the budget's numbers cannot be read.", page.ClampStatusLine);
            Assert.DoesNotContain("not stored", page.ReserveLine);
            Assert.Equal(BudgetViewModel.CardUnread, page.CardLine);
        });

        // Pressing anyway sends nothing.
        await session.Press(p => p.SwitchAsync());
        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));

        // Once the service has read it, its event shows the numbers as before.
        await session.PushAsync(FakeBudget.Ready());
        Assert.StartsWith("Off. Switched on, it holds every core to 2400 MHz", await session.Read(p => p.StateText));
        Assert.True(await session.Read(p => p.CanSwitch));
    }

    [Fact]
    public async Task AMachineWithoutAMeterForTheCpuSaysSo()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        await session.Ui.Run(() => session.Page.ShowSession(
            [new Capability(CapabilityId.CpuPower, CapabilityState.Unavailable) { Reason = "no Energy Meter counters" }]));

        Assert.Equal([BudgetViewModel.NeedsMeter], await session.Read(p => p.MissingLines));
        Assert.False(await session.Read(p => p.CanSwitch));
    }

    [Fact]
    public async Task OffAndReadySaysWhatSwitchingOnWouldHold()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Off. Switched on, it holds every core to 2400 MHz on mains, whether one core is busy or all of them.",
                page.StateText);
            Assert.False(page.HasMissing);
            Assert.True(page.CanSwitch);
            // The event's example has a limit learned by the drain guard, lower than the rating.
            Assert.Equal("Total draw limit: 330.0 W, the adapter's rating (no lower limit is set); in use: 285.0 W, learned.", page.LimitLine);
            Assert.StartsWith("System reserve: 31.0 W, measured ", page.ReserveLine);
            Assert.Equal(
                ["24.0 W with the machine idle and 31.0 W with every core busy; the higher of the two is used."],
                page.ReserveDetailLines);
            Assert.StartsWith("CPU's curve: 8 points from 1000 to 4500 MHz, measured ", page.CurveLine);
            Assert.EndsWith("; its first point is the CPU minimum.", page.CurveLine);
            Assert.Equal("31", page.ReserveText);
            Assert.Equal(string.Empty, page.LimitText);
            Assert.Equal(
                "Allowance for the CPU and the GPUs: 254.0 W (the limit in use of 285.0 W, learned by the drain guard, " +
                "less the reserve of 31.0 W).",
                page.AllowanceLine);
            Assert.Equal(
                [
                    "CPU's share: 79.0 W: the allowance of 254.0 W less 175.0 W, the highest limit the GPUs can be given.",
                    "While the budget is on, " + BudgetViewModel.WhyHeld,
                ],
                page.ShareLines);
            // 2400 MHz lies between 2000 (47.0 W) and 2500 MHz (66.0 W): 62.2 W, read 15 % higher.
            Assert.Equal(
                "Standing cap once the budget is on: 2400 MHz, where the curve has 62.2 W with every core busy, " +
                "read as 71.5 W with the margin of 15 %.",
                page.StandingLine);
            Assert.Equal(
                [
                    "Sustained CPU limit that would fit beside the GPUs' limits: 79.0 W (the allowance less those limits).",
                    BudgetViewModel.NotSetHere,
                ],
                page.AdviceLines);
            Assert.Empty(page.LiveLines);
            Assert.Equal(
                "Adapter budget: off; switched on, it would hold every core to 2400 MHz; limit learned: 285.0 W.",
                page.CardLine);
        });
    }

    [Fact]
    public async Task TheSwitchOnQuestionSaysThisMachinesFigures()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var question = await session.Read(p => BudgetViewModel.SwitchOnQuestion(p.State!));

        Assert.Equal("Switch the adapter budget on", question.Title);
        Assert.Equal("Switch on", question.GoLabel);
        Assert.Equal("Cancel", question.CancelLabel);
        Assert.Contains("to a cap of 2400 MHz on its frequency. No core runs above 2400 MHz, whether one core is busy or all of them.", question.Text);
        Assert.Contains("its share of 79.0 W: the 254.0 W the adapter leaves for the CPU and the GPUs, less 175.0 W", question.Text);
        Assert.Contains("work that leans on one or two fast cores", question.Text);
        Assert.Contains("above 2400 MHz, although it would not have drawn much", question.Text);
        Assert.Contains("A limit in watts does not cost that.", question.Text);
        Assert.Contains("set the CPU's sustained power limit, 79.0 W there holds the CPU to its share", question.Text);
        Assert.Contains("GPUTuner does not set that limit.", question.Text);
        // The example carries a learned limit in use: the question names it and the way back.
        Assert.Contains("The total draw limit in use is 285.0 W, which the drain guard learned", question.Text);
        Assert.Contains("because the battery's voltage sagged under load twice within ten minutes.", question.Text);
        Assert.Contains("\"Forget what was learned\" on this page puts your own limit, or the adapter's rating, back.", question.Text);
        Assert.Equal(
            "Saving another rating, or clearing it, forgets the limit of 285.0 W the drain guard learned: it was " +
            "learned for the adapter before.",
            await session.Read(p => p.RatingForgetsNote));

        // With nothing learned neither is said.
        var unlearned = With(FakeBudget.Ready(), s =>
        {
            s["guard"]!.AsObject()["learned"] = null;
            s["limit_in_use_mw"] = 330000;
        });
        await session.PushAsync(unlearned);
        var plain = await session.Read(p => BudgetViewModel.SwitchOnQuestion(p.State!));
        Assert.DoesNotContain("drain guard", plain.Text);
        Assert.False(await session.Read(p => p.HasRatingForgetsNote));
        await session.PushAsync(FakeBudget.Ready());

        // At another limit the figures are that state's, not the example's.
        var lower = With(FakeBudget.Ready(), s =>
        {
            s["total_draw_limit_mw"] = 280000;
            var clamp = s["clamp"]!.AsObject();
            clamp["allowance_mw"] = 249000;
            clamp["cpu_share_mw"] = 74000;
            clamp["fitting_sustained_mw"] = 74000;
            clamp["standing_cap_mhz"] = 2500;
        });
        await session.PushAsync(lower);
        var other = await session.Read(p => BudgetViewModel.SwitchOnQuestion(p.State!));
        Assert.Contains("No core runs above 2500 MHz", other.Text);
        Assert.Contains("its share of 74.0 W: the 249.0 W", other.Text);
        Assert.Contains("74.0 W there holds the CPU", other.Text);
    }

    [Fact]
    public async Task SwitchingOnAsksOnceAndSendsOnlyAfterSwitchOn()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        session.Answers.Enqueue(false);
        await session.Press(p => p.SwitchAsync());
        Assert.Single(session.Questions);
        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Equal("Not switched on. Nothing was sent.", await session.Read(p => p.SwitchMessage));
        Assert.False(await session.Read(p => p.SwitchMessageIsError));

        await session.Press(p => p.SwitchAsync());
        Assert.Equal(2, session.Questions.Count);
        var sent = Assert.Single(session.Fake.Requests(Methods.SetBudgetEnabled));
        Assert.True(sent["params"]!["enabled"]!.GetValue<bool>());
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Switched on.", page.SwitchMessage);
            Assert.Equal("On. Every core is held to 3200 MHz while the machine runs on mains.", page.StateText);
            Assert.Equal("Switch off", page.SwitchText);
            Assert.True(page.CanSwitch);
        });

        // Switching off asks nothing.
        await session.Press(p => p.SwitchAsync());
        Assert.Equal(2, session.Questions.Count);
        Assert.False(session.Fake.Requests(Methods.SetBudgetEnabled)[^1]["params"]!["enabled"]!.GetValue<bool>());
        Assert.Equal("Switched off: the cap is taken away.", await session.Read(p => p.SwitchMessage));
        Assert.Equal("Switch on...", await session.Read(p => p.SwitchText));
    }

    [Fact]
    public async Task ARefusalOnSwitchingOnIsShownInItsOwnSentenceAndChangesNothing()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.SetBudgetEnabled, _ => FakeBudget.Refusal(
            "not_available", "the budget cannot be switched on: no highest limit is known for the GPU yet"));

        await session.Press(p => p.SwitchAsync());

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Not switched on: The budget cannot be switched on: no highest limit is known for the GPU yet.",
                page.SwitchMessage);
            Assert.True(page.SwitchMessageIsError);
            Assert.False(page.State!.Enabled);
            Assert.StartsWith("Off. Switched on, it holds", page.StateText);
            Assert.True(page.CanSwitch);
        });

        // Without the configure level the page says who may.
        session.Fake.Respond = Answer(Methods.SetBudgetEnabled, _ => FakeBudget.Refusal("access_denied", "access denied"));
        await session.Press(p => p.SwitchAsync());
        Assert.Equal(BudgetViewModel.NotPermitted, await session.Read(p => p.SwitchMessage));
    }

    [Fact]
    public async Task OnAndHoldingShowsTheClampLive()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Holding()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("On. Every core is held to 3200 MHz while the machine runs on mains.", page.StateText);
            Assert.False(page.StateIsCaution);
            Assert.Equal("Clamp: on, holding the CPU to the cap on its frequency.", page.ClampStatusLine);
            Assert.False(page.ClampStatusIsCaution);
            Assert.StartsWith("Standing cap: 3200 MHz, where the curve has 100.2 W", page.StandingLine);
            Assert.Equal(BudgetViewModel.WhyHeld[0..1].ToUpperInvariant() + BudgetViewModel.WhyHeld[1..], page.ShareLines[1]);
            Assert.Equal(
                [
                    "Draws it steers by, each an average of the latest readings: CPU package 118.0 W, GPUs 172.0 W, together 290.0 W.",
                    "Cap it holds: 3200 MHz on mains.",
                    "Highest CPU package draw seen with the cap at its floor: 26.4 W.",
                ],
                page.LiveLines);
            Assert.Equal("Adapter budget: on, every core held to 3200 MHz on mains.", page.CardLine);
            Assert.True(page.HasOutcome);
            Assert.StartsWith("Newest measurement: the system reserve, ended ", page.OutcomeLine);
            Assert.EndsWith("; its figure was stored.", page.OutcomeLine);
            Assert.Equal(
                "The system reserve is 31.0 W: 24.0 W with the machine idle and 31.0 W with every core busy, and the higher of the two is stored.",
                page.OutcomeText);
            Assert.False(page.OutcomeIsCaution);
        });

        // The clamp's figures follow the event.
        await session.PushAsync(With(FakeBudget.Holding(), s =>
        {
            s["clamp"]!["cpu_mw"] = 95000;
            s["clamp"]!["gpus_mw"] = 174000;
        }));
        Assert.StartsWith(
            "Draws it steers by, each an average of the latest readings: CPU package 95.0 W, GPUs 174.0 W, together 269.0 W.",
            (await session.Read(p => p.LiveLines))[0]);
    }

    [Fact]
    public async Task OnAndTrimmedSaysTheCapIsBelowTheStandingCap()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Holding(), state =>
            state["clamp"]!["cap_mhz"] = 2900)));

        await session.Ui.Run(() =>
        {
            Assert.Contains(
                "Cap it holds: 2900 MHz on mains, trimmed below the standing cap of 3200 MHz because the draw went over the allowance all the same.",
                session.Page.LiveLines);
            Assert.Equal("On. Every core is held to 2900 MHz while the machine runs on mains.", session.Page.StateText);
        });
    }

    [Fact]
    public async Task AtTheFloorWithTheShareNotMetSaysByHowMuch()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Holding(), state =>
        {
            state["total_draw_limit_mw"] = 220000;
            var clamp = state["clamp"]!.AsObject();
            clamp["status"] = "at_floor";
            clamp["allowance_mw"] = 189000;
            clamp["cpu_share_mw"] = 14000;
            clamp["fitting_sustained_mw"] = 14000;
            clamp["standing_cap_mhz"] = 1000;
            clamp["cap_mhz"] = 1000;
            clamp["over_by_mw"] = 15900;
        })));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Clamp: on, with the cap at its floor and the draw still over the allowance by 15.9 W: the budget cannot be met by the CPU alone.",
                page.ClampStatusLine);
            Assert.True(page.ClampStatusIsCaution);
            Assert.True(page.StateIsCaution);
            Assert.True(page.CardLineIsCaution);
            Assert.Equal(
                "Standing cap: 1000 MHz, where the curve has 26.0 W with every core busy, read as 29.9 W with the margin of 15 %. " +
                "That is the floor, and the CPU's share cannot be met even there, by 15.9 W.",
                page.StandingLine);
        });
    }

    [Theory]
    [InlineData("on_battery", null,
        "Clamp: on, and doing nothing while the machine runs on battery: the cap on the processor's frequency is a mains value.")]
    [InlineData("unavailable", "the cap on the processor's frequency cannot be written",
        "Clamp: on, but it cannot act on this machine now; the cap stays where it stands. The cap on the processor's frequency cannot be written.")]
    [InlineData("let_go", "the CPU package's draw has been missing for 10 s",
        "Clamp: on, but it has let go: a reading it needs is missing, so nothing is steered until it is back, and the cap stays where it stands. The CPU package's draw has been missing for 10 s.")]
    [InlineData("let_go", null,
        "Clamp: on, but it has let go: a reading it needs is missing, so nothing is steered until it is back, and the cap stays where it stands. The service gave no reason.")]
    [InlineData("idle", null, "Clamp: on; the first cap has not been set yet.")]
    [InlineData("from_a_newer_service", "it does something new",
        "Clamp: in a state this window does not know. It does something new.")]
    public async Task EveryStatusOfTheClampIsSaidInPlainWords(string status, string? reason, string expected)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Holding(), state =>
        {
            state["clamp"]!["status"] = status;
            state["clamp"]!["reason"] = reason;
        })));

        Assert.Equal(expected, await session.Read(p => p.ClampStatusLine));
        Assert.Equal(status is "unavailable" or "let_go" or "from_a_newer_service", await session.Read(p => p.ClampStatusIsCaution));
    }

    [Fact]
    public async Task ACalibrationUnderWayWithoutAPointShowsTheStepThePhaseAndTheTimeLeft()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Example(Methods.StartCalibration)));
        session.Clock = DateTimeOffset.FromUnixTimeSeconds(1762790620);
        await session.Ui.Run(() => { });

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasRun);
            Assert.True(page.ShowMeasuring);
            Assert.Equal("Measuring the system reserve, with the machine idle: at most 70 s left.", page.RunLine);
            Assert.False(page.HasRunNowLine);
            Assert.False(page.HasRunPoints);
            Assert.Equal(BudgetViewModel.LeaveUnplugged, page.RunAskText);
            Assert.True(page.CanCancelMeasure);
            Assert.False(page.CanMeasure);
            Assert.False(page.CanEditReserve);
        });

        session.Clock = DateTimeOffset.FromUnixTimeSeconds(1762790700);
        Assert.Equal("Measuring the system reserve, with the machine idle: its end time has passed.", await session.Read(p => p.RunLine));
    }

    [Fact]
    public async Task ACalibrationOfTheCurveShowsEachPointAsItComesWithTheCapThatFollows()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Clock = DateTimeOffset.FromUnixTimeSeconds(1762790620);

        JsonObject Run(long cap, JsonObject? point) => With(FakeBudget.Ready(), s => s["calibration"] = new JsonObject
        {
            ["step"] = "cpu_minimum",
            ["phase"] = "loaded",
            ["started_at_unix_s"] = 1762790600,
            ["ends_at_unix_s"] = 1762790782,
            ["cap_mhz"] = cap,
            ["last_point"] = point,
        });

        // Started elsewhere: the page shows it all the same.
        await session.PushAsync(Run(1000, null));
        await session.Ui.Run(() =>
        {
            Assert.Equal("Measuring the CPU's curve, with every core busy: at most 162 s left.", session.Page.RunLine);
            Assert.Equal("Now measuring the point at 1000 MHz.", session.Page.RunNowLine);
            Assert.Empty(session.Page.RunPointLines);
            Assert.Equal(BudgetViewModel.LeavePluggedIn, session.Page.RunAskText);
            Assert.False(session.Page.CanSwitch);
        });

        await session.PushAsync(Run(1500, new JsonObject { ["cap_mhz"] = 1000, ["mw"] = 24600 }));
        await session.PushAsync(Run(2000, new JsonObject { ["cap_mhz"] = 1500, ["mw"] = 31400 }));
        // The same point again changes nothing.
        await session.PushAsync(Run(2000, new JsonObject { ["cap_mhz"] = 1500, ["mw"] = 31400 }));

        Assert.Equal(
            ["1000 MHz: 24.6 W; the next point is at 1500 MHz.", "1500 MHz: 31.4 W; the next point is at 2000 MHz."],
            await session.Read(p => p.RunPointLines));
        Assert.Equal("Now measuring the point at 2000 MHz.", await session.Read(p => p.RunNowLine));

        // Cancelled from the page: the run ends with the service's sentence, nothing stored.
        await session.Press(p => p.CancelMeasureAsync());
        Assert.Equal(1, session.Fake.Count(Methods.CancelCalibration));
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.False(page.HasRun);
            Assert.Empty(page.RunPointLines);
            Assert.Equal("Cancelled.", page.MeasureMessage);
            Assert.EndsWith("; nothing was stored.", page.OutcomeLine);
            Assert.Equal("The calibration of the system reserve was cancelled after 20 s; nothing was stored.", page.OutcomeText);
            Assert.True(page.OutcomeIsCaution);
            Assert.True(page.CanMeasure);
            // A curve's run asks for nothing to be plugged in afterwards.
            Assert.False(page.ShowPlugIn);
        });

        // Never switched on as a consequence of anything.
        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
    }

    [Fact]
    public async Task MeasuringAsksFirstSaysWhatToDoAndSendsTheStep()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        session.Answers.Enqueue(false);
        await session.Press(p => p.MeasureCurveAsync());
        Assert.Equal(0, session.Fake.Count(Methods.StartCalibration));
        Assert.Equal("Not started. Nothing was sent.", await session.Read(p => p.MeasureMessage));

        var curve = session.Questions[0];
        Assert.Equal("Measure the CPU's curve", curve.Title);
        Assert.Equal("Measure", curve.GoLabel);
        Assert.Contains("How long: at most about three minutes.", curve.Text);
        Assert.Contains("Plug the power adapter in, and leave it in.", curve.Text);
        Assert.Contains("Close every game and every program that uses the GPU", curve.Text);
        Assert.Contains("its highest performance mode in the manufacturer's program", curve.Text);
        Assert.Contains("any external cooler or dock", curve.Text);

        await session.Press(p => p.MeasureReserveAsync());
        var reserve = session.Questions[1];
        Assert.Equal("Measure the system reserve", reserve.Title);
        Assert.Contains("How long: about a minute and a half.", reserve.Text);
        Assert.Contains("Now: unplug the power adapter, then press Measure.", reserve.Text);
        Assert.Contains("Afterwards: plug the power adapter in again", reserve.Text);
        var sent = Assert.Single(session.Fake.Requests(Methods.StartCalibration));
        Assert.Equal("reserve", sent["params"]!["step"]!.GetValue<string>());
        Assert.Equal("Started: measuring the system reserve.", await session.Read(p => p.MeasureMessage));
        Assert.True(await session.Read(p => p.HasRun));

        // While it runs no other measurement can be started, from either button.
        await session.Press(p => p.MeasureCurveAsync());
        Assert.Equal(2, session.Questions.Count);
        Assert.Equal(1, session.Fake.Count(Methods.StartCalibration));

        // It ends with a stored figure: the page asks for the adapter again, until it is in.
        await session.PushAsync(With(FakeBudget.Ready(), s => s["calibration"] = null));
        Assert.True(await session.Read(p => p.ShowPlugIn));
        Assert.Equal(BudgetViewModel.PlugInAgain, await session.Read(p => p.PlugInText));
        await session.Ui.Run(() => session.Page.ObservePowerSource(false));
        Assert.True(await session.Read(p => p.ShowPlugIn));
        await session.Ui.Run(() => session.Page.ObservePowerSource(true));
        Assert.False(await session.Read(p => p.ShowPlugIn));

        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
    }

    [Fact]
    public async Task ARefusedMeasurementSaysTheServicesSentence()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.StartCalibration, _ => FakeBudget.Refusal(
            "not_available", "the calibration of the system reserve needs the machine on battery: unplug the power adapter first"));

        await session.Press(p => p.MeasureReserveAsync());

        Assert.Equal(
            "Not started: The calibration of the system reserve needs the machine on battery: unplug the power adapter first.",
            await session.Read(p => p.MeasureMessage));
        Assert.True(await session.Read(p => p.MeasureMessageIsError));
        Assert.False(await session.Read(p => p.HasRun));
    }

    [Fact]
    public async Task TheLimitIsSavedFromItsBoxAndTheRatingUsedAgain()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() => session.Page.LimitText = "two hundred");
        await session.Press(p => p.SaveLimitAsync());
        Assert.Equal(BudgetViewModel.LimitInputError, await session.Read(p => p.LimitMessage));
        Assert.Equal(0, session.Fake.Count(Methods.SetTotalDrawLimit));

        await session.Ui.Run(() => session.Page.LimitText = "280");
        await session.Press(p => p.SaveLimitAsync());
        var sent = Assert.Single(session.Fake.Requests(Methods.SetTotalDrawLimit));
        Assert.Equal(280000, sent["params"]!["mw"]!.GetValue<long>());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Saved: the total draw limit is 280.0 W.", session.Page.LimitMessage);
            Assert.Equal("Total draw limit: 280.0 W, set by hand (the adapter's rating is 330.0 W).", session.Page.LimitLine);
            Assert.Equal("280", session.Page.LimitText);
            Assert.True(session.Page.CanUseRating);
        });

        await session.Press(p => p.UseRatingAsync());
        Assert.Equal("{\"mw\":null}", session.Fake.Requests(Methods.SetTotalDrawLimit)[^1]["params"]!.ToJsonString());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Saved: the adapter's rating is the total draw limit.", session.Page.LimitMessage);
            Assert.Equal(string.Empty, session.Page.LimitText);
            Assert.False(session.Page.CanUseRating);
        });

        // A limit the service refuses is said in its sentence.
        session.Fake.Respond = Answer(Methods.SetTotalDrawLimit, _ => FakeBudget.Refusal(
            "out_of_range", "a total draw limit of 400.0 W is above the adapter's rating of 330.0 W"));
        await session.Ui.Run(() => session.Page.LimitText = "400");
        await session.Press(p => p.SaveLimitAsync());
        Assert.Equal(
            "Not saved: A total draw limit of 400.0 W is above the adapter's rating of 330.0 W.",
            await session.Read(p => p.LimitMessage));
        Assert.Equal("400", await session.Read(p => p.LimitText));

        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
    }

    [Fact]
    public async Task TheReserveIsEnteredFromItsBox()
    {
        await using var session = await BudgetSession.StartAsync();

        await session.Ui.Run(() => session.Page.ReserveText = "-3");
        await session.Press(p => p.SaveReserveAsync());
        Assert.Equal(BudgetViewModel.ReserveInputError, await session.Read(p => p.ReserveMessage));

        await session.Ui.Run(() => session.Page.ReserveText = "35");
        await session.Press(p => p.SaveReserveAsync());
        var sent = Assert.Single(session.Fake.Requests(Methods.SetSystemReserve));
        Assert.Equal(35000, sent["params"]!["mw"]!.GetValue<long>());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Saved: the system reserve is 35.0 W, entered by hand.", session.Page.ReserveMessage);
            Assert.StartsWith("System reserve: 35.0 W, entered by hand ", session.Page.ReserveLine);
            Assert.DoesNotContain(BudgetViewModel.NeedsReserve, session.Page.MissingLines);
        });
    }

    [Fact]
    public async Task AnOlderServiceLeavesThePageSayingSoWithNothingToPress()
    {
        await using var session = await BudgetSession.StartAsync(s =>
            s.Fake.Respond = Answer(Methods.GetBudget, _ => FakeService.Error("unknown_method")));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(BudgetViewModel.OlderService, page.StatusLine);
            Assert.True(page.StatusIsCaution);
            Assert.False(page.HasState);
            Assert.False(page.CanReadAgain);
            Assert.False(page.CanSwitch);
            Assert.False(page.CanMeasure);
            Assert.False(page.CanEditLimit);
            Assert.Equal(BudgetViewModel.CardOlder, page.CardLine);
        });

        // Pressing the buttons anyway sends nothing and asks nothing.
        await session.Press(p => p.SwitchAsync());
        await session.Press(p => p.MeasureCurveAsync());
        Assert.Equal(1, session.Fake.Count(Methods.GetBudget));
        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled) + session.Fake.Count(Methods.StartCalibration));
        Assert.Empty(session.Questions);
    }

    [Fact]
    public async Task AReadThatFailsSaysWhyAndKeepsWhatWasShownAsOld()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.GetBudget, _ => FakeBudget.Refusal(
            "not_available", "the budget's numbers cannot be read: the file is not one the service trusts"));

        await session.Press(p => p.ReadAgainAsync());

        await session.Ui.Run(() =>
        {
            Assert.Equal(
                BudgetViewModel.ReadFailed + "The budget's numbers cannot be read: the file is not one the service trusts. " +
                BudgetViewModel.OldState,
                session.Page.StatusLine);
            Assert.True(session.Page.HasState);
            Assert.True(session.Page.IsOld);
        });
    }

    [Fact]
    public async Task AChangeThatIsNotAnsweredInTimeSaysTheOutcomeIsUnknownAndDropsTheConnection()
    {
        await using var session = await BudgetSession.StartAsync(
            s => s.Fake.State(FakeBudget.Ready()), callTimeout: TimeSpan.FromMilliseconds(300));
        var never = new TaskCompletionSource<JsonNode?>(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = request => request["method"]!.GetValue<string>() == Methods.SetBudgetEnabled
            ? never.Task
            : Task.FromResult<JsonNode?>(null);

        await session.Press(p => p.SwitchAsync());

        await session.Ui.Run(() =>
        {
            Assert.Equal(
                BudgetViewModel.Unanswered("the budget was switched on"),
                session.Page.SwitchMessage);
            Assert.True(session.Page.SwitchMessageIsError);
            Assert.True(session.Page.IsOld);
        });
        await session.Ui.Until(() => !session.Window.IsConnected, "the connection is dropped");
        never.TrySetResult(null);
    }

    [Fact]
    public async Task TheRatingSavedOnThePageIsReadIntoTheBudgetAgain()
    {
        await using var session = await BudgetSession.StartAsync();
        var reads = session.Fake.Count(Methods.GetBudget);

        await session.Ui.Run(() => session.Window.PowerCard.RatingText = "330");
        await session.Ui.RunAsync(() => session.Window.PowerCard.SaveRatingAsync());
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the budget is read again");
        await session.Settled();

        Assert.Equal(1, session.Fake.Count(Methods.SetAdapterRating));
        Assert.Same(session.Window.PowerCard, await session.Read(p => p.Rating));
    }

    [Fact]
    public async Task ThePowerCardLeadsToTheBudgetsPage()
    {
        await using var session = await BudgetSession.StartAsync();
        Assert.Equal(0, await session.Ui.Run(() => session.Window.SelectedPage));
        await session.Ui.Run(() => session.Window.ShowBudgetPage());
        Assert.Equal(MainViewModel.BudgetPageIndex, await session.Ui.Run(() => session.Window.SelectedPage));
    }

    /// <summary><see cref="FakeBudget.Ready"/> with the CPU's curve being measured.</summary>
    private static JsonObject Measuring() => With(FakeBudget.Ready(), state => state["calibration"] = new JsonObject
    {
        ["step"] = "cpu_minimum",
        ["phase"] = "loaded",
        ["started_at_unix_s"] = 1762790600,
        ["ends_at_unix_s"] = 1762790782,
        ["cap_mhz"] = 1000,
        ["last_point"] = null,
    });

    private static BudgetState Parsed(JsonObject state) =>
        System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

    [Fact]
    public async Task AQuestionThatCannotBeAskedIsSaidAsSuchAndNothingIsSent()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        // Nobody to ask: not the user's "no", and nothing goes out.
        await session.Ui.Run(() => session.Page.Ask = null);
        await session.Press(p => p.SwitchAsync());
        await session.Press(p => p.MeasureCurveAsync());
        await session.Press(p => p.ForgetAsync());
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Not switched on: the window could not ask its question, so nothing was sent.", page.SwitchMessage);
            Assert.True(page.SwitchMessageIsError);
            Assert.Equal("Not started: the window could not ask its question, so nothing was sent.", page.MeasureMessage);
            Assert.True(page.MeasureMessageIsError);
            Assert.Equal("Not forgotten: the window could not ask its question, so nothing was sent.", page.GuardMessage);
            Assert.True(page.GuardMessageIsError);
        });

        // "Cancel" is the user's no, in its own words.
        await session.Ui.Run(() => session.Page.Ask = _ => false);
        await session.Press(p => p.SwitchAsync());
        Assert.Equal("Not switched on. Nothing was sent.", await session.Read(p => p.SwitchMessage));

        // A dialog that fails to show asked nothing either.
        await session.Ui.Run(() => session.Page.Ask = _ => throw new InvalidOperationException("no window to show it over"));
        await session.Press(p => p.SwitchAsync());
        Assert.Equal(
            "Not switched on: the window could not ask its question, so nothing was sent.",
            await session.Read(p => p.SwitchMessage));

        Assert.Equal(
            0,
            session.Fake.Count(Methods.SetBudgetEnabled) + session.Fake.Count(Methods.StartCalibration)
            + session.Fake.Count(Methods.ForgetLearnedLimit));
    }

    [Fact]
    public async Task AnEventThatCameWhileTheBudgetWasReadIsNotOverwrittenByTheOlderAnswer()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()));
        Assert.True(await session.Read(p => p.HasRun));
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var built = Measuring();
        session.Fake.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.GetBudget) return null;
            await release.Task;
            return FakeBudget.Ok(built);
        };
        var reads = session.Fake.Count(Methods.GetBudget);

        // "Read again": the answer is built while the measurement still runs...
        await session.Ui.Run(() => { _ = session.Page.ReadAgainAsync(); });
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the read is on its way");
        // ...the measurement ends, and its event reaches the window first.
        await session.PushAsync(FakeBudget.Ready());
        release.SetResult();
        await session.Settled();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.False(page.HasRun);
            Assert.False(page.CanCancelMeasure);
            Assert.True(page.CanMeasure);
            Assert.True(page.CanSwitch);
            Assert.False(page.IsOld);
        });
    }

    [Fact]
    public async Task AnAnswerToAChangeThatAnEventOvertookIsNotShownOverItAndTheBudgetIsReadAgain()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.StartCalibration) return null;
            await release.Task;
            return FakeBudget.Ok(Measuring());
        };

        // The answer to "Measure" says the measurement runs; before it arrives, the event that
        // it has ended (as soon as it began) is already on the page.
        await session.Ui.Run(() => { _ = session.Page.MeasureCurveAsync(); });
        await session.Ui.Until(() => session.Fake.Count(Methods.StartCalibration) == 1, "the request is on its way");
        await session.PushAsync(FakeBudget.Ready());
        var reads = session.Fake.Count(Methods.GetBudget);
        release.SetResult();
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the budget is read again");
        await session.Settled();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Started: measuring the CPU's curve.", page.MeasureMessage);
            Assert.False(page.HasRun);
            Assert.False(page.CanCancelMeasure);
            Assert.True(page.CanMeasure);
            Assert.True(page.CanSwitch);
        });
        Assert.Equal(reads + 1, session.Fake.Count(Methods.GetBudget));

        // With no event in between the answer is shown as it came, and nothing is read again.
        session.Fake.Respond = null;
        reads = session.Fake.Count(Methods.GetBudget);
        await session.Press(p => p.MeasureCurveAsync());
        Assert.True(await session.Read(p => p.HasRun));
        Assert.Equal(reads, session.Fake.Count(Methods.GetBudget));
    }

    [Fact]
    public async Task SwitchingOnSendsNothingWhenWhatTheQuestionNamedChangedWhileItWasOpen()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var lower = Parsed(With(FakeBudget.Ready(), s =>
        {
            s["total_draw_limit_mw"] = 280000;
            var clamp = s["clamp"]!.AsObject();
            clamp["allowance_mw"] = 249000;
            clamp["cpu_share_mw"] = 74000;
            clamp["fitting_sustained_mw"] = 74000;
            clamp["standing_cap_mhz"] = 2500;
        }));

        // While the question stands open (a modal dialog lets events in), a budget event changes
        // the standing cap and the CPU's share it names; then "Switch on" is pressed.
        await session.Ui.Run(() => session.Page.Ask = question =>
        {
            session.Questions.Add(question);
            session.Page.OnBudgetEvent(lower);
            return true;
        });
        await session.Press(p => p.SwitchAsync());

        Assert.Contains("No core runs above 2400 MHz", Assert.Single(session.Questions).Text);
        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Equal(
            "Not switched on: the figures the question named changed while it was open. Look at them again. " +
            "Nothing was sent.",
            await session.Read(p => p.SwitchMessage));
        Assert.False(await session.Read(p => p.SwitchMessageIsError));

        // Asked again, in the figures as they are now, "Switch on" switches on.
        await session.Ui.Run(() => session.Page.Ask = question =>
        {
            session.Questions.Add(question);
            return true;
        });
        await session.Press(p => p.SwitchAsync());
        Assert.Contains("No core runs above 2500 MHz", session.Questions[^1].Text);
        Assert.Equal(1, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Equal("Switched on.", await session.Read(p => p.SwitchMessage));

        // Switched off, then on again from elsewhere while the question stands open: nothing is sent.
        await session.Press(p => p.SwitchAsync());
        Assert.False(await session.Read(p => p.State!.Enabled));
        var on = Parsed(FakeBudget.Holding());
        await session.Ui.Run(() => session.Page.Ask = _ =>
        {
            session.Page.OnBudgetEvent(on);
            return true;
        });
        await session.Press(p => p.SwitchAsync());
        Assert.Equal(2, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Equal(
            "Not switched on: the budget changed while the question was open, and it cannot be switched on as it " +
            "is now. Nothing was sent.",
            await session.Read(p => p.SwitchMessage));
    }

    [Fact]
    public async Task AMeasurementThatCanNoLongerStartAfterItsQuestionSaysSo()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var running = Parsed(Measuring());
        await session.Ui.Run(() => session.Page.Ask = _ =>
        {
            // Another client starts one while the question stands open.
            session.Page.OnBudgetEvent(running);
            return true;
        });

        await session.Press(p => p.MeasureReserveAsync());

        Assert.Equal(0, session.Fake.Count(Methods.StartCalibration));
        Assert.Equal(
            "Not started: the budget changed while the question was open, and a measurement cannot be started " +
            "now. Nothing was sent.",
            await session.Read(p => p.MeasureMessage));
    }

    [Fact]
    public void TheBoxesTakeTheServicesBoundsWithADotAsTheDecimalPoint()
    {
        // The service's bounds: RESERVE_MIN_MW and RESERVE_MAX_MW in crates/gt-core/src/budget.rs
        // (2 W and 150 W), ADAPTER_RATING_MIN_MW and ADAPTER_RATING_MAX_MW in
        // crates/gt-core/src/settings.rs (20 W and 1000 W). A total draw limit has no bound of its
        // own there (check_total_draw_limit): at most the rating, so at most 1000 W, and above the
        // reserve, both of which the service refuses in its own sentence.
        Assert.Equal(2_000, BudgetViewModel.ReserveMinMw);
        Assert.Equal(150_000, BudgetViewModel.ReserveMaxMw);
        Assert.Equal(20_000, PowerViewModel.MinRatingMw);
        Assert.Equal(1_000_000, PowerViewModel.MaxRatingMw);
        var core = Path.Combine(FakeService.RepositoryFolder("crates"), "gt-core", "src");
        var budget = File.ReadAllText(Path.Combine(core, "budget.rs"));
        var settings = File.ReadAllText(Path.Combine(core, "settings.rs"));
        Assert.Contains("pub const RESERVE_MIN_MW: u32 = 2_000;", budget);
        Assert.Contains("pub const RESERVE_MAX_MW: u32 = 150_000;", budget);
        Assert.Contains("pub const ADAPTER_RATING_MIN_MW: u32 = 20_000;", settings);
        Assert.Contains("pub const ADAPTER_RATING_MAX_MW: u32 = 1_000_000;", settings);

        static long? Reserve(string text) => BudgetViewModel.TryParseReserve(text, out var mw) ? mw : null;
        static long? Limit(string text) => BudgetViewModel.TryParseLimit(text, out var mw) ? mw : null;
        static long? Rating(string text) => PowerViewModel.TryParseRating(text, out var mw) ? mw : null;

        Assert.Equal(2_000, Reserve("2"));
        Assert.Equal(27_500, Reserve(" 27.5 "));
        Assert.Equal(150_000, Reserve("150"));
        Assert.Null(Reserve("1.9"));
        Assert.Null(Reserve("150.1"));
        Assert.Null(Reserve("0"));
        Assert.Null(Reserve("-3"));
        Assert.Null(Reserve("27,5"));

        Assert.Equal(280_000, Limit("280"));
        Assert.Equal(2_500, Limit("2.5"));
        Assert.Equal(1_000_000, Limit("1000"));
        Assert.Null(Limit("1000.1"));
        Assert.Null(Limit("0"));
        Assert.Null(Limit("262,5"));
        Assert.Null(Limit("99999999999999999999999999"));

        Assert.Equal(20_000, Rating("20"));
        Assert.Equal(65_500, Rating("65.5"));
        Assert.Equal(1_000_000, Rating("1000"));
        Assert.Null(Rating("19.9"));
        Assert.Null(Rating("1000.1"));
        Assert.Null(Rating("65,5"));

        // Each box's sentence says its bounds and that "." is the decimal point: on a Windows that
        // writes "65,5" the refusal is explained.
        Assert.Equal(
            "Enter the reserve in watts, from 2 to 150, with \".\" as the decimal point (for example 31 or 27.5).",
            BudgetViewModel.ReserveInputError);
        Assert.Equal(
            "Enter the limit in watts, with \".\" as the decimal point (for example 280 or 262.5): at most the " +
            "adapter's rating, and above the system reserve.",
            BudgetViewModel.LimitInputError);
        Assert.Equal(
            "Enter the adapter's rating in watts, from 20 to 1000, with \".\" as the decimal point (for example " +
            "230 or 65.5).",
            PowerViewModel.RatingInputError);
    }

    [Fact]
    public async Task ACommaInTheReserveBoxIsRefusedWithTheReason()
    {
        await using var session = await BudgetSession.StartAsync();

        await session.Ui.Run(() => session.Page.ReserveText = "27,5");
        await session.Press(p => p.SaveReserveAsync());
        Assert.Equal(BudgetViewModel.ReserveInputError, await session.Read(p => p.ReserveMessage));
        await session.Ui.Run(() => session.Page.ReserveText = "160");
        await session.Press(p => p.SaveReserveAsync());
        Assert.Equal(BudgetViewModel.ReserveInputError, await session.Read(p => p.ReserveMessage));
        Assert.Equal(0, session.Fake.Count(Methods.SetSystemReserve));
    }

    [Theory]
    [InlineData("{}")]
    [InlineData("{\"settings\":null}")]
    public async Task ARatingAnswerWithoutItsSettingsIsSaidAsUnreadAndTheBudgetIsReadAgain(string result)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.SetAdapterRating, _ => new JsonObject
        {
            ["id"] = 0,
            ["ok"] = true,
            ["result"] = JsonNode.Parse(result),
        });
        var reads = session.Fake.Count(Methods.GetBudget);

        // Before, the save threw out of the button's handler and the card said nothing.
        await session.Ui.Run(() => session.Window.PowerCard.RatingText = "300");
        await session.Ui.RunAsync(() => session.Window.PowerCard.SaveRatingAsync());

        await session.Ui.Run(() =>
        {
            var card = session.Window.PowerCard;
            Assert.Equal(PowerViewModel.UnreadableAnswer, card.RatingMessage);
            Assert.True(card.RatingMessageIsError);
            Assert.True(card.CanEditRating);
            Assert.True(session.Window.IsConnected);
        });
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the budget, with the rating, is read again");
        await session.Settled();
    }
}
