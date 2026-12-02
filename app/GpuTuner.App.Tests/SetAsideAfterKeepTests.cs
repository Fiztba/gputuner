using System.Text.Json.Nodes;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The contract's leftover (the Tuning card's "set aside" line stays after the profile is kept
/// again), shown against the fake service: the line follows the service's state, and only it.
/// While the state after the keep still names <c>set_aside</c> as the newest incident, which is
/// what the service sends (its incidents are replaced, never cleared, and a keep records none),
/// the line stays; once a state without it comes, the line goes. Nothing reaches the real
/// service or any hardware.
/// </summary>
public sealed class SetAsideAfterKeepTests
{
    private static JsonObject SetAside() => new()
    {
        ["at_unix_s"] = 1795127413,
        ["kind"] = "set_aside",
        ["detail"] = "the power limit of 180.0 W, above its factory maximum of 175.0 W, was set aside",
    };

    [Fact]
    public async Task TheLineStaysWhileTheServicesStateSaysSetAsideAndGoesWithIt()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000);
            s.Tuning.ApplyProfileElsewhere("Quiet");
            s.Tuning.State(state => state["last_incident"] = SetAside());
        });
        Assert.StartsWith("Last incident, ", (await session.Shot()).IncidentLine);

        // Kept again: the service's state after the keep still has set_aside as its newest
        // incident, as the fake (like the service) answers it, and the window says what it says.
        await session.KeepProfileAsync("Quiet");
        await session.Settled();
        Assert.Equal(1, session.Tuning.Count(Methods.Keep));
        Assert.Contains("set a limit above the factory maximum aside", (await session.Shot()).IncidentLine);

        // A state without the incident: the line goes with it, without a reload.
        session.Tuning.State(state => state["last_incident"] = null);
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => session.Card.IncidentLine.Length == 0, "the set-aside line is gone");
        Assert.False(await session.Ui.Run(() => session.Card.ShowIncidentRestart));
    }
}
