using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Security;
using Microsoft.Win32;

namespace GpuTuner.App;

/// <summary>What the window does with the overlay's program. Tests put their own in its place.</summary>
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
}

/// <summary>
/// The overlay's program beside this window's, started with this window's rights: the user's.
/// Only a window that is not elevated uses it.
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

    /// <summary>Held by the overlay while it runs (<c>crates/gt-overlay/src/main.rs</c>).</summary>
    private const string MutexName = @"Local\GPUTuner2.Overlay";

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

    public bool Start()
    {
        if (_path is null) return false;
        try
        {
            var start = new ProcessStartInfo(_path) { UseShellExecute = false, WorkingDirectory = Path.GetDirectoryName(_path)! };
            using var started = Process.Start(start);
            return started is not null;
        }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or FileNotFoundException)
        {
            return false;
        }
    }

    public bool StartWithWindows(bool on)
    {
        try
        {
            using var key = Registry.CurrentUser.CreateSubKey(RunKey);
            if (on) key.SetValue(RunValue, $"\"{_path}\"");
            else key.DeleteValue(RunValue, throwOnMissingValue: false);
            return true;
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or SecurityException or IOException)
        {
            return false;
        }
    }
}
