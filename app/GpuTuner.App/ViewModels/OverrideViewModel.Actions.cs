using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class OverrideViewModel
{
    /// <summary>True while nothing of the override's own is in flight. For tests to wait on.</summary>
    internal bool IsIdle => !_calling && !_carrying && _inFlight.Count == 0;

    /// <summary>Asks <paramref name="question"/>; without a way to ask, or when it fails, the answer is "Cancel".</summary>
    private Answer Put(Question question) => Question.AskOrCancel(Ask, question);

    /// <summary>apply_override with <paramref name="request"/>; its line says what was written.</summary>
    private PageCall ApplyCall(string gpu, OverrideRequest request) => new(
        Methods.ApplyOverride, Part.Plan, "Not written. ", "the values were written to the driver's settings",
        Writes: true,
        async (service, ct) =>
        {
            var state = (await service.ApplyOverrideAsync(gpu, request, ct)).State;
            if (state is null || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal)) return (UnreadableResult, true);
            if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
            return (WrittenMessage(state), false);
        });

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
    /// "Remove the raise...": one question with three answers: remove and reload the driver now,
    /// remove and leave the unload to the next restart of Windows, or cancel. Then
    /// remove_override, and for "now", while the removal is pending, reload_driver and the wait.
    /// Never throws.
    /// </summary>
    public Task RemoveAsync()
    {
        if (!CanRemove || _gpu is not { } gpu) return Task.CompletedTask;
        var choice = Put(RemoveQuestion(Sample(gpu), Shown));
        if (choice == Answer.Cancel) return Task.CompletedTask;
        if (!CanRemove || _client is not { } client || !string.Equals(_gpu, gpu, StringComparison.Ordinal))
        {
            Report(Part.KeepRemove, ChangedWhileAskedRemove, isError: true);
            Render();
            return Task.CompletedTask;
        }

        // "Remove at restart": the driver lets go of the values when Windows next starts.
        if (choice == Answer.Other) return Start(client, gpu, RemoveCall(gpu));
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
        if (Put(ForeignQuestion(Foreign)) != Answer.Go) return Task.CompletedTask;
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

        if (allow && Put(AllowQuestion) != Answer.Go)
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

        return Start(client, _gpu, AllowCall(client, allow));
    }

    /// <summary>set_allow_unvalidated_overrides; its line goes under the switch.</summary>
    private PageCall AllowCall(ServiceClient client, bool allow) => new(
        Methods.SetAllowUnvalidatedOverrides, Part.Allow, "Not changed. ", "the setting was changed",
        Writes: true,
        async (service, ct) =>
        {
            var settings = (await service.SetAllowUnvalidatedOverridesAsync(allow, ct)).Settings;
            if (settings is not null && ReferenceEquals(_client, client)) _settings = settings;
            return (AllowOutcome(allow, settings), settings is null || settings.AllowUnvalidatedOverrides != allow);
        });
}
