using System.ComponentModel;
using System.Runtime.CompilerServices;

namespace GpuTuner.App.ViewModels;

public abstract class ObservableObject : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    protected void Raise([CallerMemberName] string? name = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));

    protected bool Set<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value)) return false;
        field = value;
        Raise(name);
        return true;
    }
}

/// <summary>One live readout. The value text is "n/a" whenever the service reported null.</summary>
public sealed class TileViewModel : ObservableObject
{
    private string _value = Format.NotAvailable;
    private string _detail = string.Empty;

    public TileViewModel(string title) => Title = title;

    public string Title { get; }

    public string Value
    {
        get => _value;
        set => Set(ref _value, value);
    }

    public string Detail
    {
        get => _detail;
        set => Set(ref _detail, value);
    }
}

public sealed record CapabilityRow(string Name, string State, string Reason, bool IsUnverified);

/// <summary>Something a GPU does not give, with the service's reason.</summary>
public sealed record MissingRow(string Name, string Reason);
