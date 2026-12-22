using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App;

/// <summary>
/// Display formatting for wire values. A null always renders as "n/a": an unknown reading
/// must never look like a real zero.
/// </summary>
public static class Format
{
    public const string NotAvailable = "n/a";

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    public static string Scaled(long? raw, double divisor, string format, string unit) =>
        raw is null ? NotAvailable : (raw.Value / divisor).ToString(format, Inv) + " " + unit;

    public static string Watts(long? milliwatts) => Scaled(milliwatts, 1000.0, "0.0", "W");

    /// <summary>
    /// A power from milliwatts, exactly: up to three decimals and at least one ("175.0 W",
    /// and "0.001 W" for one milliwatt, which one decimal would show as zero).
    /// </summary>
    public static string WattsExact(long? milliwatts) => Scaled(milliwatts, 1000.0, "0.0##", "W");

    /// <summary>
    /// A power limit that is set rather than measured, from milliwatts: with no more digits than
    /// it has ("175 W", "175.5 W", "0.001 W").
    /// </summary>
    public static string LimitWatts(long? milliwatts) => Scaled(milliwatts, 1000.0, "0.###", "W");

    /// <summary>A current from milliamperes: up to three decimals and at least one ("12.434 A", "189.0 A").</summary>
    public static string Amperes(long? milliamperes) => Scaled(milliamperes, 1000.0, "0.0##", "A");

    public static string Celsius(long? millidegrees) => Scaled(millidegrees, 1000.0, "0.0", "°C");

    /// <summary>
    /// A temperature that is set rather than measured: whole degrees without a decimal
    /// ("87 °C"), anything else with one ("87.5 °C").
    /// </summary>
    public static string Degrees(long? millidegrees) => Scaled(millidegrees, 1000.0, "0.#", "°C");

    public static string Megahertz(long? kilohertz) => Scaled(kilohertz, 1000.0, "0", "MHz");

    /// <summary>
    /// What a clock is changed by, from kilohertz, in MHz with its sign: "+150 MHz", "-200 MHz";
    /// a value that is not whole MHz keeps its digits ("+150.5 MHz"). No change has its sign too,
    /// "+0 MHz", as other tuning programs show it: the window does not say "offset", and a clock of
    /// "0 MHz" would be one that stands still.
    /// </summary>
    public static string SignedMegahertz(long? kilohertz) =>
        kilohertz is not { } khz ? NotAvailable
        : ((decimal)khz / 1000m).ToString("+0.###;-0.###;+0", Inv) + " MHz";

    public static string Volts(long? microvolts) => Scaled(microvolts, 1_000_000.0, "0.000", "V");

    public static string Percent(long? percent) =>
        percent is null ? NotAvailable : percent.Value.ToString(Inv) + " %";

    public static string Mebibytes(long? bytes) => Scaled(bytes, 1024.0 * 1024.0, "0", "MiB");

    public static string Rpm(long? rpm) => rpm is null ? NotAvailable : rpm.Value.ToString(Inv) + " RPM";

    public static string Hex4(long? id) => id is null ? NotAvailable : id.Value.ToString("X4", Inv);

    public static string Text(string? value) => string.IsNullOrWhiteSpace(value) ? NotAvailable : value;

    /// <summary>
    /// A moment the service gives in Unix seconds, as this PC's local date and time. "n/a" when
    /// it is null or not a date the calendar can hold.
    /// </summary>
    public static string LocalTime(long? unixSeconds)
    {
        if (unixSeconds is not { } seconds) return NotAvailable;
        try
        {
            return DateTimeOffset.FromUnixTimeSeconds(seconds).ToLocalTime().ToString("yyyy-MM-dd HH:mm", Inv);
        }
        catch (ArgumentOutOfRangeException)
        {
            return NotAvailable;
        }
    }

    /// <summary>The local date of a moment the service gives in Unix seconds: "2025-11-10"; "n/a" as <see cref="LocalTime"/>.</summary>
    public static string LocalDate(long? unixSeconds)
    {
        var time = LocalTime(unixSeconds);
        return time.Length >= 10 && time != NotAvailable ? time[..10] : time;
    }

    /// <summary>
    /// How long ago a moment the service gives in Unix seconds was, rounded for people (the
    /// design's rule 7): "just now", "5 minutes ago", "2 hours ago", "yesterday", "3 days ago".
    /// The date and time go in a tooltip (<see cref="LocalTime"/>). A moment ahead of
    /// <paramref name="nowUnixSeconds"/> (a clock set back) counts as just now. Empty when there
    /// is no moment.
    /// </summary>
    public static string Ago(long? unixSeconds, long nowUnixSeconds)
    {
        if (unixSeconds is not { } then) return string.Empty;
        var seconds = Math.Max(0, nowUnixSeconds - then);
        if (seconds < 60) return "just now";
        var minutes = seconds / 60;
        if (minutes < 60) return minutes == 1 ? "1 minute ago" : minutes.ToString(Inv) + " minutes ago";
        var hours = minutes / 60;
        if (hours < 24) return hours == 1 ? "1 hour ago" : hours.ToString(Inv) + " hours ago";
        var days = hours / 24;
        return days == 1 ? "yesterday" : days.ToString(Inv) + " days ago";
    }

    /// <summary>
    /// A message of the service as a sentence of its own: the service writes them without a
    /// capital or a full stop, so that they can follow a colon.
    /// </summary>
    public static string Sentence(string? message)
    {
        var text = WithStop(message);
        return char.IsLower(text[0]) ? char.ToUpperInvariant(text[0]) + text[1..] : text;
    }

    /// <summary>
    /// A message of the service with a full stop at its end and its first letter left as it
    /// is, to follow a colon. A message that is missing says so; the result is never empty.
    /// </summary>
    public static string WithStop(string? message)
    {
        var text = (message ?? string.Empty).Trim();
        if (text.Length == 0) return "the service gave no reason.";
        return text[^1] is '.' or '!' or '?' ? text : text + ".";
    }

    public static string Pci(PciIds? pci)
    {
        if (pci is null) return NotAvailable;
        var text = $"{Hex4(pci.VendorId)}:{Hex4(pci.DeviceId)}";
        if (pci.SubsystemVendorId is not null || pci.SubsystemDeviceId is not null)
            text += $"  subsystem {Hex4(pci.SubsystemVendorId)}:{Hex4(pci.SubsystemDeviceId)}";
        if (pci.RevisionId is not null) text += $"  rev {pci.RevisionId.Value.ToString("X2", Inv)}";
        return text;
    }

    public static string Vendor(GpuVendor vendor) => vendor switch
    {
        GpuVendor.Nvidia => "NVIDIA",
        GpuVendor.Amd => "AMD",
        GpuVendor.Intel => "Intel",
        _ => "Other",
    };

    public static string State(CapabilityState state) => state switch
    {
        CapabilityState.Available => "Available",
        CapabilityState.ReadOnly => "Read-only",
        CapabilityState.Unavailable => "Unavailable",
        _ => "Unverified",
    };

    /// <summary>Splits an enum member name into words: "PowerBrake" becomes "Power brake".</summary>
    public static string Words(string pascal)
    {
        var sb = new System.Text.StringBuilder(pascal.Length + 4);
        for (var i = 0; i < pascal.Length; i++)
        {
            var c = pascal[i];
            if (i > 0 && char.IsUpper(c)) sb.Append(' ').Append(char.ToLowerInvariant(c));
            else sb.Append(c);
        }
        return sb.ToString();
    }

    /// <summary>A limiter reason as shown to people.</summary>
    public static string Limiter(LimiterReason reason) => reason switch
    {
        LimiterReason.VoltageReliability => "Voltage reliability limit (full boost)",
        LimiterReason.BoardLimit => "Board limit",
        _ => Words(reason.ToString()),
    };
}
