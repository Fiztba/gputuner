using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App;

/// <summary>
/// Identifies "this hardware" for the safety warning, from what the service reports.
/// The window never probes hardware itself.
/// </summary>
public static class HardwareKey
{
    /// <summary>Stored when the warning is acknowledged while the hardware is unidentified.</summary>
    public const string Unknown = "unknown";

    public static string From(SystemInfo system)
    {
        var gpus = (system.Gpus ?? [])
            .Select(g => g.Identity)
            .Select(i => i.Pci is { } p
                ? string.Create(CultureInfo.InvariantCulture,
                    $"{p.VendorId:x4}:{p.DeviceId:x4}:{p.SubsystemVendorId ?? 0:x4}:{p.SubsystemDeviceId ?? 0:x4}")
                : i.Name)
            .OrderBy(s => s, StringComparer.Ordinal);
        return string.Join('|',
            new[] { system.Machine?.Manufacturer ?? "", system.Machine?.Model ?? "" }.Concat(gpus));
    }

    /// <summary>Asks the service; null when it is not running or does not answer in time.</summary>
    public static async Task<string?> TryQueryAsync()
    {
        try
        {
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(3));
            var connect = await ServiceClient.ConnectAsync(cancellationToken: cts.Token);
            if (connect.Client is not { } client) return null;
            await using (client)
            {
                await client.HelloAsync("window", cts.Token);
                return From(await client.GetSystemAsync(cts.Token));
            }
        }
        catch (Exception)
        {
            return null;
        }
    }
}
