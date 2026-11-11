using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>Everything the dashboard shows for one GPU. Read-only: it issues no commands.</summary>
public sealed partial class GpuViewModel : ObservableObject
{
    private bool _baselineUntrusted;
    private string _baselineSummary = "Baseline: not loaded yet.";
    private IReadOnlyList<string> _modifications = [];
    private string _gpuTempLimit = Format.NotAvailable;
    private string _sampleNote = "Waiting for the first sample.";

    public GpuViewModel(SystemGpu gpu)
    {
        var id = gpu.Identity;
        Id = id.Id;
        Name = id.Name;
        Vendor = Format.Vendor(id.Vendor);
        Vbios = Format.Text(id.VbiosVersion);
        Driver = id.Driver is null
            ? Format.NotAvailable
            : Format.Text(string.Join("  ", new[] { id.Driver.Version, id.Driver.Branch, id.Driver.Date }
                .Where(s => !string.IsNullOrWhiteSpace(s))));
        Pci = Format.Pci(id.Pci);
        Backend = Format.Text(gpu.Backend);
        Capabilities = gpu.Capabilities
            .Select(c => new CapabilityRow(
                Format.Words(c.Id.ToString()),
                Format.State(c.State),
                c.Reason ?? string.Empty,
                c.State == CapabilityState.Unverified))
            .ToList();
        HasUnverified = Capabilities.Any(c => c.IsUnverified);
        UnverifiedNotice = HasUnverified
            ? "Unverified hardware: " +
              string.Join(", ", Capabilities.Where(c => c.IsUnverified).Select(c => c.Name)) +
              " could not be confirmed on this machine. Those features stay disabled and their " +
              "readings should not be relied on."
            : string.Empty;
        Tiles =
        [
            Power, CoreTemp, HotspotTemp, MemoryTemp, Clocks, Voltage, Utilisation, MemoryUse, Fans,
            Limiters,
        ];
    }

    public string Id { get; }
    public string Name { get; }
    public string Vendor { get; }
    public string Vbios { get; }
    public string Driver { get; }
    public string Pci { get; }
    public string Backend { get; }
    public IReadOnlyList<CapabilityRow> Capabilities { get; }
    public bool HasUnverified { get; }
    public string UnverifiedNotice { get; }
    public IReadOnlyList<TileViewModel> Tiles { get; }

    public TileViewModel Power { get; } = new("Power");
    public TileViewModel CoreTemp { get; } = new("Core temperature");
    public TileViewModel HotspotTemp { get; } = new("Hotspot temperature");
    public TileViewModel MemoryTemp { get; } = new("Memory temperature");
    public TileViewModel Clocks { get; } = new("Clocks");
    public TileViewModel Voltage { get; } = new("Core voltage");
    public TileViewModel Utilisation { get; } = new("Utilisation");
    public TileViewModel MemoryUse { get; } = new("Memory use");
    public TileViewModel Fans { get; } = new("Fans");
    public TileViewModel Limiters { get; } = new("Limiter reasons");

    /// <summary>True when the service says the baseline cannot be trusted as factory state.</summary>
    public bool BaselineUntrusted { get => _baselineUntrusted; private set => Set(ref _baselineUntrusted, value); }

    public string BaselineSummary { get => _baselineSummary; private set => Set(ref _baselineSummary, value); }

    public IReadOnlyList<string> Modifications { get => _modifications; private set => Set(ref _modifications, value); }

    public string GpuTempLimit { get => _gpuTempLimit; private set => Set(ref _gpuTempLimit, value); }

    public string SampleNote { get => _sampleNote; private set => Set(ref _sampleNote, value); }

    public override string ToString() => Name;
}
