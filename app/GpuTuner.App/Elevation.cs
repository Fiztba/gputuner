using System.ComponentModel;
using System.Diagnostics;
using System.Security.Claims;
using System.Security.Principal;
using GpuTuner.Ipc;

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

    /// <summary>
    /// Nothing was started: the window's program, or the folder it is in, can be changed by
    /// programs without administrator rights (<see cref="ProgramPlace"/>).
    /// </summary>
    NotProtected,
}

/// <summary>
/// Whether this window runs as an elevated administrator, and how to start it again as one.
/// The window never needs that to read or to tune within factory limits. The service gives
/// the <c>override</c> level only to an elevated administrator, so everything that goes
/// beyond factory limits does. The window changes nothing about its own rights: the only
/// way up is a new process, which Windows asks the user about, and only from a place that
/// passes the trust check: whatever is in a folder that programs without administrator rights
/// can change could be started as administrator in this window's place.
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

    private static readonly Lazy<string?> UnprotectedPlace = new(() => JudgeOwnPlace(IsElevated, ProgramPath, ProgramPlace.Check));

    /// <summary>
    /// True when this process holds an elevated administrator's token. It cannot change while
    /// the process runs, so it is asked once.
    /// </summary>
    public static bool IsElevated => Elevated.Value;

    private static readonly Lazy<bool> Administrator = new(QueryAccount);

    /// <summary>
    /// True when this account is an administrator's, whether or not this window uses its rights:
    /// the service lets such an account tune within factory limits.
    /// </summary>
    public static bool MayTune => Administrator.Value;

    /// <summary>The program this window runs from; null when Windows does not say.</summary>
    public static string? ProgramPath => Environment.ProcessPath;

    /// <summary>
    /// For a window that was already elevated when it started: the path of its program when
    /// that program or its folder fails the trust check; null otherwise (and always null for a
    /// window that is not elevated). Judged once, the first time it is asked (at start).
    /// </summary>
    public static string? ElevatedFromUnprotectedPlace => UnprotectedPlace.Value;

    /// <summary>
    /// Said where "Restart as administrator" was pressed and the window's place failed the
    /// trust check: why, the path found, and what to do instead.
    /// </summary>
    public static string NotProtectedText(string? path) =>
        "The window can be restarted as administrator only from its installed place, because anything in " +
        "a folder that programs without administrator rights can change could be started as administrator " +
        "in its place. It runs from " + (path is { Length: > 0 } ? path : "a place Windows does not name") +
        ": run gputuner service stage and gputuner service install, then start " + Protocol.WindowProgramName +
        " from the program folder.";

    /// <summary><see cref="NotProtectedText"/> as what to do, in one line, for the bar above the page.</summary>
    public const string NotProtectedShort = "Start GPUTuner from its installed folder to run it as administrator.";

    /// <summary>
    /// The line, in Overview's Details, of a window that was started as administrator from a
    /// place that is not protected. A fact, not a warning: it is also in the report.
    /// </summary>
    public static string ElevatedUnprotectedText(string path) =>
        "Running as administrator from a folder that is not protected: " + path;

    /// <summary>
    /// Starts this program again with Windows' "run as administrator", once its file and
    /// folder pass the trust check. Windows asks the user; this call returns once they have
    /// answered. It does not close this window: the caller does that when the answer is
    /// <see cref="ElevatedRestart.Started"/>.
    /// </summary>
    public static ElevatedRestart Restart() => Restart(ProgramPath, ProgramPlace.Check, StartElevated);

    /// <summary>
    /// <see cref="Restart()"/> with the trust check and the start given, for tests: nothing is
    /// started unless <paramref name="check"/> passes, and then the path it judged is started.
    /// Never throws.
    /// </summary>
    internal static ElevatedRestart Restart(
        string? path, Func<string, PlaceVerdict> check, Func<string, ElevatedRestart> start)
    {
        if (path is not { Length: > 0 }) return ElevatedRestart.Failed;
        PlaceVerdict verdict;
        try
        {
            verdict = check(path);
        }
        // Deliberately broad: a check that could not be made did not pass.
        catch (Exception)
        {
            return ElevatedRestart.NotProtected;
        }

        if (!verdict.Trusted) return ElevatedRestart.NotProtected;
        try
        {
            return start(verdict.Program);
        }
        // Deliberately broad: whatever went wrong, nothing was started.
        catch (Exception)
        {
            return ElevatedRestart.Failed;
        }
    }

    /// <summary>
    /// The judgement an elevated window makes of its own place once: the path of its program
    /// when it fails; null when it passes or the window is not elevated. Never throws.
    /// </summary>
    internal static string? JudgeOwnPlace(bool elevated, string? path, Func<string, PlaceVerdict> check)
    {
        if (!elevated) return null;
        if (path is not { Length: > 0 }) return "a place Windows does not name";
        try
        {
            return check(path).Trusted ? null : path;
        }
        // Deliberately broad: a check that could not be made did not pass.
        catch (Exception)
        {
            return path;
        }
    }

    private static ElevatedRestart StartElevated(string path)
    {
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

    /// <summary>
    /// Whether the token names the group of administrators in any form. An ordinary window of
    /// such an account has it only to be denied things ("User Account Control", Microsoft Learn).
    /// </summary>
    private static bool QueryAccount()
    {
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            var group = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null).Value;
            return identity.Claims.Any(claim => claim.Type is ClaimTypes.GroupSid or ClaimTypes.DenyOnlySid && claim.Value == group);
        }
        catch (Exception ex) when (ex is System.Security.SecurityException or UnauthorizedAccessException)
        {
            return false;
        }
    }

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
