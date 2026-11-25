using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The window's connection loop while a reload of its own is under way: the service drops
/// every connection when the adapter is back, and that is not a service that is not running.
/// Against the fake service; nothing here reaches the real service or any hardware.
/// </summary>
public sealed class ReloadConnectionTests
{
    private static async Task<OverrideSession> Start(Action<OverrideSession>? stage = null)
    {
        var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(OverrideReloadTests.Ceilings("written", loaded: false));
            stage?.Invoke(s);
        });
        session.KeepServing();
        return session;
    }

    [Fact]
    public async Task DuringAReloadOfItsOwnTheWindowShowsACalmLineAndConnectsAgainEverySecond()
    {
        await using var session = await Start(s => s.Fake.Outcomes.Enqueue(OverrideReloadTests.Ceilings("on_trial")));

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(() => !session.Window.IsConnected, "the fake has dropped the connection");
        await session.Ui.Run(() =>
        {
            var window = session.Window;
            Assert.False(window.IsNotRunning);
            Assert.True(window.IsWaiting);
            Assert.Equal(MainViewModel.ReloadingMessage, window.WaitingReason);
            Assert.Equal(MainViewModel.ReloadingMessage, window.Status);
            Assert.Equal(
                "The graphics driver is being reloaded. The window is reconnecting to the GPUTuner service.",
                MainViewModel.ReloadingMessage);
        });
        await session.Ui.Until(() => session.Connections == 2, "the window has connected again");
        var waited = OverrideSession.Between(session.Fake.DroppedAt, session.AcceptedAt[1]);
        // The short wait of a reload, not the ordinary one: it came back sooner than the
        // ordinary interval allows. The upper end is that interval itself, less a little, and
        // not a tight figure: on a machine busy with other tests a one-second timer can fire
        // well over a second late, which failed this test now and then at 2.5 s.
        Assert.InRange(
            waited, TimeSpan.FromMilliseconds(700), MainViewModel.RetryInterval - TimeSpan.FromMilliseconds(100));
        Assert.Equal(TimeSpan.FromSeconds(1), MainViewModel.ReloadRetryInterval);

        await pressing.WaitAsync(TimeSpan.FromSeconds(10));
        await session.Ui.Run(() =>
        {
            Assert.True(session.Window.IsConnected);
            Assert.False(session.Window.IsWaiting);
            Assert.False(session.Window.IsNotRunning);
            Assert.StartsWith("Connected to service", session.Window.Status);
        });
    }

    [Fact]
    public async Task WithoutAReloadALostConnectionIsShownAsBeforeAndAskedAgainAfterThreeSeconds()
    {
        await using var session = await Start();

        var dropped = System.Diagnostics.Stopwatch.GetTimestamp();
        await session.Connection.DisposeAsync();
        await session.Ui.Until(() => !session.Window.IsConnected, "the window has seen the loss");
        await session.Ui.Run(() =>
        {
            Assert.True(session.Window.IsNotRunning);
            Assert.False(session.Window.IsWaiting);
            Assert.False(session.Page.CarriesReload);
            Assert.StartsWith("The connection to the GPUTuner service was lost", session.Window.NotRunningReason);
        });
        await session.Ui.Until(() => session.Connections == 2, "the window has connected again");
        Assert.True(
            OverrideSession.Between(dropped, session.AcceptedAt[1]) >= MainViewModel.RetryInterval - TimeSpan.FromMilliseconds(500));
    }

    [Fact]
    public async Task AfterTheNinetySecondsALostConnectionIsShownAsBefore()
    {
        await using var session = await Start(s => s.Fake.DropOnReload = false);
        await session.UseClock();

        var pressing = session.Ui.RunAsync(() => session.Page.ReloadAsync());
        await session.Ui.Until(() => session.Page.HasReloadStateLine && session.Page.CarriesReload, "the reload is under way");
        session.Clock += TimeSpan.FromSeconds(91);
        await pressing.WaitAsync(TimeSpan.FromSeconds(10));
        Assert.False(await session.Read(p => p.CarriesReload));

        var dropped = System.Diagnostics.Stopwatch.GetTimestamp();
        await session.Connection.DisposeAsync();
        await session.Ui.Until(() => !session.Window.IsConnected, "the window has seen the loss");
        await session.Ui.Run(() =>
        {
            Assert.True(session.Window.IsNotRunning);
            Assert.False(session.Window.IsWaiting);
        });
        await session.Ui.Until(() => session.Connections == 2, "the window has connected again");
        Assert.True(
            OverrideSession.Between(dropped, session.AcceptedAt[1]) >= MainViewModel.RetryInterval - TimeSpan.FromMilliseconds(500));
        Assert.Equal(1, session.Fake.Count(Methods.ReloadDriver));
    }
}
