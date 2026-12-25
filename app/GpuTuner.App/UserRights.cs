using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace GpuTuner.App;

/// <summary>
/// The user's ordinary rights, for what belongs to the user: the files in %LocalAppData%, the list
/// of programs that start at sign-in, and the program in the background
/// (docs/ARCHITECTURE.md, "A window that runs as administrator loses nothing").
/// <para>
/// Every program of the user can change those files, or put a junction in their place. A window that
/// runs as administrator therefore does not touch them with its own rights: it borrows those of the
/// desktop, which are the ones the user's other programs have. An ordinary window has no others.
/// </para>
/// <para>References (Microsoft Learn): TOKEN_ELEVATION_TYPE, GetShellWindow, DuplicateTokenEx,
/// "Client Impersonation", WindowsIdentity.RunImpersonated, UpdateProcThreadAttribute
/// (PROC_THREAD_ATTRIBUTE_PARENT_PROCESS: the new process has the token of that one).</para>
/// </summary>
internal static class UserRights
{
    private static readonly Lazy<bool> Raised = new(() => IsRaised(WindowsIdentity.GetCurrent().AccessToken));

    private static readonly object Gate = new();
    private static SafeAccessTokenHandle? _borrowed;

    /// <summary>
    /// False only in a window that runs as administrator where the desktop's rights cannot be had:
    /// it runs under another account, or no desktop runs.
    /// </summary>
    public static bool AreThere => !Raised.Value || Borrowed() is not null;

    /// <summary>
    /// Does <paramref name="action"/> with the user's ordinary rights.
    /// </summary>
    /// <exception cref="UnauthorizedAccessException">They are not there; nothing was done.</exception>
    public static T With<T>(Func<T> action) =>
        !Raised.Value ? action()
        : Borrowed() is { } token ? WindowsIdentity.RunImpersonated(token, action)
        : throw new UnauthorizedAccessException();

    /// <summary>Starts a program with the user's ordinary rights; false when it did not start.</summary>
    /// <param name="program">Its full path.</param>
    public static bool Start(string program)
    {
        // Without borrowed rights there is no desktop of this user's to start it from.
        if (Raised.Value)
        {
            if (Borrowed() is null) return false;
            using var child = StartFromTheDesktop(program);
            return child is not null;
        }

        var start = new System.Diagnostics.ProcessStartInfo(program)
        {
            UseShellExecute = false,
            WorkingDirectory = System.IO.Path.GetDirectoryName(program)!,
        };
        try
        {
            using var started = System.Diagnostics.Process.Start(start);
            return started is not null;
        }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or System.IO.FileNotFoundException)
        {
            return false;
        }
    }

    private static SafeAccessTokenHandle? Borrowed()
    {
        lock (Gate) return _borrowed ??= TakeFromTheDesktop();
    }

    /// <summary>
    /// The desktop's rights, to act with: null when it is another account's, was itself given an
    /// administrator's, or cannot be asked.
    /// </summary>
    internal static SafeAccessTokenHandle? TakeFromTheDesktop()
    {
        using var desktop = Desktop(ProcessQueryLimitedInformation);
        if (desktop is null || !OpenProcessToken(desktop, TokenQuery | TokenDuplicate, out var held)) return null;
        using (held)
        {
            if (!IsThisUser(held) || IsRaised(held)) return null;
            return DuplicateTokenEx(
                held, TokenQuery | TokenDuplicate | TokenImpersonate, IntPtr.Zero, SecurityImpersonation, TokenTypeImpersonation, out var token)
                ? token
                : null;
        }
    }

    /// <summary>
    /// Starts it as a child of the desktop, whose rights it then has. <paramref name="flags"/> are
    /// for tests: CREATE_NO_WINDOW. The new process, or null when nothing was started.
    /// </summary>
    internal static SafeProcessHandle? StartFromTheDesktop(string program, uint flags = 0)
    {
        using var desktop = Desktop(ProcessCreateProcess | ProcessQueryLimitedInformation);
        if (desktop is null || !OpenProcessToken(desktop, TokenQuery, out var token)) return null;
        // Judged again, on this very process: the desktop may have been started anew.
        using (token)
        {
            if (!IsThisUser(token) || IsRaised(token)) return null;
        }

        nint size = 0;
        InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
        var list = Marshal.AllocHGlobal(size);
        var parent = Marshal.AllocHGlobal(IntPtr.Size);
        try
        {
            if (!InitializeProcThreadAttributeList(list, 1, 0, ref size)) return null;
            try
            {
                Marshal.WriteIntPtr(parent, desktop.DangerousGetHandle());
                if (!UpdateProcThreadAttribute(list, 0, ParentProcess, parent, IntPtr.Size, IntPtr.Zero, IntPtr.Zero)) return null;
                var start = new StartupInfoEx { Size = Marshal.SizeOf<StartupInfoEx>(), Attributes = list };
                var line = $"\"{program}\"\0".ToCharArray();
                if (!CreateProcessW(
                        program, line, IntPtr.Zero, IntPtr.Zero, false, flags | ExtendedStartupInfoPresent,
                        IntPtr.Zero, System.IO.Path.GetDirectoryName(program), ref start, out var started))
                {
                    return null;
                }

                CloseHandle(started.Thread);
                return new SafeProcessHandle(started.Process, ownsHandle: true);
            }
            finally
            {
                DeleteProcThreadAttributeList(list);
            }
        }
        finally
        {
            Marshal.FreeHGlobal(parent);
            Marshal.FreeHGlobal(list);
        }
    }

    /// <summary>The process that shows the desktop, or null.</summary>
    private static SafeProcessHandle? Desktop(uint access)
    {
        var window = GetShellWindow();
        if (window == IntPtr.Zero || GetWindowThreadProcessId(window, out var process) == 0) return null;
        var handle = OpenProcess(access, false, process);
        if (!handle.IsInvalid) return handle;
        handle.Dispose();
        return null;
    }

    private static bool IsThisUser(SafeAccessTokenHandle token)
    {
        using var own = WindowsIdentity.GetCurrent();
        using var other = new WindowsIdentity(token.DangerousGetHandle());
        return own.User is { } user && other.User is { } theirs && user.Equals(theirs);
    }

    /// <summary>
    /// Whether these are an administrator's rights beside which the user has ordinary ones. Where User
    /// Account Control is off there is one kind only, and nothing to keep apart. What cannot be told counts as raised.
    /// </summary>
    internal static bool IsRaised(SafeAccessTokenHandle token) =>
        !GetTokenInformation(token, TokenElevationType, out var type, sizeof(int), out _) || type == TokenElevationTypeFull;

    private const uint ProcessCreateProcess = 0x0080;
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private const uint TokenDuplicate = 0x0002;
    private const uint TokenImpersonate = 0x0004;
    private const uint TokenQuery = 0x0008;
    private const int SecurityImpersonation = 2;
    private const int TokenTypeImpersonation = 2;
    private const int TokenElevationType = 18;
    private const int TokenElevationTypeFull = 2;
    private const uint ExtendedStartupInfoPresent = 0x00080000;
    private const nint ParentProcess = 0x00020000;

    /// <summary>STARTUPINFOEXW; what this program leaves empty is only counted.</summary>
    [StructLayout(LayoutKind.Sequential)]
    private struct StartupInfoEx
    {
        public int Size;
        private readonly IntPtr _reserved;
        private readonly IntPtr _desktop;
        private readonly IntPtr _title;
        private readonly int _x;
        private readonly int _y;
        private readonly int _width;
        private readonly int _height;
        private readonly int _columns;
        private readonly int _rows;
        private readonly int _fill;
        private readonly int _flags;
        private readonly short _show;
        private readonly short _reservedSize;
        private readonly IntPtr _reservedBytes;
        private readonly IntPtr _input;
        private readonly IntPtr _output;
        private readonly IntPtr _error;
        public IntPtr Attributes;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ProcessInformation
    {
        public IntPtr Process;
        public IntPtr Thread;
        public uint ProcessId;
        public uint ThreadId;
    }

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetShellWindow();

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern SafeProcessHandle OpenProcess(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint process);

    [DllImport("advapi32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool OpenProcessToken(SafeProcessHandle process, uint access, out SafeAccessTokenHandle token);

    [DllImport("advapi32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DuplicateTokenEx(
        SafeAccessTokenHandle token, uint access, IntPtr attributes, int level, int type, out SafeAccessTokenHandle copy);

    [DllImport("advapi32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetTokenInformation(SafeAccessTokenHandle token, int what, out int value, int size, out int needed);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, uint flags, ref nint size);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UpdateProcThreadAttribute(
        IntPtr list, uint flags, nint attribute, IntPtr value, nint size, IntPtr previous, IntPtr returned);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern void DeleteProcThreadAttributeList(IntPtr list);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CreateProcessW(
        string program, [In, Out] char[] line, IntPtr process, IntPtr thread, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint flags,
        IntPtr environment, string? folder, ref StartupInfoEx start, out ProcessInformation started);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr handle);
}
