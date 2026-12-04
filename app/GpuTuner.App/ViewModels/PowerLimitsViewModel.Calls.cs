using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class PowerLimitsViewModel
{
    private readonly HashSet<string> _inFlight = new(StringComparer.Ordinal);
    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _shown;

    /// <summary>
    /// How many changes of the selected GPU this card has been told of. A read that sees it move
    /// while its request was out cannot tell whether its answer is from before the change or
    /// after: the answer is not shown and the GPU is read again (as the budget page takes a
    /// <c>budget</c> event that overtakes its read).
    /// </summary>
    private long _changes;

    /// <summary>How many changes of the selected GPU the card has been told of. For tests.</summary>
    internal long ChangesTold => _changes;

    /// <summary>Longest wait for one answer; anything but the default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>The card's latest read, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Reading { get; private set; } = Task.CompletedTask;

    /// <summary>
    /// True while a read may be started: there is a connection, a GPU is selected, the service
    /// knows the method, and that GPU is not being read already.
    /// </summary>
    internal bool CanRead =>
        _client is not null && _gpu is { } gpu && !_older && !_inFlight.Contains(gpu);

    /// <summary>True while the Limits page, which holds the card in its Details, is the page shown.</summary>
    internal bool IsShown => _shown;

    /// <summary>
    /// The live connection the card reads through; null when there is none. A new connection
    /// reads the selected GPU at once while the Limits page is shown. <paramref name="dropConnection"/>
    /// ends that connection as lost: an unanswered call counts as a lost connection.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        // Whatever was read belongs to the connection before; it stays on the card as old.
        _fresh.Clear();
        _inFlight.Clear();
        if (client is not null)
        {
            // A new connection may be to a newer service, and earlier failures are its to repeat.
            _older = false;
            _problems.Clear();
        }

        Render();
        if (_shown) StartRead();
    }

    /// <summary>
    /// Whether the Limits page is the page shown. Opening it reads the selected GPU, every
    /// time: that is the user's own act, and the platform controller's target can move by
    /// itself while the page is closed. Closing it reads nothing.
    /// </summary>
    internal void SetShown(bool shown)
    {
        if (_shown == shown) return;
        _shown = shown;
        if (shown) StartRead();
    }

    /// <summary>
    /// A change this window made or heard of on <paramref name="gpu"/>: an apply, a put back, a
    /// profile applied, or the power-ceiling override written, removed or reloaded. While the
    /// Limits page is shown, the selected GPU is read again; a read already out is not shown
    /// when it comes, and another follows it. While the page is closed nothing is read: opening
    /// it reads. A change on another GPU changes nothing here.
    /// </summary>
    internal void OnChange(string? gpu)
    {
        if (gpu is null || !string.Equals(gpu, _gpu, StringComparison.Ordinal)) return;
        _changes++;
        if (_shown) StartRead();
    }

    /// <summary>Reads the selected GPU now. Reports its outcome on the card; never throws. For tests.</summary>
    internal Task ReadAgainAsync()
    {
        StartRead();
        return Reading;
    }

    private void StartRead()
    {
        if (!CanRead || _client is not { } client || _gpu is not { } gpu) return;
        Reading = ReadAsync(client, gpu);
    }

    /// <summary>
    /// One <c>get_power_policies</c> call for <paramref name="gpu"/>. A good answer replaces the
    /// GPU's reading whole, unless a change of that GPU was told while it was out; anything else
    /// leaves the reading as it was and says why in one line. An answer that does not come in
    /// time has the connection dropped, as every call of the window does.
    /// </summary>
    private async Task ReadAsync(ServiceClient client, string gpu)
    {
        _inFlight.Add(gpu);
        var changes = _changes;
        Render();
        string? problem = null;
        Exception? unanswered = null;
        var overtaken = false;
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetPowerPoliciesAsync(gpu, t), Methods.GetPowerPolicies, CallTimeout,
                CancellationToken.None);
            if (!ReferenceEquals(_client, client)) return;
            if (result.Power is null) problem = ReadFailed + UnreadableAnswer;
            // Showing one GPU's power limit under another GPU's name would be worse than none.
            else if (!string.Equals(result.Gpu, gpu, StringComparison.Ordinal)) problem = ReadFailed + WrongGpu;
            // A change came while the answer was on its way: it may be from before the change.
            else if (changes != _changes && string.Equals(gpu, _gpu, StringComparison.Ordinal)) overtaken = true;
            else
            {
                _readings[gpu] = result;
                _fresh.Add(gpu);
                _problems.Remove(gpu);
            }
        }
        catch (OlderServiceException)
        {
            if (!ReferenceEquals(_client, client)) return;
            _older = true;
        }
        catch (ServiceErrorException ex)
        {
            problem = ReadFailed + Format.Sentence(ex.Message);
        }
        catch (TimeoutException ex)
        {
            problem = NoAnswer;
            unanswered = ex;
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            problem = ReadFailed + UnreadableAnswer;
        }
        // Deliberately broad: nobody awaits a read started by a selection, so nothing may
        // escape it. A connection that ended is the usual cause, and the window notices that
        // by itself.
        catch (Exception)
        {
            problem = ConnectionLost;
        }
        finally
        {
            if (ReferenceEquals(_client, client)) _inFlight.Remove(gpu);
        }

        if (!ReferenceEquals(_client, client)) return;
        if (problem is not null) Fail(gpu, problem);
        else Render();
        if (unanswered is not null)
        {
            _dropConnection?.Invoke(unanswered);
            return;
        }

        // The overtaken answer was not shown; what holds after the change is asked for now.
        if (overtaken && _shown) StartRead();
    }

    /// <summary>Notes why the latest read of <paramref name="gpu"/> failed; its reading is now old.</summary>
    private void Fail(string gpu, string problem)
    {
        _problems[gpu] = problem;
        _fresh.Remove(gpu);
        Render();
    }
}
