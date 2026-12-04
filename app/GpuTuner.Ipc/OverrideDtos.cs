using System.Text.Json.Serialization;
namespace GpuTuner.Ipc;

/// <summary>
/// Which of a power policy's three numbers a field of the firmware image holds.
/// <see cref="Other"/> stands for a kind a newer service added.
/// </summary>
public enum MapFieldKind { Minimum, Default, Maximum, Other }

/// <summary>
/// Whether the override values in the GPU's driver key are in effect, as the service's
/// comparison of the firmware image, the key and the driver showed. <see cref="Undecided"/>
/// means the values change nothing the driver reports, so it cannot be told.
/// <see cref="Other"/> stands for an answer a newer service added.
/// </summary>
public enum KeyEffect { NoValues, InEffect, NotInEffect, UnversionedOnly, Undecided, Other }

/// <summary>
/// What this app has done about the power-ceiling override on one GPU.
/// <see cref="Written"/>: its values are in the driver key as it wrote them, and nothing
/// changes for the GPU until the driver next loads. <see cref="RemovalPending"/>: it deleted
/// them, and the driver holds what it loaded until Windows is restarted.
/// <see cref="RemovedExternally"/>: its values are gone or were changed by somebody else.
/// <see cref="Unknown"/>: its journal cannot be read. <see cref="OnTrial"/>: the driver has
/// loaded the values, and the check after that load found exactly the planned change; for the
/// proof that is a proof that passed. <see cref="Ineffective"/>, <see cref="Unexpected"/>,
/// <see cref="RemovedAtStart"/> and <see cref="IdentityChanged"/>: the service deleted the
/// values, because they changed nothing, changed something else, the first run under them
/// went wrong, or the GPU or its firmware is another one. <see cref="Other"/> stands for the
/// states a newer service adds.
/// </summary>
public enum OverrideStatus
{
    None,
    Written,
    RemovalPending,
    OnTrial,
    Kept,
    Ineffective,
    Unexpected,
    RemovedAtStart,
    IdentityChanged,
    RemovedInSafeMode,
    RemovedExternally,

    /// <summary>
    /// The service restarted the display adapter to load or unload its values, and the
    /// adapter did not come back as it should. The service deleted its values.
    /// </summary>
    ReloadFailed,
    Unknown,
    Other,
}

/// <summary>
/// A decoded override value: when the driver loads, it puts <see cref="Value"/> (four bytes,
/// read as a little-endian number) at <see cref="Offset"/> of its copy of the firmware image,
/// counted from the start of the PC-compatible image. <see cref="VersionHex"/> is null when the
/// value is meant for any firmware version.
/// </summary>
public sealed record OverrideRecord(string? VersionHex, long Offset, long Value);

/// <summary>
/// One field of one policy in the firmware image: where it is, what the image holds there (the
/// factory value, raw, in the policy's unit), and whether the driver itself confirmed it.
/// </summary>
public sealed record MapField(long Offset, long Factory, bool Confirmed);

/// <summary>The three fields of one policy the driver reports.</summary>
public sealed record MapPolicy(
    long Index,
    PowerPolicyRole Role,
    PowerPolicyUnit Unit,
    MapField Min,
    MapField Default,
    MapField Max);

/// <summary>
/// Where each power policy's fields are in a firmware image, and the factory values the image
/// holds there. The service builds it afresh for every answer; nothing here is applied.
/// </summary>
public sealed record PowerMap(
    string FirmwareVersion,
    long TableOffset,
    long EntryBytes,
    long Entries,
    long FieldPosition,
    IReadOnlyList<MapPolicy>? Policies,
    KeyEffect KeyEffect);

/// <summary>
/// Where the firmware image the service holds came from: a file a client handed over
/// (<c>put_firmware_image</c>) or the driver itself (<c>read_firmware_image</c>).
/// <see cref="Other"/> stands for a source a newer service added.
/// </summary>
public enum ImageSource { File, Driver, Other }

/// <summary>The firmware image the service holds for one GPU.</summary>
public sealed record FirmwareImageInfo(string Sha256, long Bytes, bool Stored, long TakenAtUnixS)
{
    /// <summary>
    /// Where the image came from. Null from an older service, which does not say, and then not
    /// written to the wire: such an image came from a file (see <see cref="SourceOrFile"/>).
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public ImageSource? Source { get; init; }

    /// <summary>Where the image came from, a file when the service does not say.</summary>
    [JsonIgnore]
    public ImageSource SourceOrFile => Source ?? ImageSource.File;
}

/// <summary>
/// Whether the service may be asked now to read the firmware image from the driver
/// (<c>read_firmware_image</c>), and when not, its sentence why. <see cref="Possible"/> says
/// the read may be asked for, not that it is needed: it is also true while a usable image is held.
/// </summary>
public sealed record ImageReadState(bool Possible, string? Reason);

/// <summary>The policy field a value in the key puts its bytes at, as the map tells it.</summary>
public sealed record TouchedField(
    long Policy,
    PowerPolicyRole Role,
    PowerPolicyUnit Unit,
    MapFieldKind Field,
    long Factory);

/// <summary>
/// One override value in the GPU's driver key: its name, its bytes as stored, the decoded form
/// when the service knows it, and the policy field it replaces when the map can tell.
/// </summary>
public sealed record KeyValue(
    string Name,
    string DataHex,
    OverrideRecord? Record,
    bool Own,
    TouchedField? Touches);

/// <summary>
/// The power-ceiling override's state on one GPU. There is a <see cref="Map"/> or a
/// <see cref="NoMapReason"/>, never both. Only read; nothing here is applied.
/// </summary>
public sealed record OverrideState(
    string Gpu,
    OverrideStatus Status,
    FirmwareImageInfo? Image,
    PowerMap? Map,
    string? NoMapReason,
    IReadOnlyList<KeyValue>? KeyValues,
    string? KeyError,
    OwnOverride? Own,
    OverrideCheck? Check,
    ProofRecord? Proof)
{
    /// <summary>
    /// When the service began a reload of the graphics driver that is still under way, in
    /// seconds since 1970; null when none is, and then not written to the wire.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? ReloadBegunAtUnixS { get; init; }

    /// <summary>
    /// While the override is on trial after a reload of the graphics driver whose check passed at
    /// once, and the two minutes after that reload are not over: in how many seconds Keep becomes
    /// possible (rounded up), as the service counted when it sent this state; <c>keep_override</c>
    /// is refused until then. Seconds left, not a time of day: the service counts the two minutes in
    /// the waits of its watch, not on a clock. Null when nothing is waited for, from an older
    /// service, and then not written to the wire.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public long? KeepPossibleInS { get; init; }

    /// <summary>
    /// Override values GPUTuner did not write that the service deleted (<c>remove_foreign_override</c>)
    /// after the driver may have loaded them, while that removal is the last thing the override
    /// journal records; null otherwise, from an older service, and then not written to the wire.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public ForeignRemoved? ForeignRemoved { get; init; }

    /// <summary>
    /// Whether the service may be asked to read the firmware image from the driver now, and why
    /// not. Null from an older service, which cannot read it (see <see cref="ImageReadPossible"/>),
    /// and then not written to the wire.
    /// </summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public ImageReadState? ImageRead { get; init; }

    /// <summary>True only when the service says the read may be asked for now; false from an older service.</summary>
    [JsonIgnore]
    public bool ImageReadPossible => ImageRead?.Possible == true;
}

/// <summary>
/// Override values GPUTuner did not write, deleted while the driver may have loaded them: when,
/// their names, whether the driver may still hold what it loaded from them (the status is
/// <see cref="OverrideStatus.RemovalPending"/> meanwhile, and a reload of the driver or a restart of
/// Windows lets go of it), and what was found once it had loaded again (null before that).
/// </summary>
public sealed record ForeignRemoved(
    long RemovedAtUnixS,
    IReadOnlyList<string>? Names,
    bool LoadNeeded,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] ForeignAfterLoad? AfterLoad);

/// <summary>
/// What was found once the driver had loaded again after values GPUTuner did not write were deleted:
/// <see cref="AtFactory"/> when it reports every power policy as the firmware image holds it, false
/// when that could not be checked; <see cref="Text"/> says what was found.
/// </summary>
public sealed record ForeignAfterLoad(bool AtFactory, string Text);

/// <summary>
/// The check the service made after the driver loaded with this app's values: whether it
/// reported exactly the planned change, in the service's sentences, with the platform
/// controller's values before the write and at the check.
/// </summary>
public sealed record OverrideCheck(
    long AtUnixS,
    bool Passed,
    string Text,
    PlatformPowerReading? PlatformBefore,
    PlatformPowerReading? PlatformAfter,
    long? EnforcedLimitMw);

/// <summary>The outcome of the proof on this GPU model, firmware version and driver.</summary>
public sealed record ProofRecord(bool Passed, long AtUnixS, string Text);

/// <summary>
/// What this app wrote to a GPU's driver key. While <see cref="RestartNeeded"/> is true,
/// Windows has not been restarted since, and nothing has changed for the GPU.
/// </summary>
public sealed record OwnOverride(
    bool Proof,
    IReadOnlyList<PlannedValue>? Values,
    long WrittenAtUnixS,
    bool RestartNeeded);

/// <summary>Parameters of <c>apply_override</c>.</summary>
public sealed record ApplyOverrideParams(string Gpu, OverrideRequest Request);

/// <summary>The answer to <c>apply_override</c>: the state after the write.</summary>
public sealed record ApplyOverrideResult(OverrideState? State);

/// <summary><c>data</c> of the <c>override</c> event: the override's new state on one GPU.</summary>
public sealed record OverrideEvent(OverrideState? State);

/// <summary>Parameters of <c>remove_foreign_override</c>.</summary>
public sealed record RemoveForeignOverrideParams(string Gpu);

/// <summary>
/// The answer to <c>remove_foreign_override</c>: the state afterwards, the values another tool
/// had written that were deleted, and the name of the file in the service's data folder they
/// were saved to first (null when there was nothing to save).
/// </summary>
public sealed record RemoveForeignOverrideResult(
    OverrideState? State,
    IReadOnlyList<KeyValue>? Removed,
    string? SavedAs)
{
    /// <summary>
    /// True when the driver may still hold what it loaded from the deleted values: where the state is
    /// <see cref="OverrideStatus.RemovalPending"/> a reload of the driver lets go of it, otherwise a
    /// restart of Windows. Null from an older service, which does not say.
    /// </summary>
    public bool? LoadNeeded { get; init; }
}

/// <summary>Parameters of <c>keep_override</c>.</summary>
public sealed record KeepOverrideParams(string Gpu);

/// <summary>The answer to <c>keep_override</c>: the state afterwards.</summary>
public sealed record KeepOverrideResult(OverrideState? State);

/// <summary>
/// Parameters of <c>set_allow_unvalidated_overrides</c>: the machine switch that lets a power
/// ceiling be raised although no validation of it exists yet.
/// </summary>
public sealed record SetAllowUnvalidatedOverridesParams(bool Allow);

/// <summary>The answer to <c>set_allow_unvalidated_overrides</c>: the settings afterwards.</summary>
public sealed record SetAllowUnvalidatedOverridesResult(MachineSettings? Settings);

/// <summary>Parameters of <c>remove_override</c>.</summary>
public sealed record RemoveOverrideParams(string Gpu);

/// <summary>
/// The answer to <c>remove_override</c>: the state afterwards, and the values that were left
/// alone because somebody else had changed them.
/// </summary>
public sealed record RemoveOverrideResult(OverrideState? State, IReadOnlyList<KeyValue>? Left);

public sealed record GetOverrideParams(string Gpu);

/// <summary>The answer to <c>get_override</c>.</summary>
public sealed record GetOverrideResult(OverrideState? State);

/// <summary>
/// One piece of a firmware image file for <c>put_firmware_image</c>: the GPU, the size of the
/// whole file, where the piece starts in it, the piece as lower-case hexadecimal text, and the
/// SHA-256 of the whole file as lower-case hexadecimal. Sending needs the <c>override</c> level.
/// </summary>
public sealed record PutFirmwareImageParams(string Gpu, long TotalBytes, long Offset, string DataHex, string Sha256);

/// <summary>
/// The answer to <c>put_firmware_image</c>. <see cref="State"/> is null while pieces are still
/// owed.
/// </summary>
public sealed record PutFirmwareImageResult(long ReceivedBytes, long TotalBytes, OverrideState? State);

/// <summary>Parameters of <c>read_firmware_image</c>. Needs the <c>override</c> level.</summary>
public sealed record ReadFirmwareImageParams(string Gpu);

/// <summary>
/// The answer to <c>read_firmware_image</c>: <see cref="Read"/> is true when an image was read
/// from the driver and kept by this call, false when a usable image was already held and
/// nothing was read; <see cref="State"/> is the override's state afterwards.
/// </summary>
public sealed record ReadFirmwareImageResult(bool Read, OverrideState? State);

/// <summary>
/// What Windows answered when the service asked it to restart a display adapter.
/// <see cref="Other"/> stands for an answer a newer service added.
/// </summary>
public enum ReloadAnswer { Restarting, WindowsRestartNeeded, Other }

/// <summary>Parameters of <c>reload_driver</c>. Needs the <c>override</c> level.</summary>
public sealed record ReloadDriverParams(string Gpu);

/// <summary>
/// The answer to <c>reload_driver</c>. It comes as soon as Windows has answered the restart,
/// before the driver has loaded again: what comes of the reload is in the override's state
/// afterwards and in the <c>override</c> event.
/// </summary>
public sealed record ReloadDriverResult(OverrideState? State, ReloadAnswer Answer);
