using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Globalization;
using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One reading on Overview: its label, the number rounded for people, and one caption.</summary>
public sealed class ReadingViewModel : ObservableObject
{
    private string _value = string.Empty;
    private string _caption = string.Empty;
    private bool _isShown;

    public ReadingViewModel(string label) => Label = label;

    public string Label { get; }

    public string Value { get => _value; private set => Set(ref _value, value); }

    public string Caption { get => _caption; private set => Set(ref _caption, value); }

    /// <summary>False while there is no such reading: the tile is left out rather than showing "n/a".</summary>
    public bool IsShown { get => _isShown; private set => Set(ref _isShown, value); }

    internal void Show(string? value, string caption = "")
    {
        IsShown = value is not null;
        Value = value ?? string.Empty;
        Caption = value is null ? string.Empty : caption;
    }
}

/// <summary>
/// One "needs attention" bar on Overview: one line, in one of the state looks, with the page
/// where it is dealt with when there is one.
/// </summary>
public sealed record AttentionBar(StateKind Kind, string Title, string Message, int? Page = null, string ActionText = "")
{
    /// <summary>The bar's button. One word: the bar's title already says what it opens.</summary>
    public const string OpenLabel = "Open";

    public bool HasAction => Page is not null;

    public string ActionLabel => OpenLabel;

    /// <summary>What a screen reader calls the bar's button.</summary>
    public string ActionName => "Open " + ActionText;
}

/// <summary>
/// The Overview page: what the selected GPU and the machine are doing now. The GPU's name and
/// one state word; the live readings as tiles; the power source and battery; and at most three
/// bars of what needs attention, the most serious first. Everything else that the dashboard
/// showed is in the page's Details, bound straight to the cards that hold it. It reads what
/// the other view models already know and changes nothing.
/// </summary>
public sealed class OverviewViewModel : ObservableObject
{
    // The state word's vocabulary: one or two words each, decided in this order (StateOf).
    public const string NoReadings = "No readings";
    public const string NeedsAttention = "Needs attention";
    public const string SwitchedOff = "Switched off";
    public const string Resting = "Resting";
    public const string UnknownState = "Unknown state";
    public const string CeilingRaised = "Ceiling raised";
    public const string RemovalPending = "Removal pending";
    public const string OnTrial = "On trial";
    public const string LimitsApplied = "Limits applied";
    public const string NotTuned = "Not tuned";

    // The one sentence a state that needs its reason has under the name.
    public const string NoSampleReason = "The service has sent no reading of this GPU yet.";
    public const string StaleReason = "No new readings are arriving from the service.";
    public const string SwitchedOffReason = "Windows has switched it off while nothing uses it.";
    public const string RestingReason = "Nothing is using it, so GPUTuner leaves it alone and Windows may switch it off.";
    public const string UnknownStateReason = "The service reports a state of this GPU that this window does not know.";

    /// <summary>The most bars the page shows at once.</summary>
    public const int MostBars = 3;

    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    private readonly MainViewModel _window;
    private GpuViewModel? _gpu;
    private string _gpuName = string.Empty;
    private string _stateWord = string.Empty;
    private StateKind _stateKind = StateKind.Information;
    private string _stateReason = string.Empty;
    private bool _showsReadings;
    private bool _updating;

    internal OverviewViewModel(MainViewModel window)
    {
        _window = window;
        window.PropertyChanged += OnWindowChanged;
        foreach (var card in new ObservableObject[]
                 {
                     window.PowerCard, window.TuningCard, window.OverrideCard, window.BudgetCard,
                 })
        {
            card.PropertyChanged += OnSomethingChanged;
        }

        window.TuningCard.Profiles.CollectionChanged += OnProfilesChanged;
        Update();
    }

    public string GpuName { get => _gpuName; private set => Set(ref _gpuName, value); }

    /// <summary>The state word (<see cref="StateOf"/>).</summary>
    public string StateWord { get => _stateWord; private set => Set(ref _stateWord, value); }

    public StateKind StateKind { get => _stateKind; private set => Set(ref _stateKind, value); }

    /// <summary>The one sentence a state that needs its reason has; empty for the others.</summary>
    public string StateReason
    {
        get => _stateReason;
        private set
        {
            if (!Set(ref _stateReason, value)) return;
            Raise(nameof(HasStateReason));
        }
    }

    public bool HasStateReason => _stateReason.Length > 0;

    /// <summary>True while the GPU's newest sample is awake: its readings are shown as tiles.</summary>
    public bool ShowsReadings { get => _showsReadings; private set => Set(ref _showsReadings, value); }

    public ReadingViewModel Power { get; } = new("Power");

    public ReadingViewModel Temperature { get; } = new("Temperature");

    public ReadingViewModel Load { get; } = new("Load");

    public ReadingViewModel Memory { get; } = new("Memory");

    public ReadingViewModel Clock { get; } = new("Clock");

    public ReadingViewModel Fans { get; } = new("Fans");

    public ReadingViewModel Source { get; } = new("Power source");

    public ReadingViewModel Battery { get; } = new("Battery");

    public ReadingViewModel Cpu { get; } = new("CPU");

    /// <summary>"Budget": the card's way to the page says "Power budget" already.</summary>
    public ReadingViewModel Budget { get; } = new("Budget");

    /// <summary>At most <see cref="MostBars"/>, the most serious first.</summary>
    public ObservableCollection<AttentionBar> Bars { get; } = [];

    public bool HasBars => Bars.Count > 0;

    private void OnWindowChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MainViewModel.SelectedGpu)) Follow(_window.SelectedGpu);
        Update();
    }

    private void OnSomethingChanged(object? sender, PropertyChangedEventArgs e) => Update();

    private void OnProfilesChanged(object? sender, NotifyCollectionChangedEventArgs e) => Update();

    private void Follow(GpuViewModel? gpu)
    {
        if (ReferenceEquals(_gpu, gpu)) return;
        if (_gpu is not null) _gpu.PropertyChanged -= OnSomethingChanged;
        _gpu = gpu;
        if (gpu is not null) gpu.PropertyChanged += OnSomethingChanged;
    }

    /// <summary>
    /// The state word for what the selected GPU is doing now and its look, decided in this order:
    /// no sample yet, or readings stopped ("No readings"); the service does not know what is
    /// applied ("Needs attention"); the GPU is not awake ("Switched off", "Resting", "Unknown
    /// state"); a raised ceiling is in force, on trial or kept ("Ceiling raised"); override
    /// values were removed and the driver still holds what it loaded ("Removal pending": the
    /// owner, 2026-12-08, of "Not tuned" beside "Not at factory state": "Shouldn't one of those
    /// be true?"); the profile applied is on trial ("On trial"); values of this app are applied
    /// ("Limits applied"); otherwise "Not tuned".
    /// </summary>
    internal static (string Word, StateKind Kind, string Reason) StateOf(
        TelemetrySample? sample, bool stale, bool tuningUnknown, OverrideStatus? ceiling, bool onTrial, bool applied)
    {
        if (sample is null) return (NoReadings, StateKind.Attention, NoSampleReason);
        if (stale) return (NoReadings, StateKind.Attention, StaleReason);
        if (tuningUnknown) return (NeedsAttention, StateKind.Attention, string.Empty);
        switch (sample.State)
        {
            case GpuState.PoweredDown: return (SwitchedOff, StateKind.Information, SwitchedOffReason);
            case GpuState.Resting: return (Resting, StateKind.Information, RestingReason);
            case GpuState.Awake: break;
            default: return (UnknownState, StateKind.Information, UnknownStateReason);
        }

        if (ceiling is OverrideStatus.OnTrial or OverrideStatus.Kept) return (CeilingRaised, StateKind.Attention, string.Empty);
        if (ceiling is OverrideStatus.RemovalPending) return (RemovalPending, StateKind.Attention, string.Empty);
        if (onTrial) return (OnTrial, StateKind.Attention, string.Empty);
        if (applied) return (LimitsApplied, StateKind.Fine, string.Empty);
        return (NotTuned, StateKind.Fine, string.Empty);
    }

    /// <summary>Works everything out again from what the cards hold. Cheap; called on every change.</summary>
    private void Update()
    {
        // A change raised while this runs is already part of what it reads.
        if (_updating) return;
        _updating = true;
        try
        {
            var gpu = _window.SelectedGpu;
            GpuName = gpu?.Name ?? string.Empty;
            var sample = gpu?.LatestSample;
            var tuning = _window.TuningCard;
            var (word, kind, reason) = StateOf(
                sample, gpu?.IsStale == true || _window.IsStale, tuning.SelectedIsUnknown,
                _window.OverrideCard.ShownStatus, tuning.SelectedOnTrial, tuning.SelectedIsApplied);
            StateWord = gpu is null ? string.Empty : word;
            StateKind = kind;
            StateReason = gpu is null ? string.Empty : reason;
            var awake = sample is { State: GpuState.Awake } ? sample : null;
            ShowsReadings = awake is not null;
            ShowReadings(awake);
            ShowPower(_window.PowerCard, _window.BudgetCard);
            ShowBars(Decide(gpu));
        }
        finally
        {
            _updating = false;
        }
    }

    // The numbers, rounded for people (the design's rule 7).

    internal static string WholeWatts(long milliwatts) => Math.Round(milliwatts / 1000.0, MidpointRounding.AwayFromZero).ToString("0", Inv) + " W";

    internal static string WholeDegrees(long millidegrees) => Math.Round(millidegrees / 1000.0, MidpointRounding.AwayFromZero).ToString("0", Inv) + " °C";

    internal static string Gigabytes(long bytes) => (bytes / (1024.0 * 1024 * 1024)).ToString("0.0", Inv) + " GB";

    internal static string Megahertz(long kilohertz) => Math.Round(kilohertz / 1000.0, MidpointRounding.AwayFromZero).ToString("0", Inv) + " MHz";

    private void ShowReadings(TelemetrySample? s)
    {
        Power.Show(s?.PowerMw is { } power ? WholeWatts(power) : null,
            s?.PowerLimitMw is { } limit ? "limit " + WholeWatts(limit) : string.Empty);
        Temperature.Show(s?.CoreTempMc is { } core ? WholeDegrees(core) : null,
            s?.TempLimitMc is { } tempLimit ? "limit " + WholeDegrees(tempLimit)
            : s?.HotspotTempMc is { } hotspot ? "hotspot " + WholeDegrees(hotspot) : string.Empty);
        Load.Show(s?.GpuUtilPercent is { } util ? util.ToString(Inv) + " %" : null);
        Memory.Show(s?.MemoryUsedBytes is { } used ? Gigabytes(used) : null,
            s?.MemoryTotalBytes is { } total ? "of " + Gigabytes(total) : string.Empty);
        Clock.Show(s?.CoreClockKhz is { } clock ? Megahertz(clock) : null,
            s?.MemoryClockKhz is { } memoryClock ? "memory " + Megahertz(memoryClock) : string.Empty);

        var fans = s?.Fans?.Where(f => f is not null).ToList() ?? [];
        var fastest = fans.Where(f => f.SpeedRpm is not null).MaxBy(f => f.SpeedRpm);
        Fans.Show(fastest?.SpeedRpm is { } rpm ? rpm.ToString(Inv) + " RPM" : null,
            fans.Count > 1 ? $"fastest of {fans.Count}"
            : fastest?.DutyPercent is { } duty ? $"{duty.ToString(Inv)} % speed" : string.Empty);
    }

    /// <summary>The power source in a word or two; not "Battery", which is the next fact's label.</summary>
    public const string PluggedIn = "Plugged in";

    public const string OnBattery = "On battery";

    private void ShowPower(PowerViewModel power, BudgetViewModel budget)
    {
        var s = power.Sample;
        Source.Show(s?.OnAc switch
        {
            true => PluggedIn,
            false => OnBattery,
            null => null,
        });

        var rate = s?.BatteryRateMw is { } mw ? WholeWatts(Math.Abs(Math.Max(mw, -long.MaxValue))) : null;
        Battery.Show(s is null || s.BatteryPresent == false || s.BatteryPercent is null ? null : s.BatteryPercent.Value.ToString(Inv) + " %",
            s?.Charging == true ? (rate is null ? "charging" : "charging at " + rate)
            : s?.Discharging == true ? (rate is null ? "discharging" : "discharging at " + rate)
            : s is { Charging: false, Discharging: false } ? "not charging" : string.Empty);

        Cpu.Show(power.CpuReadable && s?.CpuPackagePowerMw is { } cpu ? WholeWatts(cpu) : null, "package");

        Budget.Show(budget.TileWord);
    }

    // The bars.

    public const string UnknownTitle = "Limits not known";
    public const string UnknownMessage = "GPUTuner cannot tell what it has applied to this GPU.";
    public const string AssistTitle = "Battery draining";
    public const string AssistMessage = "The machine draws more than the adapter gives, and the battery covers the rest.";
    public const string BudgetTitle = "Budget problem";
    public const string BudgetMessage = "The power budget's numbers could not be read.";
    public const string PendingTitle = "Reload needed";
    public const string PendingMessage = "The graphics driver holds values that were removed, until it reloads or Windows restarts.";
    public const string UntrustedTitle = "Not at factory state";
    public const string UntrustedMessage = "The defaults this GPU reports are not treated as factory values.";
    public const string UnreadableTitle = "Baseline not read";
    public const string UnreadableMessage = "Until it can be read, the defaults this GPU reports are not treated as factory values.";
    public const string ModifiedTitle = "Changes found";
    public const string ModifiedMessage = "Changes were found when this GPU's baseline was recorded.";

    /// <summary>
    /// The one bar about the baseline, if any: not read, not at factory state, or changes found,
    /// in that order. While a removal is pending (<paramref name="pending"/>) "Not at factory
    /// state" is left out: the bar for the pending removal says why and what to do.
    /// </summary>
    internal static AttentionBar? BaselineBar(bool unreadable, bool untrusted, bool modified, bool pending)
    {
        if (unreadable) return new(StateKind.Attention, UnreadableTitle, UnreadableMessage);
        if (untrusted) return pending ? null : new(StateKind.Attention, UntrustedTitle, UntrustedMessage);
        return modified ? new(StateKind.Information, ModifiedTitle, ModifiedMessage) : null;
    }

    /// <summary>Every bar that holds now, the most serious first; the page shows the first <see cref="MostBars"/>.</summary>
    private List<AttentionBar> Decide(GpuViewModel? gpu)
    {
        var bars = new List<AttentionBar>();
        if (gpu is null) return bars;
        if (_window.TuningCard.SelectedIsUnknown)
        {
            bars.Add(new(StateKind.Problem, UnknownTitle, UnknownMessage, MainViewModel.LimitsPageIndex, "Limits"));
        }

        // Override values that were removed and are still loaded: the bar says the cause and the
        // way out, and opens Limits, where the reload is. It stands in for "Not at factory
        // state", which is its consequence and names neither (owner, 2026-12-08: "What does
        // this mean though?").
        var pending = _window.OverrideCard.ShownStatus == OverrideStatus.RemovalPending;
        if (pending)
        {
            bars.Add(new(StateKind.Attention, PendingTitle, PendingMessage, MainViewModel.LimitsPageIndex, "Limits"));
        }

        // A window started as administrator from a folder that is not protected gets no bar
        // (owner, 2026-12-02): the bar could only show once whatever was in that folder was
        // already running as administrator, and Windows had asked with the path before that.
        // The fact is one line in Details, "This window".

        if (_window.PowerCard.IsBatteryAssist)
        {
            bars.Add(new(StateKind.Attention, AssistTitle, AssistMessage, MainViewModel.BudgetPageIndex, "Power budget"));
        }

        if (_window.BudgetCard.CardLineIsCaution)
        {
            bars.Add(new(StateKind.Attention, BudgetTitle, BudgetMessage, MainViewModel.BudgetPageIndex, "Power budget"));
        }

        if (BaselineBar(gpu.BaselineUnreadable, gpu.BaselineUntrusted, gpu.HasModifications, pending) is { } baseline)
        {
            bars.Add(baseline);
        }

        // The most serious first; the order above holds within a look.
        return bars.OrderBy(b => b.Kind switch
        {
            StateKind.Problem => 0,
            StateKind.Attention => 1,
            _ => 2,
        }).ToList();
    }

    private void ShowBars(List<AttentionBar> all)
    {
        var shown = all.Take(MostBars).ToList();
        if (shown.SequenceEqual(Bars)) return;
        Bars.Clear();
        foreach (var bar in shown) Bars.Add(bar);
        Raise(nameof(HasBars));
    }
}
