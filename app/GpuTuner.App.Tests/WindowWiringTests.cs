using System.Reflection;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// What the view models leave to the window: every question, file chooser, load choice and
/// other way out that a page exposes for the window to fill in, and every event the window or
/// the main view model must subscribe to. A page whose question nobody gives does nothing when
/// its button is pressed, and the tests, which give their own, would not see it. Here the real
/// <see cref="MainWindow"/> is built (never shown; it connects to nothing) and every such member
/// of every view model it reaches must be set.
/// </summary>
public sealed class WindowWiringTests
{
    /// <summary>Members that are not the window's to fill in, each with why.</summary>
    private static readonly Dictionary<string, string> NotWiring = new(StringComparer.Ordinal)
    {
        // The GPU the user has selected: null until a session has listed one.
        ["MainViewModel.SelectedGpu"] = "a choice of the user's, not a part the window gives",
    };

    /// <summary>A few the walk must reach, so that it cannot pass by reaching nothing.</summary>
    private static readonly string[] KnownWiring =
    [
        "BudgetViewModel.Ask",
        "BudgetViewModel.Rating",
        "BudgetViewModel.CpuCap",
        "TuningViewModel.ConfirmDelete",
        "TuningViewModel.ConfirmAboveFactory",
        "OverrideViewModel.Confirm",
        "OverrideViewModel.Choose",
        "OverrideViewModel.FileChooser",
        "OverrideViewModel.AskToGoOn",
        "OverrideViewModel.Shutdown",
        "OverrideViewModel.ReadTuningAgain",
        "OverrideViewModel.LatestSample",
        "MainViewModel.HardwareIdentified (event)",
        "PowerViewModel.RatingStored (event)",
    ];

    [Fact]
    public async Task EveryQuestionChooserAndCallbackAPageLeavesToTheWindowIsGivenByTheRealWindow()
    {
        var (looked, unset) = await WpfHost.Ui.Run(() =>
        {
            var window = new MainWindow();
            try
            {
                return Walk((MainViewModel)window.DataContext);
            }
            finally
            {
                window.Close();
            }
        });

        Assert.True(unset.Count == 0, "Left unset by the window: " + string.Join(", ", unset) + ".");
        foreach (var name in KnownWiring) Assert.Contains(name, looked);
    }

    /// <summary>
    /// Visits every view model reachable from <paramref name="root"/> through its properties and
    /// lists, for each, every public settable member of a delegate type, of an interface type of
    /// the window's own, or of a view model's type, and every event the view model raises
    /// (except <c>PropertyChanged</c>, which the bindings take). Returns those it looked at and
    /// those of them that are null.
    /// </summary>
    private static (List<string> Looked, List<string> Unset) Walk(ObservableObject root)
    {
        var app = typeof(MainViewModel).Assembly;
        var looked = new List<string>();
        var unset = new List<string>();
        var seen = new HashSet<object>(ReferenceEqualityComparer.Instance);
        var queue = new Queue<ObservableObject>([root]);
        while (queue.Count > 0)
        {
            var model = queue.Dequeue();
            if (!seen.Add(model)) continue;
            var type = model.GetType();
            foreach (var property in type.GetProperties(BindingFlags.Public | BindingFlags.Instance))
            {
                if (property.GetIndexParameters().Length > 0 || property.GetMethod is null) continue;
                var kind = property.PropertyType;
                var isModel = typeof(ObservableObject).IsAssignableFrom(kind);
                var isWiring = typeof(Delegate).IsAssignableFrom(kind)
                               || (kind.IsInterface && kind.Assembly == app)
                               || isModel;
                var value = isWiring || ModelsIn(kind) ? property.GetValue(model) : null;

                // Wiring: settable from outside, so somebody has to set it.
                var name = $"{type.Name}.{property.Name}";
                if (isWiring && property.SetMethod is { IsPublic: true } && !NotWiring.ContainsKey(name))
                {
                    looked.Add(name);
                    if (value is null) unset.Add(name);
                }

                // On to the view models below this one.
                if (value is ObservableObject below) queue.Enqueue(below);
                else if (value is System.Collections.IEnumerable items && ModelsIn(kind))
                {
                    foreach (var item in items.OfType<ObservableObject>()) queue.Enqueue(item);
                }
            }

            foreach (var raised in type.GetEvents(BindingFlags.Public | BindingFlags.Instance))
            {
                if (raised.Name == nameof(ObservableObject.PropertyChanged)) continue;
                var field = raised.DeclaringType!.GetField(raised.Name, BindingFlags.NonPublic | BindingFlags.Instance);
                var name = $"{type.Name}.{raised.Name} (event)";
                looked.Add(name);
                if (field?.GetValue(model) is null) unset.Add(name);
            }
        }

        return (looked, unset);
    }

    /// <summary>True for a collection of view models, such as the list of GPUs or of a card's rows.</summary>
    private static bool ModelsIn(Type kind) =>
        kind != typeof(string)
        && kind.GetInterfaces().Append(kind).Any(i =>
            i.IsGenericType && i.GetGenericTypeDefinition() == typeof(IEnumerable<>)
            && typeof(ObservableObject).IsAssignableFrom(i.GetGenericArguments()[0]));
}
