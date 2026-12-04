using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A limit whose ceiling the power-ceiling override raised above its factory maximum: the
/// slider runs to the ceiling without a question, Apply asks once for the limits above their
/// factory maximum (docs/ARCHITECTURE.md, "The questions", rule 3), and applying such a value
/// needs the window run as administrator. The power limit of the <c>get_controls</c> example
/// has a factory maximum of 140 W and a ceiling of 150 W. Nothing here starts a process or ends
/// the test's application: the session puts its own functions in place of both.
/// </summary>
public sealed class TuningAboveFactoryTests
{
    private const string PowerLine = "The power limit goes to 145 W, above its factory maximum of 140 W.";

    private const string NeedsElevation =
        "The power limit at 145 W, above its factory maximum of 140 W. This needs the window to run " +
        "as administrator. Reading, and tuning within factory limits, do not.";

    private static Task<TuningSession> StartAsync(Action<TuningSession>? stage = null) =>
        TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            stage?.Invoke(s);
        });

    /// <summary>Run as administrator, and the service gives the <c>override</c> level.</summary>
    private static Task<TuningSession> StartElevatedAsync(Action<TuningSession>? stage = null) =>
        StartAsync(s =>
        {
            s.Elevated = true;
            s.Tuning.OverrideLevel = true;
            stage?.Invoke(s);
        });

    [Fact]
    public void TheQuestionNamesEachLimitAndHasTheSafetyWarningsSentenceUnderMoreDetails()
    {
        var one = TuningViewModel.AboveQuestion([(LimitKinds.Power, 145000, 140000)]);
        Assert.Equal("Apply above the factory maximum?", one.Title);
        Assert.Equal([PowerLine, "Put back returns it at once."], one.Lines);
        Assert.Equal(("Apply", "Cancel"), (one.GoLabel, one.CancelLabel));
        Assert.Null(one.OtherLabel);
        Assert.True(one.IsCaution);
        Assert.Equal(TuningViewModel.SafetyWarningWords, one.Details);

        var two = TuningViewModel.AboveQuestion([(LimitKinds.Power, 145000, 140000), (LimitKinds.CoreRail, 125000, 120000)]);
        Assert.Equal(
            [PowerLine, "The core rail current limit goes to 125.0 A, above its factory maximum of 120.0 A.", "Put back returns them at once."],
            two.Lines);

        // The safety warning's own sentence, word for word.
        var warning = System.IO.File.ReadAllText(System.IO.Path.Combine(
            FakeService.RepositoryFolder("app"), "GpuTuner.App", "SafetyWarningWindow.xaml"));
        Assert.Contains(TuningViewModel.SafetyWarningWords, warning);
    }

    [Fact]
    public async Task ASliderPastFactoryAsksNothingWhileItMovesAndApplyAsksOnce()
    {
        await using var session = await StartElevatedAsync();
        Assert.Equal(150000, (await session.LimitRow(ControlId.PowerLimit)).Maximum);

        // The slider moves into the stretch, through it and back without a question.
        Assert.Equal(130000, await session.MoveLimit(ControlId.PowerLimit, 130000));
        Assert.Equal(150000, await session.MoveLimit(ControlId.PowerLimit, 150000));
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        Assert.Empty(session.AboveQuestions);
        Assert.True((await session.LimitRow(ControlId.PowerLimit)).IsAboveFactory);

        // Cancel: nothing is sent, nothing is said, and the slider stays where it is.
        session.AboveAnswer = false;
        await session.ApplyAsync();
        var question = Assert.Single(session.AboveQuestions);
        Assert.Equal([PowerLine, "Put back returns it at once."], question.Lines);
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(string.Empty, (await session.Shot()).Message);
        Assert.Equal(145000, (await session.LimitRow(ControlId.PowerLimit)).Position);

        // A cancel is not remembered: Apply asks again, and "Apply" sends.
        session.AboveAnswer = true;
        await session.ApplyAsync();
        Assert.Equal(2, session.AboveQuestions.Count);
        Assert.Equal("{\"power_limit_mw\":145000}", Assert.Single(session.Tuning.Requests(Methods.Apply))["params"]!["values"]!.ToJsonString());

        // The yes is remembered for this limit and GPU: a second apply above factory asks nothing.
        Assert.Equal(148000, await session.MoveLimit(ControlId.PowerLimit, 148000));
        await session.ApplyAsync();
        Assert.Equal(2, session.AboveQuestions.Count);
        Assert.Equal(2, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task TwoLimitsAboveFactoryAreOneQuestion()
    {
        await using var session = await StartElevatedAsync(s => s.Tuning.LimitControl("core_rail_current_limit", c => c["ceiling"] = 130000));

        await session.MoveLimit(ControlId.PowerLimit, 145000);
        await session.MoveLimit(ControlId.CoreRailCurrentLimit, 125000);
        await session.ApplyAsync();

        var question = Assert.Single(session.AboveQuestions);
        Assert.Equal(
            [PowerLine, "The core rail current limit goes to 125.0 A, above its factory maximum of 120.0 A.", "Put back returns them at once."],
            question.Lines);
        Assert.Equal(1, session.Tuning.Count(Methods.Apply));

        // Both are confirmed by the one yes.
        await session.MoveLimit(ControlId.PowerLimit, 146000);
        await session.MoveLimit(ControlId.CoreRailCurrentLimit, 126000);
        await session.ApplyAsync();
        Assert.Single(session.AboveQuestions);
        Assert.Equal(2, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task ALimitWithinFactoryBesideOneAboveIsNotNamed()
    {
        await using var session = await StartElevatedAsync(s => s.Tuning.LimitControl("core_rail_current_limit", c => c["ceiling"] = 130000));

        await session.MoveLimit(ControlId.PowerLimit, 145000);
        await session.MoveLimit(ControlId.CoreRailCurrentLimit, 110000);
        await session.ApplyAsync();

        Assert.Equal([PowerLine, "Put back returns it at once."], Assert.Single(session.AboveQuestions).Lines);
    }

    [Fact]
    public async Task TheQuestionIsAskedForEachGpuOfItsOwn()
    {
        await using var session = await StartElevatedAsync(s => s.Tuning.OtherGpuControls = [FakeTuning.ExamplePowerLimit()]);

        await session.MoveLimit(ControlId.PowerLimit, 145000);
        await session.ApplyAsync();
        Assert.Single(session.AboveQuestions);
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        await session.ApplyAsync();
        Assert.Equal(2, session.AboveQuestions.Count);

        // Back on the first GPU the answer still holds.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        Assert.Equal(146000, await session.MoveLimit(ControlId.PowerLimit, 146000));
        await session.ApplyAsync();
        Assert.Equal(2, session.AboveQuestions.Count);
        Assert.Equal(3, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task WithNobodyToAskOrAQuestionThatThrowsNothingIsSent()
    {
        await using var session = await StartElevatedAsync();
        await session.Ui.Run(() => session.Card.AskAbove = null);

        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));

        // A question that cannot be shown is a cancel, and it confirms nothing.
        await session.Ui.Run(() => session.Card.AskAbove = _ => throw new InvalidOperationException("no window to show it over"));
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(string.Empty, (await session.Shot()).Message);
        Assert.Equal(145000, (await session.LimitRow(ControlId.PowerLimit)).Position);
        var asked = 0;
        await session.Ui.Run(() => session.Card.AskAbove = _ =>
        {
            asked++;
            return Answer.Cancel;
        });
        await session.ApplyAsync();
        Assert.Equal(1, asked);
    }

    [Fact]
    public async Task AGpuChangedWhileTheQuestionWasOpenSendsNothing()
    {
        await using var session = await StartElevatedAsync(s => s.Tuning.OtherGpuControls = [FakeTuning.ExamplePowerLimit()]);
        await session.MoveLimit(ControlId.PowerLimit, 145000);
        await session.Ui.Run(() => session.Card.AskAbove = _ =>
        {
            session.Window.SelectedGpu = session.Window.Gpus[1];
            return Answer.Go;
        });

        await session.ApplyAsync();

        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Equal(TuningViewModel.ChangedWhileAsked, (await session.Shot()).Message);
    }

    [Fact]
    public async Task NotElevatedApplyIsOffAndTheLineSaysWhyWithTheWayUp()
    {
        await using var session = await StartAsync();
        Assert.False(await session.Ui.Run(() => session.Card.ShowElevation));

        await session.MoveLimit(ControlId.PowerLimit, 145000);
        var (canApply, line, shown) = await session.Ui.Run(() =>
            (session.Card.CanApply, session.Card.ElevationText, session.Card.ShowElevation));
        Assert.False(canApply);
        Assert.True(shown);
        Assert.Equal(NeedsElevation, line);
        Assert.Equal("Restart as administrator", await session.Ui.Run(() => session.Card.RestartLabel));

        // Pressing Apply anyway asks nothing and sends nothing.
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
        Assert.Empty(session.AboveQuestions);

        // Back within the factory range, Apply is on again and the line goes.
        await session.MoveLimit(ControlId.PowerLimit, 140000);
        Assert.True(await session.Ui.Run(() => session.Card.CanApply));
        Assert.False(await session.Ui.Run(() => session.Card.ShowElevation));
    }

    [Fact]
    public async Task ElevatedTheValueIsSentAndTheSliderRestsAboveTheFactoryMaximum()
    {
        await using var session = await StartAsync(s =>
        {
            s.Elevated = true;
            s.Tuning.OverrideLevel = true;
        });

        await session.MoveLimit(ControlId.PowerLimit, 145000);
        Assert.True(await session.Ui.Run(() => session.Card.CanApply));
        Assert.False(await session.Ui.Run(() => session.Card.ShowElevation));
        await session.ApplyAsync();

        Assert.Equal("{\"power_limit_mw\":145000}", session.Tuning.Requests(Methods.Apply)[0]["params"]!["values"]!.ToJsonString());
        Assert.Equal(
            "Applied and read back: the power limit is now 145 W. This is the first confirmed change on " +
            "this GPU and driver.",
            (await session.Shot()).Message);
        var power = await session.LimitRow(ControlId.PowerLimit);
        Assert.Equal(145000, power.Position);
        Assert.True(power.IsAboveFactory);
        Assert.Equal("Now: 145 W", power.CurrentText);
    }

    [Fact]
    public async Task ARefusalForWantOfRightsShowsTheLineAndTheService()
    {
        await using var session = await StartAsync(s => s.Elevated = true);

        // Elevated in the window's eyes, but the service does not give the override level: its
        // own sentence says what it needs. Restarting would not help, so no button.
        await session.MoveLimit(ControlId.PowerLimit, 145000);
        await session.ApplyAsync();
        var shot = await session.Shot();
        Assert.True(shot.MessageIsError);
        Assert.Equal(
            "Not applied. Nothing was applied: a limit above the factory maximum needs an elevated administrator.",
            shot.Message);
        Assert.False(await session.Ui.Run(() => session.Card.ShowElevation));
        Assert.Equal(145000, (await session.LimitRow(ControlId.PowerLimit)).Position);
    }

    [Fact]
    public async Task NotPermittedToAnythingOnTheCardShowsTheLineWhileNotElevated()
    {
        await using var session = await StartAsync();
        session.Tuning.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() is Methods.Apply or Methods.PutProfile
                ? FakeService.Error("access_denied")
                : null);

        await session.MoveLimit(ControlId.PowerLimit, 100000);
        await session.ApplyAsync();
        Assert.Equal(TuningViewModel.NotPermitted, (await session.Shot()).Message);
        Assert.Equal(
            TuningViewModel.NotPermittedNeedsElevation,
            await session.Ui.Run(() => session.Card.ElevationText));

        // A request that is answered takes the line away; a refused one about a profile brings it back.
        session.Tuning.Respond = null;
        await session.ApplyAsync();
        Assert.False(await session.Ui.Run(() => session.Card.ShowElevation));
        session.Tuning.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.PutProfile ? FakeService.Error("access_denied") : null);
        await session.SaveProfileAsync("Evening");
        Assert.Equal(TuningViewModel.ProfilesNotPermitted, (await session.Section()).Message);
        Assert.True(await session.Ui.Run(() => session.Card.ShowElevation));
    }

    [Theory]
    [InlineData(ElevatedRestart.Started, "", 1)]
    [InlineData(ElevatedRestart.Declined, Elevation.DeclinedText, 0)]
    [InlineData(ElevatedRestart.Failed, Elevation.FailedText, 0)]
    public async Task RestartAsAdministratorSaysWhatCameOfIt(ElevatedRestart outcome, string line, int shutDowns)
    {
        await using var session = await StartAsync();
        session.RestartOutcome = outcome;

        await session.Ui.Run(() => session.Card.RestartAsAdministrator());

        Assert.Equal(1, session.Restarts);
        Assert.Equal(shutDowns, session.ShutDowns);
        Assert.Equal(line, await session.Ui.Run(() => session.Card.RestartMessage));
        Assert.Equal(line.Length > 0, await session.Ui.Run(() => session.Card.HasRestartMessage));
    }

    [Fact]
    public async Task ARestartThatThrowsCountsAsFailed()
    {
        await using var session = await StartAsync();
        await session.Ui.Run(() =>
        {
            session.Card.RestartElevated = () => throw new InvalidOperationException("no");
            session.Card.RestartAsAdministrator();
        });

        Assert.Equal(Elevation.FailedText, await session.Ui.Run(() => session.Card.RestartMessage));
        Assert.Equal(0, session.ShutDowns);
    }

    [Fact]
    public async Task WithoutACeilingNothingChanges()
    {
        await using var session = await StartAsync(s => s.Tuning.LimitControl("power_limit", c => c["ceiling"] = null));

        var power = await session.LimitRow(ControlId.PowerLimit);
        Assert.Equal(140000, power.Maximum);
        Assert.False(power.HasRaise);
        Assert.Equal("", power.FactoryMaximumText);
        Assert.Equal(140000, await session.MoveLimit(ControlId.PowerLimit, 150000));
        await session.ApplyAsync();
        Assert.Empty(session.AboveQuestions);
        Assert.True(await session.Ui.Run(() => session.Card.CanApply));
    }
}
