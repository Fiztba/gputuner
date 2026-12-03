using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class OverrideViewModel
{
    /// <summary>True while nothing of the page's own is in flight. For tests to wait on.</summary>
    internal bool IsIdle => !_calling && !_carrying && _inFlight.Count == 0;

    private bool Ask(string question) => Confirm?.Invoke(question) == true;

    /// <summary>Asks the three-way question; without a way to ask, or when it fails, the answer is "Cancel".</summary>
    private LoadChoice Pick(LoadQuestion question) => Choose?.Invoke(question) ?? LoadChoice.Cancel;

    /// <summary>
    /// "Restart as administrator": asks Windows to start the window again elevated. On success
    /// the application closes; otherwise the line beside the button says why. Never throws.
    /// </summary>
    public void RestartAsAdministrator()
    {
        ElevatedRestart outcome;
        try
        {
            outcome = Restart();
        }
        // Deliberately broad: whatever stops the start, the user is told it did not happen.
        catch (Exception)
        {
            outcome = ElevatedRestart.Failed;
        }

        switch (outcome)
        {
            case ElevatedRestart.Started:
                _adminMessage = (string.Empty, false);
                Render();
                Shutdown?.Invoke();
                return;
            case ElevatedRestart.Declined:
                _adminMessage = (Elevation.DeclinedText, false);
                break;
            case ElevatedRestart.NotProtected:
                _adminMessage = (Elevation.NotProtectedText(Elevation.ProgramPath), true);
                break;
            default:
                _adminMessage = (Elevation.FailedText, true);
                break;
        }

        Render();
    }

    /// <summary>What the three boxes ask for, as a request with no warning acknowledged.</summary>
    private OverrideRequest TypedRequest() => new()
    {
        Proof = false,
        PowerCeilingMw = PowerInput.IsOffered ? PowerInput.Value : null,
        CoreRailCeilingMa = CoreInput.IsOffered ? CoreInput.Value : null,
        InputCurrentCeilingMa = BoardInput.IsOffered ? BoardInput.Value : null,
    };

    /// <summary>
    /// A plan_override that shows its answer as the page's plan, if the page still shows
    /// <paramref name="gpu"/> and nothing typed changed meanwhile; otherwise the answer is left.
    /// </summary>
    private PageCall PlanCall(string gpu, OverrideRequest request, string done)
    {
        var generation = _planGeneration;
        return new PageCall(
            Methods.PlanOverride, Part.Plan, "Not checked. ", "the request could not be checked", Writes: false,
            async (service, ct) =>
            {
                var plan = (await service.PlanOverrideAsync(gpu, request, ct)).Plan;
                if (plan is null) return (UnreadableResult, true);
                if (!IsFor(plan, gpu)) return (WrongGpu, true);
                if (!ReferenceEquals(_client, service) || !KeepPlan(gpu, plan, request, generation)) return (string.Empty, false);
                return (done, false);
            });
    }

    /// <summary>"Check this request": asks the service what the boxes would write. Never throws.</summary>
    public Task CheckAsync()
    {
        if (!CanCheck || _client is not { } client || _gpu is not { } gpu) return Task.CompletedTask;
        return Start(client, gpu, PlanCall(gpu, TypedRequest(), "Checked: the plan is shown above. Nothing was written."));
    }

    /// <summary>
    /// "Write to the driver's settings...": one question per warning of the plan shown, then one
    /// last question that says what will be written, with three answers: write and reload the
    /// driver now, write and leave the load to the next restart of Windows, or cancel. Then
    /// apply_override with every warning named, and for "now" reload_driver and the wait for
    /// what came of it. Declining any question ends it and sends nothing. Never throws.
    /// </summary>
    public Task WriteAsync()
    {
        // Only the plan shown, which is the plan of the GPU shown, is ever written.
        if (!CanWrite || _gpu is not { } gpu || ShownPlan is not { } plan || !IsFor(plan, gpu)
            || _planRequest is not { } request)
        {
            return Task.CompletedTask;
        }

        var warnings = (plan.Warnings ?? []).Where(w => w is not null).ToList();
        foreach (var warning in warnings)
        {
            if (Ask(WarningQuestion(warning))) continue;
            Report(Part.Plan, Declined, isError: false);
            Render();
            return Task.CompletedTask;
        }

        var choice = Pick(WriteChoice(plan, Sample(gpu)));
        if (choice == LoadChoice.Cancel)
        {
            Report(Part.Plan, Declined, isError: false);
            Render();
            return Task.CompletedTask;
        }

        // The questions may have stood open for a while: the GPU shown, the plan shown and the
        // connection must still be the ones asked about. Otherwise one line says that nothing was written.
        if (!CanWrite || !string.Equals(_gpu, gpu, StringComparison.Ordinal) || !ReferenceEquals(ShownPlan, plan)
            || !ReferenceEquals(_planRequest, request) || _client is not { } client)
        {
            Report(Part.Plan, ChangedWhileAskedWrite, isError: true);
            Render();
            return Task.CompletedTask;
        }

        var acknowledged = warnings.Select(w => w.Id).Distinct().ToList();
        var asked = request with { Proof = false, Acknowledged = acknowledged.Count > 0 ? acknowledged : null };
        var generation = _planGeneration;
        if (choice == LoadChoice.AtRestart) return Start(client, gpu, ApplyCall(gpu, asked, request, generation));
        var run = CarryAsync(async () =>
        {
            if (await Start(client, gpu, ApplyCall(gpu, asked, request, generation))) await ReloadAfterWriteAsync(gpu);
        });
        Busy = run;
        return run;
    }

    /// <summary>
    /// apply_override with <paramref name="request"/>. When the service answers
    /// <c>unacknowledged_warning</c> all the same, the plan changed in between: the new plan
    /// of <paramref name="planned"/> is shown, if the page still shows <paramref name="gpu"/> and
    /// its plan was not taken away since <paramref name="generation"/>; nothing is asked again by itself.
    /// </summary>
    private PageCall ApplyCall(string gpu, OverrideRequest request, OverrideRequest planned, long generation) => new(
        Methods.ApplyOverride, Part.Plan, "Not written. ", "the values were written to the driver's settings",
        Writes: true,
        async (service, ct) =>
        {
            var state = (await service.ApplyOverrideAsync(gpu, request, ct)).State;
            if (state is null || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal)) return (UnreadableResult, true);
            if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
            return (WrittenMessage(state), false);
        })
    {
        OnRefusal = async (service, refusal) =>
        {
            if (refusal.Code != ErrorCode.UnacknowledgedWarning) return null;
            try
            {
                var plan = (await MainViewModel.WithTimeoutAsync(
                    t => service.PlanOverrideAsync(gpu, planned, t), Methods.PlanOverride, CallTimeout,
                    CancellationToken.None)).Plan;
                if (plan is null || !ReferenceEquals(_client, service) || !KeepPlan(gpu, plan, planned, generation))
                {
                    return null;
                }

                return PlanChanged;
            }
            // Deliberately broad: the plan could not be read again, so the service's own
            // sentence says what it refused. A service that stopped answering is noticed by
            // the read that follows.
            catch (Exception)
            {
                return null;
            }
        },
    };

    /// <summary>
    /// "Run the proof...": asks for the proof's plan and shows it; when nothing stands in its
    /// way, one question that says what the proof is, with three answers: run the whole proof
    /// now (write, reload, check, remove, reload, check), write it and leave the check to the
    /// next restart of Windows, or cancel. Never throws.
    /// </summary>
    public async Task RunProofAsync()
    {
        if (!CanRunProof || _client is not { } client || _gpu is not { } gpu) return;
        var request = new OverrideRequest { Proof = true };
        await Start(client, gpu, PlanCall(gpu, request, string.Empty));
        if (!ReferenceEquals(_client, client) || !string.Equals(_gpu, gpu, StringComparison.Ordinal)) return;
        if (ShownPlan is not { Proof: true } plan || !IsFor(plan, gpu) || !ReferenceEquals(_planRequest, request))
        {
            return; // The plan was not read; its line says why.
        }

        if ((plan.Blockers ?? []).Any(b => b is not null))
        {
            Report(Part.Plan, "The proof cannot be written now: see what stands in the way above. Nothing was written.", false);
            Render();
            return;
        }

        var choice = Pick(ProofChoice(plan, Sample(gpu)));
        if (choice == LoadChoice.Cancel)
        {
            Report(Part.Plan, Declined, isError: false);
            Render();
            return;
        }

        if (!CanRunProof || !string.Equals(_gpu, gpu, StringComparison.Ordinal) || !ReferenceEquals(ShownPlan, plan)
            || !ReferenceEquals(_client, client))
        {
            Report(Part.Plan, ChangedWhileAskedWrite, isError: true);
            Render();
            return;
        }

        var generation = _planGeneration;
        if (choice == LoadChoice.AtRestart)
        {
            await Start(client, gpu, ApplyCall(gpu, request, request, generation));
            return;
        }

        var run = CarryAsync(async () =>
        {
            _steps.Clear();
            _stepsGpu = gpu;
            if (await Start(client, gpu, ApplyCall(gpu, request, request, generation))) await ProofChainAsync(gpu);
        });
        Busy = run;
        await run;
    }

    /// <summary>"Keep": keeps the override on trial. Never throws.</summary>
    public Task KeepAsync()
    {
        if (!CanKeep || _client is not { } client || _gpu is not { } gpu) return Task.CompletedTask;
        return Start(client, gpu, new PageCall(
            Methods.KeepOverride, Part.KeepRemove, "Not kept. ", "the override was kept", Writes: true,
            async (service, ct) =>
            {
                var state = (await service.KeepOverrideAsync(gpu, ct)).State;
                if (state is null || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal)) return (UnreadableResult, true);
                if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
                return (KeptMessage(state), state.Status != OverrideStatus.Kept);
            }));
    }

    /// <summary>
    /// "Remove...": one question with three answers: remove and reload the driver now, remove
    /// and leave the unload to the next restart of Windows, or cancel. Then remove_override, and
    /// for "now", while the removal is pending, reload_driver and the wait. Never throws.
    /// </summary>
    public Task RemoveAsync()
    {
        if (!CanRemove || _gpu is not { } gpu) return Task.CompletedTask;
        var choice = Pick(RemoveChoice(Sample(gpu), Shown));
        if (choice == LoadChoice.Cancel) return Task.CompletedTask;
        if (!CanRemove || _client is not { } client || !string.Equals(_gpu, gpu, StringComparison.Ordinal))
        {
            Report(Part.KeepRemove, ChangedWhileAskedRemove, isError: true);
            Render();
            return Task.CompletedTask;
        }

        if (choice == LoadChoice.AtRestart) return Start(client, gpu, RemoveCall(gpu));
        var run = CarryAsync(async () =>
        {
            if (await Start(client, gpu, RemoveCall(gpu))) await ReloadAfterRemovalAsync(gpu);
        });
        Busy = run;
        return run;
    }

    /// <summary>A remove_override whose line says what the removal came to.</summary>
    private PageCall RemoveCall(string gpu) => new(
        Methods.RemoveOverride, Part.KeepRemove, "Not removed. ", "the values were removed", Writes: true,
        async (service, ct) =>
        {
            var result = await service.RemoveOverrideAsync(gpu, ct);
            if (result.State is not { } state || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal))
            {
                return (UnreadableResult, true);
            }

            if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
            var left = (result.Left ?? []).Where(v => v is not null).ToList();
            return (RemovedMessage(state, left), state.Status is OverrideStatus.Written or OverrideStatus.OnTrial or OverrideStatus.Kept);
        });

    /// <summary>
    /// "Remove the other program's values...": one question that names them, then
    /// remove_foreign_override. Never throws.
    /// </summary>
    public Task RemoveForeignAsync()
    {
        if (!CanRemoveForeign || _gpu is not { } gpu) return Task.CompletedTask;
        if (!Ask(ForeignQuestion(Foreign))) return Task.CompletedTask;
        if (!CanRemoveForeign || _client is not { } client || !string.Equals(_gpu, gpu, StringComparison.Ordinal))
        {
            Report(Part.Foreign, ChangedWhileAskedForeign, isError: true);
            Render();
            return Task.CompletedTask;
        }

        return Start(client, gpu, new PageCall(
            Methods.RemoveForeignOverride, Part.Foreign, "Nothing was removed. ",
            "the other program's values were removed", Writes: true,
            async (service, ct) =>
            {
                var result = await service.RemoveForeignOverrideAsync(gpu, ct);
                if (result.State is not { } state || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal))
                {
                    return (UnreadableResult, true);
                }

                if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
                return (ForeignRemovedMessage(result), false);
            }));
    }

    /// <summary>
    /// The "allow" box was clicked so that it would show <paramref name="allow"/>. Switching it
    /// on asks first. The box goes back to showing what the service has stored, whatever
    /// happens. Never throws.
    /// </summary>
    public Task SetAllowAsync(bool allow)
    {
        if (!CanToggleAllow || _client is not { } client || allow == AllowChecked)
        {
            Render();
            return Task.CompletedTask;
        }

        if (allow && !Ask(AllowQuestion))
        {
            Render();
            return Task.CompletedTask;
        }

        if (!CanToggleAllow || !ReferenceEquals(_client, client))
        {
            Report(Part.Allow, ChangedWhileAskedAllow, isError: true);
            Render();
            return Task.CompletedTask;
        }

        return Start(client, _gpu, new PageCall(
            Methods.SetAllowUnvalidatedOverrides, Part.Allow, "Not changed. ", "the setting was changed",
            Writes: true,
            async (service, ct) =>
            {
                var settings = (await service.SetAllowUnvalidatedOverridesAsync(allow, ct)).Settings;
                if (settings is not null && ReferenceEquals(_client, client)) _settings = settings;
                return (AllowOutcome(allow, settings), settings is null || settings.AllowUnvalidatedOverrides != allow);
            }));
    }
}
