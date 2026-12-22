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
    private long? _before;
    private string _hintText = string.Empty;
    private bool _hintIsShort;

    /// <summary><paramref name="moved"/> is told after every move the row took.</summary>
    internal LimitRowViewModel(LimitKind kind, Action moved)
    {
        Kind = kind;
        _moved = moved;
    }

    internal LimitKind Kind { get; }

    /// <summary>The control's id, which never changes for the row.</summary>
    public ControlId Id => Kind.Id;

    /// <summary>The control's name at the head of its row: "Power limit".</summary>
    public string Name => Kind.Heading;

    /// <summary>The range the slider offers; null when the service gave none that is usable.</summary>
    internal LimitRange? Range => _range;

    /// <summary>
    /// True when the user moved the slider since it last rested on what the service reports. The
    /// memory clock moved back to where it rests is not moved: its page says what is not applied.
    /// </summary>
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
    /// not be moved. Nothing is asked while the slider moves, above the factory maximum too:
    /// Apply asks (docs/ARCHITECTURE.md, "The questions", rule 3).
    /// </summary>
    public double Position
    {
        get => _range is null ? 0 : _value;
        set
        {
            if (_range is not { } range || !CanMove) return;
            if (range.SnapPosition(value) is not { } snapped) return;
            if (snapped == _value)
            {
                // The control may stand somewhere else: it settles on the value again.
                Raise();
                return;
            }

            _value = snapped;
            Moved = !Kind.IsOffset || snapped != Resting;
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
    /// True when the row stands on the page's main level: its limit can be changed here (the
    /// service says so and gave a usable range). A limit that is read-only, unavailable or has
    /// no usable range is one line in Details, with its reason.
    /// </summary>
    public bool IsMain => _control is not null && _canChange;

    /// <summary>True when the row is a line in Details instead (<see cref="IsMain"/>).</summary>
    public bool IsInDetails => _control is not null && !_canChange;

    /// <summary>
    /// The row's line in Details while it cannot be changed here: the service's reason, and the
    /// value now where there is one. Empty for a row on the main level.
    /// </summary>
    public string DetailsLine
    {
        get
        {
            if (!IsInDetails) return string.Empty;
            if (IsUnavailable) return UnavailableText;
            var now = _control?.Current is { } current ? " " + Kind.Show(current) + "." : string.Empty;
            // The current a power limit needs, where this row cannot show it on the main level.
            var hint = HasHint ? " " + HintText + "." : string.Empty;
            return (Name + ":" + now + " " + Note).TrimEnd() + hint;
        }
    }

    /// <summary>
    /// The value this limit had before this app's first change, which Put back returns it to;
    /// null when the service names none (nothing is applied, or it did not say).
    /// </summary>
    internal long? Before => _before;

    /// <summary>
    /// The quiet line under the row's name (item 5 of the owner's word): what this app applied
    /// and the value from before, which Put back returns ("Applied · before 87 °C"); while a
    /// moved slider stands elsewhere, the applied value is named ("Applied 80 °C · before
    /// 87 °C"); where the limit holds another value than the one applied, that is named too
    /// ("Applied 80 °C · now 87 °C · before 87 °C"); a moved slider on a limit that holds nothing of this app's names the value now
    /// ("Now 87 °C"). Empty for a limit that holds nothing of this app's and was not moved: a
    /// row that is not applied says nothing about it.
    /// </summary>
    public string AppliedCaption => Caption(Kind, _control?.Applied, _before, _control?.Current, Moved ? _value : null);

    /// <summary>True while <see cref="AppliedCaption"/> has something to say.</summary>
    public bool HasAppliedCaption => AppliedCaption.Length > 0;

    /// <summary>The tooltip of the line: what Put back does with this limit, in a sentence.</summary>
    public string AppliedTip => PutBackTip(Kind, _control?.Applied, _before);

    /// <summary>
    /// The row's caption, worked out from the control's values: <paramref name="moved"/> is the
    /// slider's value while it was moved and not applied, null otherwise.
    /// </summary>
    internal static string Caption(LimitKind kind, long? applied, long? before, long? current, long? moved)
    {
        if (applied is { } value)
        {
            // The applied value is named where the value shown is another: a moved slider, or a
            // limit that something else has changed since (the service's next check says so).
            var drifted = current is { } held && held != value;
            var text = (moved is { } at && at != value) || drifted ? "Applied " + kind.Show(value) : "Applied";
            if (drifted) text += " · now " + kind.Show(current!.Value);
            return before is { } was ? text + " · before " + kind.Show(was) : text;
        }

        return moved is { } m && current is { } now && m != now ? "Now " + kind.Show(now) : string.Empty;
    }

    /// <summary>"Put back returns the power limit to 140 W, its value from before this app's first change."</summary>
    internal static string PutBackTip(LimitKind kind, long? applied, long? before) =>
        applied is null ? string.Empty
        : before is { } was ? $"Put back returns {kind.InSentence} to {kind.Show(was)}, its value from before this app's first change."
        : "Put back returns it to its value from before this app's first change.";

    /// <summary>The factory range for Details: "35 W to 140 W", with the raised top: "35 W to 140 W, raised to 150 W".</summary>
    public string FactoryText => _range is { } range
        ? Kind.Show(range.Min) + " to " + Kind.Show(range.Max)
          + (range.InForce > range.Max ? ", raised to " + Kind.Show(range.InForce) : string.Empty)
        : string.Empty;

    /// <summary>
    /// The current a power limit needs, on the input current row only: "250 W needs about
    /// 17.8 A" (<see cref="CurrentEstimate"/>); empty where it cannot be worked out.
    /// </summary>
    public string HintText { get => _hintText; private set => Set(ref _hintText, value); }

    /// <summary>True while <see cref="HintText"/> has something to say.</summary>
    public bool HasHint => _hintText.Length > 0;

    /// <summary>True while the input current chosen lies below the figure: the hint takes the attention look.</summary>
    public bool HintIsShort { get => _hintIsShort; private set => Set(ref _hintIsShort, value); }

    /// <summary>Puts the card's figure for this row in place; empty text takes it away.</summary>
    internal void ShowHint(string text, bool isShort)
    {
        HintIsShort = isShort && text.Length > 0;
        if (HintText == text) return;
        HintText = text;
        Raise(nameof(HasHint));
        Raise(nameof(DetailsLine));
    }

    /// <summary>
    /// The limit's value as it stands for what it comes to: the slider's while it has a range,
    /// else what this app applied, else the value now; null when none is known.
    /// </summary>
    internal long? Standing => _range is not null ? _value : _control?.Applied ?? _control?.Current;

    /// <summary>The factory maximum the service gives (the control's own maximum, not its ceiling); null when it gives none.</summary>
    internal long? FactoryMax => _control?.Max;

    /// <summary>True when the service lists the control as one that is there: not unavailable.</summary>
    internal bool IsListed => _control is not null && !IsUnavailable;

    /// <summary>What the slider rests on: what this app applied, else the value now, else the control's neutral value.</summary>
    private long? Resting => _control?.Applied ?? _control?.Current ?? Kind.Neutral;

    /// <summary>
    /// Shows <paramref name="control"/> (this row's control, as the service sent it now), and
    /// <paramref name="before"/>, its value from before this app's first change.
    /// A value the user moved to and has not applied stays, inside the range as it is now;
    /// otherwise the slider rests on what this app applied, else on the current value, else on
    /// the factory maximum.
    /// </summary>
    internal void Show(ControlInfo control, long? before = null, long? end = null)
    {
        _control = control;
        _before = before;
        _end = end;
        // An offset has no factory maximum to go above: a ceiling is not offered for it, so
        // none of the raise's parts can show on its row.
        var range = LimitRange.From(Kind.IsOffset ? control with { Ceiling = null } : control, Kind.Unit, Kind.IsOffset ? null : end);
        _canChange = range is not null && control.State is CapabilityState.Available or CapabilityState.Unverified;
        if (range is { } offered)
        {
            // With nothing known, a control with a neutral value (an offset's 0) rests there;
            // a limit rests at its factory maximum, the end that changes least.
            _value = Moved && _canChange ? offered.Snap(_value)
                : Resting is { } value ? offered.Snap(value)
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
        Raise(nameof(IsMain));
        Raise(nameof(IsInDetails));
        Raise(nameof(DetailsLine));
        Raise(nameof(FactoryText));
        Raise(nameof(AppliedTip));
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
        if (_control is { } control) Show(control, _before, _end);
    }

    /// <summary>
    /// Puts the slider on <paramref name="value"/> as moved, inside the
    /// range as it is: a raise under way keeps the values the user chose while the window
    /// reconnects after each reload of the graphics driver.
    /// </summary>
    internal void Hold(long value)
    {
        if (_range is not { } range || !_canChange) return;
        _value = range.Snap(value);
        Moved = true;
        RaisePosition();
    }

    /// <summary>How far the slider reaches while a raise could be asked for; null when it reaches what the service reports.</summary>
    private long? _end;

    /// <summary>True while the slider stands above the maximum in force: applying it needs a raise first.</summary>
    internal bool WouldRaise => _range is { } range && _canChange && range.WouldRaise(_value);

    /// <summary>The maximum in force (<see cref="LimitRange.InForce"/>); null without a range.</summary>
    internal long? InForce => _range?.InForce;

    private void RaisePosition()
    {
        Raise(nameof(Position));
        Raise(nameof(ValueText));
        Raise(nameof(IsAboveFactory));
        Raise(nameof(AppliedCaption));
        Raise(nameof(HasAppliedCaption));
    }

    public override string ToString() => Name;
}
