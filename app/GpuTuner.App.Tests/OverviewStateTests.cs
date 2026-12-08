using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Overview's state word: the window's own short vocabulary for what the selected GPU is doing,
/// how each word is decided, and its look. Pinned here, so that a new word or a changed order is
/// a decision and not an accident.
/// </summary>
public sealed class OverviewStateTests
{
    private static TelemetrySample Sample(GpuState state = GpuState.Awake) => new(
        1, false, 112_400, 140_000, 87_000, 61_000, 70_000, null, 1_800_000, 9_000_000, null, 40, null, null, null,
        2L * 1024 * 1024 * 1024, 8L * 1024 * 1024 * 1024, null, null, null, state);

    /// <summary>Every word there is, in the order they are decided.</summary>
    public static readonly string[] Vocabulary =
    [
        OverviewViewModel.NoReadings, OverviewViewModel.NeedsAttention, OverviewViewModel.SwitchedOff,
        OverviewViewModel.Resting, OverviewViewModel.UnknownState, OverviewViewModel.CeilingRaised,
        OverviewViewModel.RemovalPending, OverviewViewModel.OnTrial, OverviewViewModel.LimitsApplied,
        OverviewViewModel.NotTuned,
    ];

    [Fact]
    public void TheVocabularyIsTheseTenWordsEachOneOrTwoWordsLong()
    {
        Assert.Equal(
            [
                "No readings", "Needs attention", "Switched off", "Resting", "Unknown state",
                "Ceiling raised", "Removal pending", "On trial", "Limits applied", "Not tuned",
            ],
            Vocabulary);
        Assert.All(Vocabulary, word => Assert.InRange(word.Split(' ').Length, 1, 2));
        Assert.Equal(Vocabulary.Length, Vocabulary.Distinct().Count());
    }

    public static TheoryData<string, TelemetrySample?, bool, bool, OverrideStatus?, bool, bool, string, StateKind, string> Cases() => new()
    {
        // No sample at all, and readings that stopped, come before everything: nothing else can be known.
        { "no sample", null, false, true, OverrideStatus.Kept, true, true,
          OverviewViewModel.NoReadings, StateKind.Attention, OverviewViewModel.NoSampleReason },
        { "stale", Sample(), true, true, OverrideStatus.Kept, true, true,
          OverviewViewModel.NoReadings, StateKind.Attention, OverviewViewModel.StaleReason },
        // Not knowing what is applied comes before what the GPU is doing.
        { "unknown tuning", Sample(GpuState.Resting), false, true, OverrideStatus.Kept, true, true,
          OverviewViewModel.NeedsAttention, StateKind.Attention, "" },
        { "powered down", Sample(GpuState.PoweredDown), false, false, OverrideStatus.Kept, true, true,
          OverviewViewModel.SwitchedOff, StateKind.Information, OverviewViewModel.SwitchedOffReason },
        { "resting", Sample(GpuState.Resting), false, false, null, false, true,
          OverviewViewModel.Resting, StateKind.Information, OverviewViewModel.RestingReason },
        { "a newer service's state", Sample(GpuState.Other), false, false, null, false, false,
          OverviewViewModel.UnknownState, StateKind.Information, OverviewViewModel.UnknownStateReason },
        // Awake: a raised ceiling, on trial or kept, before a profile on trial, before limits applied.
        { "ceiling on trial", Sample(), false, false, OverrideStatus.OnTrial, true, true,
          OverviewViewModel.CeilingRaised, StateKind.Attention, "" },
        { "ceiling kept", Sample(), false, false, OverrideStatus.Kept, false, false,
          OverviewViewModel.CeilingRaised, StateKind.Attention, "" },
        // Removed and still loaded: not "Not tuned", which would read as "at factory" beside the bar
        // that says it is not (owner, 2026-12-08); before a profile on trial and limits applied.
        { "removal pending", Sample(), false, false, OverrideStatus.RemovalPending, false, false,
          OverviewViewModel.RemovalPending, StateKind.Attention, "" },
        { "removal pending with limits applied", Sample(), false, false, OverrideStatus.RemovalPending, true, true,
          OverviewViewModel.RemovalPending, StateKind.Attention, "" },
        { "ceiling written, not yet loaded", Sample(), false, false, OverrideStatus.Written, false, true,
          OverviewViewModel.LimitsApplied, StateKind.Fine, "" },
        { "profile on trial", Sample(), false, false, OverrideStatus.None, true, true,
          OverviewViewModel.OnTrial, StateKind.Attention, "" },
        { "applied", Sample(), false, false, OverrideStatus.None, false, true,
          OverviewViewModel.LimitsApplied, StateKind.Fine, "" },
        { "nothing of this app's", Sample(), false, false, null, false, false,
          OverviewViewModel.NotTuned, StateKind.Fine, "" },
    };

    [Theory]
    [MemberData(nameof(Cases))]
    public void EachWordIsDecidedInItsOrderWithItsLookAndItsReason(
        string because, TelemetrySample? sample, bool stale, bool unknown, OverrideStatus? ceiling, bool onTrial, bool applied,
        string word, StateKind kind, string reason)
    {
        var (w, k, r) = OverviewViewModel.StateOf(sample, stale, unknown, ceiling, onTrial, applied);
        Assert.True(word == w, $"{because}: \"{w}\" instead of \"{word}\"");
        Assert.Equal(kind, k);
        Assert.Equal(reason, r);
    }

    [Fact]
    public void AReasonIsOneSentenceOfAtMost110CharactersAndTheLooksAreNeverFineForAStateThatNeedsALook()
    {
        foreach (var reason in new[]
                 {
                     OverviewViewModel.NoSampleReason, OverviewViewModel.StaleReason, OverviewViewModel.SwitchedOffReason,
                     OverviewViewModel.RestingReason, OverviewViewModel.UnknownStateReason,
                 })
        {
            Assert.Single(DesignRules.Sentences(reason));
            Assert.InRange(reason.Length, 1, DesignRules.LongestSentence);
        }
    }

    [Fact]
    public void EveryBarIsOneLineOfAtMost110CharactersWithAShortTitle()
    {
        (string Title, string Message)[] bars =
        [
            (OverviewViewModel.UnknownTitle, OverviewViewModel.UnknownMessage),
            (OverviewViewModel.AssistTitle, OverviewViewModel.AssistMessage),
            (OverviewViewModel.BudgetTitle, OverviewViewModel.BudgetMessage),
            (OverviewViewModel.PendingTitle, OverviewViewModel.PendingMessage),
            (OverviewViewModel.UnreadableTitle, OverviewViewModel.UnreadableMessage),
            (OverviewViewModel.UntrustedTitle, OverviewViewModel.UntrustedMessage),
            (OverviewViewModel.ModifiedTitle, OverviewViewModel.ModifiedMessage),
        ];
        foreach (var (title, message) in bars)
        {
            Assert.InRange(title.Split(' ').Length, 1, 4);
            // The Overview page's own link already says "Power budget".
            Assert.NotEqual("Power budget", title);
            Assert.InRange((title + " " + message).Length, 1, DesignRules.LongestSentence);
            Assert.Single(DesignRules.Sentences(message));
            Assert.Empty(DesignRules.Internals([title, message]));
        }

        Assert.Equal(bars.Length, bars.Select(b => b.Title).Distinct().Count());
        Assert.Equal(3, OverviewViewModel.MostBars);
    }

    [Fact]
    public void WhileARemovalIsPendingItsBarStandsInForNotAtFactoryStateAndForNothingElse()
    {
        // The pending removal is why the defaults are not factory values: one bar, the one
        // that says the cause and the way out.
        Assert.Null(OverviewViewModel.BaselineBar(unreadable: false, untrusted: true, modified: false, pending: true));
        Assert.Null(OverviewViewModel.BaselineBar(unreadable: false, untrusted: true, modified: true, pending: true));
        Assert.Equal(
            OverviewViewModel.UntrustedTitle,
            OverviewViewModel.BaselineBar(unreadable: false, untrusted: true, modified: true, pending: false)?.Title);

        // A baseline that cannot be read, and changes found, are other facts and stay.
        Assert.Equal(
            OverviewViewModel.UnreadableTitle,
            OverviewViewModel.BaselineBar(unreadable: true, untrusted: true, modified: false, pending: true)?.Title);
        Assert.Equal(
            OverviewViewModel.ModifiedTitle,
            OverviewViewModel.BaselineBar(unreadable: false, untrusted: false, modified: true, pending: true)?.Title);
        Assert.Null(OverviewViewModel.BaselineBar(unreadable: false, untrusted: false, modified: false, pending: false));
    }

    [Theory]
    [InlineData(112_400, "112 W")]
    [InlineData(112_500, "113 W")]
    [InlineData(499, "0 W")]
    [InlineData(500, "1 W")]
    public void WattsAreWhole(long milliwatts, string shown) => Assert.Equal(shown, OverviewViewModel.WholeWatts(milliwatts));

    [Theory]
    [InlineData(61_400, "61 °C")]
    [InlineData(61_500, "62 °C")]
    [InlineData(87_000, "87 °C")]
    public void DegreesAreWhole(long millidegrees, string shown) => Assert.Equal(shown, OverviewViewModel.WholeDegrees(millidegrees));

    [Theory]
    [InlineData(6, 648, 3)] // the smallest window: 3 and 3
    [InlineData(6, 780, 3)] // the usual window: 3 fit, 3 and 3
    [InlineData(6, 900, 3)] // 4 fit, but 4 and 2 would leave a row half empty
    [InlineData(6, 1300, 6)]
    [InlineData(5, 648, 3)] // 3 and 2
    [InlineData(4, 648, 2)] // 2 and 2, not 3 and 1
    [InlineData(1, 648, 1)]
    [InlineData(0, 648, 1)]
    [InlineData(6, 300, 1)]
    public void TheTilesTakeEvenRows(int shown, double width, int columns) =>
        Assert.Equal(columns, Controls.TilePanel.ColumnsFor(shown, width, 200, 12));

    [Fact]
    public void AWindowWithoutAGpuSaysNoWordAndShowsNoBar()
    {
        var overview = new MainViewModel(action => action()).Overview;
        Assert.Equal(string.Empty, overview.StateWord);
        Assert.Equal(string.Empty, overview.StateReason);
        Assert.False(overview.HasBars);
        Assert.False(overview.ShowsReadings);
        Assert.All(new[] { overview.Power, overview.Temperature, overview.Load, overview.Memory, overview.Clock, overview.Fans },
            reading => Assert.False(reading.IsShown));
    }

    [Fact]
    public void TheLabelsOfTheTilesAndFactsAreShortAndNoneIsSaidTwice()
    {
        var overview = new MainViewModel(action => action()).Overview;
        string[] labels =
        [
            overview.Power.Label, overview.Temperature.Label, overview.Load.Label, overview.Memory.Label,
            overview.Clock.Label, overview.Fans.Label, overview.Source.Label, overview.Battery.Label,
            overview.Cpu.Label, overview.Budget.Label,
        ];
        Assert.Equal(["Power", "Temperature", "Load", "Memory", "Clock", "Fans", "Power source", "Battery", "CPU", "Budget"], labels);
        Assert.Empty(DesignRules.Repeated(labels));
        Assert.DoesNotContain(OverviewViewModel.PluggedIn, labels);
        Assert.DoesNotContain(OverviewViewModel.OnBattery, labels);
    }
}
