namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Raised on a thread-pool thread for every "budget" event: the adapter power budget's
    /// numbers, the clamp or a calibration changed, through this client, any other, or the
    /// service itself. It carries the whole new state. Sent only after
    /// <see cref="SubscribeAsync"/>.
    /// </summary>
    public event EventHandler<BudgetEvent>? BudgetChanged;

    /// <summary>
    /// The adapter power budget's numbers: whether it is on, the rating, the total draw limit,
    /// the reserve, the CPU's curve, the clamp (while the budget is off: what would hold if it
    /// were switched on), and a calibration under way or the newest one's outcome. Only reads.
    /// Like every method below it throws <see cref="OlderServiceException"/> when the installed
    /// service is older than this client and does not know the method; the connection stays
    /// usable.
    /// </summary>
    public Task<BudgetResult> GetBudgetAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, BudgetResult>(Methods.GetBudget, new EmptyParams(), ct);

    /// <summary>
    /// Switches the budget on or off and returns the state afterwards. Switched on, the service
    /// holds the CPU to the standing cap on its frequency at all times while the machine runs
    /// on mains; switched off, it takes that cap away. Needs <c>configure</c>: throws
    /// <see cref="NotPermittedException"/> without it, and <see cref="ServiceErrorException"/>
    /// with <c>not_available</c> when something the budget needs is missing (the sentence says
    /// what), or <c>service_not_elevated</c> when the service cannot store its numbers.
    /// </summary>
    public Task<BudgetResult> SetBudgetEnabledAsync(bool enabled, CancellationToken ct = default) =>
        CallAsync<SetBudgetEnabledParams, BudgetResult>(
            Methods.SetBudgetEnabled, new SetBudgetEnabledParams(enabled), ct);

    /// <summary>
    /// Stores the user's own total draw limit in milliwatts, or forgets it when
    /// <paramref name="mw"/> is null, so that the adapter's rating is used. Changes only the
    /// service's own numbers. Needs <c>configure</c>; throws
    /// <see cref="ServiceErrorException"/> with <c>out_of_range</c> for a limit above the
    /// rating, one that leaves nothing beside the reserve, or one with no rating stored.
    /// </summary>
    public Task<BudgetResult> SetTotalDrawLimitAsync(long? mw, CancellationToken ct = default) =>
        CallAsync<SetTotalDrawLimitParams, BudgetResult>(
            Methods.SetTotalDrawLimit, new SetTotalDrawLimitParams(mw), ct);

    /// <summary>
    /// Stores a system reserve the user enters, in milliwatts, or forgets the stored one when
    /// <paramref name="mw"/> is null. Changes only the service's own numbers. Needs
    /// <c>configure</c>; throws <see cref="ServiceErrorException"/> with <c>out_of_range</c>
    /// for a reserve outside the service's bounds, and <c>not_available</c> while a calibration
    /// is under way.
    /// </summary>
    public Task<BudgetResult> SetSystemReserveAsync(long? mw, CancellationToken ct = default) =>
        CallAsync<SetSystemReserveParams, BudgetResult>(
            Methods.SetSystemReserve, new SetSystemReserveParams(mw), ct);

    /// <summary>
    /// Starts a calibration and returns the state as it began; what comes of it arrives in
    /// <see cref="BudgetChanged"/> and in the state afterwards. The CPU's curve
    /// (<see cref="CalibrationStep.CpuMinimum"/>) keeps every core busy at a row of caps on
    /// mains; the reserve is measured on battery. Needs <c>configure</c>; throws
    /// <see cref="ServiceErrorException"/> with <c>not_available</c> when it cannot be done now
    /// (one is under way, the power state is wrong, the GPU is busy), with the service's
    /// sentence.
    /// </summary>
    public Task<BudgetResult> StartCalibrationAsync(CalibrationStep step, CancellationToken ct = default) =>
        CallAsync<StartCalibrationParams, BudgetResult>(
            Methods.StartCalibration, new StartCalibrationParams(step), ct);

    /// <summary>
    /// Ends the calibration under way, if there is one, and returns the state afterwards.
    /// Needs <c>configure</c>.
    /// </summary>
    public Task<BudgetResult> CancelCalibrationAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, BudgetResult>(Methods.CancelCalibration, new EmptyParams(), ct);

    /// <summary>
    /// Forgets the total draw limit the drain guard learned, and returns the state afterwards:
    /// the limit in use is then the user's own limit, or the adapter's rating. That is a higher
    /// limit, so the CPU is allowed more; the guard learns again if the battery helps again.
    /// Changes only the service's own numbers. Needs <c>configure</c>: throws
    /// <see cref="NotPermittedException"/> without it, and <see cref="ServiceErrorException"/>
    /// with the service's sentence when it refuses.
    /// </summary>
    public Task<BudgetResult> ForgetLearnedLimitAsync(CancellationToken ct = default) =>
        CallAsync<EmptyParams, BudgetResult>(Methods.ForgetLearnedLimit, new EmptyParams(), ct);
}
