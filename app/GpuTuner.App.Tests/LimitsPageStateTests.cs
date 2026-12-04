using System.Text.Json.Nodes;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// What the Limits page says at a glance in each state (the owner's item 5): the state word and
/// its look, the one line of where the applied values came from, what each row says it holds
/// and held before, the outcome of the last press in one line, the trial with its Keep, and the
/// last incident in one short line with its age.
/// </summary>
public sealed class LimitsPageStateTests
{
    /// <summary>Everything of the page's main level that item 5 is about, taken in one go.</summary>
    private sealed record PageShot(
        string Word, StateKind Kind, string Line, string LineTip, string TempCaption, string Incident,
        string IncidentTip, bool Trial, string TrialTitle, bool ApplyIsPrimary, string Message);

    private static Task<PageShot> Shot(TuningSession session) => session.Ui.Run(() =>
    {
        var c = session.Card;
        return new PageShot(
            c.PageWord, c.PageKind, c.PageLine, c.PageLineTip, c.TempCaption, c.IncidentShort, c.IncidentTip,
            c.HasTrial, c.TrialTitle, c.ApplyIsPrimary, c.Message);
    });

    private static readonly string Since = "Since " + Format.LocalTime(1762790401);

    [Fact]
    public async Task NothingAppliedSaysNotTunedAndNothingMore()
    {
        await using var session = await TuningSession.StartAsync();

        Assert.Equal(
            new PageShot(TuningViewModel.NotTunedWord, StateKind.Fine, "", "", "", "", "", false, "", true, ""),
            await Shot(session));
        // A row that holds nothing of this app's says nothing about it.
        Assert.False(await session.Ui.Run(() => session.Card.HasTempCaption));
    }

    [Fact]
    public async Task AppliedSaysFromWhereAndWhenAndTheRowSaysWhatItHeldBefore()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ApplyElsewhere(80000));

        Assert.Equal(
            new PageShot(
                TuningViewModel.AppliedWord, StateKind.Fine, "Set by hand · 2 hours ago", Since,
                "Applied · before 87 °C", "", "", false, "", true, ""),
            await Shot(session));
        Assert.Equal(
            "Put back returns the GPU temperature limit to 87 °C, its value from before this app's first change.",
            await session.Ui.Run(() => session.Card.TempTip));

        // A moved slider names the applied value beside the one it stands on.
        await session.MoveSlider(78);
        Assert.Equal("Applied 80 °C · before 87 °C", (await Shot(session)).TempCaption);
    }

    [Fact]
    public async Task AppliedAndKeptFromAProfileNamesTheProfile()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000, "kept");
            s.Tuning.ApplyProfileElsewhere("Quiet", atStartUp: true);
        });

        var shot = await Shot(session);
        Assert.Equal(TuningViewModel.AppliedWord, shot.Word);
        Assert.Equal("From the profile Quiet at start-up · 2 hours ago", shot.Line);
        Assert.False(shot.Trial);
    }

    [Fact]
    public async Task OnTrialSaysWhatIsOnTrialAndMakesKeepThePrimaryButton()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.AddProfile("Quiet", 80000);
            s.Tuning.ApplyProfileElsewhere("Quiet");
        });

        Assert.Equal(
            new PageShot(
                TuningViewModel.OnTrialWord, StateKind.Attention, "From the profile Quiet · 2 hours ago", Since,
                "Applied · before 87 °C", "", "", true, "Keep the profile Quiet?", false, ""),
            await Shot(session));

        // Keep on the bar keeps it, and the bar goes.
        Assert.True(await session.Ui.Run(() => session.Card.CanKeepTrial));
        await session.Ui.RunAsync(() => session.Card.KeepTrialAsync());
        Assert.Equal(1, session.Tuning.Count(Methods.Keep));
        var after = await Shot(session);
        Assert.Equal(TuningViewModel.AppliedWord, after.Word);
        Assert.False(after.Trial);
        Assert.True(after.ApplyIsPrimary);
        Assert.Equal("Kept the profile Quiet: it is no longer on trial.", await session.Ui.Run(() => session.Card.KeepMessage));
    }

    [Fact]
    public async Task AboveTheFactoryMaximumSaysSoInTheAttentionLook()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.ApplyElsewhere(new JsonObject { ["power_limit_mw"] = 145000 });
        });

        var shot = await Shot(session);
        Assert.Equal((TuningViewModel.AboveFactoryWord, StateKind.Attention), (shot.Word, shot.Kind));
        Assert.Equal("Set by hand · 2 hours ago", shot.Line);
        var power = await session.Ui.Run(() => session.Card.Limits.Single(r => r.Id == ControlId.PowerLimit));
        Assert.Equal("Applied · before 115 W", await session.Ui.Run(() => power.AppliedCaption));
        Assert.True(await session.Ui.Run(() => power.IsAboveFactory));
    }

    [Fact]
    public async Task UnknownSaysSoInOneLineAndNothingAboutAnIncident()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.State(state =>
        {
            state["status"] = "unknown";
            state["last_incident"] = new JsonObject
            {
                ["at_unix_s"] = 1762790000, ["kind"] = "journal_unreadable",
                ["detail"] = "the tuning journal cannot be read: it is not valid JSON",
            };
        }));

        var shot = await Shot(session);
        Assert.Equal((TuningViewModel.NotKnownWord, StateKind.Problem), (shot.Word, shot.Kind));
        Assert.Equal(TuningViewModel.NotKnownLine, shot.Line);
        Assert.Equal("", shot.Incident);
        // The whole account is in Details.
        Assert.Contains("the tuning journal cannot be read", await session.Ui.Run(() => session.Card.AppliedLine));
    }

    [Fact]
    public async Task AnIncidentIsOneShortLineWithItsAgeAndItsDateAsTheTip()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.State(state => state["last_incident"] =
                FakeService.Example(Methods.GetTuningState)["result"]!["state"]!["last_incident"]!.DeepClone());
            s.Now = 1762790000 + 3 * 86400 + 600;
        });

        var shot = await Shot(session);
        Assert.Equal("Last incident, 3 days ago: applied values were dropped.", shot.Incident);
        Assert.Equal(Format.LocalTime(1762790000), shot.IncidentTip);
        Assert.Equal(TuningViewModel.NotTunedWord, shot.Word);
        // The account in the service's words is in Details.
        Assert.StartsWith("Last incident, " + Format.LocalTime(1762790000), await session.Ui.Run(() => session.Card.IncidentLine));
    }

    [Fact]
    public async Task TheOutcomeOfAPressIsOneLine()
    {
        await using var session = await TuningSession.StartAsync();

        await session.MoveSlider(80);
        await session.ApplyAsync();

        var shot = await Shot(session);
        Assert.Equal(
            "Applied and read back: the GPU temperature limit is now 80 °C. This is the first confirmed change on this GPU and driver.",
            shot.Message);
        Assert.Equal(TuningViewModel.AppliedWord, shot.Word);
        Assert.Equal("Applied · before 87 °C", shot.TempCaption);
    }

    [Theory]
    [InlineData(true, true, true, true, true, "Not read")]
    [InlineData(false, true, true, true, true, "Not known")]
    [InlineData(false, false, true, true, true, "On trial")]
    [InlineData(false, false, false, true, true, "Above factory")]
    [InlineData(false, false, false, false, true, "Applied")]
    [InlineData(false, false, false, false, false, "Not tuned")]
    public void TheStateWordIsDecidedInOrder(bool notRead, bool unknown, bool trial, bool above, bool applied, string word) =>
        Assert.Equal(word, TuningViewModel.PageStateOf(notRead, unknown, trial, above, applied).Word);

    [Theory]
    [InlineData(null, "")]
    [InlineData(1000L, "just now")]
    [InlineData(1000L - 59, "just now")]
    [InlineData(1000L - 60, "1 minute ago")]
    [InlineData(1000L - 150, "2 minutes ago")]
    [InlineData(1000L + 50, "just now")]
    public void AgesAreSaidInWords(long? at, string words) => Assert.Equal(words, Format.Ago(at, 1000));

    [Theory]
    [InlineData(3600, "1 hour ago")]
    [InlineData(2 * 3600 + 120, "2 hours ago")]
    [InlineData(30 * 3600, "yesterday")]
    [InlineData(3 * 86400 + 5, "3 days ago")]
    public void LongerAgesAreSaidInHoursAndDays(long seconds, string words) =>
        Assert.Equal(words, Format.Ago(1_000_000 - seconds, 1_000_000));
}
