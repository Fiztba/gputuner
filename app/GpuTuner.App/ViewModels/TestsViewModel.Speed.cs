using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The Speed card: how fast what is applied now is against the GPU's own settings
/// (docs/ARCHITECTURE.md, "Slice D"). The service switches what is applied off and on while the load
/// measures, and says what came out; every value is shown as a difference.
/// </summary>
public sealed partial class TestsViewModel
{
    private IReadOnlyList<ComparedValue> _tiles = [];
    private TestResult? _tilesOf;
    private IReadOnlyList<MissingRow> _comparedFigures = [];
    private TestResult? _comparedOf;

    /// <summary>The newest comparison of what is applied now that ran to its end; null without one.</summary>
    private TestResult? OfAppliedCompared
    {
        get
        {
            if (Applied is null) return null;
            static bool Is(TestResult? result) => result is { Kind: TestKind.Comparison, Outcome: TestOutcome.Measured, Comparison: not null };
            return AppliedProfile is { } row
                ? row.Profile.Tests?.Comparison is { } own && Is(own) ? own : null
                : NewestOfApplied(Is);
        }
    }

    public bool IsComparing => Run?.Kind == TestKind.Comparison;

    /// <summary>Under the card's name: what it compares with, or what the comparison does now.</summary>
    public string SpeedNote => !IsComparing ? AgainstOwn : Run!.Piece is null ? WarmingUp : Measuring;

    /// <summary>
    /// The differences, while none is being measured anew. The list stays the same object while the
    /// result does.
    /// </summary>
    public IReadOnlyList<ComparedValue> Tiles => _tiles;

    public bool HasTiles => !IsComparing && _tiles.Count > 0;

    /// <summary>When what is shown was measured.</summary>
    public string ComparedAgo => HasTiles && _tilesOf is { } result ? Format.Ago(result.AtUnixS, Clock()) : string.Empty;

    public bool HasComparedAgo => ComparedAgo.Length > 0;

    /// <summary>What to know when reading the differences; empty when there is nothing.</summary>
    public string ComparedRemark => !HasTiles || _tilesOf?.Comparison is not { } found ? string.Empty
        : string.Join(" ", new[] { found.HeatLimited ? HeatHeld : null, found.Settled ? null : NotSettled }.OfType<string>());

    public bool HasComparedRemark => ComparedRemark.Length > 0;

    public bool CanCompare =>
        IsIdle && _starting is null && _client is not null && _state is not null && Obstacle() is null && Applied is not null;

    public string CompareWord => IsStarting(TestKind.Comparison) ? StartingText : CompareText;

    /// <summary>
    /// Beside the button: that there is nothing to compare, or how long it takes. What stands in the way
    /// of both tests is said once, on the Stability card above.
    /// </summary>
    public string CompareNote =>
        Obstacle() is not null ? string.Empty : Applied is null ? NothingAppliedNote : CompareLengthNote;

    /// <summary>
    /// Compare is the page's primary button once what is applied has passed the stability test, as
    /// long as it was not compared and Keep is not asked for.
    /// </summary>
    public bool CompareIsPrimary => IsIdle && Applied is not null && Badge == PassedWord && !AsksToKeep && _tiles.Count == 0;

    public bool CompareIsStandard => IsIdle && !CompareIsPrimary;

    /// <summary>The newest comparison in full, for Details; the same object while the result is.</summary>
    public IReadOnlyList<MissingRow> ComparedFigures => _comparedFigures;

    public bool HasComparedFigures => IsIdle && _comparedFigures.Count > 0;

    /// <summary>True while Details has anything in it.</summary>
    public bool HasDetails => HasFigures || HasComparedFigures;
}
