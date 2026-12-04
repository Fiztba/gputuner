using System.Text.Json.Nodes;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The battery's voltage on the Power card, with the window connected to the fake service: from
/// the session's first sample, from pushed events, from a sample without it, and stale. The
/// window only shows it: no threshold, no warning, nothing steered.
/// </summary>
public sealed class PowerCardVoltageTests
{
    /// <summary>The examples' battery line without the voltage.</summary>
    private const string Line = "74 %, on AC, discharging at 18.3 W";

    private static JsonNode Event(long? voltageMv, long percent)
    {
        var node = PowerCardCpuTests.SystemEvent(43_070, percent);
        node["data"]!["sample"]!["battery_voltage_mv"] = voltageMv;
        return node;
    }

    private static Task<(string Line, bool HasVoltage)> Shot(TuningSession session) =>
        session.Ui.Run(() => (session.Window.PowerCard.BatteryLine, session.Window.PowerCard.HasVoltage));

    private static async Task Push(TuningSession session, JsonNode message, string startsWith)
    {
        await FakeService.PushAsync(session.Connection, message);
        await session.Ui.Until(
            () => session.Window.PowerCard.BatteryLine.StartsWith(startsWith, StringComparison.Ordinal), "the event is shown");
    }

    [Fact]
    public async Task TheVoltageFollowsTheFirstSampleAndEveryEventAndIsLeftOutWhereThereIsNone()
    {
        await using var session = await TuningSession.StartAsync();

        // The session's first sample: 16 255 mV, in volts with three decimals.
        Assert.Equal((Line + ", 16.255 V", true), await Shot(session));

        await Push(session, Event(15_970, percent: 73), "73 %");
        Assert.Equal(("73 %, on AC, discharging at 18.3 W, 15.970 V", true), await Shot(session));

        // A sample without it (a desktop, an older service, a failed reading): nothing is said, no "n/a".
        await Push(session, Event(null, percent: 72), "72 %");
        Assert.Equal(("72 %, on AC, discharging at 18.3 W", false), await Shot(session));

        await Push(session, Event(16_000, percent: 71), "71 %");
        Assert.Equal(("71 %, on AC, discharging at 18.3 W, 16.000 V", true), await Shot(session));
    }

    [Fact]
    public async Task AFirstSampleWithoutTheVoltageSaysNothingOfIt()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.Respond = request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.GetTelemetry) return Task.FromResult<JsonNode?>(null);
            var answer = FakeService.Example(Methods.GetTelemetry);
            answer["result"]!["system"]!.AsObject().Remove("battery_voltage_mv");
            return Task.FromResult<JsonNode?>(answer);
        });

        Assert.Equal((Line, false), await Shot(session));
    }

    [Fact]
    public async Task TheVoltageIsMarkedStaleWithTheCardsOtherReadings()
    {
        await using var session = await TuningSession.StartAsync();

        await session.Ui.Until(() => session.Window.PowerCard.HasStaleNote, "the readings are marked stale");
        // It keeps its last value under the card's one stale note, as the other readings do.
        Assert.Equal((Line + ", 16.255 V", true), await Shot(session));

        await Push(session, Event(16_100, percent: 70), "70 %");
        Assert.False(await session.Ui.Run(() => session.Window.PowerCard.HasStaleNote));
        Assert.Equal(("70 %, on AC, discharging at 18.3 W, 16.100 V", true), await Shot(session));
    }

    [Fact]
    public void BeforeASessionAndAfterAResetNoVoltageIsShown()
    {
        var card = new PowerViewModel();
        Assert.False(card.HasVoltage);
        card.ShowSample(new SystemSample(1, true, true, false, false, 0, 80, false, 25_060, 16_255));
        Assert.True(card.HasVoltage);
        Assert.EndsWith(", 16.255 V", card.BatteryLine);
        card.Reset();
        Assert.False(card.HasVoltage);
        Assert.Equal(Format.NotAvailable, card.BatteryLine);
    }

    [Fact]
    public void TheNoteSaysWhatToWatchInOneSentenceAndTheGuardsDetailsNameTheVoltage()
    {
        Assert.Equal(
            "Some laptops let the battery help on mains without reporting a discharge; the sign is then a " +
            "voltage that drops within seconds as the load rises.",
            PowerViewModel.VoltageNote);
        Assert.Single(PowerViewModel.VoltageNote.Split(". "));
        // The budget page's guard watches that sign: its Details say it reads the battery's voltage.
        Assert.Contains(BudgetViewModel.GuardFacts, line => line.Contains("resting voltage", StringComparison.Ordinal));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task TheCardWithItsVoltageLineFitsAtTheSmallestWidth(bool withVoltage)
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        if (!withVoltage)
        {
            await Push(session, Event(null, percent: 60), "60 %");
        }

        var (texts, problems) = await session.Ui.RunAsync(async () =>
        {
            // The battery's lines are in Overview's Details, "Power and battery".
            var width = LaidOutPages.PageWidths[0];
            var board = new LaidOutDashboard(session.Window, width, card: "PowerLines");
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            board.Layout();
            if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
            {
                board.SaveCard(folder, $"power-voltage-{(withVoltage ? "with" : "without")}-{width:0}");
            }

            return (board.ShownTexts(), board.Problems());
        });

        Assert.True(problems.Count == 0, string.Join("; ", problems));
        Assert.Equal("Battery", texts[0]);
        if (withVoltage)
        {
            Assert.Equal(Line + ", 16.255 V", texts[1]);
            Assert.Equal(PowerViewModel.VoltageNote, texts[2]);
            Assert.Equal("CPU package", texts[3]);
        }
        else
        {
            Assert.Equal("60 %, on AC, discharging at 18.3 W", texts[1]);
            Assert.DoesNotContain(PowerViewModel.VoltageNote, texts);
            Assert.DoesNotContain(texts, t => t.Contains(" V", StringComparison.Ordinal) && t.Contains("n/a", StringComparison.Ordinal));
        }
    }
}
