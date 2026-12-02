using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The budget page's block "CPU frequency cap" as the window really builds it, laid out in
/// memory at the window's smallest and usual sizes. No window is opened, and nothing reaches
/// the real service, a power plan or any hardware.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class CpuCapLayoutTests
{
    [Fact]
    public async Task NoCapIsOneLineAboveTheBudget()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()), ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "cpu-cap-none");

        BudgetLayoutTests.AssertNothingClipped(shots);
        var texts = shots[0].Texts;
        Assert.Equal(1, texts.Count(t => t == CpuCapViewModel.NoCap));
        Assert.DoesNotContain(CpuCapViewModel.Heading, texts);
        Assert.Equal(texts.IndexOf(CpuCapViewModel.NoCap) + 1, texts.IndexOf("State"));
    }

    [Fact]
    public async Task ACapThatCouldNotBePutBackFitsAtTheNarrowestWidthAndIsSaidFirst()
    {
        await using var session = await BudgetSession.StartAsync(
            s =>
            {
                s.Fake.State(FakeBudget.Ready());
                s.Fake.Cap(CpuCapBlockTests.PutBackFailed());
            },
            ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "cpu-cap-put-back-failed");

        BudgetLayoutTests.AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        var texts = shots[0].Texts;
        await session.Ui.Run(() =>
        {
            var cap = session.Cap;
            var expected = new List<string> { CpuCapViewModel.Heading };
            expected.AddRange(cap.WarningLines);
            expected.Add(cap.SummaryLine);
            expected.AddRange(cap.DetailLines);
            var heading = texts.IndexOf(CpuCapViewModel.Heading);
            Assert.Equal(expected, texts.Skip(heading).Take(expected.Count));
            // Under the page's top and above the budget's own parts.
            Assert.Equal(2, heading);
            Assert.Equal("State", texts[heading + expected.Count]);

            // The warning is the page's caution line, and the block is named for a screen reader.
            var view = pages.View.BudgetViewPage;
            var warning = (TextBlock)view.FindName("CpuCapWarning");
            Assert.Equal(cap.WarningLines[0], warning.Text);
            Assert.Equal("True", warning.Tag?.ToString());
            Assert.Equal(
                (System.Windows.Media.Brush)Application.Current.FindResource("CautionBrush"),
                warning.Foreground);
            Assert.Equal("CPU frequency cap", AutomationProperties.GetName((FrameworkElement)view.FindName("CpuCapBlock")));
        });
        // The block has no button: it only reads.
        Assert.DoesNotContain(shots[0].Buttons, b => b.Item1.Contains("cap", StringComparison.OrdinalIgnoreCase));
    }

    [Fact]
    public async Task ACapInForceWithAnIncidentAndAnAbsentClassFits()
    {
        var state = CpuCapBlockTests.Applied(3000);
        state["mains_mhz"] = new System.Text.Json.Nodes.JsonArray(3000, 3000, 0);
        state["absent_classes"] = new System.Text.Json.Nodes.JsonArray(2);
        state["last_incident"] = FakeBudget.CapEventExample()["last_incident"]!.DeepClone();
        await using var session = await BudgetSession.StartAsync(
            s =>
            {
                s.Fake.State(FakeBudget.Ready());
                s.Fake.Cap(state);
            },
            ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "cpu-cap-applied");

        BudgetLayoutTests.AssertNothingClipped(shots);
        var texts = shots[0].Texts;
        await session.Ui.Run(() =>
        {
            Assert.Contains(session.Cap.SummaryLine, texts);
            foreach (var line in session.Cap.DetailLines) Assert.Contains(line, texts);
            Assert.Contains(session.Cap.IncidentLines.Single(), texts);
        });
    }

    [Fact]
    public async Task AnOlderServiceIsOneQuietLine()
    {
        await using var session = await BudgetSession.StartAsync(
            s => s.Fake.Respond = request => Task.FromResult<System.Text.Json.Nodes.JsonNode?>(
                request["method"]!.GetValue<string>() == GpuTuner.Ipc.Methods.GetCpuCap ? FakeService.Error("unknown_method") : null),
            ui: WpfHost.Ui);
        var pages = await BudgetLayoutTests.ShowAsync(session);

        var shots = await BudgetLayoutTests.AtEverySize(session, pages, "cpu-cap-older");

        BudgetLayoutTests.AssertNothingClipped(shots);
        Assert.Equal(1, shots[0].Texts.Count(t => t == CpuCapViewModel.OlderService));
        Assert.DoesNotContain(CpuCapViewModel.Heading, shots[0].Texts);
    }
}
