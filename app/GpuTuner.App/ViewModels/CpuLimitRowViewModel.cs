using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// One group of cores on the Limits page (docs/ARCHITECTURE.md, rule 22): its name, a slider from
/// the floor to the group's top in steps, whose last stop is "No limit", what is applied and the
/// battery guard's hold. The row sends nothing itself; <see cref="CpuCapViewModel"/> fills it from
/// the service's state and sends what the moved rows hold. It stays the same object for as long as
/// the group is listed. Use it on the UI thread.
/// </summary>
public sealed class CpuLimitRowViewModel : ObservableObject
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    private readonly Action _moved;
    private CoreGroup _group;
    private long _floor;
    private long _step;
    private long _value;
    private bool _touched;
    private bool _mayAct;

    internal CpuLimitRowViewModel(CoreGroup group, long floor, long step, Action moved)
    {
        _moved = moved;
        _group = group;
        (_floor, _step) = Ends(group, floor, step);
        _value = Resting(group);
    }

    /// <summary>The group's efficiency class, which never changes for the row.</summary>
    internal int Class => _group.Class;

    /// <summary>"Performance cores", "Efficiency cores", "Middle cores" or "All cores".</summary>
    public string Name => NameOf(_group.Kind, _group.Class);

    /// <summary>The group's name in the middle of a sentence: "efficiency cores".</summary>
    internal string LowerName => _group.Kind == CoreGroupKind.Other ? Name : Name.ToLowerInvariant();

    internal static string NameOf(CoreGroupKind kind, int cls) => kind switch
    {
        CoreGroupKind.All => "All cores",
        CoreGroupKind.Performance => "Performance cores",
        CoreGroupKind.Efficiency => "Efficiency cores",
        CoreGroupKind.Middle => "Middle cores",
        _ => "Cores of class " + cls.ToString(Inv),
    };

    /// <summary>The slider's top: the group's highest frequency, which stands for "No limit".</summary>
    internal long Top => Math.Max(_group.TopMhz, _floor);

    public double SliderMinimum => _floor;

    public double SliderMaximum => Top;

    public double SliderStep => _step;

    public double SliderLargeStep => _step * 10.0;

    /// <summary>The limit the slider stands for: null on its last stop, "No limit".</summary>
    internal long? Limit => _value >= Top ? null : _value;

    /// <summary>The user's limit the service holds for the group; null: no limit.</summary>
    internal long? Applied => _group.LimitMhz;

    /// <summary>True while the slider was moved and stands elsewhere than what is applied: Apply sends it.</summary>
    internal bool Moved => _touched && Limit != Applied;

    /// <summary>True while the slider may be moved: connected, and no call running.</summary>
    public bool CanMove => _mayAct;

    /// <summary>The slider's position in megahertz; whatever is written goes to the nearest stop.</summary>
    public double Position
    {
        get => _value;
        set
        {
            if (!_mayAct) return;
            var snapped = Snap(value);
            if (snapped == _value)
            {
                Raise(nameof(Position));
                return;
            }

            _value = snapped;
            _touched = true;
            RaisePosition();
            _moved();
        }
    }

    /// <summary>"4500 MHz" or "No limit".</summary>
    public string ValueText => Show(Limit);

    /// <summary>
    /// The line under the name: the battery guard's hold while it holds the group; else, while the
    /// slider was moved, what is applied ("Now no limit"); else "Applied" while a limit is applied.
    /// </summary>
    public string Caption =>
        _group.GuardMhz is { } held ? $"Held at {held.ToString(Inv)} MHz by the battery guard"
        : Moved ? (Applied is { } applied ? "Now " + Show(applied) : "Now no limit")
        : Applied is not null ? "Applied"
        : string.Empty;

    public bool HasCaption => Caption.Length > 0;

    /// <summary>True while the guard holds the group: the caption takes the attention look.</summary>
    public bool IsHeld => _group.GuardMhz is not null;

    internal static string Show(long? mhz) => mhz is { } value ? value.ToString(Inv) + " MHz" : "No limit";

    /// <summary>The service's state of the group, now. A moved slider keeps its position, inside the new ends.</summary>
    internal void Show(CoreGroup group, long floor, long step)
    {
        _group = group;
        (_floor, _step) = Ends(group, floor, step);
        _value = _touched ? Snap(_value) : Resting(group);
        if (!Moved) _touched = false;
        Raise(nameof(Name));
        Raise(nameof(SliderMinimum));
        Raise(nameof(SliderMaximum));
        Raise(nameof(SliderStep));
        Raise(nameof(SliderLargeStep));
        Raise(nameof(IsHeld));
        RaisePosition();
    }

    /// <summary>Puts the slider back on what is applied: after an apply or a put back that held.</summary>
    internal void Rest()
    {
        _touched = false;
        _value = Resting(_group);
        RaisePosition();
    }

    internal void Allow(bool mayAct)
    {
        if (_mayAct == mayAct) return;
        _mayAct = mayAct;
        Raise(nameof(CanMove));
    }

    private long Resting(CoreGroup group) => group.LimitMhz is { } limit ? Snap(limit) : Top;

    private static (long Floor, long Step) Ends(CoreGroup group, long floor, long step)
    {
        var f = floor > 0 ? floor : 1000;
        return (Math.Min(f, Math.Max(group.TopMhz, f)), step > 0 ? step : 100);
    }

    /// <summary>The nearest stop: the floor and every step above it, and the top.</summary>
    private long Snap(double value)
    {
        var top = Top;
        if (double.IsNaN(value) || value >= top) return top;
        if (value <= _floor) return _floor;
        var steps = Math.Round((value - _floor) / _step, MidpointRounding.AwayFromZero);
        var stop = _floor + ((long)steps * _step);
        if (stop >= top) return top;
        // The top is the nearer stop when the last step lies closer to the floor than to it.
        return top - value < value - stop ? top : stop;
    }

    private void RaisePosition()
    {
        Raise(nameof(Position));
        Raise(nameof(ValueText));
        Raise(nameof(Caption));
        Raise(nameof(HasCaption));
    }

    public override string ToString() => Name;
}
