using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace GpuTuner.App;

/// <summary>
/// One window for each Windows session (docs/ARCHITECTURE.md, "The tray icon and profile
/// shortcuts"): a second start brings the open one to the front and ends, and so does a click on
/// the icon, through the same event. A start as administrator gives way only to a window with
/// those rights: the user asked for more than the ordinary one has.
/// <para>All the event can do is to bring a window to the front, so a window that runs as
/// administrator lets the user's other programs set it. References (Microsoft Learn):
/// CreateEventExW, "Mandatory Integrity Control", "Security Descriptor String Format",
/// AllowSetForegroundWindow.</para>
/// </summary>
internal sealed class SingleWindow : IDisposable
{
    /// <summary>The ordinary window's event, as <c>crates/gt-overlay/src/open.rs</c> has it.</summary>
    public const string EventName = @"Local\GPUTuner2.Window";

    /// <summary>Follows the name for a window that runs as administrator.</summary>
    public const string Administrator = ".Administrator";

    private readonly bool _elevated;
    private readonly Action _bring;
    private readonly string _name;
    private EventWaitHandle? _event;
    private RegisteredWaitHandle? _wait;

    /// <param name="elevated">Whether this window runs as administrator.</param>
    /// <param name="bring">Brings this window to the front; called on another thread.</param>
    /// <param name="name">The event's name; anything but the default is for tests.</param>
    public SingleWindow(bool elevated, Action bring, string name = EventName)
    {
        (_elevated, _bring, _name) = (elevated, bring, name);
    }

    /// <summary>
    /// True when this is the window to show. False when another one was asked to come to the front:
    /// then this program is to end.
    /// </summary>
    public bool Begin()
    {
        if (Ask(_name + Administrator) || (!_elevated && Ask(_name))) return false;
        try
        {
            _event = _elevated
                ? ForEveryProgramOfTheUser(_name + Administrator)
                : new EventWaitHandle(false, EventResetMode.AutoReset, _name);
            _wait = ThreadPool.RegisterWaitForSingleObject(_event, (_, _) => _bring(), null, Timeout.Infinite, executeOnlyOnce: false);
        }
        // Without the event there is a window all the same, only not a single one.
        catch (Exception ex) when (ex is UnauthorizedAccessException or System.IO.IOException or WaitHandleCannotBeOpenedException)
        {
            Release();
        }

        return true;
    }

    /// <summary>Makes room for a new window of the same rights, before this one ends.</summary>
    public void Release()
    {
        _wait?.Unregister(null);
        _event?.Dispose();
        (_wait, _event) = (null, null);
    }

    public void Dispose() => Release();

    /// <summary>Asks the window that waits for this event to come to the front; false when there is none.</summary>
    private static bool Ask(string name)
    {
        try
        {
            if (!EventWaitHandleAcl.TryOpenExisting(name, EventWaitHandleRights.Modify, out var open)) return false;
            using (open)
            {
                // The user has just started this program, so it may pass on the right to the front.
                AllowSetForegroundWindow(AnyProcess);
                return open.Set();
            }
        }
        // Another account's, or none at all.
        catch (Exception ex) when (ex is UnauthorizedAccessException or System.IO.IOException)
        {
            return false;
        }
    }

    /// <summary>An event the user's programs without administrator rights can set, and no more.</summary>
    private static EventWaitHandle ForEveryProgramOfTheUser(string name)
    {
        using var identity = WindowsIdentity.GetCurrent();
        // SYNCHRONIZE | EVENT_MODIFY_STATE for the user, all for Windows itself, and the label
        // "medium", without which Windows refuses to let such a program write to it.
        var rules = $"D:(A;;0x100002;;;{identity.User})(A;;GA;;;SY)S:(ML;;NW;;;ME)";
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(rules, 1, out var descriptor, IntPtr.Zero))
        {
            throw new UnauthorizedAccessException();
        }

        try
        {
            var attributes = new SecurityAttributes { Length = Marshal.SizeOf<SecurityAttributes>(), Descriptor = descriptor };
            var handle = CreateEventExW(ref attributes, name, 0, EventAllAccess);
            if (handle == IntPtr.Zero) throw new UnauthorizedAccessException();
            return new EventWaitHandle(false, EventResetMode.AutoReset) { SafeWaitHandle = new SafeWaitHandle(handle, ownsHandle: true) };
        }
        finally
        {
            LocalFree(descriptor);
        }
    }

    private const int AnyProcess = -1;
    private const uint EventAllAccess = 0x1F0003;

    [StructLayout(LayoutKind.Sequential)]
    private struct SecurityAttributes
    {
        public int Length;
        public IntPtr Descriptor;
        public int Inherit;
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string text, uint revision, out IntPtr descriptor, IntPtr length);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern IntPtr CreateEventExW(ref SecurityAttributes attributes, string name, uint flags, uint access);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern IntPtr LocalFree(IntPtr memory);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AllowSetForegroundWindow(int process);
}
