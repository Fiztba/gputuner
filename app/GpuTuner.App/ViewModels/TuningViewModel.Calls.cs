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
    /// What the service answered to a call: the result line, and the tuning state where the
    /// answer has one. <see cref="Failed"/> is for an answer that is not a refusal and yet says
    /// that what was asked for was not done; its line is then shown as a problem.
    /// </summary>
    private sealed record CallAnswer(string Message, TuningState? State = null, bool Failed = false);

    /// <summary>
    /// One request of the card that changes something, with the words for each way it can end.
    /// <see cref="Send"/> makes the request and turns the answer into the result line.
    /// </summary>
    private sealed record CardCall(
        string Method,
        Func<ServiceClient, CancellationToken, Task<CallAnswer>> Send,
        string RefusedPrefix,
        string? NotPermitted,
        string OutcomeUnknown,
        string ConnectionLost)
    {
        /// <summary>
        /// True when the request can change what is applied on the GPU: the GPU is then read
        /// again after the answer. False for a request that only changes the stored profiles.
        /// </summary>
        public bool ChangesTuning { get; init; }

        /// <summary>The profile the request is about; null for the slider's Apply and for Put back.</summary>
        public string? Profile { get; init; }

        /// <summary>True when the result line belongs under the profile list, not under the slider.</summary>
        public bool AboutProfiles => Profile is not null || !ChangesTuning;
    }

    /// <summary>
    /// The live connection the card's calls go through; null when there is none.
    /// <paramref name="dropConnection"/> ends that connection as lost: an unanswered call counts
    /// as a lost connection, and the next one reads again what is applied.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        if (client is null)
        {
            _stale.Clear();
            _profilesStale = false;
        }

        RaiseEnabled();
        Pump();
        StartFansPoll();
    }

    /// <summary>
    /// Sends the value of every slider the user moved since it last rested, in one apply; with
    /// none moved, the temperature limit's slider, as before there were other limits. Reports
    /// its outcome on the card; never throws.
    /// </summary>
    /// <remarks>
    /// Moved CPU limits are sent after the GPU's apply, and only when it ended well (the raise's
    /// included); otherwise they stay moved and unsent. With only CPU limits moved, only they are sent.
    /// </remarks>
    public async Task ApplyAsync()
    {
        if (!CanApply || _client is not { } client) return;
        if (CpuMoved && !GpuMoved)
        {
            await CpuAsync(clear: false, gpuLine: null);
            return;
        }

        if (_gpu is not { } gpu) return;
        // Above the maximum in force the maximum is raised first (TuningViewModel.Raise.cs).
        if (MovedWouldRaise())
        {
            await RaiseAsync();
            return;
        }

        var sent = Sending();
        // Above the factory maximum and within the maximum in force: one question for every such
        // limit not yet confirmed for this GPU. A cancel sends nothing and says nothing.
        if (AboveUnconfirmed(gpu) is { Count: > 0 } above)
        {
            var question = AboveQuestion(above.Select(row => (row.Kind, row.Value, row.Range!.Value.Max)).ToList());
            if (Question.AskOrCancel(AskAbove, question) != Answer.Go) return;

            // The question may have stood open a while: what it was about must still hold.
            if (!string.Equals(_gpu, gpu, StringComparison.Ordinal) || !ReferenceEquals(_client, client) || !CanApply)
            {
                Report(ChangedWhileAsked, isError: true);
                return;
            }

            foreach (var row in above) _raiseConfirmed.Add((gpu, row.Id));
        }

        if (await SendApply(client, gpu, sent, FansSending(), VfSending())) await FollowWithCpuAsync(client);
    }

    /// <summary>After a GPU apply that ended well: the moved CPU limits, as one clause of its line.</summary>
    private async Task FollowWithCpuAsync(ServiceClient client)
    {
        if (CpuMoved && ReferenceEquals(_client, client)) await CpuAsync(clear: false, gpuLine: Message);
    }

    /// <summary>
    /// One apply of <paramref name="sent"/> and, when they are given, the fan setting
    /// <paramref name="fans"/> and the V/F curve's shape or points <paramref name="vfCurve"/>; its outcome
    /// is the line under the buttons. True when it ended well.
    /// </summary>
    private Task<bool> SendApply(
        ServiceClient client, string gpu, IReadOnlyList<(LimitKind Kind, long Value)> sent, FanSetting? fans,
        VfSetting? vfCurve)
    {
        // A refusal of a value above the factory maximum is given in the service's words: it
        // says what it needs, which the window's sentence about tuning rights would not.
        var raised = sent.Any(entry => Limits.FirstOrDefault(row => row.Kind == entry.Kind) is { Range: { } range }
                                       && range.IsAbove(entry.Value));
        var values = LimitValues.Make(sent, fans, vfCurve);
        var kinds = sent.Select(entry => entry.Kind).ToList();
        if (fans is not null) kinds.Add(LimitKinds.Fans);
        if (vfCurve is not null) kinds.Add(LimitKinds.VfCurve);
        var curve = CurveControl();
        return RunAsync(client, gpu, new CardCall(
            Methods.Apply,
            async (service, ct) =>
            {
                var result = await service.ApplyAsync(gpu, values, ct);
                return new CallAnswer(AppliedMessage(result, kinds, curve), result.State);
            },
            "Not applied. ", raised ? null : NotPermitted, OutcomeUnknown, ConnectionLost) { ChangesTuning = true });
    }

    /// <summary>
    /// Asks the service to put back what was there before this app's first change. Reports its
    /// outcome on the card; never throws.
    /// </summary>
    /// <remarks>
    /// While a CPU limit is applied, <c>clear_cpu_cap</c> follows the GPU's revert, unless that
    /// revert's outcome is not known; with nothing of the GPU's to put back, it is sent alone.
    /// </remarks>
    public async Task PutBackAsync()
    {
        if (!CanPutBack || _client is not { } client) return;
        if (_gpu is not { } gpu || !_mayPutBack)
        {
            await CpuAsync(clear: true, gpuLine: null);
            return;
        }

        var done = await RevertAsync(client, gpu);
        if (CpuApplied && ReferenceEquals(_client, client)) await CpuAsync(clear: true, gpuLine: Message, gpuDone: done);
    }

    private Task<bool> RevertAsync(ServiceClient client, string gpu)
    {
        var curve = CurveControl();
        return RunAsync(client, gpu, new CardCall(
            Methods.Revert,
            async (service, ct) =>
            {
                var result = await service.RevertAsync(gpu, ct);
                return new CallAnswer(RestoredMessage(result, curve), result.State);
            },
            "Not put back. ", NotPermitted, OutcomeUnknown, ConnectionLost) { ChangesTuning = true });
    }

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

            // Each limit once, the first the service listed; a control this window does not know
            // (it reads as Other) or has no row for is left out, and costs nothing else.
            var limits = controls.Controls
                .Where(c => c is not null && LimitKinds.Row(c.Id) is not null)
                .GroupBy(c => c.Id)
                .Select(group => group.First())
                .ToList();
            return TuningLoad.Loaded(
                controls.Controls.FirstOrDefault(c => c is { Id: ControlId.GpuTempLimit }), state, limits,
                controls.Controls.FirstOrDefault(c => c is { Id: ControlId.Fans }),
                controls.Controls.FirstOrDefault(c => c is { Id: ControlId.VfCurve }));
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
    internal static bool IsUnreadableAnswer(ServiceDisconnectedException ex, ServiceClient client) =>
        ex.InnerException is JsonException or KeyNotFoundException
        || (ex.InnerException is null && client.IsConnected);

    /// <summary>
    /// One request, then a fresh read of what it can have changed: the GPU, when the request
    /// can change what is applied, and the stored profiles. Nothing on the card changes until
    /// all of it is in: the result line, the values, the state of the control and the list of
    /// profiles then change together. When the outcome cannot be known the card says so, keeps
    /// what it showed, and has the connection dropped so that the next one reads what really
    /// holds.
    /// </summary>
    /// <returns>True when the service carried the request out and the card shows it.</returns>
    private async Task<bool> RunAsync(ServiceClient client, string gpu, CardCall call)
    {
        _calling = true;
        _refusedForRights = false;
        // The raise's line gives way to what this call comes to.
        _raiseLine = null;
        _raiseKeepPressed = false;
        RaiseOutcome();
        // Whether the line under the trial bar may show this call's outcome: only a Keep's.
        _lastProfileCallWasKeep = call.Method == Methods.Keep;
        RaiseEnabled();
        try
        {
            string message;
            var carriedOut = false;
            TuningState? answered = null;
            try
            {
                // The awaits keep the UI context, so everything after them runs on the UI thread.
                var answer = await MainViewModel.WithTimeoutAsync(
                    t => call.Send(client, t), call.Method, CallTimeout, CancellationToken.None);
                answered = answer.State;
                message = answer.Message;
                carriedOut = !answer.Failed;
            }
            catch (OlderServiceException)
            {
                // The service does not know the method after all. Without apply or revert the
                // whole card is off, as it is when the service says so while the session is
                // read; without a profile method only the profiles are.
                if (!ReferenceEquals(_client, client)) return false;
                if (call.ChangesTuning) Store(gpu, TuningLoad.OlderService);
                else _profiles = ProfilesLoad.OlderService;
                Report(string.Empty, isError: false);
                Render();
                return false;
            }
            catch (ServiceErrorException ex) when (MainViewModel.IsComeBackLater(ex))
            {
                // The service did not look at the request. Nothing changed, so nothing is read again.
                if (_client is null || ReferenceEquals(_client, client))
                {
                    Report(
                        RefusedMessage(call.RefusedPrefix, call.NotPermitted, ex),
                        isError: true, call.AboutProfiles);
                }

                return false;
            }
            catch (ServiceErrorException ex)
            {
                // An answer: the service refused, or wrote and put back. It says which. A
                // refusal for want of rights also gets the line that offers the way up.
                message = RefusedMessage(call.RefusedPrefix, call.NotPermitted, ex);
                _refusedForRights = ex is NotPermittedException;
            }
            catch (TimeoutException ex)
            {
                // The request was sent and may still be carried out.
                Abandon(client, call, call.OutcomeUnknown, ex);
                return false;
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
                Abandon(client, call, call.ConnectionLost, ex);
                return false;
            }

            TuningLoad? load = null;
            var profiles = _profiles;
            try
            {
                if (call.ChangesTuning)
                {
                    _stale.Remove(gpu);
                    load = await ReadAsync(client, gpu, CallTimeout, CancellationToken.None);
                }

                // Every request of the card can change a profile or its state (an apply by
                // hand takes a profile off trial), so the list is read with it. A service
                // that has no profiles to give is not asked again.
                if (load?.Kind != TuningLoadKind.OlderService
                    && profiles is { Kind: not ProfilesLoadKind.OlderService })
                {
                    _profilesStale = false;
                    profiles = await ReadProfilesAsync(client, CallTimeout, CancellationToken.None);
                }
            }
            // Deliberately broad, for the same reasons: no answer, "come back later", a lost
            // connection or anything else leaves the card without a fresh read to show.
            catch (Exception ex)
            {
                Abandon(client, call, message + " " + ThenSilent, ex);
                return false;
            }

            // A session that ended meanwhile has taken the card over; this answer is not for it.
            if (!ReferenceEquals(_client, client)) return false;
            if (load is not null)
            {
                if (load.Kind == TuningLoadKind.Unreadable && answered is not null)
                {
                    load = load with { State = answered };
                }

                Store(gpu, load);
            }

            _profiles = profiles;
            // What decides the power limit is read again after a change that held (item 6).
            if (carriedOut && call.ChangesTuning) TellChanged(gpu);
            if (!string.Equals(gpu, _gpu, StringComparison.Ordinal))
            {
                // Another GPU was selected meanwhile: the result line would be about the wrong
                // one. What was read is shown all the same: the list of profiles is every
                // GPU's, and an older service is older for every GPU.
                Render();
                return false;
            }

            // After a change of what is applied that held, the slider rests on the new value again.
            if (carriedOut && call.ChangesTuning)
            {
                _sliderMoved = false;
                RestLimits();
            }
            if (carriedOut && call.Method == Methods.Apply
                && profiles?.Find(call.Profile) is { State: ProfileState.OnTrial })
            {
                message += " " + OnTrialHint;
            }

            Report(message, isError: !carriedOut, call.AboutProfiles);
            Render();
            return carriedOut;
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
    private void Abandon(ServiceClient client, CardCall call, string message, Exception cause)
    {
        if (ReferenceEquals(_client, client))
        {
            var drop = _dropConnection;
            SetClient(null);
            Report(message, isError: true, call.AboutProfiles);
            drop?.Invoke(cause);
        }
        else if (_client is null)
        {
            // The session ended first and took the connection away; the card still shows that
            // session, so the line still belongs on it. A newer session, once it is shown,
            // has read what is really applied and needs no line about the old call.
            Report(message, isError: true, call.AboutProfiles);
        }
    }

    /// <summary>Tells <see cref="Changed"/>; a handler that fails costs its own work and nothing of the card's.</summary>
    private void TellChanged(string gpu)
    {
        try
        {
            Changed?.Invoke(gpu);
        }
        // Deliberately broad: the card's own outcome must still be shown.
        catch (Exception)
        {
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

    /// <summary>
    /// Starts reading what events marked as changed (GPUs, the list of profiles), unless a
    /// call is running.
    /// </summary>
    private void Pump()
    {
        // An ask for the fans that is out is waited for: one place asks at a time.
        if (_reading || _calling || _polling || _client is null || (_stale.Count == 0 && !_profilesStale)) return;
        _reading = true;
        RaiseEnabled();
        Reading = ReadStaleAsync();
    }

    private async Task ReadStaleAsync()
    {
        try
        {
            while (_client is { } client)
            {
                bool changed;
                try
                {
                    if (NextStale() is { } gpu)
                    {
                        var load = await ReadAsync(client, gpu, CallTimeout, CancellationToken.None);
                        if (!ReferenceEquals(_client, client)) return;
                        changed = !_loads.TryGetValue(gpu, out var before) || !before.Equals(load);
                        Store(gpu, load);
                        // Another GPU's answer changes nothing that is on the card now.
                        changed &= string.Equals(gpu, _gpu, StringComparison.Ordinal)
                                   || load.Kind == TuningLoadKind.OlderService;
                    }
                    else if (_profilesStale)
                    {
                        _profilesStale = false;
                        var profiles = await ReadProfilesAsync(client, CallTimeout, CancellationToken.None);
                        if (!ReferenceEquals(_client, client)) return;
                        changed = !profiles.SameAs(_profiles);
                        _profiles = profiles;
                    }
                    else
                    {
                        return;
                    }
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

                if (!changed) continue;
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
