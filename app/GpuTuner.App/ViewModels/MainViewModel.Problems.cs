namespace GpuTuner.App.ViewModels;

/// <summary>
/// What the window does when something goes wrong that no part of it expected: an event from
/// the service that one of the cards could not take, or (through <c>App</c>) any exception on
/// the UI thread. It costs what was being done and nothing else; the window goes on, and one
/// line above the status bar says what happened until the user closes it. Nothing is swallowed
/// without a word.
/// </summary>
public sealed partial class MainViewModel
{
    /// <summary>The line for an event from the service that could not be shown.</summary>
    public const string EventProblemText =
        "An update from the GPUTuner service could not be shown and was left out. The window goes on, " +
        "and the next update shows what holds.";

    /// <summary>The line for anything else that went wrong in the window.</summary>
    public const string WindowProblemText =
        "The window hit an error and did not finish what it was doing. This is a fault in the window, not in " +
        "the GPU or the service. What it shows may be incomplete until it reads again.";

    /// <summary>The label of the button that closes the line.</summary>
    public const string DismissProblemLabel = "Close";

    private string _problemLine = string.Empty;
    private int _problemCount;

    /// <summary>Ends the present session as lost; null while there is none. For the window's own calls.</summary>
    private Action<Exception>? _dropSession;

    /// <summary>The line about the latest thing that went wrong; empty when there is none or it was closed.</summary>
    public string ProblemLine
    {
        get => _problemLine;
        private set
        {
            if (!Set(ref _problemLine, value)) return;
            Raise(nameof(HasProblemLine));
        }
    }

    public bool HasProblemLine => _problemLine.Length > 0;

    /// <summary>The bar's word for the line.</summary>
    public const string ProblemTitleText = "The window hit an error";

    /// <summary>The bar's short line for an update from the service that could not be shown.</summary>
    public const string EventProblemShort = "It could not show an update from the service. The next update puts it right.";

    /// <summary>
    /// The bar's short line for anything else. It does not say that nothing was changed on the
    /// GPU: a change the user asked for may have gone through before the window failed to show it.
    /// </summary>
    public const string WindowProblemShort = "What it shows may be out of date. Close and reopen GPUTuner to be sure.";

    private bool _problemFromEvent;

    public string ProblemTitle => ProblemTitleText;

    /// <summary>
    /// The bar's one line on the main level; <see cref="ProblemLine"/>, with what the exception
    /// said and how often it happened, is in the bar's Details.
    /// </summary>
    public string ProblemShort => _problemFromEvent ? EventProblemShort : WindowProblemShort;

    public string DismissProblemText => DismissProblemLabel;

    /// <summary>How many things have gone wrong since the window started. For tests.</summary>
    internal int ProblemCount => _problemCount;

    /// <summary>Takes the line away. The next problem shows it again.</summary>
    public void DismissProblem() => ProblemLine = string.Empty;

    /// <summary>
    /// Says in one line that something went wrong, with what the exception says in brackets so
    /// that a report of it can be acted on. Must be called on the UI thread; never throws.
    /// </summary>
    public void ReportProblem(Exception exception, bool fromEvent = false)
    {
        _problemCount++;
        var said = exception?.Message is { Length: > 0 } message ? message.Trim() : exception?.GetType().Name ?? "unknown";
        var count = _problemCount > 1 ? $" This has happened {_problemCount} times since the window started." : string.Empty;
        _problemFromEvent = fromEvent;
        Raise(nameof(ProblemShort));
        ProblemLine = (fromEvent ? EventProblemText : WindowProblemText) + $" (Details: {said.TrimEnd('.')}.)" + count;
        // A window that an update replaced is the likeliest to trip: look, so that the bar that
        // says so stands above this one.
        CheckReplaced();
    }

    /// <summary>
    /// Posts one event's work to the UI thread. Should it throw, that event is left out, the
    /// line says so, and everything else goes on: the exception goes no further, so that it
    /// cannot end the window.
    /// </summary>
    private void PostEvent(Action show) => _postToUi(() => ShowEvent(show));

    /// <summary>Runs one event's work on the UI thread; see <see cref="PostEvent"/>.</summary>
    internal void ShowEvent(Action show)
    {
        try
        {
            show();
        }
        // Deliberately broad: whatever the event did wrong, it costs that event only, and is said.
        catch (Exception ex)
        {
            ReportProblem(ex, fromEvent: true);
        }
    }
}
