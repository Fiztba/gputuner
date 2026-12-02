using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class CpuCapViewModel
{
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _reading;
    private long _events;

    /// <summary>Longest wait for a read; anything but the window's default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>The block's latest read, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Busy { get; private set; } = Task.CompletedTask;

    /// <summary>True while no read is in flight. For tests to wait on.</summary>
    internal bool IsIdle => !_reading;

    /// <summary>
    /// The live connection the block reads through; null when there is none. A new connection
    /// reads the cap at once. <paramref name="dropConnection"/> ends that connection as lost: an
    /// unanswered read counts as a lost connection, as every call of the window does.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        // Whatever was read belongs to the connection before; it stays as old.
        _fresh = false;
        _reading = false;
        if (client is not null)
        {
            // A new connection may be to a newer service, and earlier failures are its to repeat.
            _older = false;
            _problem = null;
        }

        Render();
        StartRead();
    }

    /// <summary>Reads the cap again, with the page's "Read again". Never throws.</summary>
    public Task ReadAgainAsync()
    {
        StartRead();
        return Busy;
    }

    private void StartRead()
    {
        if (_client is not { } client || _older || _reading) return;
        Busy = ReadAsync(client);
    }

    /// <summary>
    /// One <c>get_cpu_cap</c>; a good answer replaces the state whole, unless a <c>cpu_cap</c>
    /// event came while it was on its way: the event is the newer. Anything else leaves the state
    /// as it was, marked old, with one quiet line that says why. Never throws.
    /// </summary>
    private async Task ReadAsync(ServiceClient client)
    {
        _reading = true;
        var events = _events;
        Render();
        string? problem = null;
        Exception? unanswered = null;
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetCpuCapAsync(t), Methods.GetCpuCap, CallTimeout, CancellationToken.None);
            if (!ReferenceEquals(_client, client)) return;
            if (result.State is not { } state)
            {
                problem = ReadFailed + UnreadableAnswer;
            }
            else
            {
                if (_events == events) _state = state;
                _fresh = true;
            }
        }
        catch (OlderServiceException)
        {
            if (ReferenceEquals(_client, client)) _older = true;
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            problem = ReadFailed + Format.WithStop(ex.Message);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            problem = ReadFailed + UnreadableAnswer;
        }
        catch (TimeoutException ex)
        {
            problem = NoAnswer;
            unanswered = ex;
        }
        // Deliberately broad: nobody awaits a read started by a connection, so nothing may escape
        // it. A connection that ended is the usual cause, and the window notices that by itself;
        // "come back later" is the session's to handle.
        catch (Exception)
        {
            problem = ConnectionLost;
        }
        finally
        {
            if (ReferenceEquals(_client, client)) _reading = false;
        }

        if (!ReferenceEquals(_client, client)) return;
        _problem = problem;
        if (problem is not null) _fresh = false;
        Render();
        if (unanswered is not null) _dropConnection?.Invoke(unanswered);
    }
}
