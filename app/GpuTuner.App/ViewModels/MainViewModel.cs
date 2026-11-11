using System.Collections.ObjectModel;
using System.Text.Json;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// Owns the pipe connection. Everything here only reads (hello, get_system, get_baseline,
/// get_telemetry, get_settings, get_system_history, subscribe, get_report). The one call that
/// stores anything is set_adapter_rating, made by <see cref="PowerCard"/>; it changes only the
/// service's own settings file.
/// </summary>
public sealed partial class MainViewModel : ObservableObject, IAsyncDisposable
{
    public const string StartCommand = "gputuner-service.exe --console";
    public static readonly TimeSpan RetryInterval = TimeSpan.FromSeconds(3);

    /// <summary>Longest wait for any one answer before the connection is treated as lost.</summary>
    public static readonly TimeSpan CallTimeout = TimeSpan.FromSeconds(5);

    /// <summary>
    /// Raised on the UI thread after each successful get_system, with the hardware key the
    /// service reported, so the safety warning can be re-evaluated for this hardware.
    /// </summary>
    public event EventHandler<string>? HardwareIdentified;

    private long _lastEventTicks;
    private readonly Action<Action> _postToUi;
    private readonly CancellationTokenSource _cts = new();
    private ServiceClient? _client;
    private Task? _loop;
    private bool _isConnected;
    private string _status = "Connecting to the GPUTuner service...";
    private string _notRunningReason = "The GPUTuner service is not running.";
    private string _serviceVersion = string.Empty;
    private GpuViewModel? _selectedGpu;

    /// <param name="postToUi">Marshals a callback onto the UI thread.</param>
    public MainViewModel(Action<Action> postToUi) => _postToUi = postToUi;

    public ObservableCollection<GpuViewModel> Gpus { get; } = [];

    public bool IsConnected
    {
        get => _isConnected;
        private set
        {
            if (!Set(ref _isConnected, value)) return;
            Raise(nameof(IsNotConnected));
            Raise(nameof(HasNoGpus));
        }
    }

    public bool IsNotConnected => !_isConnected;

    public bool HasNoGpus => _isConnected && Gpus.Count == 0;

    public string Status { get => _status; private set => Set(ref _status, value); }

    public string NotRunningReason { get => _notRunningReason; private set => Set(ref _notRunningReason, value); }

    public string ServiceVersion { get => _serviceVersion; private set => Set(ref _serviceVersion, value); }

    public string StartCommandText => StartCommand;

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

    public GpuViewModel? SelectedGpu
    {
        get => _selectedGpu;
        set
        {
            if (Set(ref _selectedGpu, value)) PowerCard.SetGpuPower(value?.PowerMw);
        }
    }

    /// <summary>Starts the connect/retry loop. Call once, on the UI thread.</summary>
    public void Start() => _loop ??= RunAsync(_cts.Token);

    /// <summary>Fetches the compatibility report as indented wire-format JSON.</summary>
    public async Task<string> GetReportJsonAsync()
    {
        var client = _client ?? throw new InvalidOperationException(_notRunningReason);
        var result = await client.GetReportAsync(_cts.Token);
        var options = new JsonSerializerOptions(JsonOptions.Wire) { WriteIndented = true };
        return JsonSerializer.Serialize(result, options);
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_loop is not null)
        {
            try { await _loop; }
            catch (OperationCanceledException) { }
        }
        _cts.Dispose();
    }
}
