using System.Text.Json;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    private readonly HashSet<string> _stale = new(StringComparer.Ordinal);
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _calling;
    private bool _reading;

    /// <summary>Longest wait for one answer; anything but the default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>The card's own read in flight, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Reading { get; private set; } = Task.CompletedTask;

    /// <summary>
    /// The live connection the card's calls go through; null when there is none.
    /// <paramref name="dropConnection"/> ends that connection as lost: an unanswered call counts
    /// as a lost connection, and the next one reads again what is applied.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        if (client is null) _stale.Clear();
        RaiseEnabled();
        Pump();
    }

    /// <summary>Sends the slider's value to the service. Reports its outcome on the card; never throws.</summary>
    public Task ApplyAsync() =>
        CanApply && _client is { } client && _gpu is { } gpu ? CallAsync(client, gpu, _sliderMc) : Task.CompletedTask;

    /// <summary>
    /// Asks the service to put back what was there before this app's first change. Reports its
    /// outcome on the card; never throws.
    /// </summary>
    public Task PutBackAsync() =>
        CanPutBack && _client is { } client && _gpu is { } gpu ? CallAsync(client, gpu, null) : Task.CompletedTask;

    /// <summary>
    /// Reads the controls and the tuning state of one GPU, both or neither. An older service and
    /// any refusal come back as an answer of their kind. What is about the whole connection is
    /// thrown: <c>starting</c> and <c>busy</c> (<see cref="ServiceErrorException"/>), no answer
    /// in time (<see cref="TimeoutException"/>) and a connection that ended.
    /// </summary>
    internal static async Task<TuningLoad> ReadAsync(
        ServiceClient client, string gpu, TimeSpan timeout, CancellationToken ct)
    {
        try
        {
            var controls = await MainViewModel.WithTimeoutAsync(
                t => client.GetControlsAsync(gpu, t), Methods.GetControls, timeout, ct);
            var state = (await MainViewModel.WithTimeoutAsync(
                t => client.GetTuningStateAsync(gpu, t), Methods.GetTuningState, timeout, ct)).State;
            if (controls.Controls is null || state is null) return TuningLoad.Unreadable(UnreadableAnswer);
            if (!string.Equals(controls.Gpu, gpu, StringComparison.Ordinal)
                || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal))
            {
                // Showing one GPU's limit under another GPU's name would be worse than showing none.
                return TuningLoad.Unreadable(WrongGpuAnswer);
            }

            return TuningLoad.Loaded(
                controls.Controls.FirstOrDefault(c => c is { Id: ControlId.GpuTempLimit }), state);
        }
        catch (OlderServiceException)
        {
            return TuningLoad.OlderService;
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            return TuningLoad.Unreadable(Format.Sentence(ex.Message));
        }
        catch (ServiceDisconnectedException ex) when (IsUnreadableAnswer(ex, client))
        {
            return TuningLoad.Unreadable(UnreadableAnswer);
        }
    }

    /// <summary>
    /// True when <paramref name="ex"/> is about one answer this version cannot read, with the
    /// connection itself still good. <see cref="ServiceClient"/> reports both that and a
    /// connection that ended with the same exception type.
    /// </summary>
    private static bool IsUnreadableAnswer(ServiceDisconnectedException ex, ServiceClient client) =>
        ex.InnerException is JsonException or KeyNotFoundException
        || (ex.InnerException is null && client.IsConnected);

    /// <summary>
    /// One Apply (<paramref name="applyMc"/> set) or Put back (null), then a fresh read of the
    /// GPU. Nothing on the card changes until both are in: the result line, the values and the
    /// state of the control then change together. When the outcome cannot be known the card
    /// says so, keeps what it showed, and has the connection dropped so that the next one reads
    /// what is really applied.
    /// </summary>
    private async Task CallAsync(ServiceClient client, string gpu, long? applyMc)
    {
        _calling = true;
        RaiseEnabled();
        try
        {
            string message;
            var carriedOut = false;
            TuningState? answered = null;
            try
            {
                // The awaits keep the UI context, so everything after them runs on the UI thread.
                if (applyMc is { } valueMc)
                {
                    var result = await MainViewModel.WithTimeoutAsync(
                        t => client.ApplyAsync(gpu, new TuningValues { GpuTempLimitMc = valueMc }, t),
                        Methods.Apply, CallTimeout, CancellationToken.None);
                    answered = result.State;
                    message = AppliedMessage(result);
                }
                else
                {
                    var result = await MainViewModel.WithTimeoutAsync(
                        t => client.RevertAsync(gpu, t), Methods.Revert, CallTimeout, CancellationToken.None);
                    answered = result.State;
                    message = RestoredMessage(result);
                }

                carriedOut = true;
            }
            catch (OlderServiceException)
            {
                // The service does not know the method after all: the card is off, as it is
                // when the service says so while the session is read.
                if (!ReferenceEquals(_client, client)) return;
                Store(gpu, TuningLoad.OlderService);
                Report(string.Empty, isError: false);
                Render();
                return;
            }
            catch (ServiceErrorException ex) when (MainViewModel.IsComeBackLater(ex))
            {
                // The service did not look at the request. Nothing changed, so nothing is read again.
                if (_client is null || ReferenceEquals(_client, client))
                {
                    Report(RefusedMessage(applyMc is not null, ex), isError: true);
                }

                return;
            }
            catch (ServiceErrorException ex)
            {
                // An answer: the service refused, or wrote and put back. It says which.
                message = RefusedMessage(applyMc is not null, ex);
            }
            catch (TimeoutException ex)
            {
                // The request was sent and may still be carried out.
                Abandon(client, OutcomeUnknown, ex);
                return;
            }
            catch (ServiceDisconnectedException ex) when (IsUnreadableAnswer(ex, client))
            {
                // Answered, but not in words this version knows. The read below shows what holds.
                message = UnreadableResult;
            }
            // Deliberately broad. A connection that ended is the usual cause; whatever else it
            // is, the outcome is not known, and the caller is a button's handler that must not
            // be handed an exception.
            catch (Exception ex)
            {
                Abandon(client, ConnectionLost, ex);
                return;
            }

            TuningLoad load;
            try
            {
                _stale.Remove(gpu);
                load = await ReadAsync(client, gpu, CallTimeout, CancellationToken.None);
            }
            // Deliberately broad, for the same reasons: no answer, "come back later", a lost
            // connection or anything else leaves the card without a fresh read to show.
            catch (Exception ex)
            {
                Abandon(client, message + " " + ThenSilent, ex);
                return;
            }

            // A session that ended meanwhile has taken the card over; this answer is not for it.
            if (!ReferenceEquals(_client, client)) return;
            if (load.Kind == TuningLoadKind.Unreadable && answered is not null)
            {
                load = load with { State = answered };
            }

            Store(gpu, load);
            if (!string.Equals(gpu, _gpu, StringComparison.Ordinal))
            {
                // Another GPU was selected meanwhile: the result line would be about the wrong one.
                if (load.Kind == TuningLoadKind.OlderService) Render();
                return;
            }

            // After a change that held, the slider rests on the new value again.
            if (carriedOut) _sliderMoved = false;
            Report(message, isError: !carriedOut);
            Render();
        }
        finally
        {
            _calling = false;
            RaiseEnabled();
            Pump();
        }
    }

    /// <summary>
    /// Says that the outcome is not known and has the connection dropped. What the card showed
    /// stays as it was: nothing of the unfinished call is shown.
    /// </summary>
    private void Abandon(ServiceClient client, string message, Exception cause)
    {
        if (ReferenceEquals(_client, client))
        {
            var drop = _dropConnection;
            SetClient(null);
            Report(message, isError: true);
            drop?.Invoke(cause);
        }
        else if (_client is null)
        {
            // The session ended first and took the connection away; the card still shows that
            // session, so the line still belongs on it. A newer session, once it is shown,
            // has read what is really applied and needs no line about the old call.
            Report(message, isError: true);
        }
    }

    /// <summary>Puts one answer in place. An older service is older for every GPU.</summary>
    private void Store(string gpu, TuningLoad load)
    {
        if (load.Kind != TuningLoadKind.OlderService)
        {
            _loads[gpu] = load;
            return;
        }

        foreach (var known in _loads.Keys.ToList()) _loads[known] = load;
    }

    /// <summary>Starts reading the GPUs that events marked as changed, unless a call is running.</summary>
    private void Pump()
    {
        if (_reading || _calling || _client is null || _stale.Count == 0) return;
        _reading = true;
        RaiseEnabled();
        Reading = ReadStaleAsync();
    }

    private async Task ReadStaleAsync()
    {
        try
        {
            while (_client is { } client && NextStale() is { } gpu)
            {
                TuningLoad load;
                try
                {
                    load = await ReadAsync(client, gpu, CallTimeout, CancellationToken.None);
                }
                // Deliberately broad: nobody awaits this read, so nothing may escape it.
                catch (Exception ex)
                {
                    // No answer, or the service said to come back: the next connection reads
                    // everything again. The card keeps what it showed until then.
                    if (!ReferenceEquals(_client, client)) return;
                    var drop = _dropConnection;
                    SetClient(null);
                    drop?.Invoke(ex);
                    return;
                }

                if (!ReferenceEquals(_client, client)) return;
                var changed = !_loads.TryGetValue(gpu, out var before) || !before.Equals(load);
                Store(gpu, load);
                if (!changed) continue;
                var shown = string.Equals(gpu, _gpu, StringComparison.Ordinal)
                    || load.Kind == TuningLoadKind.OlderService;
                if (!shown) continue;
                // The result line described what was there before this change.
                Report(string.Empty, isError: false);
                Render();
            }
        }
        finally
        {
            _reading = false;
            RaiseEnabled();
        }
    }

    /// <summary>The next GPU to read again; marks for GPUs this session does not list are dropped.</summary>
    private string? NextStale()
    {
        while (_stale.Count > 0)
        {
            var gpu = _stale.First();
            _stale.Remove(gpu);
            if (_loads.ContainsKey(gpu)) return gpu;
        }

        return null;
    }
}
