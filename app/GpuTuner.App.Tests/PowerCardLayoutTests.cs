using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Power card as the window really builds it, with its CPU lines: the dashboard's own XAML
/// with real controls, bound to a view model that is connected to the fake service, laid out in
/// memory at the window's smallest and usual widths. No window is opened.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class PowerCardLayoutTests
{
    /// <summary>The dashboard's width in a window at its smallest size (720) and its usual one (1100).</summary>
    private static readonly double[] Widths = LaidOutPages.PageWidths;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    [Theory]
    [InlineData("reading")]
    [InlineData("sample-without-number")]
    [InlineData("unavailable")]
    [InlineData("older-service")]
    public async Task TheCpuLinesSitUnderTheBatteryAndNothingIsClipped(string state)
    {
        await using var session = await TuningSession.StartAsync(
            s =>
            {
                if (state == "unavailable")
                {
                    PowerCardCpuTests.CpuCapability(s, cpu =>
                    {
                        cpu["state"] = "unavailable";
                        cpu["reason"] = "Windows offers no Energy Meter counters for the CPU package on this machine";
                        return true;
                    });
                }
                else if (state == "older-service")
                {
                    PowerCardCpuTests.CpuCapability(s, _ => false);
                }
            },
            ui: WpfHost.Ui);

        if (state == "sample-without-number")
        {
            await FakeService.PushAsync(session.Connection, PowerCardCpuTests.SystemEvent(null, percent: 50));
            await session.Ui.Until(() => session.Window.PowerCard.CpuLine == Format.NotAvailable, "the event is shown");
        }

        string[] cpu = state switch
        {
            "reading" =>
            [
                "CPU package", "43.1 W",
                "CPU and GPU together: 155.5 W (the CPU package's 43.1 W plus the selected GPU's 112.4 W).",
            ],
            "sample-without-number" => ["CPU package", Format.NotAvailable],
            "unavailable" =>
            [
                "CPU package",
                "Not available on this machine (Windows offers no Energy Meter counters for the CPU package " +
                "on this machine).",
            ],
            _ => ["CPU package", "Not reported: the installed service is older than this window."],
        };

        var board = await session.Ui.RunAsync(async () =>
        {
            // The Power card's lines are in Overview's Details, "Power and battery".
            var laidOut = new LaidOutDashboard(session.Window, Widths[0], card: "PowerLines");
            await Idle();
            laidOut.Layout();
            return laidOut;
        });
        foreach (var width in Widths)
        {
            var (texts, problems, note) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    board.SaveCard(folder, $"power-{state}-{width:0}");
                }

                return (board.ShownTexts(), board.Problems(), session.Window.BudgetCard.CardLine);
            });

            // The battery's line, then the CPU's lines; the line of the adapter budget, which
            // took the rating's place, comes after them, and the CPU's temperature limit last.
            Assert.Equal("Battery", texts[0]);
            // Every sample of the examples carries the battery's voltage: its quiet line sits
            // under the battery's, before the CPU's.
            Assert.Equal(PowerViewModel.VoltageNote, texts[2]);
            Assert.Equal(cpu, texts.Skip(3).Take(cpu.Length));
            var budget = texts.IndexOf(note);
            Assert.True(budget > 3 + cpu.Length - 1, string.Join(" | ", texts));
            Assert.DoesNotContain(texts.Skip(3 + cpu.Length).Take(budget - 3 - cpu.Length), t => t.StartsWith("CPU", StringComparison.Ordinal));
            Assert.Equal("CPU temperature limit (read-only)", texts[budget + 1]);
            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }
    }
}
