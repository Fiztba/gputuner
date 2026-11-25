namespace GpuTuner.App.ViewModels;

/// <summary>The answer to a <see cref="LoadQuestion"/>.</summary>
public enum LoadChoice
{
    /// <summary>Go on, and have the graphics driver reloaded at once.</summary>
    Now,

    /// <summary>Go on, and leave the load of the driver to the next restart of Windows.</summary>
    AtRestart,

    /// <summary>Do nothing. The cautious answer: what Enter and Esc give.</summary>
    Cancel,
}

/// <summary>
/// One question with three answers: go on and reload the graphics driver now, go on and leave
/// it to the next restart of Windows, or do nothing. The window shows it in a dialog of its
/// own with <see cref="CancelLabel"/> as the default; tests answer it themselves.
/// </summary>
public sealed record LoadQuestion(string Title, string Text, string NowLabel, string AtRestartLabel)
{
    public string CancelLabel { get; init; } = "Cancel";
}
