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

    public static string Celsius(long? millidegrees) => Scaled(millidegrees, 1000.0, "0.0", "°C");

    public static string Megahertz(long? kilohertz) => Scaled(kilohertz, 1000.0, "0", "MHz");

    public static string Volts(long? microvolts) => Scaled(microvolts, 1_000_000.0, "0.000", "V");

    public static string Percent(long? percent) =>
        percent is null ? NotAvailable : percent.Value.ToString(Inv) + " %";

    public static string Mebibytes(long? bytes) => Scaled(bytes, 1024.0 * 1024.0, "0", "MiB");

    public static string Rpm(long? rpm) => rpm is null ? NotAvailable : rpm.Value.ToString(Inv) + " RPM";

    public static string Hex4(long? id) => id is null ? NotAvailable : id.Value.ToString("X4", Inv);

    public static string Text(string? value) => string.IsNullOrWhiteSpace(value) ? NotAvailable : value;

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

    public static string Modification(ExternalModification m)
    {
        var kind = m.Kind switch
        {
            ModificationKind.RomOverridePresent => "A VBIOS/ROM override is present",
            ModificationKind.OtherToolState => "Another tuning tool has left settings applied",
            ModificationKind.ValueDiffersFromDefault => "A current value differs from the reported default",
            _ => "Other modification",
        };
        return $"{kind}: {m.Description} (evidence: {m.Evidence})";
    }
}
