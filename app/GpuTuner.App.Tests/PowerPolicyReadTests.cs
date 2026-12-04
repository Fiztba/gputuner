using System.ComponentModel;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// When the window reads the power policies (the owner's item 6, docs/ARCHITECTURE.md "Decided
/// by the owner while trying the first slice"): there is no "Read again" button; the table, in
/// the Limits page's Details, is read when the page is opened and after every change the window
/// makes or hears of while it is open, and never on a timer. Each test counts the
/// <c>get_power_policies</c> requests the fake service received. Nothing here reaches the real
/// service or any hardware.
/// </summary>
public sealed class PowerPolicyReadTests
{
    private static int Reads(TuningSession session) => session.Tuning.Count(Methods.GetPowerPolicies);

    private static PowerLimitsViewModel Card(TuningSession session) => session.Window.PowerLimitsCard;

    /// <summary>Waits until the card has no read in flight.</summary>
    private static async Task Settled(TuningSession session)
    {
        await session.Ui.Until(() => Card(session).Reading.IsCompleted && Card(session).CanRead, "the card has finished reading");
        await session.Ui.RunAsync(() => Card(session).Reading);
    }

    /// <summary>Starts the window on the Limits page and waits for the read its opening makes.</summary>
    private static async Task<TuningSession> OnLimitsPageAsync(Action<TuningSession>? stage = null)
    {
        var session = await TuningSession.StartAsync(stage, page: MainViewModel.LimitsPageIndex);
        await session.Ui.Until(() => Reads(session) == 1, "the page's opening read is asked for");
        await Settled(session);
        return session;
    }

    /// <summary>Waits until <paramref name="count"/> reads have been asked for and answered.</summary>
    private static async Task ReadsReach(TuningSession session, int count)
    {
        await session.Ui.Until(() => Reads(session) >= count, $"{count} reads are asked for");
        await Settled(session);
        Assert.Equal(count, Reads(session));
    }

    /// <summary>Nothing more is asked for over a while in which nothing changes.</summary>
    private static async Task NoMoreReads(TuningSession session, int count)
    {
        await Task.Delay(400);
        Assert.Equal(count, Reads(session));
    }

    [Fact]
    public async Task OpeningTheLimitsPageReadsAndNothingElseDoesWhileNothingChanges()
    {
        // The window starts on Overview: no read at all, not even once connected.
        await using var session = await TuningSession.StartAsync();
        await NoMoreReads(session, 0);

        await session.Ui.Run(() => session.Window.SelectedPage = MainViewModel.LimitsPageIndex);
        await ReadsReach(session, 1);
        // Open, with nothing changing: never on a timer.
        await NoMoreReads(session, 1);

        // Leaving reads nothing; each opening reads again.
        await session.Ui.Run(() => session.Window.SelectedPage = MainViewModel.ProfilesPageIndex);
        await NoMoreReads(session, 1);
        await session.Ui.Run(() => session.Window.SelectedPage = MainViewModel.LimitsPageIndex);
        await ReadsReach(session, 2);
        await NoMoreReads(session, 2);
    }

    [Fact]
    public async Task AnApplyOfThisWindowsReadsAgain()
    {
        await using var session = await OnLimitsPageAsync();

        await session.MoveSlider(80);
        await session.ApplyAsync();

        await ReadsReach(session, 2);
        await NoMoreReads(session, 2);
    }

    [Fact]
    public async Task APutBackOfThisWindowsReadsAgain()
    {
        await using var session = await OnLimitsPageAsync(s => s.Tuning.ApplyElsewhere(80000));

        await session.PutBackAsync();

        await ReadsReach(session, 2);
        await NoMoreReads(session, 2);
    }

    [Fact]
    public async Task AProfileAppliedByThisWindowReadsAgainAndKeepingItDoesNot()
    {
        await using var session = await OnLimitsPageAsync(s => s.Tuning.AddProfile("Quiet", 80000));
        var id = session.Tuning.Stored("Quiet")!["id"]!.GetValue<string>();

        await session.Ui.RunAsync(() => session.Card.ApplyProfileAsync(id));
        await ReadsReach(session, 2);

        // Keep changes no value: nothing to read again.
        await session.Ui.RunAsync(() => session.Card.KeepTrialAsync());
        Assert.Equal(1, session.Tuning.Count(Methods.Keep));
        await NoMoreReads(session, 2);
    }

    [Fact]
    public async Task AChangeHeardOfInATuningEventReadsAgain()
    {
        await using var session = await OnLimitsPageAsync();

        // Someone else applied: the service tells every client.
        session.Tuning.ApplyElsewhere(80000);
        await session.PushTuningEventAsync();

        await ReadsReach(session, 2);
        await NoMoreReads(session, 2);
    }

    [Fact]
    public async Task AnOverrideEventReadsAgain()
    {
        await using var session = await OnLimitsPageAsync();

        // The override written, removed or reloaded, by this window or another: the event is
        // what every one of them ends in.
        await FakeService.PushAsync(session.Connection, FakeService.EventExample("override"));

        await ReadsReach(session, 2);
        await NoMoreReads(session, 2);
    }

    [Fact]
    public async Task AChangeOfAnotherGpuReadsNothing()
    {
        await using var session = await OnLimitsPageAsync();

        var other = FakeService.EventExample("override");
        other["data"]!["state"]!["gpu"] = FakeTuning.OtherGpu;
        await FakeService.PushAsync(session.Connection, other);

        await NoMoreReads(session, 1);
    }

    [Fact]
    public async Task WhileThePageIsClosedChangesReadNothingAndOpeningItReadsOnce()
    {
        await using var session = await TuningSession.StartAsync();

        await session.MoveSlider(80);
        await session.ApplyAsync();
        session.Tuning.ApplyElsewhere(81000);
        await session.PushTuningEventAsync();
        await FakeService.PushAsync(session.Connection, FakeService.EventExample("override"));
        await NoMoreReads(session, 0);

        await session.Ui.Run(() => session.Window.SelectedPage = MainViewModel.LimitsPageIndex);
        await ReadsReach(session, 1);
        await NoMoreReads(session, 1);
    }

    [Fact]
    public async Task AnAnswerOvertakenByAChangeIsNotShownAndTheGpuIsReadAgain()
    {
        var hold = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var asked = 0;
        await using var session = await OnLimitsPageAsync(s => s.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.GetPowerPolicies) return null;
            var n = Interlocked.Increment(ref asked);
            var result = FakeService.Example(Methods.GetPowerPolicies)["result"]!.DeepClone().AsObject();
            // The second answer, from before the change, is held until the change is told.
            if (n == 2) await hold.Task;
            result["power"]!["limit_mw"] = n switch { 1 => 115000, 2 => 100000, _ => 120000 };
            return new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = result };
        });
        Assert.Equal("115.0 W", await session.Ui.Run(() => Card(session).LimitText));

        // Every value the card shows from here on.
        var shown = new List<string>();
        await session.Ui.Run(() => Card(session).PropertyChanged += (sender, e) =>
        {
            if (e.PropertyName == nameof(PowerLimitsViewModel.LimitText)) shown.Add(((PowerLimitsViewModel)sender!).LimitText);
        });

        // A read goes out (an override event); while it is out, a change is heard of. (The fake
        // answers one request at a time, so nothing else is answered until the read is let go.)
        var told = await session.Ui.Run(() => Card(session).ChangesTold);
        await FakeService.PushAsync(session.Connection, FakeService.EventExample("override"));
        await session.Ui.Until(() => Reads(session) == 2, "the second read is out");
        session.Tuning.ApplyElsewhere(80000);
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => Card(session).ChangesTold == told + 2, "the change is told");
        Assert.Equal(2, Reads(session));
        hold.SetResult();

        await ReadsReach(session, 3);
        Assert.Equal("120.0 W", await session.Ui.Run(() => Card(session).LimitText));
        Assert.DoesNotContain("100.0 W", shown);
        await NoMoreReads(session, 3);
    }
}
