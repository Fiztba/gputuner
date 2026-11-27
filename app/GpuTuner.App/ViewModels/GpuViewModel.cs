using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>Everything the dashboard shows for one GPU. Read-only: it issues no commands.</summary>
public sealed partial class GpuViewModel : ObservableObject
{
    private bool _baselineUntrusted;
    private bool _baselineUnreadable;
    private bool _isStale;
    private string _baselineSummary = "Baseline: not loaded yet.";
    private IReadOnlyList<string> _modifications = [];
    private string _sampleNote = "Waiting for the first sample.";
    private GpuState _state = GpuState.Awake;
    private string _keptAwakeText = string.Empty;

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
        Capabilities = (gpu.Capabilities ?? [])
            .Select(c => new CapabilityRow(
                CapabilityName(c),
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

    /// <summary>
    /// A capability's name as the list shows it: a known one in words ("Power draw"); one this
    /// version does not know by the service's own wire name, as it came.
    /// </summary>
    internal static string CapabilityName(Capability capability) =>
        capability.Id == CapabilityId.Other ? capability.WireId : Format.Words(capability.Id.ToString());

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
    public bool BaselineUntrusted
    {
        get => _baselineUntrusted;
        private set
        {
            if (!Set(ref _baselineUntrusted, value)) return;
            Raise(nameof(ShowBaselineNotice));
            Raise(nameof(BaselineHeading));
        }
    }

    public string BaselineSummary { get => _baselineSummary; private set => Set(ref _baselineSummary, value); }

    public IReadOnlyList<string> Modifications
    {
        get => _modifications;
        private set
        {
            if (!Set(ref _modifications, value)) return;
            Raise(nameof(HasModifications));
            Raise(nameof(ShowBaselineNotice));
            Raise(nameof(BaselineHeading));
        }
    }

    /// <summary>True when the baseline could not be loaded at all (distinct from untrusted).</summary>
    public bool BaselineUnreadable
    {
        get => _baselineUnreadable;
        private set
        {
            if (!Set(ref _baselineUnreadable, value)) return;
            Raise(nameof(ShowBaselineNotice));
            Raise(nameof(BaselineHeading));
        }
    }

    public bool HasModifications => _modifications.Count > 0;

    /// <summary>The caution card shows for an untrusted or unreadable baseline, or any modification.</summary>
    public bool ShowBaselineNotice => _baselineUntrusted || _baselineUnreadable || HasModifications;

    public string BaselineHeading =>
        _baselineUnreadable ? "The baseline could not be read"
        : _baselineUntrusted ? "This machine is not at factory state"
        : "Modifications were recorded with the baseline";

    /// <summary>True when telemetry events have stopped arriving while the pipe stays open.</summary>
    public bool IsStale { get => _isStale; private set => Set(ref _isStale, value); }

    /// <summary>
    /// Must be called on the UI thread. Flags the tiles' readings as stale; for a GPU whose newest
    /// sample was not awake, which shows no readings, it says that what is said of it is from the
    /// last sample, and calls nothing stale.
    /// </summary>
    public void MarkStale()
    {
        IsStale = true;
        SampleNote = IsLeftAlone
            ? StaleLeftAloneNote
            : "No readings are arriving from the service. The values shown are stale.";
    }

    /// <summary>The state of the GPU in the newest sample; awake until one has come, and from an older service.</summary>
    public GpuState State
    {
        get => _state;
        private set
        {
            if (!Set(ref _state, value)) return;
            Raise(nameof(IsLeftAlone));
            Raise(nameof(ShowsReadings));
            Raise(nameof(StateText));
        }
    }

    /// <summary>True when the newest sample is not awake: it has no readings, and the page says why instead.</summary>
    public bool IsLeftAlone => _state != GpuState.Awake;

    /// <summary>True when the tiles are shown: the newest sample is awake, or none has come.</summary>
    public bool ShowsReadings => !IsLeftAlone;

    /// <summary>What is shown in place of the readings while <see cref="IsLeftAlone"/>; empty otherwise.</summary>
    public string StateText => StateTextOf(_state);

    /// <summary>The quiet line beside the readings, when the GPU is awake only because of GPUTuner's own work.</summary>
    public string KeptAwakeText
    {
        get => _keptAwakeText;
        private set
        {
            if (!Set(ref _keptAwakeText, value)) return;
            Raise(nameof(HasKeptAwakeText));
        }
    }

    public bool HasKeptAwakeText => _keptAwakeText.Length > 0;

    /// <summary>Power draw in the latest sample; null when the GPU reports none, and when it was not read.</summary>
    public long? PowerMw { get; private set; }

    /// <summary>The latest sample as it came, null until one has; the page beyond factory limits names its utilisation.</summary>
    public TelemetrySample? LatestSample { get; private set; }

    /// <summary>
    /// Temperature limit in the latest sample; null when the GPU reports none. The Tuning card
    /// watches it, and shows it where the service gives no value for the control itself.
    /// </summary>
    public long? TempLimitMc { get; private set; }

    public string SampleNote { get => _sampleNote; private set => Set(ref _sampleNote, value); }

    public override string ToString() => Name;
}
