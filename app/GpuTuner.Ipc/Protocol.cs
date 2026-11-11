namespace GpuTuner.Ipc;

/// <summary>Constants shared with the service. Must match crates/gt-ipc.</summary>
public static class Protocol
{
    /// <summary>Protocol version this client speaks (sent in <c>hello</c>).</summary>
    public const uint Version = 1;

    /// <summary>Full pipe path as the service creates it.</summary>
    public const string PipePath = @"\.\pipe\GPUTuner2.Service";

    /// <summary>Server name for <c>NamedPipeClientStream</c> (local machine).</summary>
    public const string PipeServer = ".";

    /// <summary>Pipe name for <c>NamedPipeClientStream</c>.</summary>
    public const string PipeName = "GPUTuner2.Service";

    /// <summary>Folder name under %LocalAppData% (per-user) and %ProgramData% (service-owned).</summary>
    public const string DataFolderName = "GPUTuner2";

    /// <summary>Name of the telemetry push event.</summary>
    public const string TelemetryEvent = "telemetry";

    /// <summary>The only folder the window may write to.</summary>
    public static string UserDataFolder =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), DataFolderName);
}

/// <summary>Method names accepted by the service. All are read-only.</summary>
public static class Methods
{
    public const string Hello = "hello";
    public const string GetSystem = "get_system";
    public const string GetBaseline = "get_baseline";
    public const string GetTelemetry = "get_telemetry";
    public const string GetHistory = "get_history";
    public const string Subscribe = "subscribe";
    public const string Unsubscribe = "unsubscribe";
    public const string GetReport = "get_report";
}
