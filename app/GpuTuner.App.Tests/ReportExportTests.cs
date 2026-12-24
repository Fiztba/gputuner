using System.Text.Json.Nodes;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// "Export compatibility report": the one call of the window that had no limit. A service that
/// does not answer it, or answers it in a form this version cannot read, must end the call with
/// a reason the menu's handler shows, never leave it waiting for ever. Nothing here reaches the
/// real service.
/// </summary>
public sealed class ReportExportTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    [Fact]
    public async Task AReportThatIsNotAnsweredEndsWithTheReasonAndDropsTheConnection()
    {
        await using var session = await OverrideSession.StartAsync();
        session.Fake.Respond = async request => request["method"]!.GetValue<string>() == Methods.GetReport
            ? await Task.Delay(TimeSpan.FromSeconds(30)).ContinueWith(_ => (JsonNode?)null)
            : null;
        await session.Ui.Run(() => session.Window.ReportTimeout = TimeSpan.FromMilliseconds(300));

        var export = session.Ui.RunAsync(() => session.Window.GetReportJsonAsync());

        var ex = await Assert.ThrowsAsync<TimeoutException>(() => export.WaitAsync(Patience));
        Assert.StartsWith("The GPUTuner service did not answer get_report within", ex.Message);
        // An unanswered call ends the connection, as every other call of the window does.
        await session.Ui.Until(() => !session.Window.IsConnected, "the window has dropped the connection");
    }

    [Fact]
    public async Task AReportAnsweredWithoutAResultEndsWithTheReasonAndTheConnectionStays()
    {
        await using var session = await OverrideSession.StartAsync();
        session.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.GetReport ? new JsonObject { ["ok"] = true } : null);

        var export = session.Ui.RunAsync(() => session.Window.GetReportJsonAsync());

        var ex = await Assert.ThrowsAsync<ServiceDisconnectedException>(() => export.WaitAsync(Patience));
        Assert.Equal("The service answered 'get_report' without a result.", ex.Message);
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task AReportThatIsAnsweredIsExportedAsBefore()
    {
        await using var session = await OverrideSession.StartAsync();

        var json = await session.Ui.RunAsync(() => session.Window.GetReportJsonAsync()).WaitAsync(Patience);

        Assert.Contains("\"system_capabilities\"", json);
        // What the service said is in the file, with nothing lost on the way.
        foreach (var field in (string[])["controls", "last_incident", "samples", "system_sample"])
            Assert.Contains($"\"{field}\"", json);
    }
}
