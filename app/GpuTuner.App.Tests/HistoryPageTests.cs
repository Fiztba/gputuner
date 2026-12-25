using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Threading;
using GpuTuner.App.Controls;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The History page (docs/ARCHITECTURE.md, "The history page"): when it asks and what for, what
/// it says of now and of a moment pointed at, and the page as the window builds it, light and
/// dark, at its smallest and usual sizes. Every answer is made up (<see cref="TrendStory"/>).
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every rendering saved in
/// its subfolder "history".
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class HistoryPageTests
{
    private readonly TrendStory _story = new();

    private Task<TuningSession> Start(Func<JsonNode, JsonNode?>? own = null, bool shown = true) => TuningSession.StartAsync(
        s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.Respond = request => Task.FromResult(request["method"]!.GetValue<string>() switch
            {
                Methods.GetTrend => own?.Invoke(request) ?? _story.Answer(request),
                Methods.GetTelemetry => Newest(),
                _ => null,
            });
        },
        ui: WpfHost.Ui,
        page: shown ? MainViewModel.HistoryPageIndex : null);

    /// <summary>The example's newest readings, without fans where the evening has none.</summary>
    private JsonNode? Newest()
    {
        if (_story.Fans) return null;
        var answer = FakeService.Example(Methods.GetTelemetry);
        foreach (var entry in answer["result"]!["gpus"]!.AsArray()) entry!["sample"]!["fans"] = new JsonArray();
        return answer;
    }

    private static HistoryViewModel Card(TuningSession session) => session.Window.HistoryCard;

    /// <summary>Has the page ask again at once instead of after a second or ten, and UTC on its clock.</summary>
    private static Task Hurry(TuningSession session) => session.Ui.Run(() =>
    {
        var card = Card(session);
        card.Zone = TimeZoneInfo.Utc;
        card.AskEvery = _ => TimeSpan.FromMilliseconds(5);
        // Leaves and comes back: a wait under way is the usual one.
        session.Window.SelectedPage = MainViewModel.OverviewPageIndex;
        session.Window.SelectedPage = MainViewModel.HistoryPageIndex;
    });

    private static Task Answered(TuningSession session, int more = 1)
    {
        var from = -1;
        return session.Ui.Until(
            () =>
            {
                if (from < 0) from = Card(session).Answers;
                return Card(session).Answers >= from + more;
            },
            "the page has an answer");
    }

    [Fact]
    public async Task NothingIsAskedUntilThePageIsShownNorOnceItIsLeft()
    {
        await using var session = await Start(shown: false);
        await session.Settled();
        Assert.Equal(0, session.Tuning.Count(Methods.GetTrend));
        await session.Ui.Run(() => Card(session).AskEvery = _ => TimeSpan.FromMilliseconds(5));
        await session.Ui.Run(() => session.Window.ShowHistoryPage());
        await Answered(session, 3);
        await session.Ui.Run(() => session.Window.SelectedPage = MainViewModel.OverviewPageIndex);
        var following = await session.Ui.Run(() => Card(session).Following);
        await following;
        var asked = session.Tuning.Count(Methods.GetTrend);
        await Task.Delay(80);
        Assert.Equal(asked, session.Tuning.Count(Methods.GetTrend));
    }

    [Fact]
    public async Task ItAsksForAllOnceAndThenForWhatIsNew()
    {
        await using var session = await Start();
        await Hurry(session);
        await Answered(session, 2);
        _story.LaterMs = 3000;
        await session.Ui.Until(() => Card(session).Axis?.EndMs == TrendStory.UntilMs + 3000, "the graphs go on");
        Assert.Equal(("recent", null), _story.Asked[0]);
        Assert.All(_story.Asked.Skip(2), a => Assert.True(a.Since >= TrendStory.UntilMs - 2000, $"asked from {a.Since}"));
        var last = await session.Ui.Run(() => Card(session).Use.Graph!.Lines[^1]);
        Assert.Equal(TrendStory.UntilMs + 3000 - 1000 + 500, last[^1].Ms, 1.0);
        // Thirty minutes at a point a second, less the pause: nothing twice, in order.
        Assert.Equal(last.OrderBy(v => v.Ms).Select(v => v.Ms).Distinct().Count(), last.Count);
    }

    [Fact]
    public async Task FourHoursComeFromTheOtherSeriesAndAChoiceIsRemembered()
    {
        await using var session = await Start();
        await Hurry(session);
        await Answered(session);
        var settings = new UserSettings { HistoryMinutes = 5 };
        var saved = 0;
        await session.Ui.Run(() => MainWindow.RememberRange(Card(session), settings, () => saved++));
        Assert.Equal((HistoryRange.FiveMinutes, 0), (await session.Ui.Run(() => Card(session).Range), saved));
        await session.Ui.Until(() => Card(session).Axis is { } a && a.EndMs - a.StartMs == 300_000, "five minutes are shown");

        await session.Ui.Run(() => Card(session).Ranges[2].IsChecked = true);
        await session.Ui.Until(() => Card(session).Axis is { } a && a.EndMs - a.StartMs == 4 * 3_600_000, "four hours are shown");
        Assert.Contains(_story.Asked, a => a is ("long", null));
        Assert.Equal((240, 1), (settings.HistoryMinutes, saved));
        var chosen = await session.Ui.Run(() => Card(session).Ranges.Where(r => r.IsChecked).Select(r => r.Label).ToList());
        Assert.Equal("4 hours", Assert.Single(chosen));
        // The limit was changed on the way, the GPU rested for a while, and three things held it back.
        await session.Ui.Run(() =>
        {
            var card = Card(session);
            Assert.Equal([100.0, 100, 115, 115], card.Power.Graph!.Limit.Select(v => v.Value));
            Assert.Equal(2, card.Temperature.Graph!.Lines.Count);
            Assert.Equal(["Temperature", "Power", "Voltage"], card.Lanes.Select(l => l.Word));
            Assert.False(card.Fan.IsShown);
        });
    }

    [Fact]
    public async Task TheNumbersAreThoseOfNowOrOfTheMomentPointedAt()
    {
        await using var session = await Start();
        await Hurry(session);
        await session.Ui.Run(() => Card(session).Ranges[2].IsChecked = true);
        await session.Ui.Until(() => Card(session).Lanes.Count == 3, "four hours are shown");
        await session.Ui.Run(() =>
        {
            var card = Card(session);
            // The example's newest reading.
            Assert.Equal(["72 °C", "112 W", "2235 MHz", "97 %"], card.Rows.Take(4).Select(r => r.Value));
            Assert.All(card.Rows, r => Assert.Null(r.Mark));
            Assert.StartsWith("History: Temperature 72 °C, Power 112 W", card.Spoken);

            var start = card.Axis!.StartMs;
            card.PointAt(start + 6_000_000);
            Assert.Equal("13:40", card.CursorText);
            Assert.Equal("79 °C", card.Temperature.Value);
            Assert.Equal(79.3, card.Temperature.Mark!.Value.Value, 0.5);
            Assert.StartsWith("13:40: Temperature 79 °C, Power 10", card.Spoken);
            // The highest is that of the whole time shown, wherever one points.
            Assert.Equal("Highest 80 °C", card.Temperature.Highest);

            // In a gap there is a line and nothing on it.
            card.PointAt(start + 12_800_000);
            Assert.Equal(["–", "–", "–", "–"], card.Rows.Take(4).Select(r => r.Value));
            Assert.All(card.Rows, r => Assert.Null(r.Mark));

            // The keys go on from there, and stop at the ends.
            card.Step(-10);
            Assert.Equal(start + 12_800_000 - 10 * 120_000, card.CursorMs);
            card.Step(-1000);
            Assert.Equal(start, card.CursorMs);
            card.PointAt(null);
            Assert.Equal("72 °C", card.Temperature.Value);
            card.Step(-1);
            Assert.Equal(card.Axis.EndMs - 120_000, card.CursorMs);
        });
    }

    [Fact]
    public async Task AnotherGpuHasAHistoryOfItsOwn()
    {
        await using var session = await Start();
        await Hurry(session);
        await Answered(session);
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        await Answered(session, 2);
        var gpus = session.Tuning.Requests(Methods.GetTrend).Select(r => r["params"]!["gpu"]!.GetValue<string>()).ToList();
        Assert.Equal(FakeTuning.OtherGpu, gpus[^1]);
        Assert.Equal(2, gpus.Distinct().Count());
        Assert.Null(session.Tuning.Requests(Methods.GetTrend).First(r => r["params"]!["gpu"]!.GetValue<string>() == FakeTuning.OtherGpu)["params"]!["since_ms"]);
    }

    [Fact]
    public async Task AnOlderServiceIsNamedAndNotAskedAgain()
    {
        await using var session = await Start(_ => FakeService.Error("unknown_method"));
        await session.Ui.Until(() => Card(session).HasMessage, "the page says why");
        Assert.Equal(HistoryViewModel.OlderService, await session.Ui.Run(() => Card(session).Message));
        Assert.False(await session.Ui.Run(() => Card(session).HasGraphs));
        Assert.Equal(1, session.Tuning.Count(Methods.GetTrend));
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
    }

    [Fact]
    public async Task AFailureIsSaidAboveTheGraphsAndGoesWithTheNextAnswer()
    {
        var failing = false;
        await using var session = await Start(_ => failing ? FakeService.Error("internal") : null);
        await Hurry(session);
        await Answered(session);
        Assert.False(await session.Ui.Run(() => Card(session).HasMessage));
        failing = true;
        await session.Ui.Until(() => Card(session).HasMessage, "the failure is said");
        Assert.StartsWith(HistoryViewModel.ReadFailed, await session.Ui.Run(() => Card(session).Message));
        Assert.True(await session.Ui.Run(() => Card(session).HasGraphs));
        failing = false;
        await session.Ui.Until(() => !Card(session).HasMessage, "the failure is gone");
    }

    [Fact]
    public async Task AServiceWithoutAPointYetIsNoFailure()
    {
        await using var session = await Start(request =>
        {
            var answer = FakeService.Example(Methods.GetTrend);
            var result = answer["result"]!.AsObject();
            foreach (var (name, value) in result.ToList())
            {
                if (value is JsonArray) result[name] = new JsonArray();
                if (value is JsonObject) result[name] = new JsonObject { ["avg"] = new JsonArray(), ["max"] = new JsonArray() };
            }

            result["until_ms"] = null;
            return answer;
        });
        await session.Ui.Until(() => Card(session).HasMessage, "the page says so");
        Assert.Equal(HistoryViewModel.NoReadings, await session.Ui.Run(() => Card(session).Message));
    }

    [Fact]
    public async Task ACallThatIsNotAnsweredEndsTheConnection()
    {
        await using var session = await Start(shown: false);
        await session.Settled();
        var silent = new TaskCompletionSource<JsonNode?>();
        session.Tuning.Respond = request => request["method"]!.GetValue<string>() == Methods.GetTrend ? silent.Task : Task.FromResult<JsonNode?>(null);
        await session.Ui.Run(() =>
        {
            Card(session).CallTimeout = TimeSpan.FromMilliseconds(60);
            session.Window.ShowHistoryPage();
        });
        await session.Ui.Until(() => !session.Window.IsConnected, "the window drops the connection");
        silent.SetResult(null);
    }

    [Fact]
    public async Task ThePointerAndTheKeysMoveTheLine()
    {
        await using var session = await Start();
        await Hurry(session);
        await session.Ui.Run(() => Card(session).Ranges[2].IsChecked = true);
        await session.Ui.Until(() => Card(session).Lanes.Count == 3, "four hours are shown");
        await session.Ui.Run(() =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Usual);
            pages.Layout();
            var view = pages.View.HistoryViewPage;
            var card = Card(session);
            var times = (HistoryTimes)view.FindName("Times");
            var width = HistoryPiece.TimeWidth(times.ActualWidth);
            view.PointAt(width / 2);
            Assert.Equal((card.Axis!.StartMs + card.Axis.EndMs) / 2, card.CursorMs);
            // Beside the graphs, on their labels or their names, one points at nothing.
            view.PointAt(width + 20);
            Assert.Null(card.CursorMs);
            view.PointAt(-5);
            Assert.Null(card.CursorMs);
            Assert.True(view.Press(Key.Home));
            Assert.Equal(card.Axis.StartMs, card.CursorMs);
            Assert.True(view.Press(Key.PageDown));
            Assert.Equal(card.Axis.StartMs + 1_200_000, card.CursorMs);
            Assert.True(view.Press(Key.Escape));
            Assert.Null(card.CursorMs);
            // Escape is the window's again, and Tab always was.
            Assert.False(view.Press(Key.Escape));
            Assert.False(view.Press(Key.Tab));
        });
    }

    [Fact]
    public async Task AReadingOnOverviewLeadsHere()
    {
        await using var session = await Start(shown: false);
        await session.Settled();
        await session.Ui.Run(() =>
        {
            var pages = new LaidOutPages(session.Window, LaidOutPages.Usual);
            pages.Layout();
            var grid = (Panel)pages.View.OverviewPage.FindName("TileGrid");
            var links = grid.Children.OfType<ReadingTile>().Where(t => t.IsLink).Select(t => t.Label);
            // Not the memory, whose past nobody keeps.
            Assert.Equal(["Power", "Temperature", "Load", "Clock", "Fans"], links);
            grid.Children[1].RaiseEvent(new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Left)
            {
                RoutedEvent = UIElement.MouseLeftButtonUpEvent,
            });
            Assert.Equal(MainViewModel.HistoryPageIndex, session.Window.SelectedPage);
            Assert.Equal(MainViewModel.HistoryPageIndex, pages.Strip.SelectedIndex);
        });
    }

    public static TheoryData<string> States() =>
    [
        "four-hours", "four-hours-pointed", "gap-pointed", "thirty-minutes", "five-minutes", "fans", "no-reasons", "nothing", "idle", "older",
    ];

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfThePageKeepsTheRules(string state)
    {
        _story.Fans = state is "fans";
        _story.Reasons = state is not "no-reasons";
        _story.Free = state is "nothing";
        _story.Idle = state is "idle";
        // In the pause of the evening half an hour has little to show: these end in the first game.
        if (state is "thirty-minutes" or "five-minutes") _story.LaterMs = -8_700_000;
        await using var session = await Start(_ => state is "older" ? FakeService.Error("unknown_method") : null);
        await session.Settled();
        if (state is not "older") await Hurry(session);
        await session.Ui.Run(() =>
        {
            var sample = JsonSerializer.Serialize(session.Window.SelectedGpu!.LatestSample, JsonOptions.Wire);
            var node = JsonNode.Parse(sample)!;
            if (state is not "fans") node["fans"] = new JsonArray();
            if (state is "idle") (node["gpu_util_percent"], node["power_mw"], node["core_clock_khz"], node["core_temp_mc"]) = (3, 13_000, 300_000, 41_000);
            session.Window.OnTelemetry(new TelemetryEvent(session.Window.SelectedGpu.Id, node.Deserialize<TelemetrySample>(JsonOptions.Wire)!));
            var minutes = state switch { "thirty-minutes" => 1, "five-minutes" => 0, _ => 2 };
            if (state is not "older") Card(session).Ranges[minutes].IsChecked = true;
        });
        if (state is not "older") await Answered(session, 3);
        var shots = Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "history") : null;
        await WpfHost.Ui.RunAsync(async () =>
        {
            var card = Card(session);
            if (state is "four-hours-pointed") card.PointAt(card.Axis!.StartMs + 9_800_000);
            if (state is "gap-pointed") card.PointAt(card.Axis!.StartMs + 12_800_000);
            foreach (var mode in new[] { ThemeMode.Light, ThemeMode.Dark })
            {
                foreach (var size in new[] { LaidOutPages.Smallest, LaidOutPages.Usual })
                {
                    WpfHost.UseTheme(new(mode, Theme.FallbackAccent, HighContrast: false));
                    var name = $"history-{state}-{mode.ToString().ToLowerInvariant()}-{(size.Width < 900 ? "720" : "1100")}";
                    try
                    {
                        var pages = new LaidOutPages(session.Window, size);
                        for (var i = 0; i < 3; i++)
                        {
                            pages.Layout();
                            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
                        }

                        if (shots is not null) pages.SavePage(shots, name, size.Width);
                        // "Power" and "Temperature" are a reading and, below, what held the GPU back;
                        // a dash stands for each reading that a gap does not have.
                        var problems = DesignRules.Broken(pages.PageRoot).Where(p => !IsAWordInBothPlaces(p)).ToList();
                        problems.AddRange(pages.Problems());
                        problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                        Assert.True(problems.Count == 0, $"{name}: {string.Join("; ", problems)}");
                        Look(pages, state);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                }
            }
        });
    }

    private static bool IsAWordInBothPlaces(string problem) =>
        problem is "said twice: \"–\"" or "said twice: \"Power\"" or "said twice: \"Temperature\"";

    private static void Look(LaidOutPages pages, string state)
    {
        var view = pages.View.HistoryViewPage;
        bool Seen(string name) => ((UIElement)view.FindName(name)).IsVisible || ((UIElement)view.FindName(name)).Visibility == Visibility.Visible;
        var texts = pages.ShownTexts();
        Assert.Contains(HistoryViewModel.Page, texts);
        Assert.Equal(state is "older", Seen("MessageLine"));
        Assert.Equal(state is not "older", Seen("GraphCard"));
        if (state is "older") return;
        Assert.Equal(state is "fans", texts.Contains("Fan speed"));
        Assert.Equal(state is not ("no-reasons" or "idle"), Seen("HeldBack"));
        Assert.Equal(state is "nothing", Seen("NothingLine"));
        Assert.Contains("GPU use", texts);
        // No sentence explains anything.
        Assert.DoesNotContain(texts, t => t.EndsWith('.'));
    }
}
