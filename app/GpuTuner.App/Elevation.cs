using System.ComponentModel;
using System.Diagnostics;
using System.Security.Principal;

namespace GpuTuner.App;

/// <summary>What became of a request to start the window again as administrator.</summary>
public enum ElevatedRestart
{
    /// <summary>Windows started the new window. This one should close now.</summary>
    Started,

    /// <summary>The user answered "No" to Windows' question. Nothing changed.</summary>
    Declined,

    /// <summary>Windows could not start it, for any other reason.</summary>
    Failed,
}

/// <summary>
/// Whether this window runs as an elevated administrator, and how to start it again as one.
/// The window never needs that to read or to tune within factory limits. The service gives
/// the <c>override</c> level only to an elevated administrator, so everything that goes
/// beyond factory limits does. The window changes nothing about its own rights: the only
/// way up is a new process, which Windows asks the user about.
/// </summary>
public static class Elevation
{
    /// <summary>The words every place uses for the way up.</summary>
    public const string RestartLabel = "Restart as administrator";

    /// <summary>Said where something needs the <c>override</c> level and the window lacks it.</summary>
    public const string Needed =
        "This needs the window to run as administrator. Reading, and tuning within factory " +
        "limits, do not.";

    /// <summary>Said when Windows' question was answered with "No".</summary>
    public const string DeclinedText =
        "The window was not started as administrator, so it stays as it is.";

    /// <summary>Said when Windows could not start the window as administrator.</summary>
    public const string FailedText = "Windows could not start the window as administrator.";

    private static readonly Lazy<bool> Elevated = new(Query);

    /// <summary>
    /// True when this process holds an elevated administrator's token. It cannot change while
    /// the process runs, so it is asked once.
    /// </summary>
    public static bool IsElevated => Elevated.Value;

    /// <summary>
    /// Starts this program again with Windows' "run as administrator". Windows asks the user;
    /// this call returns once they have answered. It does not close this window: the caller
    /// does that when the answer is <see cref="ElevatedRestart.Started"/>.
    /// </summary>
    public static ElevatedRestart Restart()
    {
        if (Environment.ProcessPath is not { Length: > 0 } path) return ElevatedRestart.Failed;
        try
        {
            using var started = Process.Start(new ProcessStartInfo(path)
            {
                UseShellExecute = true,
                Verb = "runas",
            });
            return started is null ? ElevatedRestart.Failed : ElevatedRestart.Started;
        }
        catch (Win32Exception ex) when (ex.NativeErrorCode == ErrorCancelled)
        {
            return ElevatedRestart.Declined;
        }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException)
        {
            return ElevatedRestart.Failed;
        }
    }

    /// <summary>ERROR_CANCELLED: the user answered "No".</summary>
    private const int ErrorCancelled = 1223;

    private static bool Query()
    {
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        }
        catch (Exception ex) when (ex is System.Security.SecurityException or UnauthorizedAccessException)
        {
            return false;
        }
    }
}
