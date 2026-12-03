using System.Globalization;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// One optional ceiling on the "Beyond factory limits" page: the power ceiling in whole watts,
/// or a current ceiling in amperes to the tenth. It is offered only when the map holds the
/// policy of its role, and it checks what the window can already see is wrong (not a number,
/// not on the grid, not above the factory maximum) before anything is sent. Every member must
/// be used on the UI thread.
/// </summary>
public sealed class CeilingInput : ObservableObject
{
    private static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// <summary>Above this many watts or amperes a ceiling is far too large to be sent at all.</summary>
    private static readonly decimal FarTooLarge = (long.MaxValue / 2) / 1000m;
    private readonly Action _changed;
    private string _text = string.Empty;
    private long? _factoryMax;
    private bool _factoryConfirmed = true;
    private bool _isEnabled;

    internal CeilingInput(PowerPolicyRole role, string label, string automationName, Action changed)
    {
        Role = role;
        Label = label;
        AutomationName = automationName;
        _changed = changed;
    }

    /// <summary>The role of the policy whose maximum this ceiling raises.</summary>
    public PowerPolicyRole Role { get; }

    public string Label { get; }

    /// <summary>The name a screen reader says for the box.</summary>
    public string AutomationName { get; }

    /// <summary>True for the power ceiling (whole watts); false for a current (tenths of an ampere).</summary>
    public bool IsPower => Role == PowerPolicyRole.TotalBoardPower;

    public string Unit => IsPower ? "W" : "A";

    /// <summary>What the user typed. Changing it takes the shown plan away.</summary>
    public string Text
    {
        get => _text;
        set
        {
            if (!Set(ref _text, value ?? string.Empty)) return;
            Raise(nameof(Error));
            Raise(nameof(HasError));
            _changed();
        }
    }

    /// <summary>True when the map holds this role's policy; the box is shown only then.</summary>
    public bool IsOffered => _factoryMax is not null;

    /// <summary>"Factory maximum: 140.0 W", with a mark when the driver does not confirm it.</summary>
    public string FactoryText => _factoryMax is not { } max
        ? string.Empty
        : "Factory maximum: " + OverrideViewModel.InUnit(IsPower ? PowerPolicyUnit.Milliwatt : PowerPolicyUnit.Milliampere, max)
          + (_factoryConfirmed ? string.Empty : " (not confirmed by the driver)");

    /// <summary>True while the box may be typed in.</summary>
    public bool IsEnabled { get => _isEnabled; internal set => Set(ref _isEnabled, value); }

    /// <summary>Why what is typed cannot be sent; empty when it can, or when the box is empty.</summary>
    public string Error => Parse().Error;

    public bool HasError => Error.Length > 0;

    /// <summary>True when the box is empty: this ceiling is not asked for.</summary>
    internal bool IsEmpty => _text.Trim().Length == 0;

    /// <summary>The value to send, in milliwatts or milliamperes; null when empty or wrong.</summary>
    internal long? Value => Parse().Value;

    /// <summary>Puts this GPU's factory maximum in place (null when the map has no such policy) and empties the box.</summary>
    internal void Reset(MapField? factoryMax)
    {
        _factoryMax = factoryMax?.Factory;
        _factoryConfirmed = factoryMax?.Confirmed ?? true;
        _text = string.Empty;
        Raise(string.Empty);
    }

    /// <summary>Takes the factory maximum of a new reading of the same GPU; what is typed stays.</summary>
    internal void Refresh(MapField? factoryMax)
    {
        if (_factoryMax == factoryMax?.Factory && _factoryConfirmed == (factoryMax?.Confirmed ?? true)) return;
        _factoryMax = factoryMax?.Factory;
        _factoryConfirmed = factoryMax?.Confirmed ?? true;
        Raise(string.Empty);
    }

    private (long? Value, string Error) Parse()
    {
        var text = _text.Trim();
        if (text.Length == 0 || _factoryMax is not { } max) return (null, string.Empty);
        var what = IsPower ? "The power ceiling" : Label;
        if (!decimal.TryParse(text, NumberStyles.AllowDecimalPoint, Inv, out var number))
        {
            // Digits that decimal cannot hold at all are a number all the same: far too large.
            if (IsPlainNumber(text)) return (null, what + " is far too large.");

            return (null, IsPower
                ? "Not a number: give the power ceiling in whole watts, for example 200."
                : $"Not a number: give the {Label.ToLowerInvariant()} in amperes, with \".\" as the decimal point, for example 160.5.");
        }

        // Compared before it is multiplied: a number of 26 digits or more would overflow decimal.
        if (number > FarTooLarge) return (null, what + " is far too large.");
        var thousandths = number * 1000m;
        if (IsPower ? number != decimal.Truncate(number) : thousandths % 100m != 0m)
        {
            return (null, IsPower
                ? "The power ceiling is set in whole watts."
                : what + " is set in tenths of an ampere.");
        }

        var value = (long)thousandths;
        if (value <= max)
        {
            var factory = OverrideViewModel.InUnit(IsPower ? PowerPolicyUnit.Milliwatt : PowerPolicyUnit.Milliampere, max);
            return (null, $"{what} has to be above the factory maximum of {factory}.");
        }

        return (value, string.Empty);
    }

    /// <summary>True for digits with at most one decimal point among them: what the box takes as a number.</summary>
    private static bool IsPlainNumber(string text) =>
        text.Any(char.IsAsciiDigit) && text.All(c => char.IsAsciiDigit(c) || c == '.') && text.Count(c => c == '.') <= 1;
}
