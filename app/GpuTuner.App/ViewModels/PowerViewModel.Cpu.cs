using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The Power card's CPU lines: the CPU package's draw from the system sample, and the sum of
/// it and the selected GPU's draw. Both only report; the sum is two readings added together and
/// says nothing about the adapter.
/// </summary>
public sealed partial class PowerViewModel
{
    /// <summary>What the service has said about the CPU package's draw on this machine.</summary>
    private enum CpuMeter
    {
        /// <summary>No session has been read yet.</summary>
        Unknown,

        /// <summary>The machine gives the reading: each sample has it, or "n/a" for that moment.</summary>
        Readable,

        /// <summary>The capability is unavailable here; the reason, if any, is in <see cref="_cpuReason"/>.</summary>
        Unavailable,

        /// <summary>The service does not list the capability at all: it is older than this window.</summary>
        NotListed,
    }

    private CpuMeter _cpuMeter;
    private string? _cpuReason;
    private long? _cpuPowerMw;
    private string _cpuLine = Format.NotAvailable;
    private bool _cpuLineIsQuiet;
    private string _combinedLine = string.Empty;

    /// <summary>
    /// The CPU package's draw in watts with one decimal; "n/a" for a sample without it; or, where
    /// the machine or the service gives no such reading, a quiet sentence that says so.
    /// </summary>
    public string CpuLine { get => _cpuLine; private set => Set(ref _cpuLine, value); }

    /// <summary>True when <see cref="CpuLine"/> says there is no reading here rather than showing one.</summary>
    public bool CpuLineIsQuiet { get => _cpuLineIsQuiet; private set => Set(ref _cpuLineIsQuiet, value); }

    /// <summary>"CPU and GPU together": the two draws added up; empty unless both are known.</summary>
    public string CombinedLine
    {
        get => _combinedLine;
        private set
        {
            if (!Set(ref _combinedLine, value)) return;
            Raise(nameof(HasCombined));
        }
    }

    public bool HasCombined => _combinedLine.Length > 0;

    /// <summary>True when the service gives the CPU package's draw on this machine (each sample has it, or not for that moment).</summary>
    internal bool CpuReadable => _cpuMeter == CpuMeter.Readable;

    private void ResetCpu()
    {
        _cpuMeter = CpuMeter.Unknown;
        _cpuReason = null;
        _cpuPowerMw = null;
        UpdateCpu();
    }

    /// <summary>
    /// Takes the state of <c>cpu_power</c> from the system capabilities. Only <c>unavailable</c>
    /// hides the number: a service that lists it in any other state gives it in its samples.
    /// </summary>
    private void ApplyCpuCapability(IReadOnlyList<Capability>? capabilities)
    {
        var cpu = capabilities?.FirstOrDefault(c => c.Id == CapabilityId.CpuPower);
        _cpuMeter = cpu is null ? CpuMeter.NotListed
            : cpu.State == CapabilityState.Unavailable ? CpuMeter.Unavailable
            : CpuMeter.Readable;
        _cpuReason = string.IsNullOrWhiteSpace(cpu?.Reason) ? null : cpu.Reason.Trim();
        UpdateCpu();
    }

    private void ShowCpuSample(SystemSample? sample)
    {
        _cpuPowerMw = sample?.CpuPackagePowerMw;
        UpdateCpu();
    }

    private void UpdateCpu()
    {
        switch (_cpuMeter)
        {
            case CpuMeter.Unavailable:
                CpuLine = "Not available on this machine" +
                          (_cpuReason is null ? "." : " (" + _cpuReason.TrimEnd('.') + ").");
                CpuLineIsQuiet = true;
                break;
            case CpuMeter.NotListed:
                CpuLine = "Not reported: the installed service is older than this window.";
                CpuLineIsQuiet = true;
                break;
            default:
                CpuLine = Format.Watts(_cpuMeter == CpuMeter.Readable ? _cpuPowerMw : null);
                CpuLineIsQuiet = false;
                break;
        }

        CombinedLine = _cpuMeter == CpuMeter.Readable && _cpuPowerMw is { } cpu && _gpuPowerMw is { } gpu
            ? $"CPU and GPU together: {Format.Watts(cpu + gpu)} (the CPU package's {Format.Watts(cpu)} " +
              $"plus the selected GPU's {Format.Watts(gpu)})."
            : string.Empty;
    }
}
