using System.Windows.Threading;
using GpuTuner.App.ViewModels;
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

    private static readonly double[] Widths = LaidOutPages.PageWidths;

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
    public async Task TheRefusalIsSaidInTheSidebarsFootAndNotAgainOnTheLimitsPage()
    {
        const string longPath =
            @"C:\Users\someone with a long name\Downloads\GPUTuner builds\gputuner-2026-11-27-window-single-file\GPUTuner.exe";
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.RestartOutcome = ElevatedRestart.NotProtected;
            s.ProgramPath = longPath;
        }, ui: WpfHost.Ui, page: MainViewModel.LimitsPageIndex);
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        await session.Ui.Run(() => session.Card.RestartAsAdministrator());

        foreach (var size in new[] { LaidOutPages.Smallest, LaidOutPages.Usual })
        {
            var (page, problems, foot) = await session.Ui.RunAsync(async () =>
            {
                var pages = new LaidOutPages(session.Window, size);
                pages.Layout();
                await Idle();
                pages.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    pages.SaveWindow(folder, $"restart-not-protected-{size.Width:0}");
                }

                var bar = (Controls.InfoBar)pages.View.FindName("RestartBar");
                return (pages.ShownTexts(), pages.Problems(),
                    bar.Visibility == System.Windows.Visibility.Visible ? bar.Message + "|" + bar.ToolTip : null);
            });

            Assert.True(problems.Count == 0, $"At {size.Width:0} px wide: {string.Join("; ", problems)}.");
            // The page says in a few words that the limit needs rights, and nothing more.
            Assert.Contains(TuningViewModel.AboveNeedsRights, page);
            Assert.DoesNotContain(Elevation.NotProtectedText(longPath), page);
            // The answer is in one bar above the page at every width, in a few words, with the
            // whole account as its tooltip (the narrow sidebar has icons only).
            Assert.Equal(Elevation.NotProtectedShort + "|" + Elevation.NotProtectedText(longPath), foot);
            Assert.InRange(Elevation.NotProtectedShort.Length, 1, DesignRules.LongestSentence);
        }
    }

    [Fact]
    public async Task AnElevatedWindowFromAPlaceThatIsNotProtectedSaysSoInOneLineOfDetailsAndInNoBar()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.UnprotectedPlace = Here;
        }, ui: WpfHost.Ui);

        var board = await session.Ui.RunAsync(async () =>
        {
            // The line is in Overview's Details, "This window".
            var laid = new LaidOutDashboard(session.Window, Widths[0], card: "WindowDetails");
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

        // No bar for it (owner, 2026-12-02): by the time a bar could show, whatever was in that
        // folder already runs as administrator, and Windows asked with the path before that.
        var bars = await session.Ui.Run(() => session.Window.Overview.Bars.ToList());
        Assert.DoesNotContain(bars, b =>
            (b.Title + " " + b.Message).Contains("folder", StringComparison.OrdinalIgnoreCase)
            || (b.Title + " " + b.Message).Contains("administrator", StringComparison.OrdinalIgnoreCase));
        Assert.Equal("Running as administrator from a folder that is not protected: " + Here, Elevation.ElevatedUnprotectedText(Here));
    }

    [Fact]
    public async Task OtherwiseThereIsNoSuchLine()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        var shown = await session.Ui.RunAsync(async () =>
        {
            var laid = new LaidOutDashboard(session.Window, Widths[1], card: "WindowDetails");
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
