using System.IO.Pipes;
using GpuTuner.App.ViewModels;

namespace GpuTuner.App.Tests;

/// <summary>Everything the Tuning card shows, taken in one go on the UI thread.</summary>
internal sealed record CardShot(
    double SliderMinimum,
    double SliderMaximum,
    double SliderStep,
    double SliderDegrees,
    string SliderText,
    string MinimumText,
    string MaximumText,
    string CurrentText,
    string AppliedText,
    string StateNote,
    bool StateNoteIsCaution,
    string AppliedLine,
    string IncidentLine,
    string Message,
    bool MessageIsError,
    bool CanMoveSlider,
    bool CanApply,
    bool CanPutBack)
{
    public static CardShot Of(TuningViewModel card) => new(
        card.SliderMinimum, card.SliderMaximum, card.SliderStep, card.SliderDegrees, card.SliderText,
        card.MinimumText, card.MaximumText, card.CurrentText, card.AppliedText,
        card.StateNote, card.StateNoteIsCaution, card.AppliedLine, card.IncidentLine,
        card.Message, card.MessageIsError, card.CanMoveSlider, card.CanApply, card.CanPutBack);
}

/// <summary>
/// The window's view model on a UI thread of its own, connected through a real pipe to a fake
/// service that knows tuning. Nothing here reaches the real service or any hardware.
/// </summary>
internal sealed class TuningSession : IAsyncDisposable
{
    private readonly bool _ownsUi;

    private TuningSession(UiThread? ui)
    {
        _ownsUi = ui is null;
        Ui = ui ?? new UiThread();
    }

    public FakeService Service { get; } = new();

    public FakeTuning Tuning { get; } = new();

    public UiThread Ui { get; }

    public MainViewModel Window { get; private set; } = null!;

    public TuningViewModel Card => Window.TuningCard;

    /// <summary>The connection the window is on now (the latest one accepted).</summary>
    public NamedPipeServerStream Connection { get; private set; } = null!;

    /// <summary>
    /// Starts the window against the fake and waits until it is connected.
    /// <paramref name="stage"/> sets the fake up before the window reads it;
    /// <paramref name="callTimeout"/> shortens the card's wait for an answer;
    /// <paramref name="ui"/> is a UI thread to use instead of one of the session's own (it is
    /// then left running when the session ends).
    /// </summary>
    public static async Task<TuningSession> StartAsync(
        Action<TuningSession>? stage = null, TimeSpan? callTimeout = null, UiThread? ui = null)
    {
        var session = new TuningSession(ui);
        try
        {
            stage?.Invoke(session);
            session.Window = await session.Ui.Run(() =>
            {
                var window = new MainViewModel(session.Ui.Post, session.Service.PipeName);
                if (callTimeout is { } timeout) window.TuningCard.CallTimeout = timeout;
                window.Start();
                return window;
            });
            await session.AcceptAsync();
            return session;
        }
        catch
        {
            await session.DisposeAsync();
            throw;
        }
    }

    /// <summary>Takes the window's next connection and waits until the window is connected on it.</summary>
    public async Task AcceptAsync()
    {
        Connection = await Service.AcceptAsync();
        _ = FakeService.ServeRequestsAsync(Connection, Tuning.AnswerAsync);
        await Ui.Until(() => Window.IsConnected, "the window is connected");
    }

    public Task<CardShot> Shot() => Ui.Run(() => CardShot.Of(Card));

    /// <summary>Moves the slider as a user would; returns where it came to rest, in degrees.</summary>
    public Task<double> MoveSlider(double degrees) => Ui.Run(() =>
    {
        Card.SliderDegrees = degrees;
        return Card.SliderDegrees;
    });

    /// <summary>Presses Apply and waits until the card has finished with it.</summary>
    public Task ApplyAsync() => Ui.RunAsync(() => Card.ApplyAsync());

    /// <summary>Presses Put back and waits until the card has finished with it.</summary>
    public Task PutBackAsync() => Ui.RunAsync(() => Card.PutBackAsync());

    /// <summary>Pushes the fake's present state as a <c>tuning</c> event.</summary>
    public Task PushTuningEventAsync() => FakeService.PushAsync(Connection, Tuning.Event());

    /// <summary>Waits until the card is doing nothing: no call of its own is in flight.</summary>
    public async Task Settled()
    {
        await Ui.RunAsync(() => Card.Reading);
        await Ui.Until(() => Card.Reading.IsCompleted, "the card has finished reading");
    }

    public async ValueTask DisposeAsync()
    {
        if (Window is not null) await Window.DisposeAsync();
        if (_ownsUi) Ui.Dispose();
        await Service.DisposeAsync();
    }
}
