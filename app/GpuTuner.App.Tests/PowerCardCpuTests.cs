using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>The Power card's CPU lines, taken in one go on the UI thread.</summary>
/// The card's stale note is not part of it: it may come at any moment three seconds after the
/// last reading, and the test about it looks at it on its own.
internal sealed record CpuShot(string Line, bool IsQuiet, string Combined, bool HasCombined)
{
    public static CpuShot Of(PowerViewModel card) =>
        new(card.CpuLine, card.CpuLineIsQuiet, card.CombinedLine, card.HasCombined);
}

/// <summary>
/// The Power card's line for the CPU package's draw and the line of the CPU and the GPU
/// together, with the window connected to the fake service: from the session's first sample,
/// from pushed events, on a machine without the reading, with an older service, and stale.
/// </summary>
public sealed class PowerCardCpuTests
{
    /// <summary>The examples' first GPU draws 112.4 W in the first sample and 113.1 W in the event.</summary>
    private const string FirstSampleSum =
        "CPU and GPU together: 155.5 W (the CPU package's 43.1 W plus the selected GPU's 112.4 W).";

    /// <summary>
    /// Has the fake's <c>get_system</c> list <c>cpu_power</c> as <paramref name="edit"/> leaves
    /// it (an edit that returns false takes it out of the list).
    /// </summary>
    internal static void CpuCapability(TuningSession session, Func<JsonObject, bool> edit) =>
        session.Tuning.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.GetSystem) return Task.FromResult<JsonNode?>(null);
            var answer = FakeService.Example(Methods.GetSystem);
            var list = answer["result"]!["system_capabilities"]!.AsArray();
            var cpu = list.Single(c => c!["id"]!.GetValue<string>() == "cpu_power")!.AsObject();
            if (!edit(cpu)) list.Remove(cpu);
            return Task.FromResult<JsonNode?>(answer);
        };

    /// <summary>
    /// A <c>system_telemetry</c> event with the CPU package at <paramref name="cpuMw"/>, and the
    /// battery at <paramref name="percent"/> so that a test can see the event has arrived.
    /// </summary>
    internal static JsonNode SystemEvent(long? cpuMw, long percent = 74)
    {
        var node = FakeService.EventExample("system_telemetry");
        node["data"]!["sample"]!["cpu_package_power_mw"] = cpuMw;
        node["data"]!["sample"]!["battery_percent"] = percent;
        return node;
    }

    private static Task<CpuShot> Shot(TuningSession session) =>
        session.Ui.Run(() => CpuShot.Of(session.Window.PowerCard));

    private static async Task<CpuShot> PushAndWait(TuningSession session, JsonNode message, Func<PowerViewModel, bool> arrived)
    {
        await FakeService.PushAsync(session.Connection, message);
        await session.Ui.Until(() => arrived(session.Window.PowerCard), "the event has been shown");
        return await Shot(session);
    }

    [Fact]
    public async Task TheLineShowsTheFirstSampleThenEveryEventAndNaForASampleWithoutTheNumber()
    {
        await using var session = await TuningSession.StartAsync();

        // From the session's first get_telemetry: 43 070 mW, in watts with one decimal.
        Assert.Equal(new CpuShot("43.1 W", false, FirstSampleSum, true), await Shot(session));

        // A pushed sample replaces it.
        var next = await PushAndWait(session, SystemEvent(51_260), card => card.CpuLine != "43.1 W");
        Assert.Equal(
            new CpuShot(
                "51.3 W", false,
                "CPU and GPU together: 163.7 W (the CPU package's 51.3 W plus the selected GPU's 112.4 W).",
                true),
            next);

        // A sample without the number on a machine that has the reading: "n/a" for that
        // moment, and no sum.
        var missing = await PushAndWait(session, SystemEvent(null), card => card.CpuLine != "51.3 W");
        Assert.Equal(new CpuShot(Format.NotAvailable, false, string.Empty, false), missing);

        // The next sample with it brings both back.
        var back = await PushAndWait(session, SystemEvent(20_000), card => card.HasCombined);
        Assert.Equal("20.0 W", back.Line);
        Assert.Equal(
            "CPU and GPU together: 132.4 W (the CPU package's 20.0 W plus the selected GPU's 112.4 W).",
            back.Combined);
    }

    [Fact]
    public async Task TheSumFollowsTheSelectedGpusDrawAndIsShownOnlyWhileItHasOne()
    {
        await using var session = await TuningSession.StartAsync();
        Assert.Equal(FirstSampleSum, (await Shot(session)).Combined);

        // A new reading of the selected GPU changes the sum.
        var gpu = await PushAndWait(
            session, FakeService.EventExample("telemetry"), card => card.CombinedLine != FirstSampleSum);
        Assert.Equal(
            "CPU and GPU together: 156.2 W (the CPU package's 43.1 W plus the selected GPU's 113.1 W).",
            gpu.Combined);

        // The second GPU reports no draw: the CPU line stays, the sum goes.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal(new CpuShot("43.1 W", false, string.Empty, false), await Shot(session));

        // Back on the first GPU the sum returns with its latest draw.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        Assert.Equal(gpu, await Shot(session));
    }

    [Theory]
    [InlineData("no energy meter was found", "Not available on this machine (no energy meter was found).")]
    [InlineData("Windows has no Energy Meter counters here.", "Not available on this machine (Windows has no Energy Meter counters here).")]
    [InlineData(null, "Not available on this machine.")]
    [InlineData("  ", "Not available on this machine.")]
    public async Task OnAMachineWithoutTheReadingTheLineSaysSoQuietlyAndShowsNoNumber(string? reason, string line)
    {
        await using var session = await TuningSession.StartAsync(s => CpuCapability(s, cpu =>
        {
            cpu["state"] = "unavailable";
            if (reason is not null) cpu["reason"] = reason;
            return true;
        }));

        // The examples' samples carry a number all the same: it is not shown, nor any sum.
        var expected = new CpuShot(line, true, string.Empty, false);
        Assert.Equal(expected, await Shot(session));
        await PushAndWait(session, SystemEvent(51_260, percent: 50), card => card.BatteryLine.StartsWith("50 %", StringComparison.Ordinal));
        Assert.Equal(expected, await Shot(session));
        // The card's note about what it lacks is the battery's and the rating's only.
        Assert.Equal(string.Empty, await session.Ui.Run(() => session.Window.PowerCard.UnavailableNote));
    }

    [Theory]
    [InlineData("unverified")]
    [InlineData("available")]
    public async Task OnlyUnavailableHidesTheNumber(string state)
    {
        await using var session = await TuningSession.StartAsync(s => CpuCapability(s, cpu =>
        {
            cpu["state"] = state;
            return true;
        }));

        Assert.Equal(new CpuShot("43.1 W", false, FirstSampleSum, true), await Shot(session));
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotListTheReadingIsSaidSoAndNoNumberIsShown()
    {
        await using var session = await TuningSession.StartAsync(s => CpuCapability(s, _ => false));

        var expected = new CpuShot(
            "Not reported: the installed service is older than this window.", true, string.Empty, false);
        Assert.Equal(expected, await Shot(session));
        // An event with a number changes nothing: the service has not said that it measures it.
        await FakeService.PushAsync(session.Connection, SystemEvent(51_260));
        await FakeService.PushAsync(session.Connection, FakeService.EventExample("telemetry"));
        await session.Ui.Until(
            () => session.Window.Gpus[0].Power.Value == "113.1 W", "the events have been shown");
        Assert.Equal(expected, await Shot(session));
    }

    [Fact]
    public async Task TheLinesAreMarkedStaleWithTheCardsOtherReadingsAndFreshAgainWithTheNextSample()
    {
        await using var session = await TuningSession.StartAsync();

        // The fake pushes nothing by itself: after three intervals the window marks the readings
        // stale. The CPU lines keep their last values under the card's stale note.
        await session.Ui.Until(() => session.Window.PowerCard.HasStaleNote, "the readings are marked stale");
        Assert.Equal(new CpuShot("43.1 W", false, FirstSampleSum, true), await Shot(session));
        Assert.Equal(
            "No readings are arriving from the service. The values shown are stale.",
            await session.Ui.Run(() => session.Window.PowerCard.StaleNote));

        // The next sample is fresh.
        var fresh = await PushAndWait(session, SystemEvent(30_000), card => !card.HasStaleNote);
        Assert.Equal(
            new CpuShot(
                "30.0 W", false,
                "CPU and GPU together: 142.4 W (the CPU package's 30.0 W plus the selected GPU's 112.4 W).",
                true),
            fresh);
    }

    [Fact]
    public void BeforeASessionAndAfterAResetNothingIsKnown()
    {
        var card = new PowerViewModel();
        Assert.Equal(new CpuShot(Format.NotAvailable, false, string.Empty, false), CpuShot.Of(card));

        card.ApplyCapabilities([new Capability(CapabilityId.CpuPower, CapabilityState.ReadOnly)]);
        card.SetGpuPower(100_000);
        card.ShowSample(new SystemSample(1, true, true, false, false, 0, 80, false, 25_060));
        Assert.Equal(
            new CpuShot(
                "25.1 W", false,
                "CPU and GPU together: 125.1 W (the CPU package's 25.1 W plus the selected GPU's 100.0 W).",
                true),
            CpuShot.Of(card));

        card.Reset();
        Assert.Equal(new CpuShot(Format.NotAvailable, false, string.Empty, false), CpuShot.Of(card));
    }
}
