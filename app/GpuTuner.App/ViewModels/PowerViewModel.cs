using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The dashboard's Power card: battery state, battery assist, the CPU package's draw and the
/// selected GPU's share of the stored adapter rating. It only detects and reports; no CPU or
/// GPU limit is changed. Every member must be used on the UI thread. The rating itself (its
/// box, Save and Clear) is kept here, in PowerViewModel.Rating.cs, and shown on the "Adapter
/// budget" page; the card's line of the budget is the page's. The CPU lines are in
/// PowerViewModel.Cpu.cs.
/// </summary>
public sealed partial class PowerViewModel : ObservableObject
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    private string _batteryLine = Format.NotAvailable;
    private bool _isBatteryAssist;
    private bool _hasVoltage;
    private string _assistState = "Battery assist: " + Format.NotAvailable;
    private string _assistDetail = string.Empty;
    private string _assistShare = string.Empty;
    private string _staleNote = string.Empty;
    private string _unavailableNote = string.Empty;
    private long _knownSamples;
    private long _assistSamples;
    private bool _historySeeded;
    private long? _gpuPowerMw;
    private GpuState _gpuState = GpuState.Awake;

    public PowerViewModel() => Reset();

    /// <summary>Percent, mains or battery, and the charge or discharge rate; "n/a" where unknown.</summary>
    public string BatteryLine { get => _batteryLine; private set => Set(ref _batteryLine, value); }

    /// <summary>The quiet line under the battery's, while its voltage is shown. It judges nothing.</summary>
    public const string VoltageNote =
        "Some laptops let the battery help on mains without reporting a discharge; the sign is then a " +
        "voltage that drops within seconds as the load rises.";

    /// <summary>True while the latest sample carries the battery's voltage.</summary>
    public bool HasVoltage { get => _hasVoltage; private set => Set(ref _hasVoltage, value); }

    public string VoltageNoteText => VoltageNote;

    /// <summary>True only when the service reports on AC and discharging. Unknown is not true.</summary>
    public bool IsBatteryAssist
    {
        get => _isBatteryAssist;
        private set
        {
            if (!Set(ref _isBatteryAssist, value)) return;
            Raise(nameof(IsNotBatteryAssist));
        }
    }

    public bool IsNotBatteryAssist => !_isBatteryAssist;

    /// <summary>The quiet line shown while not in battery assist ("no" or "n/a").</summary>
    public string AssistState { get => _assistState; private set => Set(ref _assistState, value); }

    /// <summary>Second line of the amber banner.</summary>
    public string AssistDetail { get => _assistDetail; private set => Set(ref _assistDetail, value); }

    public string AssistShare { get => _assistShare; private set => Set(ref _assistShare, value); }

    public string StaleNote
    {
        get => _staleNote;
        private set
        {
            if (!Set(ref _staleNote, value)) return;
            Raise(nameof(HasStaleNote));
        }
    }

    public bool HasStaleNote => _staleNote.Length > 0;

    /// <summary>Why battery readings or the adapter budget are unavailable here, when they are.</summary>
    public string UnavailableNote
    {
        get => _unavailableNote;
        private set
        {
            if (!Set(ref _unavailableNote, value)) return;
            Raise(nameof(HasUnavailableNote));
        }
    }

    public bool HasUnavailableNote => _unavailableNote.Length > 0;

    /// <summary>The latest system sample as it came; null until one has. Overview rounds its numbers for people.</summary>
    internal SystemSample? Sample { get; private set; }

    /// <summary>Back to "nothing known": used when a session starts and when the service is lost.</summary>
    public void Reset()
    {
        Sample = null;
        Raise(nameof(Sample));
        _client = null;
        _knownSamples = 0;
        _assistSamples = 0;
        _historySeeded = false;
        _budgetSupported = false;
        BatteryLine = Format.NotAvailable;
        HasVoltage = false;
        IsBatteryAssist = false;
        AssistState = "Battery assist: " + Format.NotAvailable;
        AssistDetail = string.Empty;
        StaleNote = string.Empty;
        UnavailableNote = string.Empty;
        RatingMessage = string.Empty;
        UpdateShare();
        ResetCpu();
        ApplySettings(null);
    }

    /// <summary>
    /// Reads the system capabilities (battery readings, adapter rating, the CPU package's draw);
    /// a service that reports none of them is taken at its word.
    /// </summary>
    public void ApplyCapabilities(IReadOnlyList<Capability>? capabilities)
    {
        var notes = new List<string>();
        var battery = capabilities?.FirstOrDefault(c => c.Id == CapabilityId.BatteryTelemetry);
        var budget = capabilities?.FirstOrDefault(c => c.Id == CapabilityId.AdapterBudget);
        if (battery is null) notes.Add("This service does not report battery readings.");
        else if (!battery.IsReadable) notes.Add("Battery readings: " + Describe(battery));

        if (budget is null) notes.Add("This service does not support an adapter rating.");
        else if (budget.State == CapabilityState.Unavailable) notes.Add("Adapter rating: " + Describe(budget));

        _budgetSupported = budget is not null && budget.State != CapabilityState.Unavailable;
        UnavailableNote = string.Join(" ", notes);
        UpdateRating();
        ApplyCpuCapability(capabilities);
    }

    private static string Describe(Capability capability) =>
        Format.State(capability.State).ToLowerInvariant() +
        (string.IsNullOrWhiteSpace(capability.Reason) ? "." : " (" + capability.Reason + ").");

    /// <summary>
    /// Seeds the battery-assist share from the service's stored history. Null means the history
    /// could not be read: the share then counts only readings since this window connected.
    /// </summary>
    public void SeedHistory(BatteryAssistStats? stats)
    {
        _historySeeded = stats is not null;
        _knownSamples = Math.Max(stats?.Samples ?? 0, 0);
        _assistSamples = Math.Clamp(stats?.AssistSamples ?? 0, 0, _knownSamples);
        UpdateShare();
    }

    /// <summary>Shows the latest sample without counting it (it is already in the seeded history).</summary>
    public void ShowSample(SystemSample? sample)
    {
        Sample = sample;
        Raise(nameof(Sample));
        StaleNote = string.Empty;
        BatteryLine = DescribeBattery(sample) + Voltage(sample?.BatteryVoltageMv);
        HasVoltage = sample?.BatteryVoltageMv is not null;
        ShowCpuSample(sample);
        IsBatteryAssist = sample?.BatteryAssist == true;
        AssistState = "Battery assist: " + sample?.BatteryAssist switch
        {
            true => "yes",
            false => "no",
            null => Format.NotAvailable,
        };
        AssistDetail = sample?.BatteryAssist == true
            ? "The system is drawing more than the adapter supplies, and the battery is covering " +
              "the difference (" + Rate(sample.BatteryRateMw) + ")."
            : string.Empty;
    }

    /// <summary>
    /// A pushed sample: shown, and counted toward the share when its state is known. An event
    /// without a sample says nothing: what is shown stays.
    /// </summary>
    public void ApplyEvent(SystemSample? sample)
    {
        if (sample is null) return;
        ShowSample(sample);
        if (sample.BatteryAssist is not { } assist) return;
        _knownSamples++;
        if (assist) _assistSamples++;
        UpdateShare();
    }

    public void MarkStale() =>
        StaleNote = "No readings are arriving from the service. The values shown are stale.";

    /// <summary>
    /// The selected GPU's latest draw, or null when it reports none; <paramref name="state"/> is
    /// its state in the same sample. A GPU that is not awake was not read: its draw is absent,
    /// never zero, and no sum counts it.
    /// </summary>
    public void SetGpuPower(long? powerMw, GpuState state = GpuState.Awake)
    {
        _gpuState = state;
        _gpuPowerMw = state == GpuState.Awake ? powerMw : null;
        UpdateGpuShare();
        UpdateCpu();
    }

    /// <summary>The battery's voltage after its line ("16.255 V"); nothing where the sample has none.</summary>
    private static string Voltage(long? millivolts) =>
        millivolts is { } mv ? ", " + (mv / 1000m).ToString("0.000", Inv) + " V" : string.Empty;

    private static string Rate(long? rateMw) =>
        // The lowest long has no positive of its own: it is taken as the highest.
        rateMw is null ? "rate " + Format.NotAvailable : Format.Watts(Math.Abs(Math.Max(rateMw.Value, -long.MaxValue)));

    private static string DescribeBattery(SystemSample? s)
    {
        if (s is null) return Format.NotAvailable;
        var source = s.OnAc switch
        {
            true => "on AC",
            false => "on battery",
            null => "power source " + Format.NotAvailable,
        };
        if (s.BatteryPresent == false) return "No battery reported, " + source;

        var flow = s.Charging == true ? "charging at " + Rate(s.BatteryRateMw)
            : s.Discharging == true ? "discharging at " + Rate(s.BatteryRateMw)
            : s.Charging == false && s.Discharging == false ? "not charging or discharging"
            : "charge state " + Format.NotAvailable;
        return $"{Format.Percent(s.BatteryPercent)}, {source}, {flow}";
    }

    private void UpdateShare()
    {
        var scope = _historySeeded
            ? "the service's stored history plus everything since this window connected"
            : "since this window connected";
        AssistShare = _knownSamples <= 0
            ? $"Share of readings in battery assist: {Format.NotAvailable} (no reading with a known state yet)."
            : "In battery assist for " +
              (100.0 * _assistSamples / _knownSamples).ToString("0.0", Inv) + " % of " +
              _knownSamples.ToString("N0", Inv) + " readings (" + scope + ").";
    }
}
