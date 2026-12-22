using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// What is set for the V/F curve on the Clocks page: one offset for the whole curve (the core
/// clock), the point it is flat from (the voltage limit), and what single points were pulled by
/// hand beside that. The three add up: the core clock moves the curve with what was pulled, and the
/// limit cuts whatever is above it. Pure and never changed in place, so that a drag works from the
/// plan it began with. Offsets move in the curve's step and stay in the control's range; the
/// service judges the rest.
/// </summary>
internal sealed record VfPlan
{
    /// <summary>The points that can be changed, in order.</summary>
    public required IReadOnlyList<VfPointNow> Points { get; init; }

    /// <summary>The step every offset moves in, and the control's range, in kHz.</summary>
    public required long Step { get; init; }

    public required long Min { get; init; }

    public required long Max { get; init; }

    /// <summary>The core clock: the offset of every point, in kHz.</summary>
    public long Base { get; init; }

    /// <summary>The point the curve is flat from, counted from 0; the last is no limit.</summary>
    public int Limit { get; init; }

    /// <summary>What each point was pulled by hand, beside <see cref="Base"/>, in kHz.</summary>
    public required IReadOnlyList<long> Hand { get; init; }

    public int Last => Points.Count - 1;

    public bool HasLimit => Limit < Last;

    /// <summary>The voltage of the limit; null without one, or where it could not be read.</summary>
    public long? LimitUv => HasLimit ? Points[Limit].VoltageUv : null;

    /// <summary>True when a point that is in force was pulled by hand: the curve is no longer an offset with a limit.</summary>
    public bool IsCustom => Enumerable.Range(0, Math.Min(Limit, Last) + 1).Any(i => Hand[i] != 0);

    /// <summary>The range's ends on the step.</summary>
    public long Lowest => Up(Min);

    public long Highest => Down(Max);

    private long Down(long khz) => VfShapes.OffsetInSteps(khz, Step);

    private long Up(long khz) => -VfShapes.OffsetInSteps(-khz, Step);

    /// <summary>The step nearest to <paramref name="khz"/>.</summary>
    public long Nearest(long khz) => (long)Math.Round(khz / (double)Step, MidpointRounding.AwayFromZero) * Step;

    /// <summary>A plan that changes nothing.</summary>
    public static VfPlan Own(IReadOnlyList<VfPointNow> points, long step, long min, long max) => new()
    {
        Points = points, Step = step, Min = min, Max = max, Limit = Math.Max(0, points.Count - 1), Hand = new long[points.Count],
    };

    /// <summary>The offset of the point <paramref name="i"/> without what the limit makes of it.</summary>
    private long Held(int i) => Hand[i] == 0 ? Base : Math.Clamp(Base + Hand[i], Math.Min(Lowest, Base), Math.Max(Highest, Base));

    /// <summary>
    /// The offset of the point <paramref name="i"/> as it is set: above the limit what brings it to
    /// the limit's frequency, on the step, as the service makes it (<see cref="VfShapes.LimitShape"/>).
    /// </summary>
    public long OffsetAt(int i) =>
        i > Limit && Points[Limit].FrequencyKhz is { } top && Points[i].FrequencyKhz is { } own
            ? Down(top + Held(Limit) - own)
            : Held(Math.Clamp(i, 0, Math.Max(0, Last)));

    /// <summary>The frequency the point <paramref name="i"/> runs at with it; null where its own could not be read.</summary>
    public long? FrequencyAt(int i) => Points[i].FrequencyKhz + OffsetAt(i);

    public VfOffsets Offsets => VfOffsets.Of(Points.Select((point, i) => new VfOffset(point.Index, OffsetAt(i))));

    /// <summary>
    /// What Apply sends: the core clock and the limit, which the service makes into offsets from the
    /// curve it reads then; the single offsets once a point was pulled by hand. Null when the
    /// limit's voltage could not be read.
    /// </summary>
    public VfSetting? Setting =>
        IsCustom ? VfSetting.OfPoints(Offsets)
        : !HasLimit ? VfSetting.OfShape(new VfShapeSetting(Base, null))
        : LimitUv is { } uv ? VfSetting.OfShape(new VfShapeSetting(Base, uv))
        : null;

    /// <summary>The core clock at <paramref name="khz"/>, kept in the range; what was pulled by hand moves along.</summary>
    public VfPlan WithBase(long khz) => this with { Base = Lowest <= Highest ? Math.Clamp(khz, Lowest, Highest) : Base };

    /// <summary>
    /// The lowest point the limit can be at: under it the points at the curve's top would have to
    /// come down by more than the control's range, which the service refuses.
    /// </summary>
    public int LowestLimit
    {
        get
        {
            var top = Points.Max(point => point.FrequencyKhz) ?? 0;
            for (var i = 0; i < Last; i++)
            {
                if (Points[i].FrequencyKhz is { } own && Down(own + Held(i) - top) >= Lowest) return i;
            }

            return Math.Max(0, Last);
        }
    }

    /// <summary>
    /// The limit at the point <paramref name="i"/>, or at the lowest it can be at. Points it no
    /// longer holds come up to the one before them where that was pulled above them meanwhile.
    /// </summary>
    public VfPlan WithLimit(int i)
    {
        var to = Math.Clamp(i, LowestLimit, Math.Max(0, Last));
        if (to <= Limit) return this with { Limit = to };
        var hand = Hand.ToArray();
        var at = Points[Limit].FrequencyKhz + Held(Limit);
        for (var j = Limit + 1; j <= to; j++)
        {
            if (Points[j].FrequencyKhz is not { } own) continue;
            if (own + Held(j) < at) hand[j] = Math.Clamp(Up(at.Value - own), Lowest, Highest) - Base;
            at = own + (hand[j] == Hand[j] ? Held(j) : Base + hand[j]);
        }

        return this with { Limit = to, Hand = hand };
    }

    /// <summary>Nothing pulled by hand.</summary>
    public VfPlan WithoutHand() => this with { Hand = new long[Points.Count] };

    /// <summary>
    /// The point <paramref name="i"/> pulled towards the offset <paramref name="khz"/>. The points
    /// that would then be in the way come along: no point runs slower than the one before it. A
    /// point above the limit is the flat part, which hangs on the limit's own point. An offset off
    /// the step (another program's) comes to the step nearest to it first: the service takes none.
    /// </summary>
    public VfPlan WithPoint(int i, long khz)
    {
        if (i < 0 || i > Last || Lowest > Highest) return this;
        if (!VfShapes.IsOnStep(Base, Step)) return (this with { Base = Nearest(Base) }).WithPoint(i, khz);
        i = Math.Min(i, Limit);
        var end = Math.Min(Limit, Last);
        var offsets = Enumerable.Range(0, end + 1).Select(Held).ToArray();
        offsets[i] = Math.Clamp(Nearest(khz), Lowest, Highest);
        if (Points[i].FrequencyKhz is { } own)
        {
            var at = own + offsets[i];
            for (var j = i + 1; j <= end; j++)
            {
                if (Points[j].FrequencyKhz is { } after && after + offsets[j] < at) offsets[j] = Math.Clamp(Up(at - after), Lowest, Highest);
            }

            for (var j = 0; j < i; j++)
            {
                if (Points[j].FrequencyKhz is { } before && before + offsets[j] > at) offsets[j] = Math.Clamp(Down(at - before), Lowest, Highest);
            }
        }

        var hand = Hand.ToArray();
        for (var j = 0; j <= end; j++) hand[j] = offsets[j] - Base;
        return this with { Hand = hand };
    }

    /// <summary>
    /// The plan that <paramref name="offsets"/> are: a core clock with or without a limit where they
    /// are one (<paramref name="shape"/> says so, or they are found to be), else the offset most
    /// points have, the limit where the end of the curve is flat because of it, and the rest as
    /// pulled by hand.
    /// </summary>
    public static VfPlan From(
        IReadOnlyList<VfPointNow> curve, long step, long min, long max, VfOffsets? offsets, VfShapeSetting? shape = null)
    {
        var points = VfShapes.Changeable(curve);
        var own = Own(points, step, min, max);
        if (points.Count == 0) return own;
        var byIndex = (offsets?.Points ?? []).ToDictionary(point => point.Index, point => point.OffsetKhz);
        var held = points.Select(point => byIndex.TryGetValue(point.Index, out var khz) ? khz : point.OffsetKhz ?? 0).ToArray();
        var found = shape?.Shape()
                    ?? VfShapes.ShapeOf(curve, VfOffsets.Of(points.Select((point, i) => new VfOffset(point.Index, held[i]))), step);
        switch (found.Kind)
        {
            case VfShapeKind.Own:
                return own;
            case VfShapeKind.Offset:
                return own with { Base = found.OffsetKhz };
            case VfShapeKind.Limit:
                // The last changeable point at or under the limit, as the service takes it.
                var at = points.ToList().FindLastIndex(point => point.VoltageUv <= found.LimitUv);
                return own with { Base = found.OffsetKhz, Limit = at >= 0 ? at : own.Last };
        }

        var limit = FlatFrom(points, held, step);
        var usual = held.Take(limit + 1).GroupBy(khz => khz).OrderByDescending(same => same.Count()).ThenBy(same => Math.Abs(same.Key)).First().Key;
        return own with { Base = usual, Limit = limit, Hand = held.Select((khz, i) => i <= limit ? khz - usual : 0).ToArray() };
    }

    /// <summary>
    /// The point from which <paramref name="held"/> hold the curve flat to its end; the last point
    /// when they do not, or when the GPU's own curve is what is flat there.
    /// </summary>
    private static int FlatFrom(IReadOnlyList<VfPointNow> points, long[] held, long step)
    {
        var last = points.Count - 1;
        if (points.Any(point => point.FrequencyKhz is null)) return last;
        bool IsFlatFrom(int i)
        {
            var top = points[i].FrequencyKhz!.Value + held[i];
            return Enumerable.Range(i + 1, last - i).All(j => held[j] == VfShapes.OffsetInSteps(top - points[j].FrequencyKhz!.Value, step));
        }

        var from = last;
        while (from > 0 && IsFlatFrom(from - 1)) from--;
        // A stretch with one offset is not held by a limit: the limit is at its last point.
        while (from < last && held[from + 1] == held[from]) from++;
        return from;
    }

    public bool Equals(VfPlan? other) =>
        other is not null && (Step, Min, Max, Base, Limit) == (other.Step, other.Min, other.Max, other.Base, other.Limit)
        && Points.SequenceEqual(other.Points) && Hand.SequenceEqual(other.Hand);

    public override int GetHashCode() => HashCode.Combine(Step, Min, Max, Base, Limit, Points.Count);
}
