using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// Keep inside the two minutes after a reload of the graphics driver whose check passed at once:
/// the service refuses it until they are over, and its state names how many seconds are left
/// (<see cref="OverrideState.KeepPossibleInS"/>). While a state that names them is shown, "Keep" is
/// off and one line says when it becomes available. It comes on again with the first state that
/// names no wait: the <c>override</c> event the service sends when the two minutes end, or the one
/// read this page makes at that time (not a poll: one read per wait the service names).
/// </summary>
public sealed partial class OverrideViewModel
{
    /// <summary>
    /// For each GPU whose state names a wait: when Keep becomes available, by <see cref="Now"/>, and
    /// the number of that wait, so that only the read of a GPU's latest one is made.
    /// </summary>
    private readonly Dictionary<string, (DateTimeOffset At, long Wait)> _keepAt = new(StringComparer.Ordinal);

    /// <summary>Counts the waits noted.</summary>
    private long _keepWaits;

    /// <summary>Waits the given time before the page reads again for Keep. Tests give their own.</summary>
    internal Func<TimeSpan, Task> KeepDelay { get; set; } = Task.Delay;

    /// <summary>How long after the time the service named the page reads again.</summary>
    internal static readonly TimeSpan KeepReadMargin = TimeSpan.FromSeconds(1);

    /// <summary>The longest wait a state's seconds are taken for; anything above it counts as this.</summary>
    internal static readonly TimeSpan LongestKeepWait = TimeSpan.FromHours(1);

    /// <summary>True while the state shown says that Keep is refused for some seconds yet.</summary>
    private bool KeepWaits => Shown is { Status: OverrideStatus.OnTrial, KeepPossibleInS: not null };

    /// <summary>When Keep becomes available, while the state shown names a wait; empty otherwise.</summary>
    public string KeepWaitLine =>
        KeepWaits && _gpu is { } gpu && _keepAt.TryGetValue(gpu, out var wait) ? KeepAvailableText(wait.At) : string.Empty;

    public bool HasKeepWaitLine => KeepWaitLine.Length > 0;

    /// <summary>The same wait in the trial bar's few words: "Keep is possible at 16:03:01."; empty without one.</summary>
    internal string KeepShortLine =>
        KeepWaits && _gpu is { } gpu && _keepAt.TryGetValue(gpu, out var wait) ? KeepPossibleText(wait.At) : string.Empty;

    internal static string KeepPossibleText(DateTimeOffset at) =>
        "Keep is possible at " + at.ToLocalTime().ToString("HH:mm:ss", System.Globalization.CultureInfo.InvariantCulture) + ".";

    /// <summary>
    /// Notes what <paramref name="state"/>, just stored for <paramref name="gpu"/>, says of Keep,
    /// and for a wait starts the one read at its end.
    /// </summary>
    private void NoteKeepWait(string gpu, OverrideState state)
    {
        if (state is not { Status: OverrideStatus.OnTrial, KeepPossibleInS: { } seconds })
        {
            _keepAt.Remove(gpu);
            return;
        }

        // Bounded before it becomes a time: a figure far beyond what the service means (two
        // minutes) is taken as the longest wait, after which the page reads again and the
        // service says how long is left then. Keep stays off for as long as a state names a wait.
        var left = TimeSpan.FromSeconds(Math.Clamp(seconds, 0, (long)LongestKeepWait.TotalSeconds));
        var wait = ++_keepWaits;
        var now = Now();
        _keepAt[gpu] = (now <= DateTimeOffset.MaxValue - left ? now + left : DateTimeOffset.MaxValue, wait);
        _ = ReadWhenKeepPossibleAsync(gpu, wait, left + KeepReadMargin);
    }

    /// <summary>
    /// Once the wait the state named has passed, reads the GPU again if it is still selected and
    /// no later state has named another wait or none. Only reads; never throws.
    /// </summary>
    private async Task ReadWhenKeepPossibleAsync(string gpu, long wait, TimeSpan delay)
    {
        try
        {
            await KeepDelay(delay);
        }
        // Deliberately broad: a delay that fails costs this one read; the event still comes.
        catch (Exception)
        {
            return;
        }

        if (!_keepAt.TryGetValue(gpu, out var latest) || latest.Wait != wait) return;
        if (!string.Equals(gpu, _gpu, StringComparison.Ordinal)) return;
        StartRead();
    }
}
