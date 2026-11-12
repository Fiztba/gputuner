using System.Diagnostics;
using System.Windows.Threading;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A thread with a WPF dispatcher of its own, standing in for the window's UI thread. A view
/// model that is started on it has its awaits and its posted updates run there, one at a time,
/// exactly as in the window. Tests read and change the view model only through
/// <see cref="Run{T}"/>, so that they never see an update half made.
/// </summary>
internal sealed class UiThread : IDisposable
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(15);
    private readonly Thread _thread;
    private readonly Dispatcher _dispatcher;

    public UiThread()
    {
        var ready = new TaskCompletionSource<Dispatcher>(TaskCreationOptions.RunContinuationsAsynchronously);
        _thread = new Thread(() =>
        {
            ready.SetResult(Dispatcher.CurrentDispatcher);
            Dispatcher.Run();
        })
        {
            IsBackground = true,
            Name = "test UI thread",
        };
        _thread.SetApartmentState(ApartmentState.STA);
        _thread.Start();
        _dispatcher = ready.Task.GetAwaiter().GetResult();
    }

    /// <summary>What a window hands its view model to marshal updates: queue it, do not wait.</summary>
    public void Post(Action action) => _dispatcher.BeginInvoke(action);

    public Task<T> Run<T>(Func<T> read) => _dispatcher.InvokeAsync(read).Task;

    public Task Run(Action action) => _dispatcher.InvokeAsync(action).Task;

    /// <summary>Starts <paramref name="action"/> on the UI thread and waits until it has run to its end.</summary>
    public Task RunAsync(Func<Task> action) => _dispatcher.InvokeAsync(action).Task.Unwrap();

    /// <summary>The same for an action that has a result.</summary>
    public Task<T> RunAsync<T>(Func<Task<T>> action) => _dispatcher.InvokeAsync(action).Task.Unwrap();

    /// <summary>Waits until <paramref name="condition"/>, asked on the UI thread, holds.</summary>
    public async Task Until(Func<bool> condition, string what)
    {
        var clock = Stopwatch.StartNew();
        while (!await Run(condition))
        {
            Assert.True(clock.Elapsed < Patience, "Timed out waiting until " + what + ".");
            await Task.Delay(15);
        }
    }

    public void Dispose()
    {
        _dispatcher.InvokeShutdown();
        _thread.Join(TimeSpan.FromSeconds(5));
    }
}
