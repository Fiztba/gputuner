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

    /// <summary>
    /// File name of the window once installed in the program folder by <c>service stage</c> and
    /// <c>service install</c> (beside <c>gputuner.exe</c>, the command line, which Windows'
    /// case-blind file names would not tell from the window's own <c>GPUTuner.exe</c>).
    /// </summary>
    public const string WindowProgramName = "gputuner-window.exe";

    /// <summary>Name of the telemetry push event.</summary>
    public const string TelemetryEvent = "telemetry";

    /// <summary>Name of the system (battery and adapter) telemetry push event.</summary>
    public const string SystemTelemetryEvent = "system_telemetry";

    /// <summary>Name of the event pushed whenever what is applied on a GPU changes.</summary>
    public const string TuningEvent = "tuning";

    /// <summary>
    /// Name of the event pushed, with the whole list, whenever a profile is added, changed or
    /// removed, or changes its state.
    /// </summary>
    public const string ProfilesEvent = "profiles";

    /// <summary>
    /// Name of the event pushed, with the new state, whenever the power-ceiling override's
    /// state on a GPU changes.
    /// </summary>
    public const string OverrideEvent = "override";

    /// <summary>Sent at every change of the cap on the processor's frequency.</summary>
    public const string CpuCapEvent = "cpu_cap";

    /// <summary>Sent at every change of the adapter budget's numbers or of a calibration.</summary>
    public const string BudgetEvent = "budget";

    /// <summary>Sent when a test of a tune began, went on or ended.</summary>
    public const string TestEvent = "test";

    /// <summary>Sent when a search of the auto-tuner began, went on or ended.</summary>
    public const string SearchEvent = "search";

    /// <summary>
    /// The longest firmware image file the service takes, in bytes (2 MiB). Must match
    /// <c>gt_core::FIRMWARE_IMAGE_MAX_BYTES</c>.
    /// </summary>
    public const int FirmwareImageMaxBytes = 2 * 1024 * 1024;

    /// <summary>
    /// The most bytes of the file one <c>put_firmware_image</c> piece carries (256 KiB, sent as
    /// twice as many hexadecimal characters). Must match
    /// <c>gt_ipc::methods::FIRMWARE_PIECE_MAX_BYTES</c>.
    /// </summary>
    public const int FirmwarePieceMaxBytes = 256 * 1024;

    /// <summary>The only folder the window may write to.</summary>
    public static string UserDataFolder =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), DataFolderName);
}

/// <summary>
/// Method names accepted by the service. All only read, except <see cref="SetAdapterRating"/>,
/// which changes the service's own settings file and needs the <c>configure</c> access level,
/// and those that need the <c>tune</c> access level: <see cref="Apply"/> and
/// <see cref="Revert"/>, which make the service change a hardware value within the machine's
/// own limits, and <see cref="PutProfile"/>, <see cref="DeleteProfile"/> and <see cref="Keep"/>,
/// which change the service's stored profiles. The override methods other than
/// <see cref="GetOverride"/> and <see cref="PlanOverride"/>, which only read, need the
/// <c>override</c> level: an elevated administrator.
/// </summary>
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
    public const string GetSystemHistory = "get_system_history";
    public const string GetSettings = "get_settings";
    public const string SetAdapterRating = "set_adapter_rating";
    public const string GetControls = "get_controls";
    public const string GetTuningState = "get_tuning_state";
    public const string Apply = "apply";
    public const string Revert = "revert";
    public const string Keep = "keep";
    public const string ListProfiles = "list_profiles";
    public const string PutProfile = "put_profile";
    public const string DeleteProfile = "delete_profile";
    public const string GetPowerPolicies = "get_power_policies";

    /// <summary>The power-ceiling override's state on one GPU. Only reads.</summary>
    public const string GetOverride = "get_override";

    /// <summary>
    /// One piece of a firmware image file for one GPU; the last piece builds the map
    /// (<c>override</c> level). Writes nothing but the service's own copy of the file.
    /// </summary>
    public const string PutFirmwareImage = "put_firmware_image";

    /// <summary>
    /// Asks the service to read one GPU's firmware image from the driver and keep it
    /// (<c>override</c> level). Reads nothing while a usable image is held.
    /// </summary>
    public const string ReadFirmwareImage = "read_firmware_image";

    /// <summary>What an override request would write, and what stands in the way. Only reads.</summary>
    public const string PlanOverride = "plan_override";

    /// <summary>Writes an override to a GPU's driver key (<c>override</c> level).</summary>
    public const string ApplyOverride = "apply_override";

    /// <summary>Keeps an override that is on trial (<c>override</c> level).</summary>
    public const string KeepOverride = "keep_override";

    /// <summary>Deletes this app's override values (<c>override</c> level).</summary>
    public const string RemoveOverride = "remove_override";

    /// <summary>Saves, then deletes, the override values another program wrote (<c>override</c> level).</summary>
    public const string RemoveForeignOverride = "remove_foreign_override";

    /// <summary>Restart one GPU's display adapter so that the driver loads again. Needs <c>override</c>.</summary>
    public const string ReloadDriver = "reload_driver";

    /// <summary>The cap on the processor's frequency. Open to every client.</summary>
    public const string GetCpuCap = "get_cpu_cap";

    /// <summary>Set the limits on the processor's frequency on mains, one for each group of cores named. Needs <c>tune</c>.</summary>
    public const string SetCpuCap = "set_cpu_cap";

    /// <summary>Take every limit on the processor's frequency away. Needs <c>tune</c>.</summary>
    public const string ClearCpuCap = "clear_cpu_cap";

    /// <summary>The adapter power budget's numbers. Open to every client.</summary>
    public const string GetBudget = "get_budget";

    /// <summary>Start measuring the system reserve. Needs <c>configure</c>.</summary>
    public const string StartCalibration = "start_calibration";

    /// <summary>End a calibration under way. Needs <c>configure</c>.</summary>
    public const string CancelCalibration = "cancel_calibration";

    /// <summary>Store or forget a system reserve the user enters. Needs <c>configure</c>.</summary>
    public const string SetSystemReserve = "set_system_reserve";

    /// <summary>Switch the adapter power budget on or off. Needs <c>configure</c>.</summary>
    public const string SetBudgetEnabled = "set_budget_enabled";

    /// <summary>Store or forget the user's own total draw limit. Needs <c>configure</c>.</summary>
    public const string SetTotalDrawLimit = "set_total_draw_limit";

    /// <summary>The test of a tune under way and the newest results. Open to every client.</summary>
    public const string GetTest = "get_test";

    /// <summary>Announces a test, whose load the caller then runs. Needs <c>tune</c>.</summary>
    public const string StartTest = "start_test";

    /// <summary>Says how far the load of a test is. Needs <c>tune</c>.</summary>
    public const string ReportTest = "report_test";

    /// <summary>Has the settings in force that the next piece of a comparison measures. Needs <c>tune</c>.</summary>
    public const string SwitchTest = "switch_test";

    /// <summary>Says how the load of a test ended. Needs <c>tune</c>.</summary>
    public const string EndTest = "end_test";

    /// <summary>Has the test under way stopped. Needs <c>tune</c>.</summary>
    public const string CancelTest = "cancel_test";

    /// <summary>The auto-tuner's search under way, one that was cut short, and the last one's end. Open to every client.</summary>
    public const string GetSearch = "get_search";

    /// <summary>Has the search under way stopped. Needs <c>tune</c>.</summary>
    public const string CancelSearch = "cancel_search";

    /// <summary>Forgets a search that was cut short, and how the last one ended. Needs <c>tune</c>.</summary>
    public const string DiscardSearch = "discard_search";

    /// <summary>The frame times of a program of the caller's session, for the overlay. Open to every client.</summary>
    public const string GetFrames = "get_frames";

    /// <summary>A GPU's readings over the last thirty minutes or four hours, as points. Open to every client.</summary>
    public const string GetTrend = "get_trend";
}
