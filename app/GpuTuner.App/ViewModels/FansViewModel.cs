using System.Globalization;
using GpuTuner.App.Controls;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>One of the five modes in the Fans page's row of choices.</summary>
public sealed class FanModeOption : ObservableObject
{
    private readonly FansViewModel _owner;
    private bool _isChecked;

    internal FanModeOption(FansViewModel owner, FanMode mode, string label)
    {
        _owner = owner;
        Mode = mode;
        Label = label;
    }

    public FanMode Mode { get; }

    public string Label { get; }

    /// <summary>True while this mode is the one chosen. Checking it chooses it, as a pending change.</summary>
    public bool IsChecked
    {
        get => _isChecked;
        set
        {
            if (value && !_isChecked) _owner.Choose(Mode);
            // A choice that was not taken (the page may not change the fans) springs back.
            else Raise();
        }
    }

    internal void Show(bool isChecked)
    {
        if (_isChecked == isChecked) return;
        _isChecked = isChecked;
        Raise(nameof(IsChecked));
    }
}

/// <summary>
/// The Fans page of the selected GPU: what the fans do now, the mode, and the chosen mode's own
/// controls. It holds the pending fan setting until Apply; Apply, Put back, the trial and the
/// profiles are the Tuning card's (<see cref="TuningViewModel"/>), which owns this and sends the
/// pending setting with every other pending value of the GPU. Makes no call itself. Use it on
/// the UI thread.
/// </summary>
public sealed class FansViewModel : ObservableObject
{
    /// <summary>The lowest temperature a target may hold, in whole degrees (the service's rule).</summary>
    public const long TargetLowest = 40;

    /// <summary>How far under the temperature limit in force a target must stay, in degrees (the service's rule).</summary>
    public const long TargetBelowLimit = 10;

    /// <summary>Where a target starts, in whole degrees, or the nearest the range allows.</summary>
    public const long TargetStart = 70;

    /// <summary>The target's upper end while the temperature limit in force is not known.</summary>
    public const long TargetTopUnknownLimit = 80;

    private readonly Action _moved;
    private FansInfo? _info;
    private FanSetting? _rest;
    private FanMode? _chosen;
    private bool _touched;
    private bool _fixedSet;
    private bool _isShown;
    private bool _canChange;
    private bool _mayAct;
    private long _min;
    private long _max = 100;
    private long _fixed;
    private long _target = TargetStart;
    private long _floor;
    private long _targetTop = TargetTopUnknownLimit;
    private long? _limitMc;
    private TelemetrySample? _sample;
    private FanSetting? _appliedShown;
    private FanSetting? _beforeShown;
    private string _caption = string.Empty;
    private string _note = string.Empty;
    private string _word = string.Empty;
    private StateKind _kind = StateKind.Fine;

    internal FansViewModel(Action moved)
    {
        _moved = moved;
        Options = FanText.Modes.Select(m => new FanModeOption(this, m.Mode, m.Label)).ToList();
        Curve.Edited += OnEdited;
    }

    /// <summary>The five modes, in the order the page offers them.</summary>
    public IReadOnlyList<FanModeOption> Options { get; }

    /// <summary>The curve being edited, while the mode chosen is Curve.</summary>
    public FanCurve Curve { get; } = new();

    /// <summary>True while the page exists: the GPU lists the control <c>fans</c> and it is not unavailable.</summary>
    public bool IsShown
    {
        get => _isShown;
        private set => Set(ref _isShown, value);
    }

    /// <summary>True while a mode may be chosen and the chosen mode's controls moved.</summary>
    public bool CanChoose => _canChange && _mayAct;

    /// <summary>The mode chosen: what is applied or held, or the user's pending choice; null for none this window knows.</summary>
    public FanMode? Chosen => _chosen;

    public bool IsFixed => _chosen == FanMode.Fixed;

    public bool IsTarget => _chosen == FanMode.Target;

    public bool IsCurve => _chosen == FanMode.Curve;

    /// <summary>The card's range of speeds, in percent.</summary>
    public double RangeMin => _min;

    public double RangeMax => _max;

    /// <summary>The fixed speed's slider, in whole percent within the card's range.</summary>
    public double FixedPercent
    {
        get => _fixed;
        set
        {
            if (!CanChoose) return;
            var percent = Math.Clamp((long)Math.Round(value, MidpointRounding.AwayFromZero), _min, _max);
            if (percent == _fixed) return;
            _fixedSet = true;
            _fixed = percent;
            Raise();
            Raise(nameof(FixedText));
            OnEdited();
        }
    }

    public string FixedText => Format.Percent(_fixed);

    /// <summary>The target's slider ends, in whole degrees: 40 °C, and the limit in force less 10 °C.</summary>
    public double TargetMin => TargetLowest;

    public double TargetMax => _targetTop;

    /// <summary>The target's slider, in whole degrees within its ends.</summary>
    public double TargetDegrees
    {
        get => _target;
        set
        {
            if (!CanChoose) return;
            var degrees = Math.Clamp((long)Math.Round(value, MidpointRounding.AwayFromZero), TargetLowest, _targetTop);
            if (degrees == _target) return;
            _target = degrees;
            Raise();
            Raise(nameof(TargetText));
            OnEdited();
        }
    }

    public string TargetText => _target.ToString(CultureInfo.InvariantCulture) + " °C";

    /// <summary>The target's lowest speed, in whole percent within the card's range.</summary>
    public double FloorPercent
    {
        get => _floor;
        set
        {
            if (!CanChoose) return;
            var percent = Math.Clamp((long)Math.Round(value, MidpointRounding.AwayFromZero), _min, _max);
            if (percent == _floor) return;
            _floor = percent;
            Raise();
            Raise(nameof(FloorText));
            OnEdited();
        }
    }

    public string FloorText => Format.Percent(_floor);

    /// <summary>The speed now: what the service last commanded while it runs a setting, else the telemetry's.</summary>
    public long? SpeedPercent => _info?.CommandedPercent ?? (_sample?.Fans ?? []).Select(f => f?.DutyPercent).Where(d => d is not null).Max();

    public string SpeedText => Format.Percent(SpeedPercent);

    /// <summary>Each fan's RPM, where the telemetry has it: "1850 · 1870 RPM"; empty otherwise.</summary>
    public string RpmText
    {
        get
        {
            var rpm = (_sample?.Fans ?? []).Where(f => f?.SpeedRpm is not null).OrderBy(f => f.Index)
                .Select(f => f.SpeedRpm!.Value.ToString(CultureInfo.InvariantCulture)).ToList();
            return rpm.Count == 0 ? string.Empty : string.Join(" · ", rpm) + " RPM";
        }
    }

    public bool HasRpm => RpmText.Length > 0;

    /// <summary>The GPU's temperature now, in whole degrees: "64 °C"; "n/a" when the telemetry has none.</summary>
    public string TempText => _sample?.CoreTempMc is { } mc ? FanText.Degrees(mc) : Format.NotAvailable;

    /// <summary>True while the service's guard holds the fans at maximum.</summary>
    public bool GuardHolds => _info?.GuardHolds == true;

    public string GuardLine => FanText.GuardLine;

    /// <summary>The service's sentence while the fans could not be handed back to the driver yet; empty otherwise.</summary>
    public string NotGivenBack => string.IsNullOrWhiteSpace(_info?.NotGivenBack) ? string.Empty : Format.Sentence(_info!.NotGivenBack);

    public bool HasNotGivenBack => NotGivenBack.Length > 0;

    /// <summary>The quiet line under the mode, as a limit's row has it: "Applied · before automatic", "Now automatic".</summary>
    public string Caption
    {
        get => _caption;
        private set
        {
            if (Set(ref _caption, value)) Raise(nameof(HasCaption));
        }
    }

    public bool HasCaption => _caption.Length > 0;

    /// <summary>Why the fans cannot be changed here, or that the first change is a test, in the words the Limits page uses.</summary>
    public string Note
    {
        get => _note;
        private set
        {
            if (Set(ref _note, value)) Raise(nameof(HasNote));
        }
    }

    public bool HasNote => _note.Length > 0;

    /// <summary>The page's state word, as the Limits page's; empty while there is none to say.</summary>
    public string Word
    {
        get => _word;
        private set
        {
            if (Set(ref _word, value)) Raise(nameof(HasWord));
        }
    }

    public StateKind Kind { get => _kind; private set => Set(ref _kind, value); }

    public bool HasWord => _word.Length > 0;

    /// <summary>The setting of this app's that is applied, as the service last said.</summary>
    internal FanSetting? Applied => _info?.Applied;

    /// <summary>True while the service runs a setting of this app's that it watches: fixed, curve or target.</summary>
    internal bool Watched => _isShown && _info?.Applied?.Kind is FanMode.Fixed or FanMode.Curve or FanMode.Target;

    /// <summary>True while the fans can be changed here at all, whether or not a call is running.</summary>
    internal bool CanChange => _canChange;

    /// <summary>The setting Apply would send for the fans; null when the mode chosen is none this window knows.</summary>
    internal FanSetting? Pending => _chosen switch
    {
        FanMode.Automatic => FanSetting.Automatic(),
        FanMode.Fixed => FanSetting.Fixed(_fixed),
        FanMode.Max => FanSetting.Max(),
        FanMode.Curve => FanSetting.Curve(Curve.Points),
        FanMode.Target => FanSetting.Target(_target * 1000, _floor),
        _ => null,
    };

    /// <summary>
    /// True while the user chose a setting other than the one the fans rest on (what this app
    /// applied, else what the fans hold), and it may be sent.
    /// </summary>
    internal bool Moved => _touched && _canChange && Pending is { } pending && !pending.Equals(Normal(_rest));

    /// <summary>A mode chosen in the row: a pending change, as a moved slider is.</summary>
    internal void Choose(FanMode mode)
    {
        if (!CanChoose || mode == FanMode.Other)
        {
            ShowChoice();
            return;
        }

        // A fixed speed starts at the speed the fans have when it is chosen, unless the user set one.
        if (mode == FanMode.Fixed && !_fixedSet && _rest?.Kind != FanMode.Fixed)
        {
            _fixed = Math.Clamp(SpeedPercent ?? _min, _min, _max);
            Raise(nameof(FixedPercent));
            Raise(nameof(FixedText));
        }

        _chosen = mode;
        _touched = true;
        ShowChoice();
        _moved();
    }

    /// <summary>
    /// Shows the fans' part of the control <paramref name="control"/>, the state of the GPU's
    /// tuning and the temperature limit in force (<paramref name="limitMc"/>). A choice the user
    /// made and has not applied stays, inside the ranges as they are now.
    /// </summary>
    internal void Show(ControlInfo? control, TuningLoad? load, long? limitMc, bool onTrial)
    {
        IsShown = control is not null && control.State != CapabilityState.Unavailable;
        _info = IsShown ? control!.Fans : null;
        _canChange = IsShown && control!.State is CapabilityState.Available or CapabilityState.Unverified
                     && control.Min is not null && control.Max is not null;
        _min = control?.Min ?? 0;
        _max = Math.Max(_min, control?.Max ?? 100);
        _limitMc = limitMc;
        _targetTop = TargetTop(limitMc);
        _rest = _info?.Applied ?? _info?.Setting;
        if (!_canChange) _touched = false;
        Curve.SetRange(_min, _max);
        if (!_touched) LoadRest();
        else Clamp();

        var applied = load?.IsApplied == true ? LimitValues.Fans(load.State?.Applied) : null;
        _appliedShown = applied ?? _info?.Applied;
        _beforeShown = load?.IsApplied == true ? LimitValues.Fans(load.State?.Before) : null;
        // The words of a limit's row: the service's reason after "Read-only: ", and the short
        // note that a first change is a test (TuningViewModel.DescribeState, FirstChangeShort).
        var why = !IsShown ? null
            : !string.IsNullOrWhiteSpace(control!.Reason) ? control.Reason
            : !string.IsNullOrWhiteSpace(control.Note) ? control.Note
            : null;
        Note = !IsShown ? string.Empty
            : control!.State == CapabilityState.ReadOnly
                ? "Read-only: " + (why is null ? "the service has not confirmed that this limit can be changed here." : Format.WithStop(why))
            : control.State == CapabilityState.Unverified ? TuningViewModel.FirstChangeShort
            : string.Empty;
        (Word, Kind) = WordOf(load, onTrial && _info?.Applied is not null);
        RaiseAll();
    }

    /// <summary>A live sample of the selected GPU: the speed and RPM where the service commands none, the temperature, the curve's mark.</summary>
    internal void ShowSample(TelemetrySample? sample)
    {
        _sample = sample;
        if (_limitMc is null && TargetTop(sample?.TempLimitMc) != _targetTop)
        {
            _targetTop = TargetTop(sample?.TempLimitMc);
            Clamp();
            Raise(nameof(TargetMax));
            Raise(nameof(TargetDegrees));
            Raise(nameof(TargetText));
        }

        Curve.GpuC = sample?.CoreTempMc is { } mc ? (long)Math.Round(mc / 1000.0, MidpointRounding.AwayFromZero) : null;
        Raise(nameof(SpeedPercent));
        Raise(nameof(SpeedText));
        Raise(nameof(RpmText));
        Raise(nameof(HasRpm));
        Raise(nameof(TempText));
    }

    /// <summary>Lets the mode be chosen and the controls moved while the card is idle and connected.</summary>
    internal void Allow(bool mayAct)
    {
        _mayAct = mayAct;
        Curve.MayAct = CanChoose;
        Raise(nameof(CanChoose));
    }

    /// <summary>Puts the page back on what the fans rest on: what this app applied, else what they hold.</summary>
    internal void Rest()
    {
        _touched = false;
        LoadRest();
        RaiseAll();
    }

    /// <summary>The target's upper end for a temperature limit: the limit less 10 °C, never below 40 °C.</summary>
    internal static long TargetTop(long? limitMc) =>
        limitMc is { } mc
            ? Math.Max(TargetLowest, (long)Math.Floor(mc / 1000.0) - TargetBelowLimit)
            : TargetTopUnknownLimit;

    /// <summary>
    /// The caption under the mode, in the words of a limit's row: "Applied" when what is chosen
    /// is what this app applied, "Applied fixed 60 %" when another is chosen, then "· before
    /// automatic"; with nothing applied and a change chosen, what the fans hold: "Now automatic".
    /// </summary>
    internal static string CaptionOf(FanSetting? applied, FanSetting? before, FanSetting? held, FanSetting? pending)
    {
        if (applied is not null)
        {
            var text = pending is not null && FanText.Short(applied) is { } words ? "Applied " + words : "Applied";
            return FanText.Short(before) is { } was ? text + " · before " + was : text;
        }

        return pending is not null && FanText.Short(held) is { } now ? "Now " + now : string.Empty;
    }

    /// <summary>
    /// The page's state word, in the Limits page's words and order: the answer could not be read,
    /// what is applied is not known, the fans are on trial, the fans are applied; else not tuned.
    /// </summary>
    private (string, StateKind) WordOf(TuningLoad? load, bool fansOnTrial)
    {
        if (load is null || !IsShown) return (string.Empty, StateKind.Fine);
        return TuningViewModel.PageStateOf(
            load.Kind != TuningLoadKind.Loaded, load.IsUnknown, fansOnTrial, above: false, applied: _info?.Applied is not null);
    }

    /// <summary>The setting as it is compared: a target without a lowest speed has the card's minimum.</summary>
    private FanSetting? Normal(FanSetting? setting) =>
        setting is { Kind: FanMode.Target, FloorPercent: null } ? FanSetting.Target(setting.TempMc!.Value, _min) : setting;

    private void LoadRest()
    {
        _fixedSet = false;
        var rest = _rest;
        _chosen = rest?.Kind is { } kind && kind != FanMode.Other ? kind : null;
        _fixed = Math.Clamp(rest is { Kind: FanMode.Fixed } ? rest.Percent!.Value : SpeedPercent ?? _min, _min, _max);
        _target = Math.Clamp(rest is { Kind: FanMode.Target } ? Round(rest.TempMc!.Value) : TargetStart, TargetLowest, _targetTop);
        _floor = Math.Clamp(rest is { Kind: FanMode.Target, FloorPercent: { } floor } ? floor : _min, _min, _max);
        Curve.Load(rest is { Kind: FanMode.Curve } ? rest.Points : null, _min, _max);
    }

    private void Clamp()
    {
        _fixed = Math.Clamp(_fixed, _min, _max);
        _target = Math.Clamp(_target, TargetLowest, _targetTop);
        _floor = Math.Clamp(_floor, _min, _max);
    }

    private static long Round(long millidegrees) => (long)Math.Round(millidegrees / 1000.0, MidpointRounding.AwayFromZero);

    private void OnEdited()
    {
        _touched = true;
        RaiseCaption();
        _moved();
    }

    /// <summary>The caption follows a change chosen: "Applied" alone while nothing else is.</summary>
    private void RaiseCaption() => Caption = CaptionOf(_appliedShown, _beforeShown, _info?.Setting, Moved ? Pending : null);

    private void ShowChoice()
    {
        foreach (var option in Options) option.Show(option.Mode == _chosen);
        Raise(nameof(Chosen));
        Raise(nameof(IsFixed));
        Raise(nameof(IsTarget));
        Raise(nameof(IsCurve));
        RaiseCaption();
    }

    private void RaiseAll()
    {
        ShowChoice();
        Curve.MayAct = CanChoose;
        foreach (var name in Names) Raise(name);
    }

    private static readonly string[] Names =
    [
        nameof(CanChoose), nameof(RangeMin), nameof(RangeMax), nameof(FixedPercent), nameof(FixedText),
        nameof(TargetMin), nameof(TargetMax), nameof(TargetDegrees), nameof(TargetText), nameof(FloorPercent), nameof(FloorText),
        nameof(SpeedPercent), nameof(SpeedText), nameof(RpmText), nameof(HasRpm), nameof(TempText),
        nameof(GuardHolds), nameof(NotGivenBack), nameof(HasNotGivenBack),
    ];
}
