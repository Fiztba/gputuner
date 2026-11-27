using System.IO.Pipes;
using System.Runtime.Versioning;
using System.Security.Principal;

namespace GpuTuner.Ipc;

/// <summary>
/// Decides whether the program at the other end of a connected pipe may be the GPUTuner
/// service, from who owns the pipe. The owner is fixed when the pipe's first instance is created
/// and an unprivileged program cannot name an owner other than itself, so a pipe owned by SYSTEM
/// or Administrators was not created by one. The client asks before it writes anything,
/// because a pipe server may act with the identity of a client whose message it has read.
/// </summary>
public static class PipeOwner
{
    /// <summary>LocalSystem, the account the installed service runs as.</summary>
    public const string SystemSid = "S-1-5-18";

    /// <summary>The local Administrators group, which owns what an elevated program creates.</summary>
    public const string AdministratorsSid = "S-1-5-32-544";

    /// <summary>
    /// True when a pipe owned by <paramref name="ownerSid"/> may be written to by a client that
    /// runs as <paramref name="ownSid"/>: the owner is SYSTEM, Administrators, or the client's own
    /// account (a service the same user started for development). An owner that is not known is
    /// never trusted; an own SID that is not known only removes the third case.
    /// </summary>
    public static bool IsTrusted(string? ownerSid, string? ownSid)
    {
        if (string.IsNullOrEmpty(ownerSid)) return false;
        return string.Equals(ownerSid, SystemSid, StringComparison.Ordinal)
            || string.Equals(ownerSid, AdministratorsSid, StringComparison.Ordinal)
            || (!string.IsNullOrEmpty(ownSid) && string.Equals(ownerSid, ownSid, StringComparison.Ordinal));
    }

    /// <summary>
    /// Null when the pipe may be used; otherwise the reason the connection is refused, as a
    /// sentence for the user. <paramref name="cause"/> says why the owner could not be read, when
    /// <paramref name="ownerSid"/> is null for that reason.
    /// </summary>
    public static string? Refusal(string? ownerSid, string? ownSid, string? cause = null)
    {
        if (IsTrusted(ownerSid, ownSid)) return null;
        if (string.IsNullOrEmpty(ownerSid))
        {
            return "Another program may be answering on the GPUTuner service's pipe name: the " +
                   "pipe's owner could not be read" +
                   (string.IsNullOrWhiteSpace(cause) ? "" : " (" + cause.Trim().TrimEnd('.') + ")") +
                   ", so nothing was sent to it.";
        }

        return "Another program is answering on the GPUTuner service's pipe name: the pipe is " +
               $"owned by {ownerSid}, not by SYSTEM, the Administrators group or your own " +
               "account. Nothing was sent to it.";
    }

    /// <summary>
    /// The owner of a connected pipe as a SID string, read on the pipe's own handle (not by
    /// name, so it is the pipe this client is connected to). Throws when it cannot be read.
    /// </summary>
    /// <remarks>
    /// <c>PipesAclExtensions.GetAccessControl</c> reads the owner through <c>GetSecurityInfo</c>
    /// with <c>SE_KERNEL_OBJECT</c>; the handle needs <c>READ_CONTROL</c>, which a client opened
    /// for reading has.
    /// https://learn.microsoft.com/en-us/dotnet/api/system.io.pipes.pipesaclextensions.getaccesscontrol
    /// https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo
    /// </remarks>
    public static string ReadOwnerSid(PipeStream pipe)
    {
        ArgumentNullException.ThrowIfNull(pipe);
        if (!OperatingSystem.IsWindows())
        {
            throw new PlatformNotSupportedException("The owner of a pipe can only be read on Windows.");
        }

        return ReadOwnerSidOnWindows(pipe);
    }

    /// <summary>The SID of the account this process runs as, or null when it cannot be read.</summary>
    public static string? CurrentUserSid()
    {
        if (!OperatingSystem.IsWindows()) return null;
        try
        {
            return CurrentUserSidOnWindows();
        }
        catch (Exception ex) when (ex is System.Security.SecurityException or UnauthorizedAccessException
                                       or InvalidOperationException)
        {
            return null;
        }
    }

    [SupportedOSPlatform("windows")]
    private static string ReadOwnerSidOnWindows(PipeStream pipe)
    {
        var owner = pipe.GetAccessControl().GetOwner(typeof(SecurityIdentifier));
        return owner?.Value ?? throw new IOException("Windows reported no owner for the pipe.");
    }

    /// <summary>
    /// The account whose own pipe this process may talk to: its user's, or none when the
    /// process is elevated. A program of the same user that is not elevated could take the
    /// pipe's name while the service is down; an elevated window must not believe it
    /// (security review, 2026-11-27). Null when it cannot be read.
    /// </summary>
    public static string? OwnAccountForPipe()
    {
        if (!OperatingSystem.IsWindows()) return null;
        try
        {
            return OwnAccount(IsElevatedOnWindows(), CurrentUserSidOnWindows());
        }
        catch (Exception ex) when (ex is System.Security.SecurityException or UnauthorizedAccessException
                                       or InvalidOperationException)
        {
            return null;
        }
    }

    /// <summary>The rule of <see cref="OwnAccountForPipe"/>, pure: an elevated process has no account of its own here.</summary>
    public static string? OwnAccount(bool elevated, string? ownSid) => elevated ? null : ownSid;

    [SupportedOSPlatform("windows")]
    private static bool IsElevatedOnWindows()
    {
        using var identity = WindowsIdentity.GetCurrent();
        return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
    }

    [SupportedOSPlatform("windows")]
    private static string? CurrentUserSidOnWindows()
    {
        // https://learn.microsoft.com/en-us/dotnet/api/system.security.principal.windowsidentity.getcurrent
        using var identity = WindowsIdentity.GetCurrent();
        return identity.User?.Value;
    }
}
