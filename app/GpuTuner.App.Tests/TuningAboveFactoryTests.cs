using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A limit whose ceiling the power-ceiling override raised above its factory maximum: the
/// slider runs to the ceiling, the first move into that stretch is asked about, and applying
/// such a value needs the window run as administrator. The power limit of the
/// <c>get_controls</c> example has a factory maximum of 140 W and a ceiling of 150 W. Nothing
/// here starts a process or ends the test's application: the session puts its own functions in
/// place of both.
/// </summary>
public sealed class TuningAboveFactoryTests
{
    private const string Question =
        "Set the power limit to 145 W, above its factory maximum of 140 W? Raising power or current " +
        "limits above factory values can overheat or permanently damage your hardware, and may void " +
        "its warranty. Nothing is changed until you press Apply.";

    private const string NeedsElevation =
        "The power limit at 145 W, above its factory maximum of 140 W. This needs the window to run " +
        "as administrator. Reading, and tuning within factory limits, do not.";

    private static Task<TuningSession> StartAsync(Action<TuningSession>? stage = null) =>
        TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            stage?.Invoke(s);
        });

    [Fact]
    public void TheQuestionSaysWhatTheSafetyWarningSays()
    {
        Assert.Equal(Question, TuningViewModel.AboveFactoryQuestion(LimitKinds.Power, 145000, 140000));
        // The safety warning's own sentence, word for word.
        var warning = System.IO.File.ReadAllText(System.IO.Path.Combine(
            FakeService.RepositoryFolder("app"), "GpuTuner.App", "SafetyWarningWindow.xaml"));
        Assert.Contains(TuningViewModel.SafetyWarningWords, warning);
    }

    [Fact]
    public async Task TheFirstMoveIntoTheStretchIsAskedAboutOnceAndNoPutsTheSliderOnTheFactoryMaximum()
    {
        await using var session = await StartAsync();
        Assert.Equal(150000, (await session.LimitRow(ControlId.PowerLimit)).Maximum);

        // Within the factory range nothing is asked.
        Assert.Equal(130000, await session.MoveLimit(ControlId.PowerLimit, 130000));
        Assert.Empty(session.RaiseQuestions);

        // "No" puts it on the factory maximum.
        session.RaiseAnswer = false;
        Assert.Equal(140000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        Assert.Equal([Question], session.RaiseQuestions);
        Assert.False((await session.LimitRow(ControlId.PowerLimit)).IsAboveFactory);

        // A "No" is not remembered: the next move into the stretch asks again. "Yes" lets it in.
        session.RaiseAnswer = true;
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        Assert.Equal([Question, Question], session.RaiseQuestions);
        var power = await session.LimitRow(ControlId.PowerLimit);
        Assert.True(power.IsAboveFactory);
        Assert.Equal("145 W", power.ValueText);

        // Within the stretch, and after leaving and coming back, it is not asked again for this
        // control and GPU for as long as the window runs.
        Assert.Equal(150000, await session.MoveLimit(ControlId.PowerLimit, 150000));
        Assert.Equal(120000, await session.MoveLimit(ControlId.PowerLimit, 120000));
        Assert.Equal(148000, await session.MoveLimit(ControlId.PowerLimit, 148000));
        Assert.Equal(2, session.RaiseQuestions.Count);

        // Nothing was sent by any of it.
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task TheQuestionIsAskedForEachGpuOfItsOwn()
    {
        await using var session = await StartAsync(s => s.Tuning.OtherGpuControls = [FakeTuning.ExamplePowerLimit()]);

        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        Assert.Single(session.RaiseQuestions);
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal(145000, await session.MoveLimit(ControlId.PowerLimit, 145000));
        Assert.Equal(2, session.RaiseQuestions.Count);

        // Back on the first GPU the answer still holds.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        Assert.Equal(146000, await session.MoveLimit(ControlId.PowerLimit, 146000));
        Assert.Equal(2, session.RaiseQuestions.Count);
    }

    [Fact]
    public async Task WithNobodyToAskTheAnswerIsNo()
    {
        await using var session = await StartAsync();
        await session.Ui.Run(() => session.Card.ConfirmAboveFactory = null);

        Assert.Equal(140000, await session.MoveLimit(ControlId.PowerLimit, 150000));
        Assert.Empty(session.RaiseQuestions);
        Assert.False((await session.LimitRow(ControlId.PowerLimit)).IsAboveFactory);

        // A question that cannot be asked is not a "Yes" either.
        await session.Ui.Run(() => session.Card.ConfirmAboveFactory = _ => throw new InvalidOperationException());
        Assert.Equal(140000, await session.MoveLimit(ControlId.PowerLimit, 150000));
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

        // Pressing Apply anyway sends nothing.
        await session.ApplyAsync();
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));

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
        Assert.Empty(session.RaiseQuestions);
        Assert.True(await session.Ui.Run(() => session.Card.CanApply));
    }
}
