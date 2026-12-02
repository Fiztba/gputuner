using System.Windows.Threading;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// "Restart as administrator" starts nothing unless the window's place passes the trust check,
/// says why where the button is, and an elevated window from a place that is not protected says
/// so in one standing line. Nothing here starts a process or reads the test's own place.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have pictures saved there
/// for a look by eye.
/// </remarks>
public sealed class ElevationPlaceTests
{
    private const string Here = @"C:\Users\someone\Downloads\gputuner\GPUTuner.exe";
    private const string Real = @"C:\Program Files\GPUTuner2\gputuner-window.exe";

    private static readonly double[] Widths = [704, 1084];

    [Fact]
    public void APlaceThatFailsStartsNothing()
    {
        var started = new List<string>();
        var outcome = Elevation.Restart(
            Here, path => PlaceVerdict.Fail(path, path, "is owned by someone"),
            path => { started.Add(path); return ElevatedRestart.Started; });
        Assert.Equal(ElevatedRestart.NotProtected, outcome);
        Assert.Empty(started);
    }

    [Fact]
    public void ACheckThatThrowsStartsNothing()
    {
        var started = 0;
        var outcome = Elevation.Restart(
            Here, _ => throw new InvalidOperationException("no"), _ => { started++; return ElevatedRestart.Started; });
        Assert.Equal(ElevatedRestart.NotProtected, outcome);
        Assert.Equal(0, started);
    }

    [Fact]
    public void APlaceThatPassesIsStartedByThePathTheCheckJudged()
    {
        var started = new List<string>();
        var outcome = Elevation.Restart(
            Here, _ => PlaceVerdict.Pass(Real), path => { started.Add(path); return ElevatedRestart.Declined; });
        Assert.Equal(ElevatedRestart.Declined, outcome);
        Assert.Equal([Real], started);
    }

    [Fact]
    public void NoPathOrAStartThatThrowsIsAFailure()
    {
        var checks = 0;
        Assert.Equal(ElevatedRestart.Failed, Elevation.Restart(
            null, _ => { checks++; return PlaceVerdict.Pass(Real); }, _ => ElevatedRestart.Started));
        Assert.Equal(0, checks);
        Assert.Equal(ElevatedRestart.Failed, Elevation.Restart(
            Here, _ => PlaceVerdict.Pass(Real), _ => throw new InvalidOperationException("no")));
    }

    [Fact]
    public void AnElevatedWindowJudgesItsOwnPlaceAndOneThatIsNotElevatedDoesNot()
    {
        var checks = 0;
        PlaceVerdict Fails(string path) { checks++; return PlaceVerdict.Fail(path, path, "no"); }

        Assert.Null(Elevation.JudgeOwnPlace(elevated: false, Here, Fails));
        Assert.Equal(0, checks);
        Assert.Equal(Here, Elevation.JudgeOwnPlace(elevated: true, Here, Fails));
        Assert.Equal(1, checks);
        Assert.Null(Elevation.JudgeOwnPlace(elevated: true, Real, PlaceVerdict.Pass));
        Assert.Equal(Here, Elevation.JudgeOwnPlace(elevated: true, Here, _ => throw new System.IO.IOException("no")));
    }

    [Fact]
    public void TheRefusalSaysWhyWhereAndWhatToDo()
    {
        var text = Elevation.NotProtectedText(Here);
        Assert.Contains("only from its installed place", text);
        Assert.Contains("programs without administrator rights can change", text);
        Assert.Contains(Here, text);
        Assert.Contains("gputuner service stage", text);
        Assert.Contains("gputuner service install", text);
        Assert.Contains(Protocol.WindowProgramName, text);
        Assert.Equal("gputuner-window.exe", Protocol.WindowProgramName);
        // Two sentences.
        Assert.Equal(2, text.Count(c => c == '.') - Here.Count(c => c == '.') - Protocol.WindowProgramName.Count(c => c == '.'));
    }

    [Fact]
    public async Task TheCardSaysWhyItStartedNothing()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.RestartOutcome = ElevatedRestart.NotProtected;
            s.ProgramPath = Here;
        });
        await session.Ui.Run(() => session.Card.RestartAsAdministrator());

        Assert.Equal(0, session.ShutDowns);
        Assert.Equal(Elevation.NotProtectedText(Here), await session.Ui.Run(() => session.Card.RestartMessage));
        Assert.True(await session.Ui.Run(() => session.Card.HasRestartMessage));
    }

    [Fact]
    public async Task TheRefusalFitsBesideTheButtonAtTheSmallestAndTheUsualWidth()
    {
        const string longPath =
            @"C:\Users\someone with a long name\Downloads\GPUTuner builds\gputuner-2026-11-27-window-single-file\GPUTuner.exe";
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.RestartOutcome = ElevatedRestart.NotProtected;
            s.ProgramPath = longPath;
        }, ui: WpfHost.Ui);
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        await session.Ui.Run(() => session.Card.RestartAsAdministrator());

        var board = await session.Ui.RunAsync(async () =>
        {
            var laid = new LaidOutDashboard(session.Window, Widths[0]);
            await Idle();
            laid.Layout();
            return laid;
        });

        foreach (var width in Widths)
        {
            var (texts, problems, shown) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                Shot(board, $"restart-not-protected-{width:0}");
                return (board.ShownTexts(), board.Problems(), board.IsVisible(board.Named("RestartForApply")));
            });

            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
            Assert.True(shown);
            Assert.Contains(Elevation.NotProtectedText(longPath), texts);
        }
    }

    [Fact]
    public async Task AnElevatedWindowFromAPlaceThatIsNotProtectedSaysSoInOneStandingLine()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.UnprotectedPlace = Here;
        }, ui: WpfHost.Ui);

        var board = await session.Ui.RunAsync(async () =>
        {
            var laid = new LaidOutDashboard(session.Window, Widths[0], card: "UnprotectedPlacePanel");
            await Idle();
            laid.Layout();
            return laid;
        });

        foreach (var width in Widths)
        {
            var (texts, problems, shown) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                Shot(board, $"elevated-not-protected-{width:0}");
                return (board.ShownTexts(), board.Problems(), board.Card.Visibility == System.Windows.Visibility.Visible);
            });

            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
            Assert.True(shown);
            Assert.Equal([Elevation.ElevatedUnprotectedText(Here)], texts);
        }
    }

    [Fact]
    public async Task OtherwiseThereIsNoSuchLine()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        var shown = await session.Ui.RunAsync(async () =>
        {
            var laid = new LaidOutDashboard(session.Window, Widths[1], card: "UnprotectedPlacePanel");
            await Idle();
            laid.Layout();
            return laid.Card.Visibility == System.Windows.Visibility.Visible;
        });
        Assert.False(shown);
        Assert.False(await session.Ui.Run(() => session.Card.HasUnprotectedPlaceLine));
    }

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static void Shot(LaidOutDashboard board, string name)
    {
        if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder) board.Save(folder, name);
    }
}
