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
    public const string LengthNote = "10 minutes at full power";
    public const string CompareText = "Compare";
    public const string CompareLengthNote = "3 to 8 minutes at full power";
    public const string NothingAppliedNote = "Apply a tune first.";
    public const string AgainstOwn = "Against the GPU's own settings";
    public const string WarmingUp = "Warming up";
    public const string Measuring = "Measuring";
    public const string NoDifference = "No difference";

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
    public const string TestAgainWord = "Test again";
    public const string DriverChanged = "The graphics driver changed";
    public const string FirmwareChanged = "The GPU's firmware changed";
    public const string VersionNotKnown = "The driver's version is not known";
    public const string NotFinishedTitle = "Not finished";
    public const string OwnSettingsFailedTitle = "This GPU makes errors without any tune";
    public const string PutBack = "The settings were put back.";
    public const string NotPutBack = "The settings could not be put back.";

    /// <summary>The service's own words, at the end of a failure's sentence, when the settings are still there.</summary>
    internal const string ServiceNotPutBack = "could not be put back";

    public const string KeepMessage = "It is applied and not yet kept.";
    public const string LastTest = "Last stability test";
    public const string LastComparison = "Last speed comparison";

    /// <summary>The note in a profile's row: it changes clocks, and no pass allows its start mark.</summary>
    public const string ProfileNotTested = "Start with Windows needs a passed stability test";

    /// <summary>The same for a marked profile whose pass is another driver's or firmware's.</summary>
    public const string ProfileTestAgain = "Not started with Windows: new graphics driver, test again";

    public const string ProfileTestAgainFirmware = "Not started with Windows: new GPU firmware, test again";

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
    /// Why <paramref name="passed"/> does not count on <paramref name="now"/>: the driver or the
    /// firmware is another, or one of the two versions is not known then or now. Null when it
    /// counts. The rule is the service's (<c>TestResult::counts_on</c>).
    /// </summary>
    internal static string? NoLongerCounts(TestResult passed, TestVersions now)
    {
        if (passed.DriverVersion is null || now.Driver is null) return VersionNotKnown;
        if (passed.DriverVersion != now.Driver) return DriverChanged;
        return passed.VbiosVersion is not null && passed.VbiosVersion == now.Firmware ? null : FirmwareChanged;
    }

    /// <summary>
    /// The line in a profile's row when it is not, or cannot be, started with Windows for want of
    /// a stability test; empty otherwise. <paramref name="now"/> is null while the service knows
    /// no tests. The service decides; its marks say all but whether a pass still counts.
    /// </summary>
    internal static string NoteFor(Profile profile, TestVersions? now)
    {
        if (now is null || LimitValues.IsEmpty(profile.Values)) return string.Empty;
        if (!profile.CanApplyAtStart) return ProfileNotTested;
        if (!profile.ApplyAtStart || !LimitValues.ChangesClocks(profile.Values)) return string.Empty;
        if (profile.Tests?.Stability is not { Outcome: TestOutcome.Passed } passed) return ProfileNotTested;
        return NoLongerCounts(passed, now) switch
        {
            null => string.Empty,
            FirmwareChanged => ProfileTestAgainFirmware,
            _ => ProfileTestAgain,
        };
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
            Tile("Full load", InWords(found.Full)),
            Tile("Light load", InWords(found.Narrow)),
            Tile("Memory", InWords(found.Memory)),
        };
        if (found is { PowerOwnMw: { } ownMw, PowerTuneMw: { } tuneMw })
        {
            var watts = (long)Math.Round((tuneMw - ownMw) / 1000.0, MidpointRounding.AwayFromZero);
            var same = watts == 0 || Math.Abs(tuneMw - ownMw) * 100 < ownMw;
            tiles.Add(Tile("Power", same ? null : string.Create(CultureInfo.InvariantCulture, $"{Math.Abs(watts)} W {(watts > 0 ? "more" : "less")}")));
        }

        if (found is { CoreTempOwnMc: { } ownMc, CoreTempTuneMc: { } tuneMc })
        {
            var degrees = (long)Math.Round((tuneMc - ownMc) / 1000.0, MidpointRounding.AwayFromZero);
            tiles.Add(Tile("Temperature", degrees == 0 ? null
                : string.Create(CultureInfo.InvariantCulture, $"{Math.Abs(degrees)} °C {(degrees > 0 ? "warmer" : "cooler")}")));
        }

        return tiles;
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

        rows.Add(new("Graphics driver", Format.Text(result.DriverVersion)));
        return rows;
    }

    private static string Whole(long? thousandths, string unit) => Format.Scaled(thousandths, 1000.0, "0", unit);
}
