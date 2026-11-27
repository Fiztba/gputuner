using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>What the dashboard shows of one GPU, taken in one go on the UI thread.</summary>
internal sealed record IdleShot(
    GpuState State,
    bool IsLeftAlone,
    bool ShowsReadings,
    string StateText,
    string KeptAwakeText,
    bool HasKeptAwakeText,
    string Power,
    string CoreTemp,
    string Clocks,
    string Utilisation,
    string Fans,
    string Limiters,
    long? PowerMw,
    long? TempLimitMc,
    string SampleNote)
{
    public static IdleShot Of(GpuViewModel gpu) => new(
        gpu.State, gpu.IsLeftAlone, gpu.ShowsReadings, gpu.StateText, gpu.KeptAwakeText, gpu.HasKeptAwakeText,
        gpu.Power.Value, gpu.CoreTemp.Value, gpu.Clocks.Value, gpu.Utilisation.Value, gpu.Fans.Value,
        gpu.Limiters.Value, gpu.PowerMw, gpu.TempLimitMc, gpu.SampleNote);
}

/// <summary>
/// The dashboard with a GPU that the service leaves alone or keeps awake ("The idle GPU" in the
/// contract), with the window connected to the fake service: the words in place of the
/// readings for each state, the quiet line for each reason, and what everything else that reads
/// the newest sample makes of one without readings.
/// </summary>
public sealed class IdleGpuTests
{
    private const string Gpu = FakeTuning.Gpu;

    /// <summary>The example's sample with <paramref name="state"/> and <paramref name="reason"/>; one that is not awake has no readings.</summary>
    internal static void Shape(JsonObject sample, string state, string? reason)
    {
        sample["state"] = state;
        sample["kept_awake_by"] = reason;
        if (state == "awake") return;
        foreach (var name in sample.Select(p => p.Key).ToList())
        {
            if (name is "timestamp_ms" or "late" or "state" or "kept_awake_by") continue;
            sample[name] = null;
        }
    }

    /// <summary>A <c>telemetry</c> event for the first GPU in <paramref name="state"/>, kept awake by <paramref name="reason"/>.</summary>
    internal static JsonNode Event(string state, string? reason = null, bool late = false)
    {
        var node = FakeService.EventExample("telemetry");
        var sample = node["data"]!["sample"]!.AsObject();
        Shape(sample, state, reason);
        sample["late"] = late;
        return node;
    }

    /// <summary>Has the fake's first <c>get_telemetry</c> answer give the first GPU <paramref name="state"/> and <paramref name="reason"/>.</summary>
    internal static void FirstSample(TuningSession session, string state, string? reason = null) =>
        session.Tuning.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.GetTelemetry) return Task.FromResult<JsonNode?>(null);
            var answer = FakeService.Example(Methods.GetTelemetry);
            var first = answer["result"]!["gpus"]!.AsArray().Single(g => g!["gpu"]!.GetValue<string>() == Gpu)!;
            Shape(first["sample"]!.AsObject(), state, reason);
            return Task.FromResult<JsonNode?>(answer);
        };

    private static Task<IdleShot> Shot(TuningSession session) =>
        session.Ui.Run(() => IdleShot.Of(session.Window.Gpus.Single(g => g.Id == Gpu)));

    private static async Task<IdleShot> PushAndWait(TuningSession session, JsonNode message, Func<IdleShot, bool> arrived)
    {
        await FakeService.PushAsync(session.Connection, message);
        await session.Ui.Until(
            () => arrived(IdleShot.Of(session.Window.Gpus.Single(g => g.Id == Gpu))), "the event has been shown");
        return await Shot(session);
    }

    [Fact]
    public async Task ARestingGpuShowsWhyInPlaceOfItsReadingsAndTheyComeBackWithTheNextAwakeSample()
    {
        await using var session = await TuningSession.StartAsync();
        var awake = await Shot(session);
        Assert.Equal("112.4 W", awake.Power);
        Assert.True(awake.ShowsReadings);
        Assert.Equal(string.Empty, awake.StateText);

        var resting = await PushAndWait(session, Event("resting"), shot => shot.IsLeftAlone);
        Assert.Equal(
            new IdleShot(
                GpuState.Resting, true, false, GpuViewModel.RestingText, string.Empty, false,
                Format.NotAvailable, Format.NotAvailable, Format.NotAvailable, Format.NotAvailable,
                Format.NotAvailable, Format.NotAvailable, null, null, string.Empty),
            resting);
        Assert.Equal(
            "Nothing is using this GPU, so GPUTuner is not reading it: that lets Windows switch it off. " +
            "Its readings come back as soon as something uses it.",
            resting.StateText);

        var back = await PushAndWait(session, Event("awake"), shot => shot.ShowsReadings);
        Assert.Equal("113.1 W", back.Power);
        Assert.Equal(113100, back.PowerMw);
        Assert.Equal(string.Empty, back.StateText);
        Assert.Equal(string.Empty, back.KeptAwakeText);
    }

    [Fact]
    public async Task APoweredDownGpuSaysWindowsSwitchedItOffAndShowsNoNumberFromBefore()
    {
        await using var session = await TuningSession.StartAsync();

        var off = await PushAndWait(session, Event("powered_down"), shot => shot.IsLeftAlone);
        Assert.Equal(GpuState.PoweredDown, off.State);
        Assert.Equal(
            "Windows has switched this GPU off while nothing uses it. GPUTuner reads nothing from it, so " +
            "that it stays off.",
            off.StateText);
        Assert.Equal(Format.NotAvailable, off.Power);
        Assert.Equal(Format.NotAvailable, off.CoreTemp);
        Assert.Null(off.PowerMw);
    }

    [Fact]
    public async Task AStateThisVersionDoesNotKnowIsSaidSoAndNothingElse()
    {
        await using var session = await TuningSession.StartAsync();

        var other = await PushAndWait(session, Event("hibernating"), shot => shot.IsLeftAlone);
        Assert.Equal(GpuState.Other, other.State);
        Assert.Equal(
            "The service reports a state of this GPU that this version of the window does not know.",
            other.StateText);
        Assert.Equal(string.Empty, other.KeptAwakeText);
        Assert.Equal(Format.NotAvailable, other.Power);
    }

    [Fact]
    public async Task ASampleThatIsNotAwakeShowsNoReadingEvenWhereItCarriesOne()
    {
        await using var session = await TuningSession.StartAsync();
        var node = FakeService.EventExample("telemetry");
        node["data"]!["sample"]!["state"] = "resting";

        var shot = await PushAndWait(session, node, s => s.IsLeftAlone);
        Assert.Equal(Format.NotAvailable, shot.Power);
        Assert.Null(shot.PowerMw);
        Assert.Null(shot.TempLimitMc);
    }

    [Fact]
    public async Task ALateSampleThatIsNotAwakeIsNotCalledStale()
    {
        await using var session = await TuningSession.StartAsync();

        var shot = await PushAndWait(session, Event("resting", late: true), s => s.IsLeftAlone);
        Assert.Equal(string.Empty, shot.SampleNote);
    }

    [Theory]
    [InlineData("applied",
        "Nothing is using this GPU, but GPUTuner keeps it awake: a tuning of GPUTuner's is applied to it. " +
        "Put it back (Put back, on the Tuning card) to let the GPU sleep.")]
    [InlineData("override",
        "Nothing is using this GPU, but GPUTuner keeps it awake: a power ceiling of GPUTuner's is in its " +
        "driver's settings, and GPUTuner watches the GPU for as long as that is there.")]
    [InlineData("start_up_apply",
        "Nothing is using this GPU, but GPUTuner keeps it awake: what was applied when Windows started is " +
        "still being checked. That takes a minute or two.")]
    [InlineData("budget",
        "Nothing is using this GPU, but GPUTuner keeps it awake: the adapter budget is switched on, and it " +
        "steers by every GPU's draw. Switch it off (on the Adapter budget page) to let the GPU sleep.")]
    [InlineData("calibration",
        "Nothing is using this GPU, but GPUTuner keeps it awake: a calibration is under way.")]
    [InlineData("fan_curve",
        "Nothing is using this GPU, but GPUTuner keeps it awake: something this version of the window does " +
        "not know.")]
    public async Task AGpuKeptAwakeHasOneQuietLineBesideItsReadings(string reason, string line)
    {
        await using var session = await TuningSession.StartAsync();

        var kept = await PushAndWait(session, Event("awake", reason), shot => shot.HasKeptAwakeText);
        Assert.Equal(line, kept.KeptAwakeText);
        Assert.True(kept.ShowsReadings);
        Assert.False(kept.IsLeftAlone);
        Assert.Equal("113.1 W", kept.Power);

        // Once nothing keeps it awake the line goes.
        var free = await PushAndWait(session, Event("awake"), shot => !shot.HasKeptAwakeText);
        Assert.Equal(string.Empty, free.KeptAwakeText);
    }

    [Fact]
    public void NoWordUsesJargonAndEachIsASentence()
    {
        var texts = new[] { GpuViewModel.RestingText, GpuViewModel.PoweredDownText, GpuViewModel.OtherStateText }
            .Concat(Enum.GetValues<KeepsAwake>().Select(r => GpuViewModel.KeptAwakeTextOf(r)))
            .Append(GpuViewModel.StaleLeftAloneNote);
        foreach (var text in texts)
        {
            foreach (var jargon in new[] { "D3", "D0", "RTD3", "idle_", "powered_down", "kept_awake" })
            {
                Assert.DoesNotContain(jargon, text, StringComparison.Ordinal);
            }

            Assert.EndsWith(".", text, StringComparison.Ordinal);
        }

        Assert.Equal(string.Empty, GpuViewModel.KeptAwakeTextOf(null));
        Assert.Equal(string.Empty, GpuViewModel.StateTextOf(GpuState.Awake));
    }

    [Fact]
    public async Task TheFirstSnapshotsStateIsShownAsAPushedOnesIs()
    {
        await using var session = await TuningSession.StartAsync(s => FirstSample(s, "powered_down"));

        var shot = await Shot(session);
        Assert.Equal(GpuState.PoweredDown, shot.State);
        Assert.Equal(GpuViewModel.PoweredDownText, shot.StateText);
        Assert.Equal(Format.NotAvailable, shot.Power);
    }

    [Fact]
    public async Task TheStalenessMarkCallsNoReadingStaleOnAGpuThatShowsNone()
    {
        // The fake pushes nothing by itself: after three intervals the window marks the readings stale.
        await using var session = await TuningSession.StartAsync(s => FirstSample(s, "resting"));
        await session.Ui.Until(() => session.Window.Gpus.All(g => g.IsStale), "the readings are marked stale");

        var resting = await Shot(session);
        Assert.Equal(GpuViewModel.StaleLeftAloneNote, resting.SampleNote);
        Assert.Equal(
            "No samples are arriving from the service: what is said here of this GPU is from the last one.",
            resting.SampleNote);
        Assert.DoesNotContain("stale", resting.SampleNote, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(GpuViewModel.RestingText, resting.StateText);

        // The other GPU, which is awake, keeps the mark as it was.
        var other = await session.Ui.Run(() => session.Window.Gpus.Single(g => g.Id != Gpu).SampleNote);
        Assert.Equal("No readings are arriving from the service. The values shown are stale.", other);
    }

    [Fact]
    public async Task ThePowerCardsSumDoesNotCountAGpuThatWasNotRead()
    {
        await using var session = await TuningSession.StartAsync();
        Assert.True(await session.Ui.Run(() => session.Window.PowerCard.HasCombined));

        foreach (var state in new[] { "resting", "powered_down", "hibernating" })
        {
            await FakeService.PushAsync(session.Connection, Event(state));
            await session.Ui.Until(() => !session.Window.PowerCard.HasCombined, "the sum is gone");
            Assert.Equal(string.Empty, await session.Ui.Run(() => session.Window.PowerCard.CombinedLine));
            // The CPU's own line stays.
            Assert.Equal("43.1 W", await session.Ui.Run(() => session.Window.PowerCard.CpuLine));

            await FakeService.PushAsync(session.Connection, Event("awake"));
            await session.Ui.Until(() => session.Window.PowerCard.HasCombined, "the sum is back");
        }

        Assert.Equal(
            "CPU and GPU together: 156.2 W (the CPU package's 43.1 W plus the selected GPU's 113.1 W).",
            await session.Ui.Run(() => session.Window.PowerCard.CombinedLine));
    }

    [Theory]
    [InlineData(GpuState.Resting, "Selected GPU draw: not read while nothing uses it.")]
    [InlineData(GpuState.PoweredDown, "Selected GPU draw: not read; Windows has switched it off.")]
    [InlineData(GpuState.Other, "Selected GPU draw: n/a (not in the latest sample).")]
    [InlineData(GpuState.Awake, "Selected GPU draw: n/a (this GPU reports no power reading).")]
    public void TheShareOfTheRatingSaysWhyThereIsNoDrawAndNeverCountsZero(GpuState state, string line)
    {
        var card = new PowerViewModel();
        card.ApplySettings(new MachineSettings(240_000));
        card.ApplyCapabilities([new Capability(CapabilityId.CpuPower, CapabilityState.ReadOnly)]);
        card.ShowSample(new SystemSample(1, true, true, false, false, 0, 80, false, 25_060));

        // A draw that came with a sample that is not awake is not counted either.
        card.SetGpuPower(state == GpuState.Awake ? null : 50_000, state);
        Assert.Equal(line, card.GpuShare);
        Assert.False(card.HasCombined);

        card.SetGpuPower(60_000, GpuState.Awake);
        Assert.Equal("Selected GPU draw: 60.0 W, 25 % of the 240 W adapter rating.", card.GpuShare);
        Assert.True(card.HasCombined);
    }

    [Fact]
    public void TheReloadQuestionTakesAGpuThatIsLeftAloneAsIdle()
    {
        var left = new TelemetrySample(
            0, false, null, null, null, null, null, null, null, null, null, null, null, null, null, null, null, null,
            null, null, GpuState.Resting);
        Assert.Null(OverrideViewModel.BusyLine(left));
        Assert.Null(OverrideViewModel.BusyLine(left with { State = GpuState.PoweredDown }));
        // A state this version does not know says nothing of how busy the GPU is.
        Assert.Equal(
            "How busy the GPU is could not be told: the latest reading does not say.",
            OverrideViewModel.BusyLine(left with { State = GpuState.Other }));
        // An awake sample without the number is as before.
        Assert.Equal(
            "How busy the GPU is could not be told: the latest reading does not say.",
            OverrideViewModel.BusyLine(left with { State = GpuState.Awake }));
    }
}
