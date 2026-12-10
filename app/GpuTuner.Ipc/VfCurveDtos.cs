using System.Text.Json;
using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>One point of a V/F curve setting: the point's index as the driver numbers it, and its offset in kHz (on the curve's step).</summary>
public sealed record VfOffset(long Index, long OffsetKhz);

/// <summary>
/// The offsets of a V/F curve point by point: <c>{"points":[{"index":1,"offset_khz":15000},...]}</c>,
/// the offsets in force beside the control, and one of the two forms of a setting
/// (<see cref="VfSetting"/>). It is the whole curve: every point of the GPU that can be changed,
/// once each, in order. All at 0 is the curve the GPU came with. Nothing here judges the offsets:
/// the service refuses what breaks its rules, in its own sentence.
/// </summary>
public sealed record VfOffsets(IReadOnlyList<VfOffset> Points)
{
    /// <summary>Offsets for <paramref name="points"/>, in their order.</summary>
    public static VfOffsets Of(IEnumerable<VfOffset> points) => new(points.ToList());

    /// <summary>The offsets in words without the curve they are for (<see cref="VfShapes.Text(VfOffsets)"/>).</summary>
    public string Text() => VfShapes.Text(this);

    /// <summary>True when every offset is 0: the curve the GPU came with.</summary>
    [JsonIgnore]
    public bool IsOwn => (Points ?? []).All(point => point.OffsetKhz == 0);

    /// <summary>How many points have an offset other than 0.</summary>
    [JsonIgnore]
    public int Changed => (Points ?? []).Count(point => point.OffsetKhz != 0);

    /// <summary>The offsets as they go out on the wire.</summary>
    public string Wire() => JsonSerializer.Serialize(this, JsonOptions.Wire);

    /// <summary>Two sets of offsets are equal when they go out on the wire the same.</summary>
    public bool Equals(VfOffsets? other) =>
        other is not null && string.Equals(Wire(), other.Wire(), StringComparison.Ordinal);

    public override int GetHashCode() => StringComparer.Ordinal.GetHashCode(Wire());
}

/// <summary>
/// A shape of the V/F curve as a setting holds it (gt-core, <c>VfShapeSetting</c>): an offset for
/// every point, and the voltage from which the curve is held flat. On the wire
/// <c>{"offset_khz":45000,"limit_uv":900000}</c>; <c>limit_uv</c> null or absent is an offset with
/// no limit, and is written as null. Offset 0 with no limit is the GPU's own curve. In what is
/// applied the limit is the voltage of the point it was taken at, and a limit at or above the last
/// changeable point is no limit.
/// </summary>
public sealed record VfShapeSetting(long OffsetKhz, long? LimitUv)
{
    /// <summary>The shape this setting names: the GPU's own (offset 0, no limit), an offset, or an offset with a voltage limit.</summary>
    public VfShape Shape() => LimitUv switch
    {
        null when OffsetKhz == 0 => VfShape.Own,
        null => VfShape.Offset(OffsetKhz),
        { } uv => VfShape.Limit(OffsetKhz, uv),
    };

    /// <summary>
    /// The shape in words for a sentence that has named the control, as the service says it:
    /// "the GPU's own curve", "offset +45 MHz", "offset +45 MHz, voltage limit 900 mV", "voltage
    /// limit 900 mV".
    /// </summary>
    public string Text() => Shape() is { Kind: VfShapeKind.Own } ? "the GPU's own curve" : Shape().Text();
}

/// <summary>
/// The setting of the V/F curve (the field <c>vf_curve</c> of a set of values, gt-core
/// <c>VfSetting</c>): its points, <c>{"points":[...]}</c>, or a shape,
/// <c>{"shape":{"offset_khz":45000,"limit_uv":900000}}</c>, which the service makes into offsets at
/// each apply from the curve it reads then. What the service reports as applied holds both: the
/// points it wrote and, where they were made from a shape, that shape. A request names one of the
/// two, never both (the service refuses both). A profile holds what was asked: the shape alone, or
/// the points alone.
/// </summary>
public sealed record VfSetting
{
    /// <summary>The offset of every changeable point; null for a shape not yet made.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public IReadOnlyList<VfOffset>? Points { get; init; }

    /// <summary>The shape asked for, or the shape the points were made from; null for a curve set point by point.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public VfShapeSetting? Shape { get; init; }

    /// <summary>The curve point by point.</summary>
    public static VfSetting OfPoints(VfOffsets offsets) => new() { Points = offsets.Points };

    /// <summary>A shape, made into offsets by the service at the apply.</summary>
    public static VfSetting OfShape(VfShapeSetting shape) => new() { Shape = shape };

    /// <summary>What an apply of a shape wrote: the offsets it made, and the shape they were made from.</summary>
    public static VfSetting Made(VfOffsets offsets, VfShapeSetting shape) => new() { Points = offsets.Points, Shape = shape };

    /// <summary>The offsets, where the setting holds them (points, or what was applied); null for a shape not yet made.</summary>
    [JsonIgnore]
    public VfOffsets? Offsets => Points is null ? null : new VfOffsets(Points);

    /// <summary>True when it names both its points and a shape: what an apply wrote from a shape.</summary>
    [JsonIgnore]
    public bool IsBoth => Points is not null && Shape is not null;

    /// <summary>What was asked: the shape alone where there is one, else the points. What a profile holds of what was applied.</summary>
    public VfSetting Asked() => Shape is { } shape ? OfShape(shape) : this;

    /// <summary>
    /// The setting in words for a sentence that has named the control: the shape where there is
    /// one (<see cref="VfShapeSetting.Text"/>), else the points (<see cref="VfOffsets.Text"/>).
    /// </summary>
    public string Text() => Shape?.Text() ?? Offsets?.Text() ?? "nothing";

    /// <summary>The setting as it goes out on the wire.</summary>
    public string Wire() => JsonSerializer.Serialize(this, JsonOptions.Wire);

    /// <summary>Two settings are equal when they go out on the wire the same.</summary>
    public bool Equals(VfSetting? other) =>
        other is not null && string.Equals(Wire(), other.Wire(), StringComparison.Ordinal);

    public override int GetHashCode() => StringComparer.Ordinal.GetHashCode(Wire());
}

/// <summary>
/// One point of the V/F curve as the service shows it beside the control: its index, its voltage
/// in microvolts, its own frequency without offset in kHz (the reported frequency less the offset
/// brought down to the curve's step), its offset now in kHz as the driver keeps it (off the step
/// where another program left it so; null for the fixed first point, and when it could not be
/// read), and whether it can be changed.
/// </summary>
public sealed record VfPointNow(long Index, long? VoltageUv, long? FrequencyKhz, long? OffsetKhz, bool Editable);

/// <summary>
/// The V/F curve's part of the control <c>vf_curve</c> (whose <see cref="ControlInfo.Current"/> and
/// <see cref="ControlInfo.Applied"/> are null: a curve is no number): the offsets in force, points
/// only (null when one could not be read), what this app applied (the points written, with the
/// shape they were made from where there was one; null when nothing is), every point of the curve,
/// the fixed first point included, and the graphics clock offset the vendor library reports (null
/// when it could not be read).
/// </summary>
public sealed record VfCurveInfo(
    VfOffsets? Offsets,
    VfSetting? Applied,
    IReadOnlyList<VfPointNow>? Points,
    long? GraphicsClockOffsetKhz)
{
    /// <summary>
    /// What the curve is called now (<see cref="VfShapes.CurveName"/>): by the shape this app
    /// applied while the offsets in force are the ones it wrote, else by
    /// <see cref="VfShapes.ShapeOf"/>; null when an offset in force could not be read.
    /// <paramref name="stepKhz"/> is the control's step.
    /// </summary>
    public VfShape? Name(long stepKhz) =>
        Offsets is { } inForce ? VfShapes.CurveName(Points, inForce, Applied, stepKhz) : null;

    /// <summary>The curve's part as it goes out on the wire.</summary>
    public string Wire() => JsonSerializer.Serialize(this, JsonOptions.Wire);

    /// <summary>Equal when the wire forms are: the part holds lists, which a record compares by reference.</summary>
    public bool Equals(VfCurveInfo? other) =>
        other is not null && string.Equals(Wire(), other.Wire(), StringComparison.Ordinal);

    public override int GetHashCode() => StringComparer.Ordinal.GetHashCode(Wire());
}
