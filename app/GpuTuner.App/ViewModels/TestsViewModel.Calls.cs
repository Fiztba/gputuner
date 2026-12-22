using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TestsViewModel
{
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _reading;
    private TestKind? _starting;
    private bool _sawRun;
    private bool _stopping;
    private bool _keepPressed;
    private string _problem = string.Empty;
    private long _events;

    /// <summary>Longest wait for an answer; anything but the window's default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>
    /// Runs a test of a GPU's present settings and completes when it has ended, with what the
    /// program said when it did not begin or did not pass; empty after a pass. Tests put a
    /// function of their own here: nothing in them may start a program or load a GPU.
    /// </summary>
    internal Func<string, TestKind, Task<string>> RunTest { get; set; } = TestProgram.RunAsync;

    /// <summary>The latest read, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Reading { get; private set; } = Task.CompletedTask;

    /// <summary>
    /// The live connection; null when there is none. A new connection reads the tests at once.
    /// <paramref name="dropConnection"/> ends that connection as lost: an unanswered call counts as
    /// a lost connection, as every call of the window does.
    /// </summary>
    internal void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        _reading = false;
        if (client is not null)
        {
            // A new connection may be to a newer service, and what it says replaces everything.
            _older = false;
            _state = null;
            if (_starting is null) _problem = string.Empty;
            Reading = ReadAsync(client);
        }

        Render();
    }

    /// <summary>
    /// One <c>get_test</c>; a good answer replaces the state, unless a <c>test</c> event came while
    /// it was on its way: the event is the newer. Never throws.
    /// </summary>
    private async Task ReadAsync(ServiceClient client)
    {
        if (_reading) return;
        _reading = true;
        var events = _events;
        string? problem = null;
        Exception? unanswered = null;
        TestState? read = null;
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetTestAsync(t), Methods.GetTest, CallTimeout, CancellationToken.None);
            if (result.State is { } state) read = state;
            else problem = ReadFailedPrefix + UnreadableAnswer;
        }
        catch (OlderServiceException)
        {
            if (ReferenceEquals(_client, client)) _older = true;
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            problem = ReadFailedPrefix + Format.WithStop(ex.Message);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            problem = ReadFailedPrefix + UnreadableAnswer;
        }
        catch (TimeoutException ex)
        {
            unanswered = ex;
        }
        // Deliberately broad: nobody awaits a read started by a connection, so nothing may escape
        // it. A connection that ended is the usual cause, and the window notices that by itself.
        catch (Exception)
        {
        }
        finally
        {
            if (ReferenceEquals(_client, client)) _reading = false;
        }

        if (!ReferenceEquals(_client, client)) return;
        if (_older) _state = null;
        else if (read is not null && _events == events) Take(read);
        else if (problem is not null && _state is null) _problem = problem;
        // Listed once the service answered, whatever it said: only one that does not know tests
        // has no page for them.
        List(!_older && (_state is not null || problem is not null));
        Render();
        if (unanswered is not null) _dropConnection?.Invoke(unanswered);
    }

    /// <summary>Start test: the stability test of what is applied to the selected GPU. Never throws.</summary>
    public Task StartAsync() => CanStart ? RunAsync(TestKind.Stability) : Task.CompletedTask;

    /// <summary>Compare: what is applied against the GPU's own settings. Never throws.</summary>
    public Task CompareAsync() => CanCompare ? RunAsync(TestKind.Comparison) : Task.CompletedTask;

    /// <summary>
    /// Has a test of the selected GPU's present settings run, and shows why when it does not begin.
    /// How it goes and what it came to arrives from the service. Never throws.
    /// </summary>
    private async Task RunAsync(TestKind kind)
    {
        if (_gpu is not { } gpu) return;
        (_starting, _sawRun, _keepPressed, _problem) = (kind, false, false, string.Empty);
        var before = Newest;
        Render();
        string said;
        try
        {
            said = await RunTest(gpu, kind);
        }
        // Deliberately broad: whatever kept the program from running, the page says that.
        catch (Exception ex)
        {
            said = Format.WithStop(Format.Sentence(ex.Message));
        }

        // What it says after a test that ran is on the page already, from the service. A test can
        // end before the window heard of it: then its result is there and says more.
        if (said.Length > 0 && !_sawRun)
        {
            if (_client is { } client) await ReadAsync(client);
            if (!_sawRun && Newest?.Result == before?.Result) _problem = said;
        }

        _starting = null;
        Render();
    }

    /// <summary>Stop: has the test under way stopped, whoever started it. It ends a moment later. Never throws.</summary>
    public async Task StopAsync()
    {
        if (!CanStop || _client is not { } client) return;
        (_stopping, _problem) = (true, string.Empty);
        Render();
        try
        {
            var events = _events;
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.CancelTestAsync(t), Methods.CancelTest, CallTimeout, CancellationToken.None);
            if (ReferenceEquals(_client, client) && _events == events && result.State is { } state) Take(state);
        }
        catch (ServiceErrorException ex) when (ex.Code == ErrorCode.NotAvailable)
        {
            // It ended meanwhile: the event says so.
        }
        catch (ServiceErrorException ex)
        {
            _problem = NotStoppedPrefix + Format.WithStop(Format.Sentence(ex.Message));
        }
        catch (TimeoutException ex)
        {
            _problem = StopNoAnswer;
            if (ReferenceEquals(_client, client)) _dropConnection?.Invoke(ex);
        }
        // Deliberately broad: a button's handler. The connection is gone, and the window says that.
        catch (Exception)
        {
        }
        finally
        {
            _stopping = false;
            Render();
        }
    }

    /// <summary>Keep: the profile on trial, as its row on the Profiles page keeps it. Never throws.</summary>
    public async Task KeepAsync()
    {
        if (Trial is not { CanKeep: true } row) return;
        _keepPressed = true;
        await _tuning.KeepProfileAsync(row.Id);
        Render();
    }
}
