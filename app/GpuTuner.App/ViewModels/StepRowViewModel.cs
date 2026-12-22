using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// One value of the Clocks page: a box to type it in, a step down and up, a way back to where
/// nothing is changed, and a slider that is filled from there. The slider spans what is commonly
/// used and grows to the control's whole range when the value lies outside. Use it on the UI thread.
/// </summary>
public abstract class StepRowViewModel(string name) : ObservableObject
{
    /// <summary>How many steps Page Up and Page Down move by.</summary>
    public const int LargeSteps = 5;

    public string Name { get; } = name;

    /// <summary>A few words beside the name: that the curve was pulled by hand, or what is applied while something else is set.</summary>
    public abstract string Note { get; }

    public bool HasNote => Note.Length > 0;

    /// <summary>The value with its unit: "+90 MHz", "900 mV", "No limit".</summary>
    public abstract string ValueText { get; }

    /// <summary>The slider, in steps from where nothing is changed.</summary>
    public abstract double Position { get; set; }

    public abstract double Minimum { get; }

    public abstract double Maximum { get; }

    /// <summary>The position at which nothing is changed: the slider is filled from here.</summary>
    public abstract double Zero { get; }

    public abstract bool CanMove { get; }

    /// <summary>True while something is changed: there is something to go back from.</summary>
    public abstract bool IsChanged { get; }

    public bool CanReset => IsChanged && CanMove;

    public string DownName => Name + " down";

    public string UpName => Name + " up";

    public string ResetName => "Reset " + char.ToLowerInvariant(Name[0]) + Name[1..];

    /// <summary>One or more steps up, or down with a negative number.</summary>
    public abstract void Step(int steps);

    /// <summary>Back to where nothing is changed.</summary>
    public abstract void Reset();

    /// <summary>
    /// Takes what was typed: a number with or without its unit, and nothing at all for no change.
    /// <paramref name="whileTyping"/>, only a value that can be set as it stands is taken: an empty
    /// box is no change yet, and the 9 of 900 mV no limit. False when nothing was taken.
    /// </summary>
    public bool Type(string typed, bool whileTyping = false)
    {
        if (!CanMove) return false;
        var text = typed.Trim();
        if (whileTyping && text.Length == 0) return false;
        if (text.Length == 0 || IsNone(text))
        {
            Reset();
            return true;
        }

        foreach (var unit in Units)
        {
            if (text.EndsWith(unit, StringComparison.OrdinalIgnoreCase)) text = text[..^unit.Length].TrimEnd();
        }

        // A comma for the point, as many keyboards have it; no thousands.
        if (!double.TryParse(text.Replace(',', '.'), NumberStyles.AllowLeadingSign | NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out var value)
            || !double.IsFinite(value) || Math.Abs(value) > 1_000_000)
        {
            return false;
        }

        if (whileTyping && !Holds(value)) return false;
        Set(value);
        return true;
    }

    protected abstract IReadOnlyList<string> Units { get; }

    protected virtual bool IsNone(string text) => false;

    /// <summary>True when <paramref name="value"/>, in the unit shown, lies inside what can be set.</summary>
    protected abstract bool Holds(double value);

    /// <summary>Takes <paramref name="value"/> in the unit shown.</summary>
    protected abstract void Set(double value);

    /// <summary>Shows everything again.</summary>
    internal void Refresh() => Raise(string.Empty);
}

/// <summary>The core clock: one offset for the whole curve, in steps of the curve.</summary>
internal sealed class CoreClockRow(ClocksViewModel page) : StepRowViewModel(VfText.CoreClock)
{
    /// <summary>What the slider spans, in kHz: more than any GPU takes.</summary>
    private const long Common = 300_000;

    private VfPlan Plan => page.Plan;

    public override string Note
    {
        get
        {
            var parts = new List<string>();
            if (Plan.IsCustom) parts.Add(VfText.Custom);
            if (page.AppliedPlan is { } applied && page.Moved && (applied.Base != Plan.Base || applied.IsCustom != Plan.IsCustom))
            {
                parts.Add(VfText.AppliedNote(applied.IsCustom ? VfText.CustomInSentence : Format.SignedMegahertz(applied.Base)));
            }

            return string.Join(" · ", parts);
        }
    }

    public override string ValueText => Format.SignedMegahertz(Plan.Base);

    private long Ends(long end, long common) =>
        Math.Abs(Plan.Base) > Common ? end : Math.Sign(end) * Math.Min(Math.Abs(end), VfShapes.OffsetInSteps(common, Plan.Step));

    public override double Minimum => Ends(Plan.Lowest, Common) / (double)Plan.Step;

    public override double Maximum => Ends(Plan.Highest, Common) / (double)Plan.Step;

    public override double Zero => 0;

    public override double Position
    {
        get => Plan.Base / (double)Plan.Step;
        set
        {
            if (!CanMove || double.IsNaN(value)) return;
            // An offset off the step (another program's) lies between two: the first move lands on one.
            var now = Position;
            var steps = now == Math.Floor(now) ? Math.Round(value, MidpointRounding.AwayFromZero)
                : value > now ? Math.Max(Math.Floor(value), Math.Ceiling(now))
                : Math.Min(Math.Ceiling(value), Math.Floor(now));
            page.CoreClockAt((long)steps * Plan.Step);
        }
    }

    public override bool CanMove => page.CanMove;

    public override bool IsChanged => Plan.Base != 0 || Plan.IsCustom;

    public override void Step(int steps) => Position += steps;

    /// <summary>Back to the GPU's own curve, what was pulled by hand included; the voltage limit stays.</summary>
    public override void Reset() => page.CoreClockReset();

    protected override IReadOnlyList<string> Units => ["MHz"];

    protected override bool Holds(double value) => value * 1000 >= Plan.Lowest && value * 1000 <= Plan.Highest;

    protected override void Set(double value) => page.CoreClockAt(Plan.Nearest((long)Math.Round(value * 1000)));
}

/// <summary>
/// The voltage limit: the point of the curve it is flat from. The slider goes from the lowest
/// voltage that is drawn and possible (<see cref="VfPlan.LowestLimit"/>) to the one at which the
/// GPU's own curve is at its top; one step on is no limit, since a limit above that would change
/// nothing.
/// </summary>
internal sealed class VoltageLimitRow(ClocksViewModel page) : StepRowViewModel(VfText.VoltageLimit)
{
    private VfPlan Plan => page.Plan;

    /// <summary>The first point at which the GPU's own curve is at its top.</summary>
    private int Top
    {
        get
        {
            var best = 0;
            for (var i = 0; i <= Plan.Last; i++)
            {
                if (Plan.Points[i].FrequencyKhz > (Plan.Points[best].FrequencyKhz ?? 0)) best = i;
            }

            return best;
        }
    }

    public override string Note =>
        page.AppliedPlan is { } applied && page.Moved && applied.LimitUv != Plan.LimitUv ? VfText.AppliedNote(Said(applied)) : string.Empty;

    private static string Said(VfPlan plan) =>
        !plan.HasLimit ? VfText.NoLimit : plan.LimitUv is { } uv ? VfShapes.MillivoltsText(uv) : Format.NotAvailable;

    public override string ValueText => Said(Plan);

    public override double Minimum
    {
        get
        {
            var drawn = Plan.Points.TakeWhile(point => point.VoltageUv / 1000.0 < page.Curve.Axes.MinMv).Count();
            return Math.Min(Math.Max(drawn, Plan.LowestLimit), Plan.Limit);
        }
    }

    public override double Maximum => Math.Clamp(Plan.HasLimit ? Math.Max(Top, Plan.Limit) + 1 : Top + 1, 0, Math.Max(0, Plan.Last));

    public override double Zero => Maximum;

    public override double Position
    {
        get => Plan.HasLimit ? Plan.Limit : Maximum;
        set
        {
            if (!CanMove || double.IsNaN(value)) return;
            var at = (int)Math.Round(value, MidpointRounding.AwayFromZero);
            page.LimitAt(at >= Maximum ? Plan.Last : Math.Max(0, at));
        }
    }

    public override bool CanMove => page.CanMove;

    public override bool IsChanged => Plan.HasLimit;

    public override void Step(int steps) => Position += steps;

    public override void Reset() => page.LimitAt(Plan.Last);

    protected override IReadOnlyList<string> Units => ["mV"];

    protected override bool IsNone(string text) =>
        text.Equals("none", StringComparison.OrdinalIgnoreCase) || text.Equals("no", StringComparison.OrdinalIgnoreCase)
        || text.Equals(VfText.NoLimit, StringComparison.OrdinalIgnoreCase);

    protected override bool Holds(double value) =>
        Plan.Points.Count > 0 && value * 1000 >= Plan.Points[Plan.LowestLimit].VoltageUv && value * 1000 <= Plan.Points[Plan.Last].VoltageUv;

    /// <summary>The last point at or under the voltage typed, as the service takes it; the lowest when there is none.</summary>
    protected override void Set(double value)
    {
        var at = Plan.Points.ToList().FindLastIndex(point => point.VoltageUv <= value * 1000);
        page.LimitAt(Math.Max(0, at));
    }
}

/// <summary>
/// The memory clock: the Tuning card's own row, with the box and the steps of this page. It moves in
/// steps of 50 MHz, and the slider lands on every 25; any whole number can be typed.
/// </summary>
internal sealed class MemoryClockRow(ClocksViewModel page) : StepRowViewModel(VfText.MemoryClock)
{
    private const long StepKhz = 50_000;

    private const long SliderKhz = 25_000;

    /// <summary>What the slider spans, in kHz.</summary>
    private const long CommonLowest = -1_000_000;

    private const long CommonHighest = 2_000_000;

    private LimitRowViewModel? Row => page.MemClock;

    private long Value => Row?.Value ?? 0;

    private bool IsBeyond => Value is < CommonLowest or > CommonHighest;

    public override string Note =>
        Row is { Moved: true, Applied: { } applied } && applied != Value ? VfText.AppliedNote(Format.SignedMegahertz(applied)) : string.Empty;

    public override string ValueText => Row?.ValueText ?? Format.NotAvailable;

    public override double Minimum => IsBeyond ? Row?.SliderMinimum ?? 0 : Math.Max(CommonLowest, Row?.SliderMinimum ?? 0);

    public override double Maximum => IsBeyond ? Row?.SliderMaximum ?? 1 : Math.Min(CommonHighest, Row?.SliderMaximum ?? 1);

    public override double Zero => 0;

    public override double Position
    {
        get => Value;
        set
        {
            if (!double.IsNaN(value)) At((long)Math.Round(value / SliderKhz, MidpointRounding.AwayFromZero) * SliderKhz);
        }
    }

    public override bool CanMove => Row is { CanMove: true };

    public override bool IsChanged => Value != 0;

    /// <summary>To the next whole step on that side: from +613 MHz up to +650 and down to +600.</summary>
    public override void Step(int steps)
    {
        var (from, rest) = Math.DivRem(Value, StepKhz);
        if (rest != 0 && rest > 0 != steps > 0) from += Math.Sign(rest);
        At((from + steps) * StepKhz);
    }

    public override void Reset() => At(0);

    protected override IReadOnlyList<string> Units => ["MHz"];

    protected override bool Holds(double value) => Row is { } row && value * 1000 >= row.SliderMinimum && value * 1000 <= row.SliderMaximum;

    protected override void Set(double value) => At((long)Math.Round(value * 1000));

    /// <summary>The row keeps the value in the control's range and on its step, and tells the card.</summary>
    private void At(long khz)
    {
        if (!CanMove || Row is not { } row) return;
        row.Position = Math.Clamp(khz, row.SliderMinimum, row.SliderMaximum);
        page.MemoryClockMoved();
    }
}
