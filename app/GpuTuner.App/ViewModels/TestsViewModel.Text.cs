using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TestsViewModel
{
    public const string Page = "Tests";
    public const string Stability = "Stability";
    public const string Speed = "Speed";
    public const string OwnSettings = "The GPU's own settings";

    /// <summary>What is applied when no profile is all of it.</summary>
    public const string AppliedSettings = "The settings applied now";

    /// <summary>What a stored result tested, when no profile that is still listed was all of it.</summary>
    public const string SettingsName = "The settings";

    public const string NotKnownName = "Not known";
    public const string StartText = "Start test";
    public const string StartingText = "Starting...";
    public const string StopText = "Stop";
    public const string StoppingText = "Stopping...";
    public const string LengthNote = "10 to 20 minutes at full power";
    public const string CompareText = "Compare";
    public const string CompareLengthNote = "3 to 8 minutes at full power";
    public const string NothingAppliedNote = "Apply a tune first.";
    public const string AgainstOwn = "Against the GPU's own settings";
    public const string WarmingUp = "Warming up";
    public const string Measuring = "Measuring";
    public const string NoDifference = "No difference";

    /// <summary>The name of the memory's speed among the tiles.</summary>
    internal const string MemoryLabel = "Memory";
    internal const string PowerLabel = "Power";
    internal const string FullLoadLabel = "Full load";

    /// <summary>Why a tune may look as if it did nothing at full load.</summary>
    public const string HeatHeld = "The temperature limit held both back.";

    public const string NotSettled = "The GPU's speed had not settled, so small differences are less certain.";
    public const string OnBatteryNote = "Plug in the power adapter to test.";
    public const string NotKnownNote = TuningViewModel.NotKnownLine;
    public const string OtherGpuNote = "A test runs on another GPU.";
    public const string OtherTestNote = "Another test runs on this GPU.";
    public const string NotTestedWord = "Not tested";
    public const string PassedWord = "Passed";
    public const string FailedWord = "Failed";

    /// <summary>What the stability test does once it has had its ten minutes.</summary>
    public const string HeatSettling = "Waiting for the heat to settle";

    // Which driver or firmware a pass is of, when it is not the one there is now.
    public const string OlderDriver = "On an older graphics driver";
    public const string OtherDriver = "On another graphics driver";
    public const string OlderFirmware = "On older GPU firmware";
    public const string OtherFirmware = "On other GPU firmware";
    public const string VersionNotKnown = "The driver's version is not known";

    public const string BatteryHelped = "The battery had to help the power adapter.";
    public const string NotFinishedTitle = "Not finished";
    public const string OwnSettingsFailedTitle = "This GPU makes errors without any tune";
    public const string PutBack = "The settings were put back.";
    public const string NotPutBack = "The settings could not be put back.";

    /// <summary>The service's own words, at the end of a failure's sentence, when the settings are still there.</summary>
    internal const string ServiceNotPutBack = "could not be put back";

    public const string KeepMessage = "It is applied and not yet kept.";
    public const string LastTest = "Last stability test";
    public const string LastComparison = "Last speed comparison";

    /// <summary>
    /// The note in a profile's row: it changes clocks or raises a limit above the factory maximum,
    /// and no pass allows its start mark.
    /// </summary>
    public const string ProfileNotTested = "Start with Windows needs a passed stability test";

    /// <summary>The same on a PC with a battery, where a profile is marked for each power source.</summary>
    public const string AutomaticNotTested = "Automatic use needs a passed stability test";

    /// <summary>The start of the note of a marked profile whose pass is another driver's or firmware's.</summary>
    internal const string TestedPrefix = "Tested ";

    internal const string ReadFailedPrefix = "The tests could not be read: ";
    internal const string UnreadableAnswer = "the service's answer could not be read.";
    internal const string NotStoppedPrefix = "Not stopped. ";
    internal const string StopNoAnswer = "The service did not answer, so it is not known whether the test stops.";

    /// <summary>"6:20 left".</summary>
    internal static string TimeLeftText(long seconds)
    {
        var left = Math.Max(0, seconds);
        return string.Create(CultureInfo.InvariantCulture, $"{left / 60}:{left % 60:00} left");
    }

    /// <summary>
    /// "Up to 6 min left", in whole minutes: how long the warm-up of a comparison takes is known only
    /// when it is over.
    /// </summary>
    internal static string AtMostLeftText(long seconds) => string.Create(
        CultureInfo.InvariantCulture, $"Up to {(Math.Max(1, seconds) + 59) / 60} min left");

    /// <summary>
    /// Which driver or firmware <paramref name="passed"/> is of, when it is not the one of
    /// <paramref name="now"/>, or when that cannot be told; null when it is. The pass counts all the
    /// same: testing again after an update is the user's choice.
    /// </summary>
    internal static string? PassedOn(TestResult passed, TestVersions now)
    {
        if (passed.DriverVersion is null || now.Driver is null) return VersionNotKnown;
        if (passed.DriverVersion != now.Driver) return IsOlder(passed.DriverVersion, now.Driver) ? OlderDriver : OtherDriver;
        if (passed.VbiosVersion is null || now.Firmware is null || passed.VbiosVersion == now.Firmware) return null;
        return IsOlder(passed.VbiosVersion, now.Firmware) ? OlderFirmware : OtherFirmware;
    }

    /// <summary>
    /// Whether a version is lower than another, part by part: "566.14" and "95.06.25.00.4A", whose
    /// parts are decimal or hexadecimal, so the longer part is the higher.
    /// </summary>
    internal static bool IsOlder(string then, string now)
    {
        var (one, other) = (then.Split('.'), now.Split('.'));
        for (var i = 0; i < Math.Min(one.Length, other.Length); i++)
        {
            var (a, b) = (one[i].TrimStart('0'), other[i].TrimStart('0'));
            var order = a.Length != b.Length ? a.Length - b.Length : string.CompareOrdinal(a.ToUpperInvariant(), b.ToUpperInvariant());
            if (order != 0) return order < 0;
        }

        return one.Length < other.Length;
    }

    /// <summary>
    /// The line in a profile's row about its stability test: that it needs one to be started with
    /// Windows, or that the one it passed is of another driver or firmware; empty otherwise.
    /// <paramref name="raises"/>: it holds a limit above the factory maximum, and may be marked but
    /// for the test. <paramref name="now"/> is null while the service knows no tests. The service
    /// decides what starts.
    /// </summary>
    internal static string NoteFor(Profile profile, TestVersions? now, bool raises = false, bool hasBattery = false)
    {
        var notTested = hasBattery ? AutomaticNotTested : ProfileNotTested;
        if (now is null || LimitValues.IsEmpty(profile.Values)) return string.Empty;
        if (!profile.CanApplyAutomatically) return notTested;
        if (!raises && !(profile.Automatic.Any && LimitValues.ChangesClocks(profile.Values))) return string.Empty;
        if (profile.Tests?.Stability is not { Outcome: TestOutcome.Passed } passed) return notTested;
        return profile.Automatic.Any && PassedOn(passed, now) is { } which && which != VersionNotKnown
            ? TestedPrefix + char.ToLowerInvariant(which[0]) + which[1..]
            : string.Empty;
    }

    /// <summary>
    /// What a pass alone would not say, in a line each: that the raised power limit was not
    /// reached, and that the battery had to help. Neither is a failure.
    /// </summary>
    internal static string RemarkOf(TestEnding ending)
    {
        var lines = new List<string>();
        if (ending is { ReachedTheRaisedLimit: false, RaisedPowerLimitMw: { } limit })
        {
            var held = ending.LimitedBy == LimiterReason.Thermal ? "Held at {0} by the temperature limit" : "The GPU drew {0}";
            lines.Add(string.Format(CultureInfo.InvariantCulture, held, Whole(ending.FullPowerMw, "W")) + $", so {Whole(limit, "W")} was not tested.");
        }

        if (ending.BatteryHelped) lines.Add(BatteryHelped);
        return string.Join("\n", lines);
    }

    /// <summary>"3.1 % faster", "2.0 % slower"; null when no difference was measured, or one that rounds to nothing.</summary>
    internal static string? InWords(Difference of)
    {
        var tenths = (Math.Abs(of.Hundredths) + 5) / 10;
        return of.Clear && tenths > 0
            ? string.Create(CultureInfo.InvariantCulture, $"{tenths / 10}.{tenths % 10} % {(of.Hundredths > 0 ? "faster" : "slower")}")
            : null;
    }

    /// <summary>
    /// How the tune compares, for the page's tiles, every value as a difference from the GPU's own
    /// settings. The speeds are clear or not by the service's word. Less than 1 % of the power, or a
    /// temperature that is the same in whole degrees, is no difference.
    /// </summary>
    internal static IReadOnlyList<ComparedValue> TilesOf(Comparison found)
    {
        static ComparedValue Tile(string label, string? difference) => new(label, difference ?? NoDifference, difference is null);
        var tiles = new List<ComparedValue>
        {
            Tile(FullLoadLabel, InWords(found.Full)),
            Tile("Light load", InWords(found.Narrow)),
            Tile(MemoryLabel, InWords(found.Memory)),
        };
        if (found is { PowerOwnMw: not null, PowerTuneMw: not null }) tiles.Add(Tile(PowerLabel, PowerText(found)));

        if (found is { CoreTempOwnMc: { } ownMc, CoreTempTuneMc: { } tuneMc })
        {
            var degrees = (long)Math.Round((tuneMc - ownMc) / 1000.0, MidpointRounding.AwayFromZero);
            tiles.Add(Tile("Temperature", degrees == 0 ? null
                : string.Create(CultureInfo.InvariantCulture, $"{Math.Abs(degrees)} °C {(degrees > 0 ? "warmer" : "cooler")}")));
        }

        return tiles;
    }

    /// <summary>"17 W less"; null where no difference was measured.</summary>
    internal static string? PowerText(Comparison found)
    {
        if (found is not { PowerOwnMw: { } ownMw, PowerTuneMw: { } tuneMw }) return null;
        var watts = (long)Math.Round((tuneMw - ownMw) / 1000.0, MidpointRounding.AwayFromZero);
        var same = watts == 0 || Math.Abs(tuneMw - ownMw) * 100 < ownMw;
        return same ? null : string.Create(CultureInfo.InvariantCulture, $"{Math.Abs(watts)} W {(watts > 0 ? "more" : "less")}");
    }

    /// <summary>One comparison in full, for Details: what was measured, also where it is no difference.</summary>
    internal static IReadOnlyList<MissingRow> FiguresOfComparison(string tested, TestResult result)
    {
        static string Measured(Difference of) => InWords(of)
            ?? string.Create(CultureInfo.InvariantCulture, $"{NoDifference} (measured {of.Hundredths / 100.0:+0.00;-0.00;0.00} %)");
        var rows = new List<MissingRow>
        {
            new("Compared", tested),
            new("Ended", Format.LocalTime(result.AtUnixS)),
        };
        if (result.Comparison is not { } found)
        {
            rows.Add(new("Result", Format.WithStop(Format.Sentence(result.Detail))));
        }
        else
        {
            rows.Add(new("Full load", Measured(found.Full)));
            rows.Add(new("Light load", Measured(found.Narrow)));
            rows.Add(new("Memory", Measured(found.Memory)));
            if (found is { PowerOwnMw: not null, PowerTuneMw: not null })
            {
                rows.Add(new("Power at full load", $"{Whole(found.PowerTuneMw, "W")}, with the GPU's own settings {Whole(found.PowerOwnMw, "W")}"));
            }

            if (found is { CoreTempOwnMc: not null, CoreTempTuneMc: not null })
            {
                rows.Add(new("Core temperature", $"{Whole(found.CoreTempTuneMc, "°C")}, with the GPU's own settings {Whole(found.CoreTempOwnMc, "°C")}"));
            }

            rows.Add(new("Warm-up", string.Create(CultureInfo.InvariantCulture, $"{found.WarmUpS / 60}:{found.WarmUpS % 60:00} min")));
        }

        rows.Add(new("Graphics driver", Format.Text(result.DriverVersion)));
        return rows;
    }

    /// <summary>One result in full, for Details: a label and a value each, nothing for what was not read.</summary>
    internal static IReadOnlyList<MissingRow> FiguresOf(string tested, TestResult result)
    {
        var figures = result.Figures;
        var rows = new List<MissingRow>
        {
            new("Tested", tested),
            new("Ended", Format.LocalTime(result.AtUnixS)),
            new("Result", Format.WithStop(Format.Sentence(result.Detail))),
        };
        if (figures.VoltageMinUv is { } low && figures.VoltageMaxUv is { } high)
        {
            rows.Add(new("Core voltage tested", string.Create(CultureInfo.InvariantCulture, $"{low / 1000} to {high / 1000} mV")));
        }

        if (figures.MemoryBytes is { } bytes)
        {
            rows.Add(new("Memory tested", string.Create(CultureInfo.InvariantCulture, $"{bytes / 1073741824.0:0.0} GiB")));
        }

        if (figures.PowerAvgMw is not null)
        {
            rows.Add(new("Power", $"{Whole(figures.PowerAvgMw, "W")} on average, {Whole(figures.PowerPeakMw, "W")} at most"));
        }

        if (figures.CoreTempPeakMc is not null)
        {
            var hotspot = figures.HotspotTempPeakMc is null ? string.Empty : $", hotspot {Whole(figures.HotspotTempPeakMc, "°C")}";
            rows.Add(new("Temperature", $"{Whole(figures.CoreTempPeakMc, "°C")} at most{hotspot}"));
        }

        if (figures.Ending is { } ending) rows.AddRange(EndOf(ending));
        rows.Add(new("Graphics driver", Format.Text(result.DriverVersion)));
        return rows;
    }

    /// <summary>How the GPU ran at the end of a test, for Details.</summary>
    private static IEnumerable<MissingRow> EndOf(TestEnding ending)
    {
        if (ending.FullPowerMw is not null)
        {
            var held = ending.LimitedBy switch
            {
                LimiterReason.Thermal => ", held by the temperature limit",
                LimiterReason.Power => ", held by the power limit",
                _ => string.Empty,
            };
            yield return new("Power at the end", $"{Whole(ending.FullPowerMw, "W")} at full load{held}");
        }

        var temperatures = new[] { ("Core", ending.CoreTempMc), ("hotspot", ending.HotspotTempMc), ("memory", ending.MemoryTempMc) }
            .Where(one => one.Item2 is not null)
            .Select(one => $"{one.Item1} {Whole(one.Item2, "°C")}")
            .ToList();
        if (temperatures.Count > 0)
        {
            var rising = ending.Settled == false ? "; still getting warmer" : string.Empty;
            yield return new("Heat at the end", string.Join(", ", temperatures) + rising);
        }

        if (ending.RaisedPowerLimitMw is { } limit)
        {
            var reached = ending.ReachedTheRaisedLimit switch { true => ", reached", false => ", not reached", null => string.Empty };
            yield return new("Raised power limit", Whole(limit, "W") + reached);
        }

        if (ending.BatteryHelped) yield return new("Battery", "It had to help the power adapter");
    }

    private static string Whole(long? thousandths, string unit) => Format.Scaled(thousandths, 1000.0, "0", unit);
}
