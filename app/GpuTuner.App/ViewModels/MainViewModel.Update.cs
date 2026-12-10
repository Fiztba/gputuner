using System.ComponentModel;
using System.Diagnostics;
using System.IO;

namespace GpuTuner.App.ViewModels;

/// <summary>The file a window runs from, as it was when looked at: when it was last written, and its length.</summary>
public readonly record struct ProgramFile(DateTime WrittenUtc, long Length);

/// <summary>
/// A window that was replaced while it was open (an update put a new program where this one was
/// started from) says so in one bar and offers to start again (docs/ARCHITECTURE.md, "A window
/// that was replaced says so and offers to start again"). It goes on as the old build until the
/// user restarts it: nothing is restarted without the user.
/// </summary>
public sealed partial class MainViewModel
{
    /// <summary>The bar's title.</summary>
    public const string ReplacedTitleText = "GPUTuner was updated";

    /// <summary>The bar's line.</summary>
    public const string ReplacedText = "This window is from before the update.";

    /// <summary>The bar's line once a restart was tried and the new window did not start.</summary>
    public const string NotRestartedText = "It could not be restarted. Close it and open GPUTuner again.";

    /// <summary>The label of the bar's button.</summary>
    public const string RestartLabel = "Restart";

    private ProgramFile? _startedFrom;
    private bool _startedFromRead;
    private bool _isReplaced;
    private bool _restartFailed;

    /// <summary>
    /// Reads the file this window runs from; null when it is gone or cannot be read. Tests put
    /// a function of their own here.
    /// </summary>
    public Func<ProgramFile?> ReadProgram { get; set; } = ReadOwnProgram;

    /// <summary>Starts the program this window runs from once more; false when it did not start. Tests put their own here.</summary>
    public Func<bool> StartAgain { get; set; } = StartOwnProgram;

    /// <summary>True once the file this window runs from was found to be another than at its start.</summary>
    public bool IsReplaced
    {
        get => _isReplaced;
        private set => Set(ref _isReplaced, value);
    }

    public string ReplacedTitle => ReplacedTitleText;

    /// <summary>The bar's line: that the window is the old one, or that a restart did not work.</summary>
    public string ReplacedMessage => _restartFailed ? NotRestartedText : ReplacedText;

    public string RestartText => RestartLabel;

    /// <summary>
    /// Notes the file the window runs from. Called once, when the window starts; a later call
    /// changes nothing.
    /// </summary>
    public void NoteProgram()
    {
        if (_startedFromRead) return;
        _startedFromRead = true;
        _startedFrom = Read();
    }

    /// <summary>
    /// Looks at the file the window runs from again. A file that is there and differs in time
    /// or length from the one noted means the window was replaced; a file that is gone or
    /// cannot be read means nothing. Called on the UI thread; never throws.
    /// </summary>
    public void CheckReplaced()
    {
        if (_isReplaced || _startedFrom is not { } before) return;
        if (Read() is { } now && now != before) IsReplaced = true;
    }

    /// <summary>
    /// Starts the program again and, once it has started, ends this window. Where it does not
    /// start, the bar says so and the window goes on.
    /// </summary>
    public void RestartWindow()
    {
        bool started;
        try
        {
            started = StartAgain();
        }
        // Deliberately broad: whatever kept the program from starting, the bar says it did not.
        catch (Exception)
        {
            started = false;
        }

        if (started)
        {
            TuningCard.ShutDown();
            return;
        }

        _restartFailed = true;
        Raise(nameof(ReplacedMessage));
    }

    private ProgramFile? Read()
    {
        try
        {
            return ReadProgram();
        }
        // Deliberately broad: a file that could not be looked at says nothing.
        catch (Exception)
        {
            return null;
        }
    }

    private static ProgramFile? ReadOwnProgram()
    {
        if (Environment.ProcessPath is not { Length: > 0 } path) return null;
        try
        {
            var file = new FileInfo(path);
            return file.Exists ? new ProgramFile(file.LastWriteTimeUtc, file.Length) : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or System.Security.SecurityException)
        {
            return null;
        }
    }

    private static bool StartOwnProgram()
    {
        if (Environment.ProcessPath is not { Length: > 0 } path) return false;
        try
        {
            // Not through the shell: the new window has the rights this one has.
            using var started = Process.Start(new ProcessStartInfo(path) { UseShellExecute = false });
            return started is not null;
        }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or IOException)
        {
            return false;
        }
    }
}
