using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class OverrideViewModel
{
    /// <summary>The longest a write of the page may take before its outcome counts as unknown: a removal puts a limit back first.</summary>
    internal static readonly TimeSpan DefaultWriteTimeout = TimeSpan.FromSeconds(20);

    private readonly HashSet<string> _inFlight = new(StringComparer.Ordinal);
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _calling;

    /// <summary>Longest wait for a read; anything but the window's default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>Longest wait for a write; anything but the default is for tests.</summary>
    internal TimeSpan WriteTimeout { get; set; } = DefaultWriteTimeout;

    /// <summary>The page's latest read or call, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Busy { get; private set; } = Task.CompletedTask;

    /// <summary>The section of the page a call's outcome line belongs under.</summary>
    private enum Part { Plan, Foreign, KeepRemove, Allow, Reload, Image }

    /// <summary>
    /// One request of the page, with the words for each way it can end. <see cref="Send"/>
    /// makes it and turns the answer into the outcome line; <see cref="OnRefusal"/> may give
    /// another line for a refusal (null: the service's sentence).
    /// </summary>
    private sealed record PageCall(
        string Method,
        Part Part,
        string RefusedPrefix,
        string What,
        bool Writes,
        Func<ServiceClient, CancellationToken, Task<(string Message, bool Failed)>> Send)
    {
        public Func<ServiceClient, ServiceErrorException, Task<string?>>? OnRefusal { get; init; }
    }

    /// <summary>
    /// The live connection the page reads and calls through; null when there is none. A new
    /// connection reads the selected GPU at once. <paramref name="dropConnection"/> ends that
    /// connection as lost: an unanswered call counts as a lost connection.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        // Whatever was read belongs to the connection before; it stays on the page as old.
        _fresh.Clear();
        _inFlight.Clear();
        if (client is not null)
        {
            // A new connection may be to a newer service, and earlier failures are its to repeat.
            _older = false;
            _foreignOlder = false;
            _readUnknown = false;
            _problems.Clear();
        }

        Render();
        StartRead();
    }

    /// <summary>
    /// True while "Read again" may be pressed: there is a connection, a GPU is selected, the
    /// service knows the method, and nothing of the page's own is in flight.
    /// </summary>
    public bool CanReadAgain =>
        _client is not null && _gpu is { } gpu && !_older && !_calling && !_inFlight.Contains(gpu);

    /// <summary>"Read again": reads the selected GPU's state. Reports its outcome on the page; never throws.</summary>
    public Task ReadAgainAsync()
    {
        StartRead();
        return Busy;
    }

    private void StartRead()
    {
        if (_client is not { } client || _gpu is not { } gpu || _older || _inFlight.Contains(gpu)) return;
        Busy = BackgroundReadAsync(client, gpu);
    }

    /// <summary>A read nobody awaits: its outcome is shown on the page, and nothing escapes it.</summary>
    private async Task BackgroundReadAsync(ServiceClient client, string gpu)
    {
        string? problem;
        Exception? unanswered = null;
        try
        {
            problem = await ReadStateAsync(client, gpu);
        }
        catch (TimeoutException ex)
        {
            problem = NoAnswer;
            unanswered = ex;
        }
        // Deliberately broad: a connection that ended is the usual cause, and the window
        // notices that by itself; "come back later" is the session's to handle.
        catch (Exception)
        {
            problem = ConnectionLost;
        }

        if (!ReferenceEquals(_client, client)) return;
        if (problem is not null) Fail(gpu, problem);
        else Render();
        if (unanswered is not null) _dropConnection?.Invoke(unanswered);
    }

    /// <summary>
    /// One <c>get_override</c> for <paramref name="gpu"/>. A good answer replaces the GPU's state
    /// whole; a refusal or an answer that cannot be shown leaves it and returns why. An older
    /// service turns the page off. No answer in time, "come back later" and a connection that
    /// ended are thrown.
    /// </summary>
    private async Task<string?> ReadStateAsync(ServiceClient client, string gpu)
    {
        var epoch = _epoch;
        _inFlight.Add(gpu);
        Render();
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetOverrideAsync(gpu, t), Methods.GetOverride, CallTimeout, CancellationToken.None);
            if (!ReferenceEquals(_client, client)) return null;
            if (result.State is not { } state) return ReadFailed + UnreadableAnswer;
            // Showing one GPU's override under another GPU's name would be worse than none.
            if (!string.Equals(state.Gpu, gpu, StringComparison.Ordinal)) return ReadFailed + WrongGpu;
            _absent.Remove(gpu);
            Store(gpu, state, epoch);
            _fresh.Add(gpu);
            _problems.Remove(gpu);
            return null;
        }
        catch (OlderServiceException)
        {
            if (ReferenceEquals(_client, client)) _older = true;
            return null;
        }
        catch (ServiceErrorException ex) when (ex.Code is ErrorCode.NotAvailable or ErrorCode.NotFound or ErrorCode.NotSupported)
        {
            // The override cannot exist for this GPU (another vendor's, or a backend without
            // it): the Limits page's Details say nothing of it, rather than a refusal.
            if (ReferenceEquals(_client, client))
            {
                _absent.Add(gpu);
                _problems.Remove(gpu);
            }

            return null;
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            return ReadFailed + Format.Sentence(ex.Message);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            return ReadFailed + UnreadableAnswer;
        }
        finally
        {
            if (ReferenceEquals(_client, client)) _inFlight.Remove(gpu);
        }
    }

    /// <summary>Notes why the latest read of <paramref name="gpu"/> failed; its state is now old.</summary>
    private void Fail(string gpu, string problem)
    {
        _problems[gpu] = problem;
        _fresh.Remove(gpu);
        Render();
    }

    private void Report(Part part, string text, bool isError)
    {
        var line = (text, isError);
        switch (part)
        {
            case Part.Plan: _planMessage = line; break;
            case Part.Foreign: _foreignMessage = line; break;
            case Part.KeepRemove: _keepRemoveMessage = line; break;
            case Part.Reload: _reloadMessage = line; break;
            case Part.Image: _imageMessage = line; break;
            default: _allowMessage = line; break;
        }
    }

    /// <summary>Starts one call of the page and remembers it for tests; never throws.</summary>
    private Task<bool> Start(ServiceClient client, string? gpu, PageCall call)
    {
        var run = RunAsync(client, gpu, call);
        Busy = run;
        return run;
    }

    /// <summary>
    /// One request, then a fresh read of the GPU's state, then the Tuning card is told to read
    /// the GPU again. Nothing on the page changes until the answer and the read are in. When
    /// the outcome cannot be known the page says so, keeps what it showed, and has the
    /// connection dropped so that the next one reads what really holds. Returns true when the
    /// service answered without refusing and, for a GPU, its state was read again.
    /// </summary>
    private async Task<bool> RunAsync(ServiceClient client, string? gpu, PageCall call)
    {
        _calling = true;
        Render();
        try
        {
            string message;
            bool failed;
            try
            {
                var timeout = call.Writes ? WriteTimeout : CallTimeout;
                (message, failed) = await MainViewModel.WithTimeoutAsync(
                    t => call.Send(client, t), call.Method, timeout, CancellationToken.None);
            }
            catch (OlderServiceException) when (call.Method == Methods.RemoveForeignOverride)
            {
                // Only that button goes: the line beside it says why.
                if (ReferenceEquals(_client, client)) _foreignOlder = true;
                (message, failed) = (string.Empty, false);
            }
            catch (ServiceErrorException ex) when (MainViewModel.IsComeBackLater(ex))
            {
                // The service did not look at the request. Nothing changed, so nothing is read again.
                if (_client is null || ReferenceEquals(_client, client))
                {
                    Report(call.Part, Refused(call.RefusedPrefix, ex), isError: true);
                }

                return false;
            }
            catch (ServiceErrorException ex)
            {
                // An answer: the service refused, and says why.
                var own = call.OnRefusal is { } onRefusal ? await onRefusal(client, ex) : null;
                (message, failed) = (own ?? Refused(call.RefusedPrefix, ex), true);
            }
            catch (TimeoutException ex)
            {
                // The request was sent and may still be carried out.
                Abandon(client, call, call.Writes ? Unanswered(call.What) : NoAnswerTo(call.What), ex);
                return false;
            }
            catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
            {
                // Answered, but not in words this version knows. The read below shows what holds.
                (message, failed) = (UnreadableResult, true);
            }
            // Deliberately broad. A connection that ended is the usual cause; whatever else it
            // is, the outcome is not known, and the caller is a button's handler that must not
            // be handed an exception.
            catch (Exception ex)
            {
                Abandon(client, call, call.Writes ? LostBefore(call.What) : LostBeforeCheck(call.What), ex);
                return false;
            }

            var unread = false;
            if (gpu is not null)
            {
                string? problem;
                try
                {
                    problem = await ReadStateAsync(client, gpu);
                }
                // Deliberately broad, for the same reasons: no answer, "come back later" or a
                // lost connection leave the page without a fresh read to show.
                catch (Exception ex)
                {
                    ReadTuningAgain?.Invoke(gpu);
                    Abandon(client, call, (message.Length > 0 ? message + " " : string.Empty) + ThenSilent, ex);
                    return false;
                }

                // The override decides how far a limit slider goes.
                ReadTuningAgain?.Invoke(gpu);
                if (!ReferenceEquals(_client, client)) return false;
                if (problem is not null)
                {
                    Fail(gpu, problem);
                    unread = true;
                }
            }

            // A session that ended meanwhile has taken the page over; this answer is not for it.
            if (!ReferenceEquals(_client, client)) return false;
            // Another GPU was selected meanwhile: the line would be about the wrong one. The
            // machine switch is the machine's, not a GPU's.
            if (call.Part == Part.Allow || string.Equals(gpu, _gpu, StringComparison.Ordinal))
            {
                Report(call.Part, message, failed);
            }

            return !failed && !unread;
        }
        finally
        {
            _calling = false;
            Render();
        }
    }

    private static string NoAnswerTo(string what) =>
        $"The GPUTuner service did not answer in time, so {what}. Reconnecting.";

    private static string LostBeforeCheck(string what) =>
        $"The connection to the GPUTuner service was lost before it answered, so {what}.";

    /// <summary>
    /// Says that the outcome is not known and has the connection dropped. What the page showed
    /// stays, marked old: nothing of the unfinished call is shown.
    /// </summary>
    private void Abandon(ServiceClient client, PageCall call, string message, Exception cause)
    {
        if (ReferenceEquals(_client, client))
        {
            var drop = _dropConnection;
            SetClient(null);
            Report(call.Part, message, isError: true);
            drop?.Invoke(cause);
        }
        else if (_client is null)
        {
            // The session ended first and took the connection away; the page still shows that
            // session, so the line still belongs on it.
            Report(call.Part, message, isError: true);
        }
    }
}
