using System.Text.Json.Nodes;
using GpuTuner.Ipc;

namespace GpuTuner.App.Tests;

/// <summary>
/// A made-up evening for the History page, answered as the service answers <c>get_trend</c>: four
/// hours that end at <see cref="UntilMs"/>, with a desktop, a game held by its power limit and
/// then by its temperature, a pause, a second game that draws less, and a stretch in which the
/// GPU rested. The numbers are invented for the pictures and the tests; none was measured.
/// </summary>
internal sealed class TrendStory
{
    /// <summary>16:00:01 on a day in November 2025, UTC.</summary>
    public const long UntilMs = 1762790401000;

    private const long StartMs = UntilMs - 4 * 3_600_000L;

    /// <summary>How far the evening has come, in milliseconds after <see cref="UntilMs"/>.</summary>
    public long LaterMs { get; set; }

    /// <summary>Whether the GPU says what its fans do.</summary>
    public bool Fans { get; set; }

    /// <summary>Whether it says what limits it.</summary>
    public bool Reasons { get; set; } = true;

    /// <summary>Whether nothing held it back though it was in use.</summary>
    public bool Free { get; set; }

    /// <summary>Whether it was never in use.</summary>
    public bool Idle { get; set; }

    /// <summary>What was asked: the span and the point after which.</summary>
    public List<(string Span, long? Since)> Asked { get; } = [];

    public JsonNode Answer(JsonNode request)
    {
        var parameters = request["params"]!;
        var span = parameters["span"]!.GetValue<string>();
        var since = parameters["since_ms"]?.GetValue<long>();
        Asked.Add((span, since));
        var step = span == "long" ? 10_000L : 1_000L;
        var until = UntilMs + LaterMs;
        var first = Math.Max(StartMs + 1_260_000, until - (span == "long" ? 4 * 3_600_000L : 1_800_000L));
        var points = new List<(long From, Moment Is)>();
        for (var from = first / step * step; from + step <= until; from += step)
        {
            if (from <= since || At((from - StartMs) / 1000.0) is not { } moment) continue;
            points.Add((from, moment));
        }

        JsonObject Column(Func<Moment, double?> reading, double more) => new()
        {
            ["avg"] = Array(points.Select(p => reading(p.Is))),
            ["max"] = Array(points.Select(p => reading(p.Is) * (1 + more))),
        };
        var samples = step / 1000;
        var held = new JsonArray();
        if (Reasons && !Free && !Idle)
        {
            foreach (var by in new[] { "temperature", "power", "voltage" })
            {
                var list = points.Select(p => p.Is.By == by ? samples : p.Is.Also == by ? (samples + 1) / 2 : 0).ToList();
                if (list.Any(n => n > 0)) held.Add(new JsonObject { ["by"] = by, ["samples"] = Array(list.Select(n => (double?)n)) });
            }
        }

        return new JsonObject
        {
            ["ok"] = true,
            ["result"] = new JsonObject
            {
                ["gpu"] = parameters["gpu"]!.GetValue<string>(),
                ["step_ms"] = step,
                ["until_ms"] = until,
                ["from_ms"] = new JsonArray(points.Select(p => (JsonNode?)JsonValue.Create(p.From)).ToArray()),
                ["core_temp_mc"] = Column(m => m.Temperature * 1000, 0.004),
                ["power_mw"] = Column(m => m.Power * 1000, 0.01),
                ["core_clock_khz"] = Column(m => Math.Round(m.Clock / 15) * 15000, 0),
                ["gpu_util_percent"] = Column(m => Math.Min(m.Use, 99), 0.01),
                ["fan_rpm"] = Column(m => Fans ? 1500 + (m.Temperature - 40) * 60 : null, 0.01),
                ["fan_percent"] = Column(m => Fans ? 30 + (m.Temperature - 40) : null, 0.01),
                ["temp_limit_mc"] = Array(points.Select(_ => (double?)87000)),
                ["power_limit_mw"] = Array(points.Select(p => (double?)(p.From < StartMs + 3_000_000 ? 100000 : 115000))),
                ["used"] = Array(points.Select(p => (double?)(Reasons && p.Is.Use >= 10 ? samples : 0))),
                ["held_by"] = held,
            },
        };
    }

    private static JsonArray Array(IEnumerable<double?> values) =>
        new(values.Select(v => v is { } value ? (JsonNode?)JsonValue.Create((long)Math.Round(value)) : null).ToArray());

    private sealed record Moment(double Temperature, double Power, double Clock, double Use, string By = "", string Also = "");

    /// <summary>What the GPU did that many seconds into the four hours; null while it rested.</summary>
    private Moment? At(double s)
    {
        // The same every time: no test depends on chance.
        var noise = Math.Sin(s / 13) * 0.6 + Math.Sin(s / 47 + 1) * 0.4;
        if (Idle) return new Moment(41 + noise * 0.3, 13 + noise, 300 + 90 * Math.Max(0, noise), 3 + noise);
        var desktop = new Moment(42 + noise * 0.5, 14 + 2 * noise, 390 + (noise > 0.8 ? 1000 : 0), 5 + 3 * noise);
        switch (s)
        {
            case < 3400: return desktop;
            case < 7200:
            {
                var warm = 79 - 34 * Math.Exp(-(s - 3400) / 500);
                var loading = noise < -0.93;
                return s < 5600
                    ? new Moment(warm + noise * 0.4, loading ? 70 : 114.6, 2290 + 20 * noise, loading ? 60 : 97 + noise, "power")
                    : new Moment(79.3 + noise * 0.3, loading ? 80 : 108 + noise, 2225 + 15 * noise, loading ? 62 : 97 + noise, "temperature", noise > 0.7 ? "power" : "");
            }

            case < 7550: return desktop with { Temperature = 79 - 22 * (1 - Math.Exp(-(s - 7200) / 200)) };
            case < 11500:
            {
                var warm = 78 - 18 * Math.Exp(-(s - 7550) / 600);
                return s < 8900
                    ? new Moment(warm + noise * 0.3, 88 + 3 * noise, 2310 + 10 * noise, 96 + noise, "voltage")
                    : new Moment(warm + noise * 0.3, 110 + noise, 2240 + 15 * noise, 97 + noise, "power", "temperature");
            }

            case < 12300: return desktop with { Temperature = 78 - 24 * (1 - Math.Exp(-(s - 11500) / 400)) };
            case < 13400: return null;
            default: return desktop;
        }
    }
}
