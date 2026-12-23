using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>
/// What a test of a tune asks: does the GPU compute correctly, or how fast is the tune against
/// the GPU's own settings. <see cref="Check"/> is a step of the auto-tuner's search.
/// <see cref="Other"/>: a newer service's.
/// </summary>
public enum TestKind { Stability, Comparison, Check, Other }

/// <summary>One of the two settings a comparison measures in turn. <see cref="Other"/>: a newer service's.</summary>
public enum TestSide { Own, Tune, Other }

/// <summary>
/// What a test came to. <see cref="NotFinished"/> is neither passed nor failed, and
/// <see cref="Measured"/> is a comparison that ran to its end: there is nothing in it to pass.
/// <see cref="Other"/>: a newer service's.
/// </summary>
public enum TestOutcome { Passed, Failed, NotFinished, Measured, Other }

/// <summary>
/// What a test measured. The two voltages are the lowest and the highest the GPU was seen at while
/// it was busy: a point of the V/F curve outside them was not tested. A figure that could not be
/// read is null, never zero. <see cref="Ending"/> is there for a stability test that was passed.
/// </summary>
public sealed record TestFigures(
    long LastedS,
    long Checks,
    long? MemoryBytes,
    long? VoltageMinUv,
    long? VoltageMaxUv,
    long? PowerAvgMw,
    long? PowerPeakMw,
    long? CoreTempPeakMc,
    long? HotspotTempPeakMc,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] TestEnding? Ending = null);

/// <summary>
/// How the GPU ran over the last two minutes of a stability test. <see cref="Settled"/>: whether it
/// had stopped getting warmer. <see cref="FullPowerMw"/> is its power under the full load, and
/// <see cref="LimitedBy"/> what held it there: the temperature or the power, null for neither or not
/// known. <see cref="RaisedPowerLimitMw"/> is the power limit under test when it lies above the
/// factory maximum. <see cref="BatteryHelped"/>: over the whole test, on mains.
/// </summary>
public sealed record TestEnding(
    bool? Settled,
    long? FullPowerMw,
    LimiterReason? LimitedBy,
    long? RaisedPowerLimitMw,
    long? CoreTempMc,
    long? HotspotTempMc,
    long? MemoryTempMc,
    bool BatteryHelped)
{
    /// <summary>
    /// Whether the full load drew what the raised power limit allows, to a tenth; null without such a
    /// limit, or when the power is not known. The rule is the service's.
    /// </summary>
    [JsonIgnore]
    public bool? ReachedTheRaisedLimit =>
        this is { RaisedPowerLimitMw: { } limit, FullPowerMw: { } drawn } ? drawn * 10 >= limit * 9 : null;
}

/// <summary>
/// How much faster the tune was than the GPU's own settings, in hundredths of a percent; negative
/// when it was slower. Where <see cref="Clear"/> is false no difference was measured, whatever the
/// number says.
/// </summary>
public sealed record Difference([property: JsonRequired] long Hundredths, [property: JsonRequired] bool Clear);

/// <summary>
/// What a comparison came to: under the full load, at the highest clock and of the memory, with
/// the average power and core temperature of each side under the full load. Without
/// <see cref="Settled"/> the GPU was still changing its speed, and a small difference is less certain.
/// <see cref="HeatLimited"/>: the temperature limited the full load of both sides; false also when it
/// is not known, as in an older result.
/// </summary>
public sealed record Comparison(
    Difference Full,
    Difference Narrow,
    Difference Memory,
    long? PowerOwnMw,
    long? PowerTuneMw,
    long? CoreTempOwnMc,
    long? CoreTempTuneMc,
    long WarmUpS,
    bool Settled,
    bool HeatLimited = false);

/// <summary>
/// What one test came to. <see cref="Detail"/> is the service's sentence. A pass counts only on the
/// graphics driver and the firmware it was made on.
/// </summary>
public sealed record TestResult(
    TestKind Kind,
    [property: JsonRequired] TestOutcome Outcome,
    string Detail,
    long AtUnixS,
    string? DriverVersion,
    string? VbiosVersion,
    string LoadVersion,
    TestFigures Figures,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] Comparison? Comparison = null);

/// <summary>The newest result of each test of a profile, for the values it holds now.</summary>
public sealed record ProfileTests(
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] TestResult? Stability = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] TestResult? Comparison = null);

/// <summary>
/// A test under way. <see cref="Values"/> is null when it tests the GPU's own settings, and
/// <see cref="Profile"/> is the id of the profile it tests, when it is one. <see cref="Piece"/> is the
/// piece of a comparison under way, counted from 1; null during its warm-up and for any other test.
/// <see cref="LeftS"/> is how long it still takes; null from a service that does not say it. With
/// <see cref="AtMost"/> it may end sooner: a comparison's warm-up, and a stability test that has had
/// its ten minutes and goes on until the heat has settled.
/// </summary>
public sealed record TestRun(
    long Id,
    string Gpu,
    TestKind Kind,
    string? Profile,
    TuningValues? Values,
    long StartedAtUnixS,
    long Seconds,
    long LastedS,
    string? Phase,
    long Checks,
    bool Stopping,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? Piece = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? LeftS = null,
    bool AtMost = false);

/// <summary>The newest result on one GPU, of its own settings or of values of this app's.</summary>
public sealed record StoredTest(string Gpu, string? Profile, TuningValues? Values, TestResult Result);

/// <summary>The test under way, if any, and the newest results.</summary>
public sealed record TestState(TestRun? Run, IReadOnlyList<StoredTest> Results);

/// <summary>The answer of <c>get_test</c> and <c>cancel_test</c>.</summary>
public sealed record TestStateResult(TestState State);

/// <summary>Payload of the pushed <c>test</c> event.</summary>
public sealed record TestEvent(TestState? State);

/// <summary>
/// The messages of the client that runs a test. That is the command line, <c>gputuner test</c>,
/// for the window as well; they are here so that both languages agree on every message.
/// </summary>
public sealed record StartTestParams(string Gpu, TestKind Kind, string LoadVersion);

/// <inheritdoc cref="StartTestParams"/>
public sealed record StartTestResult(long Id, long Seconds, PciIds? Pci, TestState State);

/// <inheritdoc cref="StartTestParams"/>
public sealed record ReportTestParams(long Id, string Phase, long Checks, long? MemoryBytes);

/// <inheritdoc cref="StartTestParams"/>
public sealed record ReportTestResult(bool Stop, bool Enough = false);

/// <inheritdoc cref="StartTestParams"/>
public sealed record SwitchTestParams(long Id, long Piece, TestSide Side);

/// <inheritdoc cref="StartTestParams"/>
public sealed record SwitchTestResult(bool Stop);

/// <inheritdoc cref="StartTestParams"/>
public sealed record PieceSpeeds(TestSide Side, long Full, long Narrow, long Memory);

/// <inheritdoc cref="StartTestParams"/>
public sealed record MeasuredPieces(long WarmUpMs, bool Settled, IReadOnlyList<PieceSpeeds> Pieces);

/// <inheritdoc cref="StartTestParams"/>
public sealed record EndTestParams(
    long Id, string End, string? Detail, bool EveryKindChecked, long Checks,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] MeasuredPieces? Measured = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] long? MemoryBytesPerS = null);

/// <inheritdoc cref="StartTestParams"/>
public sealed record EndTestResult(TestResult Result, TestState State);
