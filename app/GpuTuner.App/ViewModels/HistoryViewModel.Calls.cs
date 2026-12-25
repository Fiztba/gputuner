using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class HistoryViewModel
{
    internal const string OlderService = "The installed service is older than this window.";

    internal const string ReadFailed = "The history could not be read: ";

    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private CancellationTokenSource? _asking;
    private string _problem = string.Empty;
    private bool _shown;
    private bool _older;

    /// <summary>Longest wait for one answer; anything but the default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>The wait between two answers; anything but the default is for tests.</summary>
    internal Func<TrendSpan, TimeSpan> AskEvery { get; set; } = HistoryRanges.AskEvery;

    /// <summary>How many answers were taken in. For tests.</summary>
    internal int Answers { get; private set; }

    /// <summary>The latest following of the record; ends when the page is left. For tests to wait on.</summary>
    internal Task Following { get; private set; } = Task.CompletedTask;

    /// <summary>
    /// The live connection the page reads through; null when there is none. What was read stays:
    /// the next connection brings what is new. <paramref name="dropConnection"/> ends that
    /// connection as lost: an unanswered call counts as a lost connection.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        if (client is not null)
        {
            // A new connection may be to a newer service.
            _older = false;
            _problem = string.Empty;
        }

        Restart();
    }

    /// <summary>Whether the History page is the page shown: only then is the service asked.</summary>
    internal void SetShown(bool shown)
    {
        if (_shown == shown) return;
        _shown = shown;
        CursorMs = null;
        Restart();
    }

    /// <summary>Shows what is at hand and asks for the rest: called whenever what is shown changes.</summary>
    private void Restart()
    {
        _asking?.Cancel();
        _asking = null;
        Render();
        if (!_shown || _older || _client is not { } client || _gpu is not { } gpu) return;
        _asking = new CancellationTokenSource();
        Following = FollowAsync(client, gpu, HistoryRanges.Span(_range), _asking.Token);
    }

    /// <summary>
    /// Asks for what is new, again and again, until the page, the GPU, the range or the
    /// connection changes. Never throws.
    /// </summary>
    private async Task FollowAsync(ServiceClient client, string gpu, TrendSpan span, CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try
            {
                var since = _records.GetValueOrDefault((gpu, span))?.SinceMs;
                // The awaits keep the UI context, so everything after them runs on the UI thread.
                var answer = await MainViewModel.WithTimeoutAsync(
                    t => client.GetTrendAsync(gpu, span, since, t), Methods.GetTrend, CallTimeout, ct);
                if (ct.IsCancellationRequested) return;
                if (!_records.TryGetValue((gpu, span), out var record)) _records[(gpu, span)] = record = new HistoryRecord(span);
                record.Add(answer);
                _problem = string.Empty;
                Answers++;
                Render();
            }
            catch (OperationCanceledException)
            {
                return;
            }
            catch (OlderServiceException)
            {
                if (ct.IsCancellationRequested) return;
                _older = true;
                Render();
                return;
            }
            catch (ServiceErrorException ex)
            {
                if (ct.IsCancellationRequested) return;
                _problem = ReadFailed + Format.Sentence(ex.Message);
                Render();
            }
            catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
            {
                if (ct.IsCancellationRequested) return;
                _problem = ReadFailed + PowerLimitsViewModel.UnreadableAnswer;
                Render();
            }
            catch (TimeoutException ex)
            {
                if (!ct.IsCancellationRequested) _dropConnection?.Invoke(ex);
                return;
            }
            // Deliberately broad: nobody awaits this, so nothing may escape it. A connection that
            // ended is the usual cause, and the window notices that by itself.
            catch (Exception)
            {
                return;
            }

            try
            {
                await Task.Delay(AskEvery(span), ct);
            }
            catch (OperationCanceledException)
            {
                return;
            }
        }
    }
}
