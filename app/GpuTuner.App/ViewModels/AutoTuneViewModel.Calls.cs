using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class AutoTuneViewModel
{
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _starting;
    private bool _sawRun;
    private bool _stopping;
    private bool _discarding;
    private string _problem = string.Empty;
    private long _events;

    /// <summary>Longest wait for an answer; anything but the window's default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>
    /// Runs a search on a GPU for a goal, or without one goes on with what was cut short, and completes
    /// when it has ended, with what the program said when it did not begin or found nothing. Tests put a function
    /// of their own here: nothing in them may start a program or load a GPU.
    /// </summary>
    internal Func<string, SearchGoal?, Task<string>> RunSearch { get; set; } = TestProgram.SearchAsync;

    /// <summary>The latest read, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Reading { get; private set; } = Task.CompletedTask;

    /// <summary>
    /// The live connection; null when there is none. A new connection reads the state at once; what
    /// was shown stays until then, as a reset of the graphics driver drops the connection during a
    /// search. <paramref name="dropConnection"/> ends that connection as lost.
    /// </summary>
    internal void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        if (client is not null) Reading = ReadAsync(client);
        Render();
    }

    /// <summary>
    /// One <c>get_search</c>; a good answer replaces the state, unless a <c>search</c> event came
    /// while it was on its way: the event is the newer. Never throws.
    /// </summary>
    private async Task ReadAsync(ServiceClient client)
    {
        var events = _events;
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetSearchAsync(t), Methods.GetSearch, CallTimeout, CancellationToken.None);
            if (ReferenceEquals(_client, client) && _events == events && result.State is { } state) Take(state);
        }
        catch (OlderServiceException)
        {
            // It has no auto-tuner, so the page offers none.
            if (!ReferenceEquals(_client, client)) return;
            (_state, _asked) = (null, false);
            Render();
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            if (!ReferenceEquals(_client, client)) return;
            _problem = ReadFailedPrefix + Format.WithStop(ex.Message);
            Render();
        }
        catch (TimeoutException ex)
        {
            if (ReferenceEquals(_client, client)) _dropConnection?.Invoke(ex);
        }
        // Deliberately broad: nobody awaits a read started by a connection, so nothing may escape
        // it. A connection that ended is the usual cause, and the window notices that by itself.
        catch (Exception)
        {
        }
    }

    /// <summary>Auto-tune: the page asks whether to start.</summary>
    public void Open()
    {
        if (!ShowsOpen || !CanOpen) return;
        (_asked, _problem) = (true, string.Empty);
        Render();
    }

    /// <summary>Cancel: the page is as it was.</summary>
    public void Close()
    {
        if (_starting) return;
        (_asked, _problem) = (false, string.Empty);
        Render();
    }

    /// <summary>Start. Never throws.</summary>
    public Task StartAsync() => IsAsked && CanStart ? RunAsync(Goal) : Task.CompletedTask;

    /// <summary>Try lower: goes on with the search that was cut short, below the value it was at. Never throws.</summary>
    public Task TryLowerAsync() => HasLeft && CanStart ? RunAsync(goal: null) : Task.CompletedTask;

    /// <summary>
    /// Has a search run, and shows why when it does not begin. How it goes and what it came to
    /// arrives from the service.
    /// </summary>
    private async Task RunAsync(SearchGoal? goal)
    {
        if (_gpu is not { } gpu) return;
        (_starting, _sawRun, _problem) = (true, false, string.Empty);
        var before = _state?.Last;
        Render();
        string said;
        try
        {
            said = await RunSearch(gpu, goal);
        }
        // Deliberately broad: whatever kept the program from running, the page says that.
        catch (Exception ex)
        {
            said = Format.WithStop(Format.Sentence(ex.Message));
        }

        // What it says after a search that ran is on the page already, from the service. One can end
        // before the window heard of it: then its result is there and says more.
        if (said.Length > 0 && !_sawRun)
        {
            if (_client is { } client) await ReadAsync(client);
            if (!_sawRun && Equals(_state?.Last?.AtUnixS, before?.AtUnixS)) _problem = said;
            else _asked = false;
        }

        _starting = false;
        Render();
    }

    /// <summary>Stop: whoever started it. What was applied before is applied again a moment later. Never throws.</summary>
    public async Task StopAsync()
    {
        if (!CanStop) return;
        _stopping = true;
        await CallAsync(Methods.CancelSearch, (client, ct) => client.CancelSearchAsync(ct), NotStoppedPrefix);
        _stopping = false;
        Render();
    }

    /// <summary>Discard: the search that was cut short is forgotten. Never throws.</summary>
    public async Task DiscardAsync()
    {
        if (!HasLeft || !CanDiscard) return;
        _discarding = true;
        await CallAsync(Methods.DiscardSearch, (client, ct) => client.DiscardSearchAsync(ct), NotDiscardedPrefix);
        _discarding = false;
        Render();
    }

    private async Task CallAsync(
        string method, Func<ServiceClient, CancellationToken, Task<SearchStateResult>> call, string notDone)
    {
        if (_client is not { } client) return;
        _problem = string.Empty;
        Render();
        try
        {
            var events = _events;
            var result = await MainViewModel.WithTimeoutAsync(t => call(client, t), method, CallTimeout, CancellationToken.None);
            if (ReferenceEquals(_client, client) && _events == events && result.State is { } state) Take(state);
        }
        catch (ServiceErrorException ex) when (ex.Code == ErrorCode.NotAvailable && method == Methods.CancelSearch)
        {
            // It ended meanwhile: the event says so.
        }
        catch (ServiceErrorException ex)
        {
            _problem = notDone + Format.WithStop(Format.Sentence(ex.Message));
        }
        catch (TimeoutException ex)
        {
            _problem = NoAnswer;
            if (ReferenceEquals(_client, client)) _dropConnection?.Invoke(ex);
        }
        // Deliberately broad: a button's handler. The connection is gone, and the window says that.
        catch (Exception)
        {
        }
    }

    /// <summary>Keep: the profile it made, as its row on the Profiles page keeps it. Never throws.</summary>
    public Task KeepAsync() => Found is { } found ? _tuning.KeepProfileAsync(found.Row.Id) : Task.CompletedTask;

    /// <summary>Put back: the GPU's own settings again; the profile stays in the list. Never throws.</summary>
    public Task PutBackAsync() => IsDone ? _tuning.PutBackAsync() : Task.CompletedTask;
}
