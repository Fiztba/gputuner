using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// What a call of the CPU limits came to: its line, whether it was done, whether it was refused for
/// want of rights, and whether its outcome is not known (the connection is then dropped).
/// </summary>
internal sealed record CpuOutcome(string Line, bool Done, bool ForRights = false, bool Unknown = false);

public sealed partial class CpuCapViewModel
{
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _reading;
    private long _events;

    /// <summary>Longest wait for an answer; anything but the window's default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>The latest read, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Busy { get; private set; } = Task.CompletedTask;

    /// <summary>True while no read is in flight. For tests to wait on.</summary>
    internal bool IsIdle => !_reading;

    /// <summary>
    /// The live connection; null when there is none. A new connection reads the limits at once.
    /// <paramref name="dropConnection"/> ends that connection as lost: an unanswered call counts as
    /// a lost connection, as every call of the window does.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        _reading = false;
        if (client is not null)
        {
            // A new connection may be to a newer service, and earlier failures are its to repeat.
            _older = false;
            _problem = null;
        }

        Allow(_mayAct);
        Render();
        StartRead();
    }

    private void StartRead()
    {
        if (_client is not { } client || _older || _reading) return;
        Busy = ReadAsync(client);
    }

    /// <summary>
    /// One <c>get_cpu_cap</c>; a good answer replaces the state, unless a <c>cpu_cap</c> event came
    /// while it was on its way: the event is the newer. Never throws.
    /// </summary>
    private async Task ReadAsync(ServiceClient client)
    {
        _reading = true;
        var events = _events;
        string? problem = null;
        Exception? unanswered = null;
        CpuCapState? read = null;
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetCpuCapAsync(t), Methods.GetCpuCap, CallTimeout, CancellationToken.None);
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
        if (_older) ClearRows();
        if (read is not null && _events == events) Show(read);
        else
        {
            if (problem is not null && _state is null) _problem = problem;
            Render();
        }

        if (unanswered is not null) _dropConnection?.Invoke(unanswered);
    }

    private void ClearRows()
    {
        Rows.Clear();
        _state = null;
    }

    /// <summary>
    /// Sends the moved rows' limits in one <c>set_cpu_cap</c>, a "No limit" as null. Null when
    /// there is nothing to send or no connection. Never throws.
    /// </summary>
    internal Task<CpuOutcome?> SendLimitsAsync()
    {
        var moved = Rows.Where(row => row.Moved).Select(row => new CpuLimit(row.Class, row.Limit)).ToList();
        if (moved.Count == 0 || _client is not { } client) return Task.FromResult<CpuOutcome?>(null);
        return CallAsync(client, t => client.SetCpuLimitsAsync(moved, t), Methods.SetCpuCap, AppliedWords, NotAppliedPrefix);
    }

    /// <summary>Takes every limit away with <c>clear_cpu_cap</c>. Null without a connection. Never throws.</summary>
    internal Task<CpuOutcome?> ClearAsync()
    {
        if (_client is not { } client) return Task.FromResult<CpuOutcome?>(null);
        return CallAsync(client, t => client.ClearCpuCapAsync(t), Methods.ClearCpuCap, TakenAwayWords, NotTakenAwayPrefix);
    }

    private async Task<CpuOutcome?> CallAsync(
        ServiceClient client, Func<CancellationToken, Task<CpuCapResult>> send, string method, string done, string refusedPrefix)
    {
        IsCalling = true;
        Allow(_mayAct);
        try
        {
            var result = await MainViewModel.WithTimeoutAsync(send, method, CallTimeout, CancellationToken.None);
            if (!ReferenceEquals(_client, client)) return null;
            if (result.State is not { } state) return new CpuOutcome(refusedPrefix + UnreadableAnswer, false);
            _events++;
            foreach (var row in Rows) row.Rest();
            Show(state);
            return new CpuOutcome(done, true);
        }
        catch (OlderServiceException)
        {
            return new CpuOutcome(OlderService, false);
        }
        catch (ServiceErrorException ex)
        {
            return new CpuOutcome(refusedPrefix + Format.WithStop(ex.Message), false, ForRights: ex is NotPermittedException);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            return new CpuOutcome(refusedPrefix + UnreadableAnswer, false);
        }
        catch (TimeoutException ex)
        {
            if (ReferenceEquals(_client, client)) _dropConnection?.Invoke(ex);
            return new CpuOutcome(NoAnswer, false, Unknown: true);
        }
        // Deliberately broad: the caller is a button's handler, and the outcome is not known.
        catch (Exception)
        {
            return new CpuOutcome(ConnectionLost, false, Unknown: true);
        }
        finally
        {
            IsCalling = false;
            Allow(_mayAct);
            Render();
        }
    }
}
