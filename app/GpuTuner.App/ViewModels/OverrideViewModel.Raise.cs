using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>What one step of a raise came to: whether it ended as it should, and the line it left.</summary>
internal readonly record struct RaiseStep(bool Done, string Line)
{
    public static RaiseStep Ok { get; } = new(true, string.Empty);
}

/// <summary>
/// The calls of the sequence that Apply on the Limits page begins above the maximum in force
/// (docs/ARCHITECTURE.md, "Raising above factory, on the Limits page", rule 4; RaiseSequence.cs).
/// Every step goes through the calls, the waits and the outcome words the page "Beyond factory
/// limits" used (<see cref="RunAsync"/>, <see cref="ReloadAndWaitAsync"/>, <see cref="ProofChainAsync"/>):
/// there is no second copy of the reload handling. Nothing here asks the user anything; the one
/// question was asked before. Nothing is ever tried again by itself.
/// </summary>
public sealed partial class OverrideViewModel
{
    private Action? _onReload;

    /// <summary>The GPU whose proof chain last ended with the proof passed and its value removed.</summary>
    private string? _proofDone;

    /// <summary>The state of <paramref name="gpu"/> as last known; null when none is, or the service is older.</summary>
    internal OverrideState? StateOf(string gpu) => _older ? null : Known(gpu);

    /// <summary>True when the stored state of <paramref name="gpu"/> is from the present connection.</summary>
    internal bool IsFresh(string gpu) => _fresh.Contains(gpu);

    /// <summary>True once the service answered that it does not know the override.</summary>
    internal bool IsOlder => _older;

    /// <summary>What the machine setting says; null while it is not known.</summary>
    internal bool? AllowsUnvalidated => _settings?.AllowUnvalidatedOverrides;

    /// <summary>True while a call or a flow of the override's own is under way.</summary>
    internal bool IsBusy => _calling || _carrying;

    /// <summary>True while a read of the image would be asked for first: no map, the read possible, not refused just now.</summary>
    internal bool WouldReadImage(string gpu) => Known(gpu) is { Map: null } state && ReadPossible(state)
        && !string.Equals(_readFailed, gpu, StringComparison.Ordinal);

    /// <summary>True while the page has a connection to the service.</summary>
    internal bool IsConnected => _client is not null;

    /// <summary>True while the window holds the <c>override</c> level.</summary>
    internal bool HasOverrideLevel => Elevated;

    /// <summary>Told before every reload of the graphics driver the running flow asks for.</summary>
    private void TellReload()
    {
        try
        {
            _onReload?.Invoke();
        }
        // Deliberately broad: a line that could not be changed costs nothing of the reload.
        catch (Exception)
        {
        }
    }

    /// <summary>
    /// Runs <paramref name="flow"/> as one flow of the override's own: nothing else that changes
    /// something can be pressed meanwhile, and the connection loop knows a reload may be under
    /// way. <paramref name="onReload"/> is told before each reload of the driver. Never throws.
    /// </summary>
    internal Task CarryRaiseAsync(Func<Task> flow, Action onReload)
    {
        var run = CarryAsync(async () =>
        {
            _onReload = onReload;
            try
            {
                await flow();
            }
            finally
            {
                _onReload = null;
            }
        });
        Busy = run;
        return run;
    }

    /// <summary>The line a part was left with for <paramref name="gpu"/>, without the space after it.</summary>
    private string LineOf(Part part, string gpu)
    {
        if (part == Part.Image && string.Equals(gpu, _gpu, StringComparison.Ordinal)) return _imageMessage.Text;
        if (part == Part.Allow) return _allowMessage.Text;
        return Said(part, gpu).TrimEnd();
    }

    /// <summary>
    /// The image read from the driver, when no map is held and the service says it is possible:
    /// read_firmware_image and the state read again. Done when nothing had to be read, or the
    /// read was answered; otherwise the image's line says why.
    /// </summary>
    internal async Task<RaiseStep> ReadImageForRaiseAsync(string gpu)
    {
        if (!WouldReadImage(gpu)) return RaiseStep.Ok;
        if (_client is not { } client) return new RaiseStep(false, NotConnected);
        var read = await Start(client, gpu, ReadImageCall(gpu));
        return read ? RaiseStep.Ok : new RaiseStep(false, NonEmpty(LineOf(Part.Image, gpu), ImageNotReadLine));
    }

    /// <summary>
    /// plan_override for <paramref name="request"/>, and the state read again. Returns the plan,
    /// or null and the line that says why there is none.
    /// </summary>
    internal async Task<(OverridePlan? Plan, string Line)> PlanForRaiseAsync(string gpu, OverrideRequest request)
    {
        if (_client is not { } client) return (null, NotConnected);
        OverridePlan? planned = null;
        var call = new PageCall(
            Methods.PlanOverride, Part.Plan, "Not checked. ", "the request could not be checked", Writes: false,
            async (service, ct) =>
            {
                var plan = (await service.PlanOverrideAsync(gpu, request, ct)).Plan;
                if (plan is null) return (UnreadableResult, true);
                if (!string.Equals(plan.Gpu, gpu, StringComparison.Ordinal)) return (WrongGpu, true);
                planned = plan;
                return (string.Empty, false);
            });
        var ok = await Start(client, gpu, call);
        return ok && planned is not null ? (planned, string.Empty) : (null, NonEmpty(LineOf(Part.Plan, gpu), NotCheckedLine));
    }

    /// <summary>
    /// Switches "allow ceilings that have not been validated" on, when the plan named its blocker:
    /// the one question before covered it. A refusal is said as "Not raised: " and the service's
    /// sentence, not with the switch's own "Not changed.".
    /// </summary>
    internal async Task<RaiseStep> AllowForRaiseAsync()
    {
        if (_client is not { } client) return new RaiseStep(false, NotConnected);
        var ok = await Start(client, _gpu, AllowCall(client, allow: true));
        return ok && _settings?.AllowUnvalidatedOverrides == true
            ? RaiseStep.Ok
            : new RaiseStep(false, NotRaisedLine(NonEmpty(_allowMessage.Text, "The switch was not set.")));
    }

    private const string AllowRefusedLead = "Not changed. ";

    /// <summary>"Not changed. The setting ..." becomes "Not raised: the setting ...".</summary>
    internal static string NotRaisedLine(string line)
    {
        if (!line.StartsWith(AllowRefusedLead, StringComparison.Ordinal) || line.Length <= AllowRefusedLead.Length) return line;
        var rest = line[AllowRefusedLead.Length..];
        // "The setting ..." reads on after the colon in lower case; "GPUTuner ..." keeps its capitals.
        if (rest.Length > 1 && char.IsLower(rest[1])) rest = char.ToLowerInvariant(rest[0]) + rest[1..];
        return "Not raised: " + rest;
    }

    /// <summary>
    /// The proof, as "Run the proof..." ran it: its plan (a blocker stops it with the service's
    /// sentence), apply_override with the proof, then the chain of two reloads and the removal
    /// between them. Done when the chain ended with the proof passed and the value removed.
    /// </summary>
    internal async Task<RaiseStep> ProveForRaiseAsync(string gpu)
    {
        var request = new OverrideRequest { Proof = true };
        var (plan, line) = await PlanForRaiseAsync(gpu, request);
        if (plan is null) return new RaiseStep(false, line);
        var blockers = (plan.Blockers ?? []).Where(b => b is not null).ToList();
        if (blockers.Count > 0)
        {
            return new RaiseStep(false, "The proof cannot be written: " + string.Join(" ", blockers.Select(b => Format.WithStop(b.Text))));
        }

        if (_client is not { } client) return new RaiseStep(false, NotConnected);
        _steps.Clear();
        _stepsGpu = gpu;
        _proofDone = null;
        if (!await Start(client, gpu, ApplyCall(gpu, request)))
        {
            return new RaiseStep(false, NonEmpty(LineOf(Part.Plan, gpu), NotKnownLine));
        }

        await ProofChainAsync(gpu);
        var done = string.Equals(_proofDone, gpu, StringComparison.Ordinal);
        return new RaiseStep(done, done ? string.Empty : NonEmpty(LineOf(Part.Plan, gpu), NotKnownLine));
    }

    /// <summary>
    /// The raise itself: apply_override with the ceilings and the warnings named, then the reload
    /// and the wait (ReloadAfterWriteAsync). Done when the raise is in force.
    /// </summary>
    internal async Task<RaiseStep> RaiseCeilingsAsync(string gpu, OverrideRequest request)
    {
        if (_client is not { } client) return new RaiseStep(false, NotConnected);
        if (!await Start(client, gpu, ApplyCall(gpu, request)))
        {
            return new RaiseStep(false, NonEmpty(LineOf(Part.Plan, gpu), NotKnownLine));
        }

        await ReloadAfterWriteAsync(gpu);
        // Only a raise on trial goes on to the apply of the limits; every other outcome stops with its line.
        var done = Known(gpu) is { Status: OverrideStatus.OnTrial, Own.Proof: false };
        return new RaiseStep(done, done ? string.Empty : NonEmpty(LineOf(Part.Plan, gpu), NotKnownLine));
    }

    private static string NonEmpty(string line, string otherwise) => line.Length > 0 ? line : otherwise;

    internal const string ImageNotReadLine = "The firmware image was not read.";

    internal const string NotCheckedLine = "The raise could not be checked.";

    internal const string NotKnownLine = "What came of it is not known; Details, The raise, shows what holds.";
}
