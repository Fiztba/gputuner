namespace GpuTuner.Ipc;

/// <summary>
/// Asks for the frame times of one program: <c>Series</c> and <c>After</c> are those of the answer
/// before, 0 at first. The window never asks; the overlay and the command line do.
/// </summary>
public sealed record GetFramesParams(long Pid, long Series, long After);

/// <summary>The frames since then, in microseconds, oldest first.</summary>
public sealed record GetFramesResult(long Series, long Next, IReadOnlyList<long> FramesUs, long Lost);
