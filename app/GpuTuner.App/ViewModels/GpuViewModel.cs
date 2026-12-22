using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>Everything the dashboard shows for one GPU. Read-only: it issues no commands.</summary>
public sealed partial class GpuViewModel : ObservableObject
{
    private bool _baselineUntrusted;
    private bool _baselineUnreadable;
    private bool _isStale;
    private string _baselineLine = BaselineNotLoaded;
    private IReadOnlyList<string> _baselineFindings = [];
    private bool _hasModifications;
    private string _sampleNote = "Waiting for the first sample.";
    private GpuState _state = GpuState.Awake;
    private string _keptAwakeText = string.Empty;

    public GpuViewModel(SystemGpu gpu)
    {
        var id = gpu.Identity;
        Id = id.Id;
        Versions = new TestVersions(id.Driver?.Version, id.VbiosVersion);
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
        Missing = (gpu.Capabilities ?? [])
            .Where(c => c.State == CapabilityState.Unavailable && c.Id != CapabilityId.PowerCeilingOverride)
            .Select(c => new MissingRow(ReadingName(c), c.Reason ?? string.Empty))
            .ToList();
        HasUnverified = Capabilities.Any(c => c.IsUnverified);
        UnverifiedNotice = HasUnverified
            ? "Not confirmed on this machine: " +
              string.Join(", ", (gpu.Capabilities ?? []).Where(c => c.State == CapabilityState.Unverified).Select(ReadingName)) +
              ". These stay disabled; do not rely on their readings."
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

    /// <summary>
    /// A capability's name as "About this GPU" says it, in a person's words where the list's
    /// own are short for something ("Temp memory").
    /// </summary>
    internal static string ReadingName(Capability capability) => capability.Id switch
    {
        CapabilityId.TempCore => "Core temperature",
        CapabilityId.TempHotspot => "Hotspot temperature",
        CapabilityId.TempMemory => "Memory temperature",
        CapabilityId.VfCurve => "Voltage and frequency curve",
        _ => CapabilityName(capability),
    };

    public string Id { get; }

    /// <summary>The versions a stability test's pass counts on, as the service gives them.</summary>
    internal TestVersions Versions { get; }

    public string Name { get; }
    public string Vendor { get; }
    public string Vbios { get; }
    public string Driver { get; }
    public string Pci { get; }
    public string Backend { get; }
    /// <summary>Every capability the service lists. The window shows only <see cref="Missing"/>; the report has them all.</summary>
    public IReadOnlyList<CapabilityRow> Capabilities { get; }

    /// <summary>
    /// What this GPU does not give, each with the service's reason: the capabilities that are
    /// unavailable. One that works is not listed (its reading or its control is what shows
    /// it), and neither is the power-ceiling override, which has a page of its own that says
    /// what it can do here.
    /// </summary>
    public IReadOnlyList<MissingRow> Missing { get; }

    public bool HasMissing => Missing.Count > 0;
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

    // The baseline's one line, in each of its states.
    public const string BaselineNotLoaded = "Not read yet.";
    public const string BaselineNone = "No baseline recorded yet.";
    public const string BaselineNotRead = "The baseline could not be read.";
    public const string BaselineNotFactory = "Not at factory state.";
    public const string BaselineChanged = "Changes were found when the baseline was recorded.";
    public const string BaselineFactory = "At factory state when first seen.";

    /// <summary>True when the service says the baseline cannot be trusted as factory state.</summary>
    public bool BaselineUntrusted { get => _baselineUntrusted; private set => Set(ref _baselineUntrusted, value); }

    /// <summary>
    /// The baseline in one line: one of the constants above. It is said once: the reason is in
    /// <see cref="BaselineFindings"/>, and what it means for "reset to default" is the Limits
    /// page's to say where that is offered.
    /// </summary>
    public string BaselineLine { get => _baselineLine; private set => Set(ref _baselineLine, value); }

    /// <summary>
    /// Why: one line for each thing the service found, in its words, without the kind it files
    /// the finding under and without the evidence (value names, paths). Both are in the
    /// compatibility report. For a baseline that could not be read, the error.
    /// </summary>
    public IReadOnlyList<string> BaselineFindings
    {
        get => _baselineFindings;
        private set
        {
            if (!Set(ref _baselineFindings, value)) return;
            Raise(nameof(HasBaselineFindings));
        }
    }

    public bool HasBaselineFindings => _baselineFindings.Count > 0;

    /// <summary>True when the baseline could not be loaded at all (distinct from untrusted).</summary>
    public bool BaselineUnreadable { get => _baselineUnreadable; private set => Set(ref _baselineUnreadable, value); }

    /// <summary>True when the service lists modifications with the baseline, trusted or not.</summary>
    public bool HasModifications { get => _hasModifications; private set => Set(ref _hasModifications, value); }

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

    /// <summary>The latest sample as it came, null until one has; the questions before a reload of the graphics driver name its utilisation.</summary>
    public TelemetrySample? LatestSample { get; private set; }

    /// <summary>
    /// Temperature limit in the latest sample; null when the GPU reports none. The Tuning card
    /// watches it, and shows it where the service gives no value for the control itself.
    /// </summary>
    public long? TempLimitMc { get; private set; }

    public string SampleNote { get => _sampleNote; private set => Set(ref _sampleNote, value); }

    public override string ToString() => Name;
}
