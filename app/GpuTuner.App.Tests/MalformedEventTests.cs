using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// An event from the service that the window cannot use costs that event and nothing else.
/// Before, an exception in the work an event posts to the UI thread ended the whole window.
/// Nothing here reaches the real service, the registry or any hardware.
/// </summary>
public sealed class MalformedEventTests
{
    private static JsonObject OverrideStateOnTrial(long keepPossibleInS)
    {
        var state = FakeOverride.WithStatus(Methods.KeepOverride, "on_trial");
        state["keep_possible_in_s"] = keepPossibleInS;
        return state;
    }

    [Fact]
    public void ASystemSampleEventWithoutASampleChangesNothing()
    {
        var card = new PowerViewModel();
        var before = card.BatteryLine;

        Assert.Null(Record.Exception(() => card.ApplyEvent(null!)));
        Assert.Equal(before, card.BatteryLine);
    }

    [Theory]
    [InlineData(long.MaxValue)]          // TimeSpan.FromSeconds overflows
    [InlineData(300_000_000_000L)]       // a time past the year 9999
    [InlineData(-5L)]
    public async Task AKeepWaitOfAnySizeInAnEventIsBoundedAndKeepStaysOff(long seconds)
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        await session.UseClock();
        var state = OverrideStateOnTrial(seconds).Deserialize<OverrideState>(JsonOptions.Wire)!;

        var thrown = await session.Ui.Run(() => Record.Exception(() => session.Page.OnOverrideEvent(state)));

        Assert.Null(thrown);
        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.ShowKeep);
            Assert.False(session.Page.CanKeep);
            Assert.StartsWith("Keep becomes available at ", session.Page.KeepWaitLine);
        });
        lock (session.KeepDelays)
        {
            var delay = session.KeepDelays[^1].Delay;
            Assert.InRange(delay, OverrideViewModel.KeepReadMargin, OverrideViewModel.LongestKeepWait + OverrideViewModel.KeepReadMargin);
        }
    }

    [Fact]
    public async Task OverMalformedEventsTheWindowGoesOnAndSaysNothingWentWrong()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.KeepServing();
        var pushed = 0;
        foreach (var name in EventNames)
        {
            foreach (var example in Bases(name))
            {
                foreach (var variant in Variants(example))
                {
                    await FakeService.PushAsync(session.Connection, variant);
                    pushed++;
                }
            }
        }

        // The events are shown in the order they came: once this one is, every one before it was.
        var last = FakeService.EventExample("system_telemetry");
        last["data"]!["sample"]!["battery_percent"] = 42;
        last["data"]!["sample"]!["battery_assist"] = false;
        await FakeService.PushAsync(session.Connection, last);
        await session.Ui.Until(() => session.Window.PowerCard.BatteryLine.StartsWith("42 %", StringComparison.Ordinal), "the last event is shown");

        Assert.True(pushed > 500, $"only {pushed} variants were pushed");
        var (line, count) = await session.Ui.Run(() => (session.Window.ProblemLine, session.Window.ProblemCount));
        Assert.True(count == 0, $"{count} of {pushed} events could not be shown; the latest: {line}");
    }

    [Fact]
    public async Task AnEventWhoseWorkThrowsIsLeftOutAndSaidInOneLine()
    {
        await using var session = await OverrideSession.StartAsync();

        await session.Ui.Run(() =>
            session.Window.ShowEvent(() => throw new InvalidOperationException("the card could not take it")));

        await session.Ui.Run(() =>
        {
            Assert.True(session.Window.HasProblemLine);
            Assert.Equal(
                "An update from the GPUTuner service could not be shown and was left out. The window goes on, " +
                "and the next update shows what holds. (Details: the card could not take it.)",
                session.Window.ProblemLine);
            Assert.True(session.Window.IsConnected);
        });

        await session.Ui.Run(() => session.Window.ReportProblem(new InvalidOperationException("second")));
        Assert.Equal(
            "The window hit an error and did not finish what it was doing. This is a fault in the window, not in " +
            "the GPU or the service. What it shows may be incomplete until it reads again. (Details: second.) " +
            "This has happened 2 times since the window started.",
            await session.Ui.Run(() => session.Window.ProblemLine));

        await session.Ui.Run(() => session.Window.DismissProblem());
        Assert.False(await session.Ui.Run(() => session.Window.HasProblemLine));
    }

    private static readonly string[] EventNames =
        ["telemetry", "system_telemetry", "tuning", "profiles", "override", "override_reload_guard", "budget", "cpu_cap"];

    /// <summary>The example of an event, and for the override's also a state on trial that names a wait.</summary>
    private static IEnumerable<JsonNode> Bases(string name)
    {
        var example = FakeService.EventExample(name);
        yield return example;
        if (name != "override") yield break;
        var onTrial = example.DeepClone();
        onTrial["data"]!["state"]!["status"] = "on_trial";
        onTrial["data"]!["state"]!["keep_possible_in_s"] = 100;
        yield return onTrial;
    }

    /// <summary>
    /// The event with its data missing or empty, and for each value in its data: that value null,
    /// a number at either end of its range, a list with a null in it or empty, and a string empty.
    /// </summary>
    private static IEnumerable<JsonNode> Variants(JsonNode example)
    {
        var empty = example.DeepClone();
        empty["data"] = new JsonObject();
        yield return empty;
        var none = example.DeepClone();
        none["data"] = null;
        yield return none;

        foreach (var path in Paths(example["data"]!, []))
        {
            var original = At(example["data"]!, path);
            var replacements = new List<JsonNode?> { null };
            switch (original?.GetValueKind())
            {
                case JsonValueKind.Number:
                    replacements.AddRange([long.MaxValue, long.MinValue, -1]);
                    break;
                case JsonValueKind.Array:
                    replacements.AddRange([new JsonArray(), new JsonArray((JsonNode?)null)]);
                    break;
                case JsonValueKind.String:
                    replacements.Add(string.Empty);
                    break;
            }

            foreach (var replacement in replacements)
            {
                var variant = example.DeepClone();
                Set(variant["data"]!, path, replacement?.DeepClone());
                yield return variant;
            }
        }
    }

    private static IEnumerable<List<object>> Paths(JsonNode node, List<object> at)
    {
        switch (node)
        {
            case JsonObject obj:
                foreach (var (key, child) in obj)
                {
                    var path = new List<object>(at) { key };
                    yield return path;
                    if (child is not null) foreach (var deeper in Paths(child, path)) yield return deeper;
                }

                break;
            case JsonArray array:
                for (var i = 0; i < array.Count; i++)
                {
                    var path = new List<object>(at) { i };
                    yield return path;
                    if (array[i] is { } child) foreach (var deeper in Paths(child, path)) yield return deeper;
                }

                break;
        }
    }

    private static JsonNode? At(JsonNode node, List<object> path)
    {
        JsonNode? here = node;
        foreach (var step in path) here = step is string key ? here![key] : here![(int)step];
        return here;
    }

    private static void Set(JsonNode node, List<object> path, JsonNode? value)
    {
        var parent = At(node, path[..^1])!;
        if (path[^1] is string key) parent[key] = value;
        else parent[(int)path[^1]] = value;
    }
}
