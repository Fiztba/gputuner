using System.Collections.Concurrent;
using System.IO.Pipes;
using System.Text.Json;

namespace GpuTuner.Ipc;

/// <summary>
/// Outcome of a connection attempt: a client, or the reason there is none (the service is not
/// running, it refused the connection, or another program holds its pipe name).
/// </summary>
public sealed record ConnectResult(ServiceClient? Client, string? Reason)
{
    public bool ServiceRunning => Client is not null;
}

/// <summary>
/// Pipe client for the GPUTuner service. It never touches hardware itself: it exposes the
/// query methods, plus <see cref="SetAdapterRatingAsync"/>, which changes only the service's own
/// settings file, and <see cref="ApplyAsync"/> and <see cref="RevertAsync"/>, which ask the
/// service to change a hardware value. The service validates, journals, writes and reads back;
/// this client only carries the request and the answer. The profile methods are in
/// ServiceClient.Profiles.cs, and the power-ceiling override's methods, which ask the service
/// to write or delete values in a GPU's driver key, in ServiceClient.Override.cs, and the sending
/// of a firmware image, which the service only keeps and reads, in ServiceClient.Image.cs. The adapter
/// power budget's methods and its event, which change only the service's own numbers or ask it
/// to switch the budget or a calibration, are in ServiceClient.Budget.cs.
/// </summary>
public sealed partial class ServiceClient : IAsyncDisposable
{
    public static readonly TimeSpan DefaultConnectTimeout = TimeSpan.FromSeconds(2);

    private readonly Stream _stream;
    private readonly SemaphoreSlim _writeLock = new(1, 1);
    private readonly ConcurrentDictionary<ulong, PendingCall> _pending = new();
    private readonly CancellationTokenSource _shutdown = new();
    private readonly Task _readLoop;
    private long _nextId;
    private volatile Exception? _failure;
    private int _disposed;

    private sealed record PendingCall(string Method, TaskCompletionSource<JsonElement> Completion);

    /// <summary>Wraps an already connected duplex stream (a pipe, or a test double).</summary>
    public ServiceClient(Stream stream)
    {
        ArgumentNullException.ThrowIfNull(stream);
        _stream = stream;
        _readLoop = Task.Run(ReadLoopAsync);
    }

    /// <summary>Raised on a thread-pool thread for every "telemetry" event.</summary>
    public event EventHandler<TelemetryEvent>? TelemetryReceived;

    /// <summary>Raised on a thread-pool thread for every "system_telemetry" event.</summary>
    public event EventHandler<SystemTelemetryEvent>? SystemTelemetryReceived;

    /// <summary>
    /// Raised on a thread-pool thread for every "tuning" event: what is applied on one GPU has
    /// changed, through this client or any other. Sent only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<TuningEvent>? TuningChanged;

    /// <summary>
    /// Raised on a thread-pool thread for every "profiles" event: a profile was added, changed
    /// or removed, or changed its state, through this client or any other. It carries the whole
    /// list. Sent only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<ProfilesEvent>? ProfilesChanged;

    /// <summary>
    /// Raised on a thread-pool thread for every "override" event: the power-ceiling override's
    /// state on one GPU has changed, through this client or any other, or by the service
    /// itself. It carries the new state. Sent only after <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<OverrideEvent>? OverrideChanged;

    /// <summary>Raised once when the connection ends for any reason other than disposal.</summary>
    public event EventHandler<Exception>? Disconnected;

    public bool IsConnected => _failure is null && Volatile.Read(ref _disposed) == 0;

    /// <summary>
    /// Connects to the service pipe. A missing or unreachable service, and a pipe that is not
    /// the service's, are reported through <see cref="ConnectResult.Reason"/>, not thrown; only
    /// caller cancellation throws.
    /// </summary>
    /// <remarks>
    /// Before anything is written, the pipe's owner is read on the connected handle and must be
    /// SYSTEM, Administrators or this user's own account (<see cref="PipeOwner"/>). Otherwise the
    /// pipe is closed unused. The connection is made at the default (impersonation) level, which
    /// <see cref="SetAdapterRatingAsync"/> needs, so this check is what keeps the user's identity
    /// from a program that merely took the pipe's name.
    /// </remarks>
    public static Task<ConnectResult> ConnectAsync(
        TimeSpan? timeout = null,
        string pipeName = Protocol.PipeName,
        CancellationToken cancellationToken = default) =>
        ConnectCheckedAsync(
            timeout, pipeName, PipeOwner.ReadOwnerSid, PipeOwner.OwnAccountForPipe, cancellationToken);

    /// <summary>
    /// <see cref="ConnectAsync"/> with the two inputs of the owner check supplied by the caller,
    /// so that tests can present an owner they cannot create. <paramref name="readOwnerSid"/>
    /// returns the SID of the connected pipe's owner, or throws when it cannot be read;
    /// <paramref name="readOwnSid"/> returns this user's SID, or null when it is not known. Both
    /// are asked only once a pipe is connected.
    /// </summary>
    internal static async Task<ConnectResult> ConnectCheckedAsync(
        TimeSpan? timeout,
        string pipeName,
        Func<PipeStream, string> readOwnerSid,
        Func<string?> readOwnSid,
        CancellationToken cancellationToken)
    {
        var pipe = new NamedPipeClientStream(
            Protocol.PipeServer, pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        try
        {
            await pipe.ConnectAsync(timeout ?? DefaultConnectTimeout, cancellationToken)
                .ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is TimeoutException or IOException or UnauthorizedAccessException)
        {
            await pipe.DisposeAsync().ConfigureAwait(false);
            var reason = ex is UnauthorizedAccessException
                ? "The GPUTuner service refused the connection."
                : "The GPUTuner service is not running.";
            return new ConnectResult(null, reason);
        }
        catch
        {
            await pipe.DisposeAsync().ConfigureAwait(false);
            throw;
        }

        try
        {
            // Nothing has been written yet, and nothing is until the owner is known to be trusted.
            string? ownerSid = null;
            string? cause = null;
            try
            {
                ownerSid = readOwnerSid(pipe);
            }
            // Deliberately broad: whatever stops the owner from being read, the pipe is not used.
            catch (Exception ex)
            {
                cause = ex.Message;
            }

            if (PipeOwner.Refusal(ownerSid, ownerSid is null ? null : readOwnSid(), cause) is { } refusal)
            {
                await pipe.DisposeAsync().ConfigureAwait(false);
                return new ConnectResult(null, refusal);
            }

            return new ConnectResult(new ServiceClient(pipe), null);
        }
        catch
        {
            await pipe.DisposeAsync().ConfigureAwait(false);
            throw;
        }
    }

    public Task<HelloResult> HelloAsync(string? client = null, CancellationToken ct = default) =>
        CallAsync<HelloParams, HelloResult>(
            Methods.Hello, new HelloParams(Protocol.Version, client), ct);

    public Task<SystemInfo> GetSystemAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, SystemInfo>(Methods.GetSystem, new EmptyParams(), ct);

    public Task<GetBaselineResult> GetBaselineAsync(string gpu, CancellationToken ct = default) =>
        CallAsync<GetBaselineParams, GetBaselineResult>(
            Methods.GetBaseline, new GetBaselineParams(gpu), ct);

    /// <summary>Latest sample for one GPU, or for every GPU when <paramref name="gpu"/> is null.</summary>
    public Task<GetTelemetryResult> GetTelemetryAsync(string? gpu = null, CancellationToken ct = default) =>
        CallAsync<GetTelemetryParams, GetTelemetryResult>(
            Methods.GetTelemetry, new GetTelemetryParams(gpu), ct);

    public Task<GetHistoryResult> GetHistoryAsync(
        string gpu, long? sinceMs = null, long? maxSamples = null, CancellationToken ct = default) =>
        CallAsync<GetHistoryParams, GetHistoryResult>(
            Methods.GetHistory, new GetHistoryParams(gpu, sinceMs, maxSamples), ct);

    /// <summary>The GPU's points of that span that begin after <paramref name="sinceMs"/>, or all of them.</summary>
    public Task<GetTrendResult> GetTrendAsync(
        string gpu, TrendSpan span, long? sinceMs = null, CancellationToken ct = default) =>
        CallAsync<GetTrendParams, GetTrendResult>(Methods.GetTrend, new GetTrendParams(gpu, span, sinceMs), ct);

    /// <summary>Starts telemetry events for the given GPUs, or all of them when null.</summary>
    public Task<SubscribeResult> SubscribeAsync(
        IReadOnlyList<string>? gpus = null, CancellationToken ct = default) =>
        CallAsync<SubscribeParams, SubscribeResult>(Methods.Subscribe, new SubscribeParams(gpus), ct);

    public Task<UnsubscribeResult> UnsubscribeAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, UnsubscribeResult>(Methods.Unsubscribe, new EmptyParams(), ct);

    public Task<GetReportResult> GetReportAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, GetReportResult>(Methods.GetReport, new EmptyParams(), ct);

    /// <summary>System samples from the ring buffer and how many were in battery assist.</summary>
    public Task<GetSystemHistoryResult> GetSystemHistoryAsync(
        long? sinceMs = null, long? maxSamples = null, CancellationToken ct = default) =>
        CallAsync<GetSystemHistoryParams, GetSystemHistoryResult>(
            Methods.GetSystemHistory, new GetSystemHistoryParams(sinceMs, maxSamples), ct);

    public Task<GetSettingsResult> GetSettingsAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, GetSettingsResult>(Methods.GetSettings, new EmptyParams(), ct);

    /// <summary>
    /// Stores the adapter rating, or clears it when <paramref name="ratingMw"/> is null. Throws
    /// <see cref="NotPermittedException"/> when this Windows user may not change machine settings,
    /// and <see cref="ServiceErrorException"/> (invalid_params) when the rating is out of range.
    /// </summary>
    public Task<SetAdapterRatingResult> SetAdapterRatingAsync(long? ratingMw, CancellationToken ct = default) =>
        CallAsync<SetAdapterRatingParams, SetAdapterRatingResult>(
            Methods.SetAdapterRating, new SetAdapterRatingParams(ratingMw), ct);

    /// <summary>
    /// The controls of one GPU: state, range as read from the machine now, current value and
    /// the value this app applied. Only reads. Like the three methods below it throws
    /// <see cref="OlderServiceException"/> when the installed service is older than this client
    /// and does not know the method; the connection stays usable.
    /// </summary>
    public Task<GetControlsResult> GetControlsAsync(string gpu, CancellationToken ct = default) =>
        CallAsync<GetControlsParams, GetControlsResult>(
            Methods.GetControls, new GetControlsParams(gpu), ct);

    /// <summary>What this app has applied on one GPU, and the last incident. Only reads.</summary>
    public Task<GetTuningStateResult> GetTuningStateAsync(string gpu, CancellationToken ct = default) =>
        CallAsync<GetTuningStateParams, GetTuningStateResult>(
            Methods.GetTuningState, new GetTuningStateParams(gpu), ct);

    /// <summary>
    /// Asks the service to apply <paramref name="values"/> on one GPU. The service validates
    /// them against the ranges it reads now, writes its journal, writes the hardware and reads
    /// it back. Throws <see cref="NotPermittedException"/> when this Windows user may not tune,
    /// and <see cref="ServiceErrorException"/> with <c>out_of_range</c>, <c>not_available</c>,
    /// <c>readback_mismatch</c> or <c>gpu_mismatch</c> when the service refuses or the write
    /// does not hold; in each of those cases nothing stays applied by this call.
    /// </summary>
    public Task<ApplyResult> ApplyAsync(string gpu, TuningValues values, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(values);
        return CallAsync<ApplyParams, ApplyResult>(Methods.Apply, new ApplyParams(gpu, values), ct);
    }

    /// <summary>
    /// Asks the service to put back what was there before this app's first change on one GPU.
    /// With nothing applied it succeeds and restores nothing. Throws as
    /// <see cref="ApplyAsync"/> does.
    /// </summary>
    public Task<RevertResult> RevertAsync(string gpu, CancellationToken ct = default) =>
        CallAsync<RevertParams, RevertResult>(Methods.Revert, new RevertParams(gpu), ct);

    /// <summary>Sends one request and waits for the response carrying the same id.</summary>
    public async Task<TResult> CallAsync<TParams, TResult>(
        string method, TParams parameters, CancellationToken ct = default)
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
        if (_failure is { } failure)
        {
            throw new ServiceDisconnectedException("The connection to the service has ended.", failure);
        }

        var id = (ulong)Interlocked.Increment(ref _nextId);
        var completion = new TaskCompletionSource<JsonElement>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        _pending[id] = new PendingCall(method, completion);
        try
        {
            // Closes the gap where the read loop failed between the check above and the add.
            if (_failure is { } late)
            {
                throw new ServiceDisconnectedException("The connection to the service has ended.", late);
            }

            var payload = JsonSerializer.SerializeToUtf8Bytes(
                new Request<TParams>(id, method, parameters), JsonOptions.Wire);
            await _writeLock.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                await Framing.WriteFrameAsync(_stream, payload, ct).ConfigureAwait(false);
            }
            catch (Exception ex) when (ex is IOException or ObjectDisposedException)
            {
                throw new ServiceDisconnectedException("Could not send to the service.", ex);
            }
            finally
            {
                _writeLock.Release();
            }

            var result = await completion.Task.WaitAsync(ct).ConfigureAwait(false);
            var value = result.Deserialize<TResult>(JsonOptions.Wire)
                ?? throw new ServiceDisconnectedException($"The service sent an empty result for '{method}'.");
            // A result without what makes it an answer fails this request only, as a reply
            // without "ok" or "result" does: the connection goes on.
            if (value is IRequiredMembers { Missing: { } missing })
            {
                throw new ServiceDisconnectedException(
                    $"The service answered '{method}' without its {missing}.",
                    new JsonException($"The result has no \"{missing}\"."));
            }

            return value;
        }
        catch (JsonException ex)
        {
            throw new ServiceDisconnectedException(
                $"The service sent a result for '{method}' that this version cannot read.", ex);
        }
        finally
        {
            _pending.TryRemove(id, out _);
        }
    }

    private async Task ReadLoopAsync()
    {
        Exception failure;
        try
        {
            while (true)
            {
                var frame = await Framing.ReadFrameAsync(_stream, _shutdown.Token).ConfigureAwait(false);
                if (frame is null)
                {
                    failure = new EndOfStreamException("The service closed the connection.");
                    break;
                }

                Dispatch(frame);
            }
        }
        catch (Exception ex)
        {
            failure = ex;
        }

        _failure = failure;
        foreach (var id in _pending.Keys)
        {
            if (_pending.TryRemove(id, out var call))
            {
                call.Completion.TrySetException(
                    new ServiceDisconnectedException("The connection to the service has ended.", failure));
            }
        }

        if (Volatile.Read(ref _disposed) == 0)
        {
            Disconnected?.Invoke(this, failure);
        }
    }

    private long _skippedEvents;

    /// <summary>Events dropped because they could not be read or their handler threw.</summary>
    public long SkippedEvents => Interlocked.Read(ref _skippedEvents);

    private void Dispatch(byte[] frame)
    {
        using var document = JsonDocument.Parse(frame);
        var root = document.RootElement;
        if (root.ValueKind != JsonValueKind.Object)
        {
            throw new JsonException("Message is not a JSON object.");
        }

        if (root.TryGetProperty("event", out var eventName))
        {
            // Unknown events are skipped so a newer service can add them.
            // One unreadable event, or a throwing handler, costs that event only: ending the
            // read loop here would drop the connection on every tick, indefinitely.
            try
            {
                if (eventName.ValueKind == JsonValueKind.String
                    && root.TryGetProperty("data", out var payload))
                {
                    switch (eventName.GetString())
                    {
                        case Protocol.TelemetryEvent:
                            if (payload.Deserialize<TelemetryEvent>(JsonOptions.Wire) is { } gpuData)
                            {
                                TelemetryReceived?.Invoke(this, gpuData);
                            }

                            break;
                        case Protocol.SystemTelemetryEvent:
                            if (payload.Deserialize<SystemTelemetryEvent>(JsonOptions.Wire) is { } systemData)
                            {
                                SystemTelemetryReceived?.Invoke(this, systemData);
                            }

                            break;
                        case Protocol.TuningEvent:
                            // A state without a GPU cannot be routed: counted as unreadable.
                            if (payload.Deserialize<TuningEvent>(JsonOptions.Wire) is not { State.Gpu: not null } tuning)
                            {
                                throw new JsonException("The tuning event names no GPU state.");
                            }

                            TuningChanged?.Invoke(this, tuning);
                            break;
                        case Protocol.ProfilesEvent:
                            // A list that is missing, or has an entry without an id, a name,
                            // a GPU model or values, is not a list anyone could show: counted
                            // as unreadable.
                            if (payload.Deserialize<ProfilesEvent>(JsonOptions.Wire) is not { Profiles: { } list } profiles
                                || list.Any(profile => profile is not { IsComplete: true }))
                            {
                                throw new JsonException("The profiles event carries no usable list.");
                            }

                            ProfilesChanged?.Invoke(this, profiles);
                            break;
                        case Protocol.OverrideEvent:
                            // A state without a GPU cannot be routed: counted as unreadable.
                            if (payload.Deserialize<OverrideEvent>(JsonOptions.Wire) is not { State.Gpu: not null } changed)
                            {
                                throw new JsonException("The override event names no GPU state.");
                            }

                            OverrideChanged?.Invoke(this, changed);
                            break;
                        case Protocol.BudgetEvent:
                            // An event without a state says nothing: counted as unreadable.
                            if (payload.Deserialize<BudgetEvent>(JsonOptions.Wire) is not { State: not null } budget)
                            {
                                throw new JsonException("The budget event carries no state.");
                            }

                            BudgetChanged?.Invoke(this, budget);
                            break;
                        case Protocol.TestEvent:
                            // An event without a state says nothing: counted as unreadable.
                            if (payload.Deserialize<TestEvent>(JsonOptions.Wire) is not { State: not null } test)
                            {
                                throw new JsonException("The test event carries no state.");
                            }

                            TestChanged?.Invoke(this, test);
                            break;
                        case Protocol.SearchEvent:
                            // An event without a state says nothing: counted as unreadable.
                            if (payload.Deserialize<SearchEvent>(JsonOptions.Wire) is not { State: not null } search)
                            {
                                throw new JsonException("The search event carries no state.");
                            }

                            SearchChanged?.Invoke(this, search);
                            break;
                        case Protocol.CpuCapEvent:
                            // An event without a state says nothing: counted as unreadable.
                            if (payload.Deserialize<CpuCapEvent>(JsonOptions.Wire) is not { State: not null } cap)
                            {
                                throw new JsonException("The cpu_cap event carries no state.");
                            }

                            CpuCapChanged?.Invoke(this, cap);
                            break;
                    }
                }
            }
            catch (Exception)
            {
                Interlocked.Increment(ref _skippedEvents);
            }

            return;
        }

        var id = root.GetProperty("id").GetUInt64();
        if (!_pending.TryRemove(id, out var call))
        {
            return; // The caller gave up waiting; nothing to deliver to.
        }

        // The request is out of the pending list from here on: whatever is wrong with its reply
        // must complete it, or its caller would wait for ever. One reply that cannot be read
        // costs that request only; the connection and every other request go on.
        if (!root.TryGetProperty("ok", out var ok) || ok.ValueKind is not (JsonValueKind.True or JsonValueKind.False))
        {
            call.Completion.TrySetException(new ServiceDisconnectedException(
                $"The service answered '{call.Method}' without saying whether it succeeded.",
                new JsonException("The reply has no \"ok\" of true or false.")));
            return;
        }

        if (ok.GetBoolean())
        {
            if (!root.TryGetProperty("result", out var result))
            {
                call.Completion.TrySetException(new ServiceDisconnectedException(
                    $"The service answered '{call.Method}' without a result.",
                    new JsonException("The reply says \"ok\" and has no \"result\".")));
                return;
            }

            call.Completion.TrySetResult(result.Clone());
            return;
        }

        try
        {
            var error = root.GetProperty("error").Deserialize<ErrorBody>(JsonOptions.Wire)
                ?? throw new JsonException("Error body is null.");
            call.Completion.TrySetException(
                ServiceErrorException.Create(call.Method, error.Code, error.Message));
        }
        catch (Exception ex) when (ex is JsonException or KeyNotFoundException or InvalidOperationException)
        {
            call.Completion.TrySetException(new ServiceDisconnectedException(
                $"The service refused '{call.Method}' with an error this version cannot read.",
                ex as JsonException ?? new JsonException(ex.Message, ex)));
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        _shutdown.Cancel();
        await _stream.DisposeAsync().ConfigureAwait(false);
        try
        {
            await _readLoop.ConfigureAwait(false);
        }
        catch (Exception)
        {
            // The loop records its own failure; nothing more to report during disposal.
        }

        _shutdown.Dispose();
        _writeLock.Dispose();
    }
}
