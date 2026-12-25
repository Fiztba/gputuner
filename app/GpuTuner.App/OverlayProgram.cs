using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using Microsoft.Win32;

namespace GpuTuner.App;

/// <summary>What the window does with the program in the background: the overlay, the icon and the shortcuts. Tests put their own in its place.</summary>
public interface IOverlayProgram
{
    /// <summary>Whether it is installed with this window.</summary>
    bool IsThere { get; }

    /// <summary>Whether one runs in this Windows session.</summary>
    bool IsRunning { get; }

    /// <summary>Starts it; false when it did not start. One that runs already goes on, and the new one ends.</summary>
    bool Start();

    /// <summary>Has Windows start it when the user signs in, or no longer; false when that failed.</summary>
    bool StartWithWindows(bool on);

    /// <summary>Has one that runs let go of its shortcuts, so that a box gets the keys, or take them again.</summary>
    void PauseShortcuts(bool paused);
}

/// <summary>
/// The program in the background beside this window's. It is started, and entered in the user's
/// list, with the user's ordinary rights (<see cref="UserRights"/>), whatever this window has.
/// </summary>
public sealed class OverlayProgram : IOverlayProgram
{
    /// <summary>Must match <c>gt_platform::OVERLAY_EXE_NAME</c>.</summary>
    public const string ProgramName = "gputuner-overlay.exe";

    /// <summary>The user's own list of programs that start at sign-in.
    /// https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys</summary>
    public const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

    /// <summary>Its name there. Must match <c>gt_platform::OVERLAY_RUN_VALUE</c>, by which the uninstall removes it.</summary>
    public const string RunValue = "GPUTuner overlay";

    /// <summary>Held by the program while it runs (<c>crates/gt-overlay/src/main.rs</c>).</summary>
    private const string MutexName = @"Local\GPUTuner2.Overlay";

    /// <summary>The class of its hidden window, and the message that window takes (<c>crates/gt-overlay/src/window.rs</c>).</summary>
    internal const string WindowClass = "GPUTuner2.Background";

    internal const string PauseMessage = "GPUTuner2.Shortcuts";

    private readonly string? _path =
        Path.GetDirectoryName(Environment.ProcessPath) is { Length: > 0 } folder ? Path.Combine(folder, ProgramName) : null;

    public bool IsThere => File.Exists(_path);

    public bool IsRunning
    {
        get
        {
            try
            {
                if (!Mutex.TryOpenExisting(MutexName, out var held)) return false;
                held.Dispose();
                return true;
            }
            // It is there and may not be opened: it runs.
            catch (UnauthorizedAccessException)
            {
                return true;
            }
        }
    }

    public bool Start() => _path is not null && UserRights.Start(_path);

    public bool StartWithWindows(bool on)
    {
        try
        {
            return UserRights.With(() =>
            {
                using var key = Registry.CurrentUser.CreateSubKey(RunKey);
                if (on) key.SetValue(RunValue, $"\"{_path}\"");
                else key.DeleteValue(RunValue, throwOnMissingValue: false);
                return true;
            });
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or SecurityException or IOException)
        {
            return false;
        }
    }

    public void PauseShortcuts(bool paused)
    {
        // One that does not run holds none, and its window is not found.
        var window = FindWindowW(WindowClass, null);
        if (window != IntPtr.Zero) PostMessageW(window, RegisterWindowMessageW(PauseMessage), paused ? 1 : 0, 0);
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern IntPtr FindWindowW(string className, string? title);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint RegisterWindowMessageW(string name);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessageW(IntPtr window, uint message, nint w, nint l);
}
