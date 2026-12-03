using System.Collections.ObjectModel;
using System.Text.Json;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// Owns the pipe connection. Everything here only reads (hello, get_system, get_baseline,
/// get_telemetry, get_settings, get_system_history, subscribe, get_controls, get_tuning_state,
/// list_profiles, get_power_policies, get_report, get_cpu_cap). Two cards make the calls that change something:
/// <see cref="PowerCard"/> stores the adapter rating (set_adapter_rating, the service's own
/// settings file only), and <see cref="TuningCard"/> asks the service to apply or put back a
/// hardware value (apply, revert) and to store, keep or delete a profile (put_profile, keep,
/// delete_profile, the service's own list only). <see cref="OverrideCard"/> asks it to write,
/// keep or remove the power-ceiling override, to reload the graphics driver (reload_driver)
/// and to switch "allow unvalidated overrides" (each needs the window to run as
/// administrator). <see cref="BudgetCard"/> asks it to store the adapter budget's numbers, to
/// switch the budget and to start or cancel its measurements (set_total_draw_limit,
/// set_system_reserve, set_budget_enabled, start_calibration, cancel_calibration). The window
/// itself never touches hardware.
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
    public MainViewModel(Action<Action> postToUi, string pipeName = Protocol.PipeName)
    {
        _postToUi = postToUi;
        _pipeName = pipeName;
        // The override decides how far a limit slider goes: each change of it has the Tuning
        // card read that GPU again.
        OverrideCard.ReadTuningAgain = gpu => TuningCard.ReadAgain(gpu);
        // The questions before a reload name the GPU's utilisation from its latest reading.
        OverrideCard.LatestSample = gpu => Gpus.FirstOrDefault(g => g.Id == gpu)?.LatestSample;
        // The adapter rating is shown and stored on the budget's page, as the Power card kept it;
        // the budget's numbers follow from it, so the page reads them again after a change.
        BudgetCard.Rating = PowerCard;
        // The CPU frequency cap is shown on the budget's page, which tells it whether the
        // budget's clamp or a measurement holds the cap.
        BudgetCard.CpuCap = CpuCapCard;
        PowerCard.RatingStored += (_, _) => BudgetCard.ReadAfterRating();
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
        }
    }

    public bool HasNoGpus => _isConnected && Gpus.Count == 0;

    public string Status { get => _status; private set => Set(ref _status, value); }

    public string NotRunningReason { get => _notRunningReason; private set => Set(ref _notRunningReason, value); }

    public string ServiceVersion { get => _serviceVersion; private set => Set(ref _serviceVersion, value); }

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
    /// The "Beyond factory limits" page of the selected GPU: the power-ceiling override's state,
    /// its plan, and the requests that write, keep or remove it.
    /// </summary>
    public OverrideViewModel OverrideCard { get; } = new();

    /// <summary>
    /// The "Adapter budget" page: the budget's state, its numbers, the curve, the clamp, and the
    /// requests that store a number, switch the budget or start a measurement. The dashboard's
    /// Power card shows one line of it.
    /// </summary>
    public BudgetViewModel BudgetCard { get; } = new();

    /// <summary>
    /// The budget page's block "CPU frequency cap": the cap on the processor's frequency as the
    /// service sees it, from get_cpu_cap and the cpu_cap event. Only reads.
    /// </summary>
    public CpuCapViewModel CpuCapCard { get; } = new();

    /// <summary>The index of the page the strip shows: 0 the dashboard, 1 "Beyond factory limits", 2 "Adapter budget".</summary>
    public int SelectedPage { get => _selectedPage; set => Set(ref _selectedPage, value); }

    /// <summary>The index of the "Adapter budget" page in the strip.</summary>
    public const int BudgetPageIndex = 2;

    /// <summary>The Power card's way to the budget's page.</summary>
    public void ShowBudgetPage() => SelectedPage = BudgetPageIndex;

    public GpuViewModel? SelectedGpu
    {
        get => _selectedGpu;
        set
        {
            if (!Set(ref _selectedGpu, value)) return;
            PowerCard.SetGpuPower(value?.PowerMw, value?.State ?? GpuState.Awake);
            TuningCard.SetGpu(value?.Id);
            PowerLimitsCard.SetGpu(value?.Id);
            OverrideCard.SetGpu(value?.Id);
        }
    }

    /// <summary>Starts the connect/retry loop. Call once, on the UI thread.</summary>
    public void Start() => _loop ??= RunAsync(_cts.Token);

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
