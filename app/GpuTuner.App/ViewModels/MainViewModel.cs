using System.Collections.ObjectModel;
using System.Text.Json;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// Owns the pipe connection. Everything here only reads (hello, get_system, get_baseline,
/// get_telemetry, get_settings, get_system_history, subscribe, get_controls, get_tuning_state,
/// list_profiles, get_power_policies, get_report, get_cpu_cap, get_trend). Two cards make the calls that change something:
/// <see cref="PowerCard"/> stores the adapter rating (set_adapter_rating, the service's own
/// settings file only), and <see cref="TuningCard"/> asks the service to apply or put back a
/// hardware value (apply, revert) and to store, keep or delete a profile (put_profile, keep,
/// delete_profile, the service's own list only). <see cref="OverrideCard"/> asks it to write,
/// keep or remove the power-ceiling override and to reload the graphics driver
/// (reload_driver; each needs the window to run as
/// administrator). <see cref="BudgetCard"/> asks it to store the power budget's numbers, to
/// switch the budget and to start or cancel its measurements (set_total_draw_limit,
/// set_system_reserve, set_budget_enabled, start_calibration, cancel_calibration), and
/// <see cref="CpuCapCard"/>, through the Limits page's Apply and Put back, to set or take away
/// the CPU limits (set_cpu_cap, clear_cpu_cap). The window itself never touches hardware.
/// </summary>
public sealed partial class MainViewModel : ObservableObject, IAsyncDisposable
{
    /// <summary>The line above the command on the "not running" panel.</summary>
    public const string InstallInstruction = "Install it once from an administrator terminal with:";

    /// <summary>The command that installs the service; the window never runs it itself.</summary>
    public const string InstallCommand = "gputuner service install";

    /// <summary>The quieter line under the command, for people who build the service themselves.</summary>
    public const string DevelopmentNote =
        "For development you can instead run gputuner-service.exe --console.";

    /// <summary>Shown while the service answers <c>starting</c>.</summary>
    public const string StartingMessage =
        "The GPUTuner service is starting and still finding the hardware.";

    /// <summary>Shown while the service answers <c>busy</c>.</summary>
    public const string BusyMessage = "The GPUTuner service has no free connection right now.";

    /// <summary>What comes before the service's own reason for a <c>busy</c> answer.</summary>
    public const string BusyPrefix = "The GPUTuner service is busy: ";

    /// <summary>
    /// Shown in place of the "not running" panel while a reload of the graphics driver that this
    /// window began is under way: the service drops every connection when the driver is back.
    /// </summary>
    public const string ReloadingMessage =
        "The graphics driver is being reloaded. The window is reconnecting to the GPUTuner service.";

    public static readonly TimeSpan RetryInterval = TimeSpan.FromSeconds(3);

    /// <summary>Wait before connecting again while a reload of the window's own is under way.</summary>
    public static readonly TimeSpan ReloadRetryInterval = TimeSpan.FromSeconds(1);

    /// <summary>Wait before asking again a service that is still finding the hardware.</summary>
    public static readonly TimeSpan StartingRetryInterval = TimeSpan.FromSeconds(1);

    /// <summary>Longest wait for any one answer before the connection is treated as lost.</summary>
    public static readonly TimeSpan CallTimeout = TimeSpan.FromSeconds(5);

    /// <summary>
    /// Raised on the UI thread after each successful get_system, with the hardware key the
    /// service reported, so the safety warning can be re-evaluated for this hardware.
    /// </summary>
    public event EventHandler<string>? HardwareIdentified;

    private long _lastEventTicks;
    private readonly Action<Action> _postToUi;
    private readonly string _pipeName;
    private readonly CancellationTokenSource _cts = new();
    private ServiceClient? _client;
    private Task? _loop;
    private bool _isConnected;
    private string _status = "Connecting to the GPUTuner service...";
    private string _notRunningReason = "The GPUTuner service is not running.";
    private string _waitingReason = string.Empty;
    private string _serviceVersion = string.Empty;
    private GpuViewModel? _selectedGpu;
    private int _selectedPage;
    private int _disposed;

    /// <param name="postToUi">Marshals a callback onto the UI thread.</param>
    /// <param name="pipeName">The service's pipe; anything else is for tests.</param>
    /// <param name="overlay">The overlay's program; anything but the default is for tests.</param>
    /// <param name="userFolder">The folder of the overlay's files; anything but the default is for tests.</param>
    public MainViewModel(
        Action<Action> postToUi, string pipeName = Protocol.PipeName, IOverlayProgram? overlay = null, string? userFolder = null)
    {
        _postToUi = postToUi;
        _pipeName = pipeName;
        // The override decides how far a limit slider goes: each change of it has the Tuning
        // card read that GPU again.
        // The override is written, removed or reloaded, by this window or another: the power
        // policies change with it, so the Limits page reads them again while it is shown.
        OverrideCard.ReadTuningAgain = gpu =>
        {
            TuningCard.ReadAgain(gpu);
            PowerLimitsCard.OnChange(gpu);
        };
        // Every state of the override, however it came, decides how far the Limits page's sliders
        // reach above factory and what its main level says about a raise: worked out again from
        // what is known, without a call.
        TuningCard.Override = OverrideCard;
        OverrideCard.StateChanged = gpu => TuningCard.OnOverrideState(gpu);
        // The Limits page knows the sliders' ends; Details says when a raise in force lies below them.
        OverrideCard.LowerThanEnds = state => TuningCard.RaiseBelowEnds(state);
        // An apply, a put back or a profile applied by this window moves the power limit in force.
        TuningCard.Changed = gpu => PowerLimitsCard.OnChange(gpu);
        // The questions before a reload name the GPU's utilisation from its latest reading.
        OverrideCard.LatestSample = gpu => Gpus.FirstOrDefault(g => g.Id == gpu)?.LatestSample;
        // The adapter rating is shown and stored on the budget's page, as the Power card kept it;
        // the budget's numbers follow from it, so the page reads them again after a change.
        BudgetCard.Rating = PowerCard;
        // The CPU limits are rows on the Limits page, sent by its Apply after the GPU's; the
        // budget's page names the groups the battery guard holds by them.
        TuningCard.Cpu = CpuCapCard;
        BudgetCard.CpuCap = CpuCapCard;
        PowerCard.RatingStored += (_, _) => BudgetCard.ReadAfterRating();
        TuningCard.PropertyChanged += OnTuningCardChanged;
        // The Tests page tests what the Tuning card says is applied.
        TestsCard = new TestsViewModel(TuningCard)
        {
            ListedChanged = () =>
            {
                Raise(nameof(HasTestsPage));
                if (!HasTestsPage && SelectedPage == TestsPageIndex) SelectedPage = LimitsPageIndex;
            },
        };
        AutoTuneCard = new AutoTuneViewModel(TuningCard, TestsCard);
        var background = overlay ?? new OverlayProgram();
        var folder = userFolder ?? Protocol.UserDataFolder;
        OverlayCard = new OverlayViewModel(background, folder, () => HasUserRights());
        TrayCard = new TrayViewModel(background, folder, () => HasUserRights(), () => MayTune());
        TuningCard.ProfilesShown = TrayCard.ShowProfiles;
        Overview = new OverviewViewModel(this);
    }

    public ObservableCollection<GpuViewModel> Gpus { get; } = [];

    public bool IsConnected
    {
        get => _isConnected;
        private set
        {
            if (!Set(ref _isConnected, value)) return;
            Raise(nameof(IsNotRunning));
            Raise(nameof(IsWaiting));
            Raise(nameof(HasNoGpus));
            RaiseConnection();
        }
    }

    /// <summary>
    /// True while there is no session because no service could be reached: the "not running"
    /// panel shows. False while the service answers but says to come back (see
    /// <see cref="IsWaiting"/>).
    /// </summary>
    public bool IsNotRunning => !_isConnected && _waitingReason.Length == 0;

    /// <summary>
    /// True while the service answers but cannot serve this window yet: it is still finding the
    /// hardware, or has no free connection. The window keeps asking; nothing is wrong.
    /// </summary>
    public bool IsWaiting => !_isConnected && _waitingReason.Length > 0;

    /// <summary>What the service said while <see cref="IsWaiting"/>; empty otherwise.</summary>
    public string WaitingReason
    {
        get => _waitingReason;
        private set
        {
            if (!Set(ref _waitingReason, value)) return;
            Raise(nameof(IsNotRunning));
            Raise(nameof(IsWaiting));
            RaiseConnection();
        }
    }

    public bool HasNoGpus => _isConnected && Gpus.Count == 0;

    /// <summary>
    /// The connection's state in a sentence, as the status bar had it: the service's version and
    /// how often it updates, that readings stopped, or why there is no connection. The sidebar's
    /// connection line shows it as its tip.
    /// </summary>
    public string Status { get => _status; private set => Set(ref _status, value); }

    public string NotRunningReason { get => _notRunningReason; private set => Set(ref _notRunningReason, value); }

    public string ServiceVersion
    {
        get => _serviceVersion;
        private set
        {
            if (Set(ref _serviceVersion, value)) Raise(nameof(VersionTip));
        }
    }

    public string InstallInstructionText => InstallInstruction;

    public string InstallCommandText => InstallCommand;

    public string DevelopmentNoteText => DevelopmentNote;

    public string RetryNote =>
        $"Checking again every {RetryInterval.TotalSeconds:0} seconds. This window needs no " +
        "administrator rights; only the service talks to the hardware.";

    /// <summary>The service does not report a CPU temperature limit in this protocol version.</summary>
    public string CpuTempLimit => Format.NotAvailable;

    public string TempLimitNote =>
        "Shown read-only. Temperature limits can only ever be lowered from the machine's own " +
        "value, never raised.";

    /// <summary>Battery, battery assist and the adapter rating. Detects and reports only.</summary>
    public PowerViewModel PowerCard { get; } = new();

    /// <summary>
    /// The temperature limit of the selected GPU (a slider, Apply and Put back) and the
    /// profiles stored for that GPU's model.
    /// </summary>
    public TuningViewModel TuningCard { get; } = new();

    /// <summary>
    /// What decides the selected GPU's power limit: the limit in force and its source, the
    /// enforced limit, the platform power budget and the power policies. Only reads.
    /// </summary>
    public PowerLimitsViewModel PowerLimitsCard { get; } = new();

    /// <summary>
    /// The power-ceiling override of the selected GPU: its state and the requests that change it.
    /// Its parts are under the Limits page's Details; a raise is begun by Apply on that page.
    /// </summary>
    public OverrideViewModel OverrideCard { get; } = new();

    /// <summary>
    /// The "Power budget" page: the measured total against the limit, the battery guard, and the
    /// requests that store a number, switch the guard or measure the reserve.
    /// </summary>
    public BudgetViewModel BudgetCard { get; } = new();

    /// <summary>
    /// The CPU limits, one per group of cores, as rows on the Limits page: get_cpu_cap, the
    /// cpu_cap event, and set_cpu_cap and clear_cpu_cap through the page's Apply and Put back.
    /// </summary>
    public CpuCapViewModel CpuCapCard { get; } = new();

    /// <summary>
    /// The index of the page the sidebar shows: <see cref="OverviewPageIndex"/>,
    /// <see cref="LimitsPageIndex"/>, <see cref="ProfilesPageIndex"/> or <see cref="BudgetPageIndex"/>.
    /// </summary>
    public int SelectedPage
    {
        get => _selectedPage;
        set
        {
            if (!Set(ref _selectedPage, value)) return;
            // The power policies sit in the Limits page's Details: opening the page reads them.
            PowerLimitsCard.SetShown(value == LimitsPageIndex);
            // The power budget's page reads when it is opened, and follows events while it is.
            if (value == BudgetPageIndex) BudgetCard.ReadOnOpen();
            // The Fans page asks for the fans while it is shown and a setting it watches is applied.
            TuningCard.SetFansShown(value == FansPageIndex);
            // The History page asks for the record while it is shown, and only then.
            HistoryCard.SetShown(value == HistoryPageIndex);
        }
    }

    /// <summary>The indexes of the pages. The sidebar lists Fans after Limits, and only while the GPU has the page.</summary>
    public const int OverviewPageIndex = 0;

    public const int LimitsPageIndex = 1;

    public const int ProfilesPageIndex = 2;

    public const int BudgetPageIndex = 3;

    public const int FansPageIndex = 4;

    /// <summary>The Clocks page, listed after Limits and before Fans, and only while the GPU has the page.</summary>
    public const int ClocksPageIndex = 5;

    /// <summary>The Tests page's place among the pages; listed after Profiles.</summary>
    public const int TestsPageIndex = 6;

    /// <summary>The Overlay page's place among the pages; listed last, and only where the overlay is installed.</summary>
    public const int OverlayPageIndex = 7;

    /// <summary>The History page's place among the pages; listed second, after Overview.</summary>
    public const int HistoryPageIndex = 8;

    /// <summary>True while the selected GPU has a Fans page: its control <c>fans</c> is listed and not unavailable.</summary>
    public bool HasFansPage => TuningCard.HasFans;

    /// <summary>True while the selected GPU has a Clocks page: its V/F curve or memory clock offset is listed and not unavailable.</summary>
    public bool HasClocksPage => TuningCard.HasClocks;

    /// <summary>The Tests page: the test of what is applied to the selected GPU.</summary>
    public TestsViewModel TestsCard { get; }

    /// <summary>The auto-tuner, on the Clocks page.</summary>
    public AutoTuneViewModel AutoTuneCard { get; }

    /// <summary>The Overlay page: the user's choices for the overlay, which the service has no part in.</summary>
    public OverlayViewModel OverlayCard { get; }

    /// <summary>The icon in the notification area and the profiles' shortcuts, on the Profiles page.</summary>
    public TrayViewModel TrayCard { get; }

    /// <summary>Whether the user's own files and programs are within reach. Tests put their own here.</summary>
    internal Func<bool> HasUserRights { get; set; } = () => UserRights.AreThere;

    /// <summary>Whether this account may apply a profile. Tests put their own here.</summary>
    internal Func<bool> MayTune { get; set; } = () => Elevation.MayTune;

    /// <summary>The History page: what the selected GPU did over the last minutes or hours. Only reads.</summary>
    public HistoryViewModel HistoryCard { get; } = new();

    /// <summary>True while the Tests page is listed: the service knows tests.</summary>
    public bool HasTestsPage => TestsCard.IsListed;

    /// <summary>The Fans or the Clocks page went while it was shown: the window shows Limits in its place.</summary>
    private void OnTuningCardChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(TuningViewModel.HasClocks))
        {
            Raise(nameof(HasClocksPage));
            if (!TuningCard.HasClocks && SelectedPage == ClocksPageIndex) SelectedPage = LimitsPageIndex;
            return;
        }

        if (e.PropertyName != nameof(TuningViewModel.HasFans)) return;
        Raise(nameof(HasFansPage));
        if (!TuningCard.HasFans && SelectedPage == FansPageIndex) SelectedPage = LimitsPageIndex;
    }

    /// <summary>Overview's way to the budget's page.</summary>
    public void ShowBudgetPage() => SelectedPage = BudgetPageIndex;

    /// <summary>Overview's way from a reading to its past.</summary>
    public void ShowHistoryPage() => SelectedPage = HistoryPageIndex;

    /// <summary>
    /// The Overview page: the selected GPU's name and state word, its readings rounded for
    /// people, the power source and battery, and its attention bars. Only reads.
    /// </summary>
    public OverviewViewModel Overview { get; }

    public GpuViewModel? SelectedGpu
    {
        get => _selectedGpu;
        set
        {
            if (!Set(ref _selectedGpu, value)) return;
            PowerCard.SetGpuPower(value?.PowerMw, value?.State ?? GpuState.Awake);
            TuningCard.SetGpu(value?.Id);
            TestsCard.SetGpu(value?.Id, value?.Versions ?? new TestVersions(null, null));
            AutoTuneCard.SetGpu(value?.Id);
            PowerLimitsCard.SetGpu(value?.Id);
            OverrideCard.SetGpu(value?.Id);
            HistoryCard.SetGpu(value?.Id, value?.LatestSample);
        }
    }

    /// <summary>Starts the connect/retry loop. Call once, on the UI thread.</summary>
    public void Start()
    {
        if (_loop is not null) return;
        _loop = RunAsync(_cts.Token);
        OverlayCard.Begin();
        TrayCard.Begin();
    }

    /// <summary>The longest the compatibility report may take: the service gathers it from every part of the machine.</summary>
    internal static readonly TimeSpan DefaultReportTimeout = TimeSpan.FromSeconds(15);

    /// <summary>Longest wait for the compatibility report; anything but the default is for tests.</summary>
    internal TimeSpan ReportTimeout { get; set; } = DefaultReportTimeout;

    /// <summary>
    /// Fetches the compatibility report as indented wire-format JSON. A service that does not
    /// answer within <see cref="ReportTimeout"/> throws <see cref="TimeoutException"/> and has
    /// the connection dropped, as every unanswered call of the window does.
    /// </summary>
    public async Task<string> GetReportJsonAsync()
    {
        var client = _client ?? throw new InvalidOperationException(_notRunningReason);
        GetReportResult result;
        try
        {
            result = await WithTimeoutAsync(t => client.GetReportAsync(t), Methods.GetReport, ReportTimeout, _cts.Token);
        }
        catch (TimeoutException ex)
        {
            if (ReferenceEquals(_client, client)) _dropSession?.Invoke(ex);
            throw;
        }

        var options = new JsonSerializerOptions(JsonOptions.Wire) { WriteIndented = true };
        return JsonSerializer.Serialize(result, options);
    }

    /// <summary>Stops the connect loop and closes the connection. Safe to call again.</summary>
    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        _cts.Cancel();
        if (_loop is not null)
        {
            try { await _loop; }
            catch (OperationCanceledException) { }
        }
        _cts.Dispose();
    }
}
