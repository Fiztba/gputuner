using System.Diagnostics;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The window's connect loop against a fake service: what it shows, and how soon it comes back,
/// when the service answers <c>starting</c> or <c>busy</c>.
/// </summary>
public sealed class ConnectionLoopTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(15);

    /// <summary>A view model whose "UI thread" is whichever thread the update arrives on.</summary>
    private static MainViewModel Window(FakeService service) => new(action => action(), service.PipeName);

    private static async Task Eventually(Func<bool> condition, string what)
    {
        var clock = Stopwatch.StartNew();
        while (!condition())
        {
            Assert.True(clock.Elapsed < Patience, "Timed out waiting until " + what + ".");
            await Task.Delay(20);
        }
    }

    private static void AssertNothingShown(MainViewModel window, int hardwareIdentified)
    {
        Assert.False(window.IsConnected);
        Assert.False(window.HasNoGpus);
        Assert.Empty(window.Gpus);
        Assert.Null(window.SelectedGpu);
        Assert.Equal(0, hardwareIdentified);
        Assert.Equal(string.Empty, window.ServiceVersion);
        Assert.False(window.PowerCard.CanEditRating);
        Assert.False(window.PowerCard.HasRating);
        Assert.Equal(Format.NotAvailable, window.PowerCard.BatteryLine);
        Assert.False(window.TuningCard.CanMoveSlider);
        Assert.False(window.TuningCard.CanApply);
        Assert.False(window.TuningCard.CanPutBack);
        Assert.Equal(string.Empty, window.TuningCard.StateNote);
        Assert.Equal(string.Empty, window.TuningCard.AppliedLine);
        Assert.Equal(Format.NotAvailable, window.TuningCard.SliderText);
        Assert.False(window.TuningCard.ShowProfiles);
        Assert.Empty(window.TuningCard.Profiles);
        Assert.Equal(string.Empty, window.TuningCard.ProfilesNote);
        Assert.False(window.TuningCard.CanNameProfile);
        Assert.False(window.TuningCard.CanSaveProfile);
    }

    [Fact]
    public async Task StartingIsShownAsStartingAndAskedAgainAfterOneSecond()
    {
        await using var service = new FakeService();
        await using var window = Window(service);
        var identified = 0;
        window.HardwareIdentified += (_, _) => Interlocked.Increment(ref identified);
        // The power policies are read only while the Limits page is shown.
        window.SelectedPage = MainViewModel.LimitsPageIndex;
        window.Start();

        // First connection: hello is answered, everything after it is "starting".
        var first = await service.AcceptAsync();
        var asked = await FakeService.ServeAsync(
            first, method => method == Methods.Hello ? null : FakeService.Error("starting"));
        var closed = Stopwatch.StartNew();

        Assert.Equal([Methods.Hello, Methods.GetSystem], asked);
        await Eventually(() => window.IsWaiting, "the window says it is waiting");
        Assert.Equal(MainViewModel.StartingMessage, window.WaitingReason);
        Assert.Equal(MainViewModel.StartingMessage, window.Status);
        Assert.False(window.IsNotRunning);
        AssertNothingShown(window, identified);

        // Second connection arrives after the one-second wait, not the normal three.
        var second = await service.AcceptAsync();
        var waited = closed.Elapsed;
        Assert.InRange(waited, TimeSpan.FromMilliseconds(700), TimeSpan.FromMilliseconds(2500));

        var serving = FakeService.ServeAsync(second);
        await Eventually(() => window.IsConnected, "the window is connected");
        Assert.False(window.IsWaiting);
        Assert.False(window.IsNotRunning);
        Assert.Equal(string.Empty, window.WaitingReason);
        Assert.Equal(2, window.Gpus.Count);
        Assert.NotNull(window.SelectedGpu);
        Assert.Equal(1, identified);
        Assert.StartsWith("Connected to service 0.1.0.", window.Status);
        await Eventually(() => window.PowerLimitsCard.HasReading, "the power limits are read");
        await Eventually(() => window.OverrideCard.HasState, "the override's state is read");
        await Eventually(() => window.BudgetCard.HasState, "the adapter budget is read");
        await Eventually(() => window.CpuCapCard.State is not null, "the CPU frequency cap is read");

        await window.DisposeAsync();
        Assert.Equal(
            [
                Methods.Hello, Methods.GetSystem, Methods.GetBaseline, Methods.GetBaseline,
                Methods.GetTelemetry, Methods.GetSettings, Methods.GetSystemHistory, Methods.Subscribe,
                // Tuning is read after subscribing, once for each of the two GPUs, and the
                // stored profiles last of all.
                Methods.GetControls, Methods.GetTuningState, Methods.GetControls, Methods.GetTuningState,
                Methods.ListProfiles,
                // Once connected, the power limits of the selected GPU, once (the Limits page is
                // shown), the state of its
                // power-ceiling override, once, the adapter budget of the machine, once, the
                // CPU frequency cap shown on the budget's page, once, the stability tests, once, and
                // the auto-tuner, once.
                Methods.GetPowerPolicies, Methods.GetOverride, Methods.GetBudget, Methods.GetCpuCap,
                Methods.GetTest, Methods.GetSearch,
            ],
            await serving.WaitAsync(Patience));
    }

    [Theory]
    [InlineData(Methods.GetBaseline)]
    [InlineData(Methods.GetTelemetry)]
    [InlineData(Methods.GetSettings)]
    [InlineData(Methods.GetSystemHistory)]
    [InlineData(Methods.Subscribe)]
    [InlineData(Methods.GetControls)]
    [InlineData(Methods.GetTuningState)]
    [InlineData(Methods.ListProfiles)]
    public async Task StartingPartWayThroughLeavesNothingHalfShown(string startingAt)
    {
        await using var service = new FakeService();
        await using var window = Window(service);
        var identified = 0;
        window.HardwareIdentified += (_, _) => Interlocked.Increment(ref identified);
        window.Start();

        var first = await service.AcceptAsync();
        var asked = await FakeService.ServeAsync(
            first, method => method == startingAt ? FakeService.Error("starting") : null);

        // The window stopped at the refused call and closed the connection.
        Assert.Equal(startingAt, asked[^1]);
        await Eventually(() => window.IsWaiting, "the window says it is waiting");
        Assert.Equal(MainViewModel.StartingMessage, window.WaitingReason);
        Assert.False(window.IsNotRunning);
        AssertNothingShown(window, identified);
    }

    [Fact]
    public async Task BusyIsShownAsBusyAndAskedAgainAtTheNormalInterval()
    {
        await using var service = new FakeService();
        await using var window = Window(service);
        var identified = 0;
        window.HardwareIdentified += (_, _) => Interlocked.Increment(ref identified);
        window.Start();

        // The service answers the first request with "busy" and closes the connection.
        var first = await service.AcceptAsync();
        var asked = await FakeService.ServeAsync(
            first, _ => FakeService.Error("busy"), closeAfter: Methods.Hello);
        var closed = Stopwatch.StartNew();

        Assert.Equal([Methods.Hello], asked);
        await Eventually(() => window.IsWaiting, "the window says it is waiting");
        // In the service's own words, which say why.
        const string busy = "The GPUTuner service is busy: every client slot of the service is taken; try again shortly.";
        Assert.Equal(busy, window.WaitingReason);
        Assert.Equal(busy, window.Status);
        Assert.False(window.IsNotRunning);
        AssertNothingShown(window, identified);

        var second = await service.AcceptAsync();
        Assert.InRange(
            closed.Elapsed,
            MainViewModel.RetryInterval - TimeSpan.FromMilliseconds(500),
            MainViewModel.RetryInterval + TimeSpan.FromMilliseconds(2500));
        var serving = FakeService.ServeAsync(second);
        await Eventually(() => window.IsConnected, "the window is connected");
        Assert.False(window.IsWaiting);

        await window.DisposeAsync();
        await serving.WaitAsync(Patience);
    }

    [Fact]
    public async Task AServiceThatRestartsIntoStartingKeepsWhatWasShownUntilItAnswers()
    {
        await using var service = new FakeService();
        await using var window = Window(service);
        window.Start();

        // A complete session, which the service then ends (as it does when it restarts). The
        // last thing a session reads is the list of profiles.
        var first = await service.AcceptAsync();
        await FakeService.ServeRequestsAsync(
            first, null, closeWhen: asked => asked[^1] == Methods.ListProfiles);
        await Eventually(
            () => window.NotRunningReason.Contains("was lost"), "the window says the connection was lost");
        Assert.True(window.IsNotRunning);
        var shown = window.Gpus.ToList();
        var selected = window.SelectedGpu;
        Assert.Equal(2, shown.Count);

        // The service is back but still finding the hardware.
        var second = await service.AcceptAsync();
        await FakeService.ServeAsync(
            second, method => method == Methods.GetTelemetry ? FakeService.Error("starting") : null);
        await Eventually(() => window.IsWaiting, "the window says it is waiting");

        Assert.False(window.IsNotRunning);
        Assert.False(window.IsConnected);
        Assert.Equal(MainViewModel.StartingMessage, window.Status);
        // Still the complete earlier answer, not a mix of old and new.
        Assert.Equal(shown, window.Gpus);
        Assert.Same(selected, window.SelectedGpu);
    }

    [Fact]
    public async Task AnyOtherErrorIsStillAFailure()
    {
        await using var service = new FakeService();
        await using var window = Window(service);
        window.Start();

        var first = await service.AcceptAsync();
        await FakeService.ServeAsync(
            first, method => method == Methods.GetSystem ? FakeService.Error("internal") : null);

        await Eventually(() => window.NotRunningReason.Contains("was lost"), "the failure is shown");
        Assert.True(window.IsNotRunning);
        Assert.False(window.IsWaiting);
        Assert.Equal(string.Empty, window.WaitingReason);
        Assert.Empty(window.Gpus);
    }

    [Fact]
    public async Task ARefusedBaselineOrAnOlderServiceDoesNotStopTheSession()
    {
        await using var service = new FakeService();
        await using var window = Window(service);
        window.Start();

        var first = await service.AcceptAsync();
        var serving = FakeService.ServeAsync(first, method => method switch
        {
            Methods.GetBaseline => FakeService.Error("not_found"),
            Methods.GetSettings or Methods.GetSystemHistory => FakeService.Error("unknown_method"),
            _ => null,
        });

        await Eventually(() => window.IsConnected, "the window is connected");
        Assert.All(window.Gpus, gpu => Assert.True(gpu.BaselineUnreadable));
        Assert.False(window.PowerCard.HasRating);

        await window.DisposeAsync();
        await serving.WaitAsync(Patience);
    }

    [Fact]
    public void OnlyStartingAndBusyAreAnsweredByWaiting()
    {
        Assert.Equal(TimeSpan.FromSeconds(1), MainViewModel.RetryAfter(ErrorCode.Starting));
        Assert.Equal(MainViewModel.RetryInterval, MainViewModel.RetryAfter(ErrorCode.Busy));
        Assert.True(MainViewModel.StartingRetryInterval < MainViewModel.RetryInterval);
        foreach (var code in Enum.GetValues<ErrorCode>())
        {
            if (code is ErrorCode.Starting or ErrorCode.Busy) continue;
            Assert.Null(MainViewModel.RetryAfter(code));
        }

        Assert.Equal(
            "The GPUTuner service is starting and still finding the hardware.",
            MainViewModel.WaitingMessage(ErrorCode.Starting));
        Assert.Equal(
            "The GPUTuner service has no free connection right now.",
            MainViewModel.WaitingMessage(ErrorCode.Busy));
        Assert.Equal(
            "The GPUTuner service has no free connection right now.",
            MainViewModel.WaitingMessage(ErrorCode.Busy, "  "));
        // The service's reason is shown as it gave it: there are several, and the window
        // cannot tell them apart.
        Assert.Equal(
            "The GPUTuner service is busy: this account already has 4 connections open to the " +
            "service, the most one account may have at a time; close one of them and try again.",
            MainViewModel.WaitingMessage(
                ErrorCode.Busy,
                "this account already has 4 connections open to the service, the most one account " +
                "may have at a time; close one of them and try again"));
        // While it starts, the window's own sentence stands.
        Assert.Equal(
            MainViewModel.StartingMessage,
            MainViewModel.WaitingMessage(ErrorCode.Starting, "still finding the hardware"));
    }

    [Fact]
    public async Task WithNoServiceTheNotRunningPanelShows()
    {
        // A pipe name nobody serves: the same state as no service installed.
        await using var window = new MainViewModel(action => action(), "GPUTuner2.Test." + Guid.NewGuid().ToString("N"));
        Assert.True(window.IsNotRunning);
        window.Start();

        await Eventually(() => window.Status == "The GPUTuner service is not running.", "the attempt failed");
        Assert.True(window.IsNotRunning);
        Assert.False(window.IsWaiting);
        Assert.False(window.IsConnected);
        Assert.Equal("The GPUTuner service is not running.", window.NotRunningReason);
    }
}
