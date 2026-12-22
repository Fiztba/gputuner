using System.Diagnostics;
using System.IO;
using System.Text;
using GpuTuner.Ipc;

namespace GpuTuner.App;

/// <summary>
/// Runs a test: starts the command line that is installed beside the window,
/// <c>gputuner test stability|compare --gpu ID --yes</c>, which announces the test to the service
/// and starts the load as its own child (docs/ARCHITECTURE.md, "Milestone 3: validation"). It has no
/// window. It goes on when the window is closed: the test belongs to the service, not to the window.
/// </summary>
internal static class TestProgram
{
    /// <summary>The command line's file name, in the window's own folder.</summary>
    public const string FileName = "gputuner.exe";

    /// <summary>Said when the program is not beside the window: it runs from somewhere else than its installed place.</summary>
    public const string NotInstalled = "Start GPUTuner from its installed folder to run a test.";

    /// <summary>Said when the program ended badly and said nothing.</summary>
    public const string SaidNothing = "The test did not begin.";

    /// <summary>What the command line puts before a line of its own.</summary>
    private const string Prefix = "gputuner: ";

    public static Task<string> RunAsync(string gpu, TestKind kind) =>
        RunAsync(Find(Environment.ProcessPath, Elevation.IsElevated, File.Exists, ProgramPlace.Check), Arguments(gpu, kind));

    /// <summary>What the program is asked, argument by argument: none is ever put together into a line here.</summary>
    internal static IReadOnlyList<string> Arguments(string gpu, TestKind kind) =>
        ["test", kind == TestKind.Comparison ? "compare" : "stability", "--gpu", gpu, "--yes"];

    /// <summary>
    /// The program beside the window's own, <paramref name="window"/>. Throws with what to say when
    /// it is not there. The file system does not tell apart "gputuner.exe" and the name the window
    /// has before it is installed, "GPUTuner.exe": that one is never started. A window that runs as
    /// administrator starts only a program that passes the trust check, as it would be started as
    /// administrator too.
    /// </summary>
    internal static string Find(
        string? window, bool elevated, Func<string, bool> exists, Func<string, PlaceVerdict> check)
    {
        if (Path.GetDirectoryName(window) is not { Length: > 0 } folder) throw new FileNotFoundException(NotInstalled);
        var program = Path.Combine(folder, FileName);
        if (string.Equals(program, window, StringComparison.OrdinalIgnoreCase) || !exists(program))
        {
            throw new FileNotFoundException(NotInstalled);
        }

        if (!elevated) return program;
        var verdict = check(program);
        return verdict.Trusted ? verdict.Program : throw new FileNotFoundException(NotInstalled);
    }

    /// <summary>
    /// Runs <paramref name="program"/> without a window and completes when it has ended: empty when
    /// it ended well, else the last thing it said. Throws when it cannot be started.
    /// </summary>
    internal static async Task<string> RunAsync(string program, IReadOnlyList<string> arguments)
    {
        var start = new ProcessStartInfo(program)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardError = true,
            StandardErrorEncoding = Encoding.UTF8,
            WorkingDirectory = Path.GetDirectoryName(program) ?? string.Empty,
        };
        foreach (var argument in arguments) start.ArgumentList.Add(argument);
        using var process = Process.Start(start) ?? throw new InvalidOperationException(SaidNothing);
        var said = await process.StandardError.ReadToEndAsync();
        await process.WaitForExitAsync();
        return process.ExitCode == 0 ? string.Empty : LastWords(said);
    }

    /// <summary>
    /// The error the command line ended with: the first line of the last thing it said. What
    /// follows it is advice for a terminal.
    /// </summary>
    internal static string LastWords(string said)
    {
        var last = said.Split('\n').Select(line => line.Trim())
            .LastOrDefault(line => line.StartsWith(Prefix, StringComparison.Ordinal));
        return last is null || last.Length == Prefix.Length
            ? SaidNothing
            : Format.WithStop(Format.Sentence(last[Prefix.Length..].TrimEnd(':')));
    }
}
