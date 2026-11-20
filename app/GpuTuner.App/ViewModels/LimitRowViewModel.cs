using System.Windows;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// One limit under the temperature limit on the Tuning card: the power limit, a current limit
/// or the platform power budget, with its slider, the value the slider is on, the value now and
/// what this app applied. The row changes nothing itself: the card fills it from the service's
/// answer, decides whether it may be moved, and sends what it holds. It stays the same object
/// for as long as its control is listed, so that its slider keeps the keyboard focus while the
/// card is read again. Use it on the UI thread.
/// </summary>
/// <remarks>The row's sentences are in LimitRowViewModel.Text.cs.</remarks>
public sealed partial class LimitRowViewModel : ObservableObject
{
    private readonly Func<LimitRowViewModel, long, bool> _mayGoAbove;
    private readonly Action _moved;
    private ControlInfo? _control;
    private LimitRange? _range;
    private long _value;
    private bool _canChange;
    private bool _mayAct;
    private string _currentText = string.Empty;
    private string _appliedText = string.Empty;
    private string _note = string.Empty;
    private string? _testNote;

    /// <summary>
    /// <paramref name="mayGoAbove"/> is asked before the slider is let into the stretch above
    /// the factory maximum; <paramref name="moved"/> is told after every move the row took.
    /// </summary>
    internal LimitRowViewModel(LimitKind kind, Func<LimitRowViewModel, long, bool> mayGoAbove, Action moved)
    {
        Kind = kind;
        _mayGoAbove = mayGoAbove;
        _moved = moved;
    }

    internal LimitKind Kind { get; }

    /// <summary>The control's id, which never changes for the row.</summary>
    public ControlId Id => Kind.Id;

    /// <summary>The control's name at the head of its row: "Power limit".</summary>
    public string Name => Kind.Heading;

    /// <summary>The range the slider offers; null when the service gave none that is usable.</summary>
    internal LimitRange? Range => _range;

    /// <summary>True when the user moved the slider since it last rested on what the service reports.</summary>
    internal bool Moved { get; private set; }

    /// <summary>The value the slider is on, in the control's unit; meaningful only while there is a range.</summary>
    internal long Value => _value;

    /// <summary>True while the service says the control can be changed and gave a usable range.</summary>
    internal bool CanChange => _canChange;

    /// <summary>What this app has applied to the control, as the service last said; null for nothing.</summary>
    internal long? Applied => _control?.Applied;

    /// <summary>The note that the first change is a test, when the control is unverified; the card shows it once.</summary>
    internal string? TestNote => _testNote;

    /// <summary>True when the service says the control is not available: the row is one muted line.</summary>
    public bool IsUnavailable => _control?.State == CapabilityState.Unavailable;

    /// <summary>True when the row shows the control's name, its values and, where it has a range, its slider.</summary>
    public bool IsShown => !IsUnavailable;

    /// <summary>True when the row has a slider: the control is available and gave a usable range.</summary>
    public bool HasSlider => IsShown && _range is not null;

    /// <summary>Lower end of the slider, in the control's unit; 0 while there is no range.</summary>
    public double SliderMinimum => _range?.Min ?? 0;

    /// <summary>Upper end of the slider: the ceiling when one is above the factory maximum, else the factory maximum.</summary>
    public double SliderMaximum => _range?.Top ?? 1;

    /// <summary>What one press of an arrow key moves the slider by: one step.</summary>
    public double SliderStep => _range?.Step ?? 1;

    /// <summary>What Page Up and Page Down move the slider by: ten steps.</summary>
    public double SliderLargeStep => (_range?.Step ?? 1) * 10.0;

    /// <summary>True while the slider may be moved: the control can be changed and the card is idle.</summary>
    public bool CanMove => _canChange && _mayAct;

    /// <summary>
    /// The slider's position in the control's unit. Whatever is written is moved to the nearest
    /// value the control offers and kept inside its range, and is ignored while the slider may
    /// not be moved. The first move into the stretch above the factory maximum is asked about;
    /// "No" puts the slider on the factory maximum.
    /// </summary>
    public double Position
    {
        get => _range is null ? 0 : _value;
        set
        {
            if (_range is not { } range || !CanMove) return;
            if (range.SnapPosition(value) is not { } snapped) return;
            if (range.IsAbove(snapped) && !range.IsAbove(_value) && !_mayGoAbove(this, snapped))
            {
                snapped = range.Max;
            }

            if (snapped == _value)
            {
                // The control may stand somewhere else: it settles on the value again.
                Raise();
                return;
            }

            _value = snapped;
            Moved = true;
            RaisePosition();
            _moved();
        }
    }

    /// <summary>The value the slider is on, with its unit; "n/a" without a range.</summary>
    public string ValueText => _range is null ? Format.NotAvailable : Kind.Show(_value);

    /// <summary>True while the slider stands above the factory maximum: the value is shown in the caution colour.</summary>
    public bool IsAboveFactory => _range is { } range && range.IsAbove(_value);

    /// <summary>The lower end of the slider, with its unit; empty without a range.</summary>
    public string MinimumText => _range is { } range ? Kind.Show(range.Min) : string.Empty;

    /// <summary>The top of the slider: the ceiling when there is one above the factory maximum.</summary>
    public string MaximumText => _range is { } range ? Kind.Show(range.Top) : string.Empty;

    /// <summary>True when the slider runs past the factory maximum: the stretch above it is coloured.</summary>
    public bool HasRaise => HasSlider && _range is { HasRaise: true };

    /// <summary>Where the coloured stretch begins, as a share of the track: the factory maximum.</summary>
    public double CautionFrom => _range is { HasRaise: true } range ? range.CautionFrom : 1;

    /// <summary>Where the coloured stretch ends, as a share of the track: the top.</summary>
    public double CautionTo => _range is { HasRaise: true } range ? range.CautionTo : 1;

    /// <summary>The part of the track below the factory maximum, for the view's columns.</summary>
    public GridLength BeforeBand => new(Math.Max(CautionFrom, 0), GridUnitType.Star);

    /// <summary>The coloured part of the track, above the factory maximum, for the view's columns.</summary>
    public GridLength Band => new(Math.Max(CautionTo - CautionFrom, 0), GridUnitType.Star);

    /// <summary>The factory maximum's name under its mark: "Factory maximum 140 W"; empty without a raise.</summary>
    public string FactoryMaximumText => HasRaise && _range is { } range ? "Factory maximum " + Kind.Show(range.Max) : string.Empty;

    /// <summary>True when the name of the factory maximum stands left of its mark, where there is more room.</summary>
    public bool FactoryLabelBefore => HasRaise && CautionFrom >= 0.5;

    /// <summary>True when the name of the factory maximum stands right of its mark.</summary>
    public bool FactoryLabelAfter => HasRaise && CautionFrom < 0.5;

    /// <summary>The value the hardware holds now, as the service last read it.</summary>
    public string CurrentText { get => _currentText; private set => Set(ref _currentText, value); }

    /// <summary>What this app applied; shown only when it differs from the current value.</summary>
    public string AppliedText
    {
        get => _appliedText;
        private set
        {
            if (!Set(ref _appliedText, value)) return;
            Raise(nameof(HasAppliedText));
        }
    }

    /// <summary>True while <see cref="AppliedText"/> has something to say.</summary>
    public bool HasAppliedText => _appliedText.Length > 0;

    /// <summary>
    /// The service's note about the control under its row: why it is read-only, why it has no
    /// slider, or what the service said about it. The note that a first change is a test is
    /// the card's, said once.
    /// </summary>
    public string Note
    {
        get => _note;
        private set
        {
            if (!Set(ref _note, value)) return;
            Raise(nameof(HasNote));
        }
    }

    /// <summary>True while <see cref="Note"/> has something to say.</summary>
    public bool HasNote => _note.Length > 0;

    /// <summary>The one line of a control that is not available: its name and the service's reason.</summary>
    public string UnavailableText => IsUnavailable ? UnavailableLine(Kind, _control) : string.Empty;

    /// <summary>
    /// Shows <paramref name="control"/> (this row's control, as the service sent it now).
    /// A value the user moved to and has not applied stays, inside the range as it is now;
    /// otherwise the slider rests on what this app applied, else on the current value, else on
    /// the factory maximum.
    /// </summary>
    internal void Show(ControlInfo control)
    {
        _control = control;
        var range = LimitRange.From(control, Kind.Unit);
        _canChange = range is not null && control.State is CapabilityState.Available or CapabilityState.Unverified;
        if (range is { } offered)
        {
            var resting = control.Applied ?? control.Current;
            _value = Moved && _canChange ? offered.Snap(_value)
                : resting is { } value ? offered.Snap(value)
                : offered.Max;
        }

        if (!_canChange) Moved = false;
        _range = range;
        CurrentText = "Now: " + Kind.Show(control.Current);
        AppliedText = control.Applied is { } applied && applied != control.Current
            ? "Applied by this app: " + Kind.Show(applied)
            : string.Empty;
        (Note, _testNote) = DescribeNote(control, range is not null);
        Raise(nameof(IsUnavailable));
        Raise(nameof(IsShown));
        Raise(nameof(UnavailableText));
        Raise(nameof(HasSlider));
        // Ends before the position: the slider keeps a position inside the ends it has.
        Raise(nameof(SliderMinimum));
        Raise(nameof(SliderMaximum));
        Raise(nameof(SliderStep));
        Raise(nameof(SliderLargeStep));
        Raise(nameof(MinimumText));
        Raise(nameof(MaximumText));
        Raise(nameof(HasRaise));
        Raise(nameof(CautionFrom));
        Raise(nameof(CautionTo));
        Raise(nameof(BeforeBand));
        Raise(nameof(Band));
        Raise(nameof(FactoryMaximumText));
        Raise(nameof(FactoryLabelBefore));
        Raise(nameof(FactoryLabelAfter));
        RaisePosition();
        Raise(nameof(CanMove));
    }

    /// <summary>Whether the card is idle and connected, so that the slider may be moved.</summary>
    internal void Allow(bool mayAct)
    {
        if (_mayAct == mayAct) return;
        _mayAct = mayAct;
        Raise(nameof(CanMove));
    }

    /// <summary>Puts the slider back on what the service reports: after an apply that held, or another GPU.</summary>
    internal void Rest()
    {
        Moved = false;
        if (_control is { } control) Show(control);
    }

    private void RaisePosition()
    {
        Raise(nameof(Position));
        Raise(nameof(ValueText));
        Raise(nameof(IsAboveFactory));
    }

    public override string ToString() => Name;
}
