using System.Globalization;
using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the "Power budget" page: few on the main level, the rest under Details. Every
/// figure is the service's; nothing here judges one.
/// </summary>
public sealed partial class BudgetViewModel
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    internal const string Title = "Power budget";

    internal const string OlderService = "The installed service is older than this window.";

    internal const string NotConnected = "Not connected.";

    internal const string NotConnectedOld = "Not connected. Shown as last read.";

    internal const string ReadingNow = "Reading.";

    internal const string ReadFailed = "The power budget could not be read.";

    internal const string NoAnswer = "No answer. Reconnecting.";

    internal const string ConnectionLost = "The connection was lost.";

    internal const string UnreadableResult = "The answer could not be read. Reading again.";

    // The state words.

    internal const string WordOff = "Off";

    internal const string WordWatching = "Watching";

    internal const string WordHolding = "Holding the CPU";

    internal const string WordCannotWatch = "Cannot watch";

    internal const string WordNotKnown = "Not known";

    // The guard.

    public const string GuardName = "Battery guard";

    internal const string GuardSentence = "Slows the CPU when the battery starts to drain while plugged in.";

    internal const string NoBatteryLine = "This machine has no battery: nothing to guard.";

    internal const string Rising = "Letting the CPU back up.";

    internal const string MissingTitle = "Cannot be switched on yet";

    internal const string NotSwitchedOn = "Not switched on: ";

    internal const string NotSwitchedOff = "Not switched off: ";

    internal const string StillOff = "The service answered, but the guard is off.";

    internal const string StillOn = "The service answered, but the guard is still on.";

    // The numbers.

    internal const string NotSet = "Not set";

    internal const string TheRating = "The rating";

    internal const string Saved = "Saved.";

    internal const string NotSaved = "Not saved: ";

    internal const string RatingInputError = PowerViewModel.RatingInputError;

    internal const string LimitInputError = "Enter watts, for example 280 or 262.5.";

    internal const string ReserveInputError = "Enter watts from 2 to 150, for example 31 or 27.5.";

    // Measuring.

    internal const string Measuring = "Measuring";

    internal const string PlugInAgain = "Measured. Plug the adapter in again.";

    internal const string NotStarted = "Not started: ";

    internal const string CouldNotAsk = "the question could not be shown.";

    internal const string ChangedWhileAsked = "the budget changed while the question was open.";

    internal const string NoRunStarted = "The service answered, but no measurement is under way.";

    internal const string NotCancelled = "Not cancelled: ";

    internal const string Cancelled = "Cancelled.";

    internal const string StillMeasuring = "The service answered, but the measurement goes on.";

    // The dashboard.

    internal const string CardOlder = "Power budget: the installed service is older than this window.";

    internal const string CardUnknown = "Power budget: not read yet.";

    internal const string CardUnread = "Power budget: its numbers could not be read.";

    /// <summary>The service's sentence for a machine without a battery, in its missing list or the guard's reason.</summary>
    internal const string NoBatteryFound = "No battery found.";

    private static bool IsNoBatterySentence(string? sentence) =>
        string.Equals(sentence?.Trim(), NoBatteryFound, StringComparison.OrdinalIgnoreCase);

    /// <summary>The question before the reserve is measured: short, with the rest under "More details".</summary>
    internal static readonly Question MeasureQuestion = new(
        "Measure the system reserve?",
        ["Unplug the adapter, then press Measure. It takes about a minute and a half."],
        "Measure")
    {
        Details =
            "On battery, the battery's discharge is the whole machine's draw. Less the CPU's and the GPUs' " +
            "draw, that is the reserve. It is read idle and with every core busy; the higher figure is kept.\n\n" +
            "Leave the machine alone until it ends, then plug the adapter in again.",
    };

    /// <summary>"243 W": a measured figure in whole watts.</summary>
    internal static string Whole(long milliwatts) =>
        Math.Round(milliwatts / 1000.0, MidpointRounding.AwayFromZero).ToString("0", Inv) + " W";

    private static long WholeOf(long milliwatts) => (long)Math.Round(milliwatts / 1000.0, MidpointRounding.AwayFromZero);

    /// <summary>A stored number in the box: "27.8".</summary>
    private static string WattsText(long milliwatts) => (milliwatts / 1000m).ToString("0.###", Inv);

    /// <summary>The state word and its look.</summary>
    internal static (string Word, StateKind Kind) WordOf(BudgetState state)
    {
        if (state.FileUnread is not null) return (WordNotKnown, StateKind.Problem);
        if (!state.Enabled) return (WordOff, StateKind.Information);
        return state.Guard?.Status switch
        {
            GuardStatus.Settling or GuardStatus.Watching => (WordWatching, StateKind.Fine),
            GuardStatus.SteppingDown or GuardStatus.Holding or GuardStatus.Rising => (WordHolding, StateKind.Attention),
            GuardStatus.CannotWatch => (WordCannotWatch, StateKind.Information),
            GuardStatus.Off => (WordOff, StateKind.Information),
            _ => (WordNotKnown, StateKind.Information),
        };
    }

    /// <summary>
    /// "CPU 62 W · GPU 153 W · rest of the machine 28 W". Each part is rounded, and the rest is what
    /// the rounded total leaves, so that the parts add up to the figure shown.
    /// </summary>
    internal static string PartsOf(MeasuredTotal measured)
    {
        if (measured.TotalMw is not { } totalMw) return string.Empty;
        var total = WholeOf(totalMw);
        var cpu = measured.CpuMw is { } c ? WholeOf(c) : (long?)null;
        var gpu = measured.GpusMw is { } g ? WholeOf(g) : (long?)null;
        if (cpu is null || gpu is null) return string.Empty;
        var rest = Math.Max(0, total - cpu.Value - gpu.Value);
        return $"CPU {cpu} W · GPU {gpu} W · rest of the machine {rest} W";
    }

    /// <summary>With no total: what it needs, in one line.</summary>
    internal static string NeededOf(BudgetState state)
    {
        // Without the rating or the reserve the guard's bar names what is missing: not said twice.
        var needs = new List<string>();
        if (state.AdapterRatingMw is not null && state.Reserve is not null && state.Measured is { } m)
        {
            if (m.GpusMw is null || m.GpusUnknown is { Count: > 0 }) needs.Add("a reading of every GPU");
            if (m.CpuMw is null) needs.Add("a reading of the CPU");
        }

        return needs.Count switch
        {
            0 => "No total yet.",
            1 => $"Needs {needs[0]}.",
            _ => $"Needs {string.Join(", ", needs.Take(needs.Count - 1))} and {needs[^1]}.",
        };
    }

    /// <summary>While the guard acts: what it holds, that it is letting the CPU back up, or why it cannot watch.</summary>
    private string ActOf(GuardState guard) => guard.Status switch
    {
        GuardStatus.CannotWatch => Format.Sentence(guard.Reason),
        GuardStatus.SteppingDown or GuardStatus.Holding => HoldLineOf(guard.Hold?.Classes),
        GuardStatus.Rising => Rising,
        _ => string.Empty,
    };

    /// <summary>"Performance cores held at 3200 MHz, efficiency cores at 3000 MHz."</summary>
    internal string HoldLineOf(IReadOnlyList<ClassMhz>? classes)
    {
        var held = (classes ?? []).Where(c => c is not null).ToList();
        if (held.Count == 0) return string.Empty;
        var parts = held.Select((c, i) =>
        {
            // The hold says what its group is called; an older service's does not.
            var name = c.Kind is { } kind and not CoreGroupKind.Other
                ? CpuLimitRowViewModel.NameOf(kind, c.Class).ToLowerInvariant()
                : CpuCap?.LowerNameOf(c.Class) ?? "cores of class " + c.Class.ToString(Inv);
            if (i == 0) name = char.ToUpperInvariant(name[0]) + name[1..];
            return (i == 0 ? $"{name} held at " : $"{name} at ") + c.Mhz.ToString(Inv) + " MHz";
        });
        return string.Join(", ", parts) + ".";
    }

    /// <summary>"Last drain: 2 days ago, at 268 W."</summary>
    internal static string DrainOf(LastDrain drain, long nowUnixS)
    {
        var at = drain.TotalMw is { } total ? ", at " + Whole(total) : string.Empty;
        return $"Last drain: {Format.Ago(drain.AtUnixS, nowUnixS)}{at}.";
    }

    private static string DrainTipOf(LastDrain drain) =>
        Format.LocalTime(drain.AtUnixS) + (drain.Sign switch
        {
            DrainSign.Sag => ": the battery's voltage sagged.",
            DrainSign.Discharging => ": the battery discharged.",
            _ => ".",
        });

    /// <summary>Details, "How the total is counted".</summary>
    internal static IReadOnlyList<string> CountedLinesOf(BudgetState state, DateTimeOffset? readAt)
    {
        var lines = new List<string>
        {
            "The total adds the CPU package, every GPU and the system reserve, and is set against the limit.",
        };
        if (state.Measured is { } m)
        {
            var when = readAt is { } at ? at.ToLocalTime().ToString("HH:mm", Inv) : Format.NotAvailable;
            lines.Add($"At {when}: CPU {Read(m.CpuMw)}, GPUs {Read(m.GpusMw)}, reserve {Read(m.ReserveMw)}, total {Read(m.TotalMw)}.");
            if (m.GpusAtLimit is { Count: > 0 } atLimit)
            {
                lines.Add(atLimit.Count == 1
                    ? "One GPU's draw is not read, so it is counted at its power limit."
                    : $"{atLimit.Count} GPUs' draws are not read, so they are counted at their power limits.");
            }

            if (m.GpusUnknown is { Count: > 0 }) lines.Add("A GPU's draw and its limit are not known, so there is no total.");
        }

        lines.Add((state.TotalDrawLimitMw, state.AdapterRatingMw) switch
        {
            ({ } own, { } rating) => $"The limit is the one set here, {Format.LimitWatts(own)}; the adapter's rating is {Format.LimitWatts(rating)}.",
            ({ } own, null) => $"The limit is the one set here, {Format.LimitWatts(own)}.",
            (null, { } rating) => $"The limit is the adapter's rating, {Format.LimitWatts(rating)}.",
            _ => "There is no limit until the adapter rating is stored.",
        });
        return lines;
    }

    private static string Read(long? milliwatts) => milliwatts is { } mw ? Format.Watts(mw) : "not read";

    /// <summary>Details, "The guard": at most five short lines, the service's numbers.</summary>
    internal static readonly IReadOnlyList<string> GuardFacts =
    [
        "On mains it watches the battery, after 60 s spent reading its resting voltage.",
        "On a sign of drain it steps the CPU down 200 MHz a second, never below 1000 MHz.",
        "After the sign ends it holds 60 s, then rises 100 MHz every 5 s.",
        "A sign that returns doubles the wait, up to 960 s; that is forgotten after 10 minutes.",
        "A hold ends at once on battery, on a gap in readings, during a measurement, or when switched off.",
    ];

    private IReadOnlyList<string> GuardLinesOf() =>
        _state?.Guard?.BatteryAside is { } aside ? [.. GuardFacts, AsideLineOf(aside)] : GuardFacts;

    /// <summary>The one thing the guard does to a GPU: said where it happened.</summary>
    internal static string AsideLineOf(BatteryAside aside) =>
        $"{Format.LocalTime(aside.AtUnixS)}: the drain went on with the CPU at its floor, so a raised GPU limit was set aside.";

    /// <summary>Details, "The reserve's measurement".</summary>
    internal static IReadOnlyList<string> ReserveLinesOf(BudgetState state)
    {
        var lines = new List<string>();
        switch (state.Reserve)
        {
            case null:
                lines.Add("Not stored. It is measured on battery in about a minute and a half, or entered by hand.");
                break;
            case { Origin: ReserveOrigin.Entered } entered:
                lines.Add($"Entered by hand {Format.LocalTime(entered.AtUnixS)}.");
                break;
            case { IdleMw: { } idle, LoadedMw: { } loaded } measured:
                lines.Add($"Measured {Format.LocalTime(measured.AtUnixS)}: {Format.Watts(idle)} idle, " +
                          $"{Format.Watts(loaded)} with every core busy; the higher is used.");
                break;
            case { } other:
                lines.Add($"Measured {Format.LocalTime(other.AtUnixS)}.");
                break;
        }

        if (state.Reserve is { GpuUncounted: true }) lines.Add("A GPU's draw was not read then, so the reserve is higher than it really is.");
        if (state.LastCalibration is { } last)
        {
            lines.Add($"Newest measurement, {Format.LocalTime(last.AtUnixS)}: {Format.WithStop(last.Text)}");
        }

        return lines;
    }

    /// <summary>The one line about the page as a whole: an older service, no connection, a failed read, a read under way.</summary>
    private string DescribeStatus()
    {
        if (_older || OlderState) return OlderService;
        if (_problem is { } problem) return problem;
        if (_client is null) return _state is not null ? NotConnectedOld : NotConnected;
        if (_reading && _state is null) return ReadingNow;
        return string.Empty;
    }
}
