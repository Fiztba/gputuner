using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The budget page's block "CPU frequency cap" against the fake service: every state it says,
/// the <c>cpu_cap</c> event, an older service, and a state that cannot be had. The block only
/// reads: no test sends <c>set_cpu_cap</c> or <c>clear_cpu_cap</c>, and the fake answers neither.
/// Nothing here reaches the real service, a power plan or any hardware.
/// </summary>
public sealed class CpuCapBlockTests
{
    internal const string Balanced = "381b4222-f694-41f0-9685-ff5bb260df2e";

    internal const string PutBackFailedDetail =
        "a run of the service left a cap of 3000 MHz behind in the power plan " + Balanced +
        ", and it could not be put back at start: Windows refused the write of the power setting (access is denied)";

    /// <summary>A cap of <paramref name="mhz"/> MHz GPUTuner applied in the plan Balanced, with no cap there before.</summary>
    internal static JsonObject Applied(long mhz)
    {
        var state = FakeBudget.CapExample();
        state["status"] = "applied";
        state["mains_mhz"] = new JsonArray(mhz, mhz, mhz);
        state["applied_mhz"] = mhz;
        state["before_mhz"] = new JsonArray(0, 0, 0);
        state["applied_at_unix_s"] = 1762790460;
        return state;
    }

    /// <summary>A cap GPUTuner wrote and could not put back: no longer GPUTuner's, still in the plan.</summary>
    internal static JsonObject PutBackFailed()
    {
        var state = FakeBudget.CapExample();
        state["mains_mhz"] = new JsonArray(3000, 3000, 3000);
        state["highest_mhz"] = 3000;
        state["last_incident"] = new JsonObject
        {
            ["at_unix_s"] = 1762790400,
            ["kind"] = "put_back_failed",
            ["detail"] = PutBackFailedDetail,
        };
        return state;
    }

    private static Task<BudgetSession> StartAsync(JsonObject cap, JsonObject? budget = null) =>
        BudgetSession.StartAsync(s =>
        {
            s.Fake.Cap(cap);
            if (budget is not null) s.Fake.State(budget);
        });

    private sealed record Shown(
        bool Block, string Quiet, string Summary, IReadOnlyList<string> Details,
        IReadOnlyList<string> Warning, IReadOnlyList<string> Incident, string Note);

    private static Task<Shown> Show(BudgetSession session) => session.Ui.Run(() =>
    {
        var cap = session.Cap;
        Assert.Equal(!cap.ShowBlock, cap.ShowQuiet);
        return new Shown(
            cap.ShowBlock, cap.QuietLine, cap.SummaryLine, cap.DetailLines, cap.WarningLines, cap.IncidentLines, cap.NoteLine);
    });

    private static void NeverChanged(BudgetSession session)
    {
        Assert.Equal(0, session.Fake.Count(Methods.SetCpuCap));
        Assert.Equal(0, session.Fake.Count(Methods.ClearCpuCap));
    }

    [Fact]
    public async Task NoCapAndNoIncidentIsOneLine()
    {
        await using var session = await StartAsync(FakeBudget.CapExample());

        var shown = await Show(session);

        Assert.False(shown.Block);
        Assert.Equal("No CPU cap is set.", shown.Quiet);
        Assert.Equal(string.Empty, shown.Summary);
        Assert.Empty(shown.Details);
        Assert.Equal(1, session.Fake.Count(Methods.GetCpuCap));
        NeverChanged(session);
    }

    [Fact]
    public async Task ACapSetByHandSaysItsMegahertzWhoSetItThePlanAndWhatClearingPutsBack()
    {
        await using var session = await StartAsync(Applied(3000));

        var shown = await Show(session);

        Assert.True(shown.Block);
        Assert.Equal(
            $"A CPU cap of 3000 MHz is in force while the machine runs on mains, set by GPUTuner on {Format.LocalTime(1762790460)}. " +
            "The adapter budget is off, so it was set by hand, with gputuner cpu-cap set.",
            shown.Summary);
        Assert.Equal(
            [
                $"It is written in the active power plan, Balanced ({Balanced}), which holds 3000 MHz on every efficiency class on mains.",
                "Clearing it puts back what the plan held before GPUTuner's first change: no cap on any efficiency class.",
            ],
            shown.Details);
        Assert.Empty(shown.Warning);
        Assert.Empty(shown.Incident);
        NeverChanged(session);
    }

    [Fact]
    public async Task ACapTheBudgetHoldsIsSaidToBeTheBudgets()
    {
        // The set_budget_enabled example holds the CPU to 3200 MHz.
        await using var session = await StartAsync(Applied(3200), FakeBudget.Holding());

        var shown = await Show(session);

        Assert.EndsWith(" " + CpuCapViewModel.BudgetHolds, shown.Summary);

        // Switched off elsewhere while the cap is still there: it is no longer the budget's.
        var off = FakeBudget.Holding();
        off["enabled"] = false;
        off["clamp"]!["status"] = "off";
        off["clamp"]!["cap_mhz"] = null;
        await session.PushAsync(off);
        Assert.EndsWith(" " + CpuCapViewModel.ByHand, (await Show(session)).Summary);
    }

    [Fact]
    public async Task ACapThatCouldNotBePutBackIsSaidFirstWithThePlanTheServicesSentenceAndWhatToDo()
    {
        await using var session = await StartAsync(PutBackFailed());

        var shown = await Show(session);

        Assert.True(shown.Block);
        Assert.Equal(
            [
                $"The CPU is still capped although GPUTuner no longer holds the cap: putting it back in the power plan Balanced ({Balanced}) " +
                $"failed on {Format.LocalTime(1762790400)}.",
                Format.Sentence(PutBackFailedDetail),
                "To put it back: run gputuner cpu-cap clear in a terminal, or in Windows' power plan settings set " +
                "\"Maximum processor frequency\" for \"Plugged in\" back to what it was (0 is no cap).",
            ],
            shown.Warning);
        Assert.Equal("The power plan still holds a CPU cap: 3000 MHz on every efficiency class on mains.", shown.Summary);
        Assert.Equal(
            [$"It is written in the active power plan, Balanced ({Balanced}), which holds 3000 MHz on every efficiency class on mains."],
            shown.Details);
        Assert.Empty(shown.Incident);
        Assert.True(await session.Ui.Run(() => session.Cap.HasWarning));
    }

    [Fact]
    public async Task ACapStillAppliedWhosePutBackFailedSaysTheCpuStaysCappedAndWhatToPutBack()
    {
        var state = Applied(3000);
        state["last_incident"] = new JsonObject
        {
            ["at_unix_s"] = 1762790500,
            ["kind"] = "put_back_failed",
            ["detail"] = "the cap of 3000 MHz could not be put back in the power plan " + Balanced + ": Windows refused the write",
        };
        await using var session = await StartAsync(state);

        var warning = (await Show(session)).Warning;

        Assert.Equal(
            $"Putting the cap back in the power plan Balanced ({Balanced}) failed on {Format.LocalTime(1762790500)}: " +
            "the CPU stays capped until it is put back.",
            warning[0]);
        Assert.EndsWith("back to what it held before (no cap on any efficiency class).", warning[2]);
    }

    [Fact]
    public async Task ACapSomebodyElseSetAndTheIncidentDroppedAreSaid()
    {
        // The cpu_cap event's wire example: nothing of GPUTuner's applied, 2600 MHz in the plan.
        await using var session = await StartAsync(FakeBudget.CapEventExample());

        var shown = await Show(session);

        Assert.Equal(
            "The power plan holds a CPU cap that GPUTuner did not set: 2600 MHz on every efficiency class on mains. " +
            "Windows' power plan settings, or another program, set it.",
            shown.Summary);
        Assert.Equal(
            [
                $"Newest incident, {Format.LocalTime(1762790520)}, the cap was dropped: the power plan holds 2600 MHz on mains where " +
                "this app wrote 3000 MHz: somebody else changed it; nothing was put back over their value.",
            ],
            shown.Incident);
        Assert.Empty(shown.Warning);
    }

    [Fact]
    public async Task NoCapWithAnIncidentIsMoreThanOneLine()
    {
        var state = FakeBudget.CapExample();
        state["last_incident"] = new JsonObject
        {
            ["at_unix_s"] = 1762790520,
            ["kind"] = "put_back_at_start",
            ["detail"] = "a run of the service left a cap behind (written for budget), and it was put back at start",
        };
        await using var session = await StartAsync(state);

        var shown = await Show(session);

        Assert.True(shown.Block);
        Assert.Equal(CpuCapViewModel.NoCap, shown.Summary);
        Assert.Empty(shown.Details);
        Assert.Single(shown.Incident);
        Assert.StartsWith($"Newest incident, {Format.LocalTime(1762790520)}, put back at start: a run", shown.Incident[0]);
    }

    [Fact]
    public async Task TheClassesWindowsHasNoSettingForAreSaid()
    {
        var state = Applied(3000);
        state["mains_mhz"] = new JsonArray(3000, 3000, 0);
        state["absent_classes"] = new JsonArray(2);
        await using var session = await StartAsync(state);

        var details = (await Show(session)).Details;

        Assert.Equal(
            [
                $"It is written in the active power plan, Balanced ({Balanced}), which holds 3000 MHz on every efficiency class " +
                "Windows has the setting for on mains.",
                "Clearing it puts back what the plan held before GPUTuner's first change: no cap on any efficiency class Windows has " +
                "the setting for.",
                "Windows here has no \"Maximum processor frequency\" setting for efficiency class 2, so no cap is written for that class.",
            ],
            details);
    }

    [Fact]
    public void ClassesThatDifferAreSaidOneByOne()
    {
        Assert.Equal("efficiency class 0: no cap, class 1: 2500 MHz, class 2: 4000 MHz", CpuCapViewModel.ClassesOf([0, 2500, 4000], []));
        Assert.Equal("efficiency class 0: 2500 MHz, class 1: no cap", CpuCapViewModel.ClassesOf([2500, 0, 0], [2]));
        Assert.Equal(
            "Windows here has no \"Maximum processor frequency\" setting for efficiency classes 1 and 2, so no cap is written for those classes.",
            CpuCapViewModel.AbsentOf([2, 1]));
        Assert.Null(CpuCapViewModel.AbsentOf([]));
        Assert.Equal("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".Insert(0, "High performance (") + ")",
            CpuCapViewModel.PlanName("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"));
        Assert.Equal("0b1c6b0e-0000-4000-8000-000000000001", CpuCapViewModel.PlanName("0b1c6b0e-0000-4000-8000-000000000001"));
    }

    [Fact]
    public async Task ACapThatCannotBeSetHereIsOneQuietLine()
    {
        var state = FakeBudget.CapExample();
        state["status"] = "unavailable";
        state["reason"] = "the in-process engine stores nothing and sets no cap";
        await using var session = await StartAsync(state);

        var shown = await Show(session);

        Assert.False(shown.Block);
        Assert.Equal("GPUTuner cannot set a CPU cap on this machine: the in-process engine stores nothing and sets no cap.", shown.Quiet);
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotKnowTheMethodIsOneQuietLineAndTheBudgetStillShows()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.GetCpuCap ? FakeService.Error("unknown_method") : null));

        var shown = await Show(session);

        Assert.False(shown.Block);
        Assert.Equal(CpuCapViewModel.OlderService, shown.Quiet);
        Assert.NotNull(await session.Read(p => p.State));
        // An older service is not asked again on "Read again"; the budget is.
        await session.Ui.RunAsync(() => session.Cap.ReadAgainAsync());
        await session.Settled();
        Assert.Equal(1, session.Fake.Count(Methods.GetCpuCap));
    }

    [Fact]
    public async Task AStateThatCannotBeHadIsOneQuietLineAndNeverAnErrorDialog()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.GetCpuCap
                ? FakeBudget.Refusal("not_available", "the cap's journal cannot be used: the data folder cannot be read")
                : null));

        var shown = await Show(session);

        Assert.False(shown.Block);
        Assert.Equal(
            "The CPU frequency cap could not be read: the cap's journal cannot be used: the data folder cannot be read.",
            shown.Quiet);
        // No question was asked: the block has none to ask.
        Assert.Empty(session.Questions);
    }

    [Fact]
    public async Task WithoutAConnectionTheBlockSaysSoInOneLine()
    {
        // Nothing read yet: that there is no connection.
        var never = new CpuCapViewModel();
        Assert.True(never.ShowQuiet);
        Assert.Equal(CpuCapViewModel.NotConnected, never.QuietLine);

        // Read on a connection that was lost since: the line, marked old.
        await using var session = await BudgetSession.StartAsync();
        await session.Ui.Run(() => session.Cap.SetClient(null));
        Assert.Equal(CpuCapViewModel.NoCap + " " + CpuCapViewModel.OldQuiet, (await Show(session)).Quiet);
    }

    [Fact]
    public async Task ACapShownBeforeTheConnectionWasLostStaysMarkedOld()
    {
        await using var session = await StartAsync(Applied(3000));
        await session.Ui.Run(() => session.Cap.SetClient(null));

        var shown = await Show(session);

        Assert.True(shown.Block);
        Assert.Equal(CpuCapViewModel.OldState, shown.Note);
        Assert.StartsWith("A CPU cap of 3000 MHz", shown.Summary);
    }

    [Fact]
    public async Task TheEventShowsACapSetFromTheCommandLineAndAnIncidentWithoutAReload()
    {
        await using var session = await StartAsync(FakeBudget.CapExample());
        Assert.Equal(CpuCapViewModel.NoCap, (await Show(session)).Quiet);

        // gputuner cpu-cap set 3000, elsewhere.
        await session.PushCapAsync(Applied(3000));
        var shown = await Show(session);
        Assert.True(shown.Block);
        Assert.StartsWith("A CPU cap of 3000 MHz is in force", shown.Summary);

        // Then the put-back fails.
        await session.PushCapAsync(PutBackFailed());
        shown = await Show(session);
        Assert.Equal(3, shown.Warning.Count);
        Assert.StartsWith("The CPU is still capped", shown.Warning[0]);

        // And somebody puts it back by hand: one line again.
        await session.PushCapAsync(FakeBudget.CapExample());
        Assert.Equal(CpuCapViewModel.NoCap, (await Show(session)).Quiet);

        // Only the first read went to the service; the rest came with the events.
        Assert.Equal(1, session.Fake.Count(Methods.GetCpuCap));
        NeverChanged(session);
    }

    [Fact]
    public async Task ReadAgainReadsTheCapAgain()
    {
        await using var session = await StartAsync(FakeBudget.CapExample());
        session.Fake.Cap(Applied(2800));

        await session.Ui.RunAsync(() => session.Cap.ReadAgainAsync());
        await session.Settled();

        Assert.StartsWith("A CPU cap of 2800 MHz", (await Show(session)).Summary);
        Assert.Equal(2, session.Fake.Count(Methods.GetCpuCap));
    }
}
