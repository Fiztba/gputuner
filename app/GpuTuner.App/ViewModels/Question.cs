namespace GpuTuner.App.ViewModels;

/// <summary>The answer to a <see cref="Question"/>.</summary>
public enum Answer
{
    /// <summary>"Cancel": the default, what Enter, Esc and the close box give, and what a question that cannot be shown counts as.</summary>
    Cancel,

    /// <summary>The first button that goes on (<see cref="Question.GoLabel"/>).</summary>
    Go,

    /// <summary>The second button that goes on (<see cref="Question.OtherLabel"/>), where there is one.</summary>
    Other,
}

/// <summary>
/// One question asked before a write (docs/ARCHITECTURE.md, "The questions (owner, 2026-12-04)"):
/// a title that is the question, at most three short lines, one or two buttons that go on, "Cancel",
/// and "More details" where there are any. The window shows every question in its one dialog
/// (QuestionWindow.xaml); tests answer it themselves. A notice with nothing to decide is the same
/// dialog with no button that goes on and "Close" (<see cref="Notice"/>).
/// </summary>
public sealed record Question(string Title, IReadOnlyList<string> Lines, string? GoLabel)
{
    /// <summary>The second button that goes on; null for a question with one.</summary>
    public string? OtherLabel { get; init; }

    public string CancelLabel { get; init; } = "Cancel";

    /// <summary>What "More details" holds, closed at first; empty for a question without them, which shows no expander.</summary>
    public string Details { get; init; } = string.Empty;

    /// <summary>True for the amber triangle: the yes reloads the driver or lets a limit above factory. Else the information look.</summary>
    public bool IsCaution { get; init; }

    public bool HasLines => Lines.Count > 0;

    public bool HasDetails => Details.Length > 0;

    public bool HasGo => GoLabel is not null;

    public bool HasOther => OtherLabel is not null;

    /// <summary>The short lines, one to a line.</summary>
    public string Text => string.Join("\n", Lines);

    /// <summary>A notice: nothing to decide, one button, "Close".</summary>
    public static Question Notice(string title, params string[] lines) => new(title, lines, null) { CancelLabel = "Close" };

    /// <summary>Asks <paramref name="question"/> through <paramref name="ask"/>; nobody to ask, or a question that throws, is "Cancel".</summary>
    internal static Answer AskOrCancel(Func<Question, Answer>? ask, Question question)
    {
        if (ask is null) return Answer.Cancel;
        try
        {
            return ask(question);
        }
        // Deliberately broad: a question that could not be shown was not answered with a yes.
        catch (Exception)
        {
            return Answer.Cancel;
        }
    }

    /// <summary>Paragraphs for "More details", the empty ones left out.</summary>
    internal static string Paragraphs(params string?[] parts) =>
        string.Join("\n\n", parts.Where(p => !string.IsNullOrWhiteSpace(p)));
}
