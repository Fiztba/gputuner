namespace GpuTuner.App.ViewModels;

/// <summary>
/// One question with two answers: go on (<see cref="GoLabel"/>) or cancel. The budget page
/// asks it, and the override page before it replaces a firmware image.
/// The window shows it in a dialog of its own with "Cancel" as the default; tests answer it
/// themselves.
/// </summary>
public sealed record BudgetQuestion(string Title, string Text, string GoLabel)
{
    public string CancelLabel { get; init; } = "Cancel";
}
