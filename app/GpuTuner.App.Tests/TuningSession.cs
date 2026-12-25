using System.IO.Pipes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;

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

/// <summary>One limit's row as the card shows it.</summary>
internal sealed record LimitShot(
    string Name,
    bool IsUnavailable,
    string UnavailableText,
    bool HasSlider,
    double Minimum,
    double Maximum,
    double Position,
    string ValueText,
    string MinimumText,
    string MaximumText,
    string CurrentText,
    string AppliedText,
    string Note,
    bool CanMove,
    bool HasRaise,
    double CautionFrom,
    double CautionTo,
    string FactoryMaximumText,
    bool IsAboveFactory)
{
    public static LimitShot Of(LimitRowViewModel row) => new(
        row.Name, row.IsUnavailable, row.UnavailableText, row.HasSlider, row.SliderMinimum, row.SliderMaximum,
        row.Position, row.ValueText, row.MinimumText, row.MaximumText, row.CurrentText, row.AppliedText,
        row.Note, row.CanMove, row.HasRaise, row.CautionFrom, row.CautionTo, row.FactoryMaximumText,
        row.IsAboveFactory);
}

/// <summary>One profile's row as the card lists it.</summary>
internal sealed record RowShot(
    string Name,
    string Values,
    string State,
    bool StateIsCaution = false,
    bool IsApplied = false,
    bool AtStart = false,
    bool CanApply = true,
    bool CanKeep = false,
    bool CanDelete = true,
    bool CanSetAtStart = true)
{
    public static RowShot Of(ProfileRowViewModel row) => new(
        row.Name, row.ValuesText, row.StateText, row.StateIsCaution, row.IsApplied, row.ApplyAtStart,
        row.CanApply, row.CanKeep, row.CanDelete, row.CanSetAtStart);
}

/// <summary>Everything the profile section of the Tuning card shows, taken in one go on the UI thread.</summary>
internal sealed record SectionShot(
    bool Shown,
    string Note,
    bool NoteIsCaution,
    IReadOnlyList<RowShot> Rows,
    bool SaveShown,
    string Name,
    bool CanName,
    bool CanSave,
    string Message,
    bool MessageIsError)
{
    public static SectionShot Of(TuningViewModel card) => new(
        card.ShowProfiles, card.ProfilesNote, card.ProfilesNoteIsCaution,
        card.Profiles.Select(RowShot.Of).ToList(), card.ShowProfileSave, card.ProfileName,
        card.CanNameProfile, card.CanSaveProfile, card.ProfileMessage, card.ProfileMessageIsError);

    /// <summary>Two shots are equal when they show the same rows, not the same list object.</summary>
    public bool Equals(SectionShot? other) =>
        other is not null && Shown == other.Shown && Note == other.Note && NoteIsCaution == other.NoteIsCaution
        && Rows.SequenceEqual(other.Rows) && SaveShown == other.SaveShown && Name == other.Name
        && CanName == other.CanName && CanSave == other.CanSave && Message == other.Message
        && MessageIsError == other.MessageIsError;

    public override int GetHashCode() => HashCode.Combine(Shown, Note, Rows.Count, Name, Message);

    public override string ToString() =>
        $"shown {Shown}, note \"{Note}\" (caution {NoteIsCaution}), rows [{string.Join("; ", Rows)}], " +
        $"save shown {SaveShown}, name \"{Name}\", can name {CanName}, can save {CanSave}, " +
        $"message \"{Message}\" (error {MessageIsError})";
}

/// <summary>
/// The window's view model on a UI thread of its own, connected through a real pipe to a fake
/// service that knows tuning and profiles. Nothing here reaches the real service or any
/// hardware.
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

    /// <summary>The title of every "Delete the profile ...?" the card asked, in order.</summary>
    public List<string> Questions { get; } = [];

    /// <summary>Every question before a profile is deleted, whole, in order.</summary>
    public List<Question> DeleteQuestions { get; } = [];

    /// <summary>What the user answers to that question; "Delete" unless a test says otherwise.</summary>
    public bool AnswerYes { get; set; } = true;

    /// <summary>Every question Apply asked before a limit above its factory maximum, in order.</summary>
    public List<Question> AboveQuestions { get; } = [];

    /// <summary>What the user answers to that question; "Apply" unless a test says otherwise.</summary>
    public bool AboveAnswer { get; set; } = true;

    /// <summary>
    /// The clock the Limits page counts ages from, in Unix seconds: two hours after the fake's
    /// values were applied (1762790401), unless a test says otherwise.
    /// </summary>
    public long Now { get; set; } = 1762790401 + 2 * 3600;

    /// <summary>Whether the window counts as run as administrator; not, unless a test says otherwise.</summary>
    public bool Elevated { get; set; }

    /// <summary>Whether the user's own files and programs are within reach.</summary>
    public bool UserRights { get; set; } = true;

    /// <summary>What "Restart as administrator" comes to. It never starts anything.</summary>
    public ElevatedRestart RestartOutcome { get; set; } = ElevatedRestart.Declined;

    /// <summary>The program path the card names when its place is not protected.</summary>
    public string? ProgramPath { get; set; } = @"C:\Users\someone\Downloads\gputuner\GPUTuner.exe";

    /// <summary>The program path of an elevated window whose place failed the trust check; null (none) unless a test says otherwise.</summary>
    public string? UnprotectedPlace { get; set; }

    /// <summary>The GPUs whose test the page had run, and which, in order. No test program is ever started.</summary>
    public List<(string Gpu, TestKind Kind)> TestsStarted { get; } = [];

    /// <summary>What the test's program comes to in this session: nothing said, unless a test says otherwise.</summary>
    public Func<string, Task<string>> TestAnswer { get; set; } = _ => Task.FromResult(string.Empty);

    /// <summary>Has the next test's program go on until the result is set.</summary>
    public TaskCompletionSource<string> HoldTest()
    {
        var ended = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        TestAnswer = _ => ended.Task;
        return ended;
    }

    /// <summary>The searches the Clocks page had run: the GPU and the goal, which is null where one was gone on with. None is ever started.</summary>
    public List<(string Gpu, SearchGoal? Goal)> SearchesStarted { get; } = [];

    /// <summary>What the auto-tuner's program comes to in this session: nothing said, unless a test says otherwise.</summary>
    public Func<Task<string>> SearchAnswer { get; set; } = () => Task.FromResult(string.Empty);

    /// <summary>Has the next search's program go on until the result is set.</summary>
    public TaskCompletionSource<string> HoldSearch()
    {
        var ended = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        SearchAnswer = () => ended.Task;
        return ended;
    }

    /// <summary>How often the card asked to be started again as administrator, and how often it shut the window down.</summary>
    public int Restarts { get; private set; }

    public int ShutDowns { get; private set; }

    /// <summary>The connection the window is on now (the latest one accepted).</summary>
    public NamedPipeServerStream Connection { get; private set; } = null!;

    /// <summary>The overlay's program and the folder of its files, for its page; without them the page is not listed.</summary>
    public IOverlayProgram? Overlay { get; set; }

    public string? UserFolder { get; set; }

    /// <summary>
    /// Starts the window against the fake and waits until it is connected.
    /// <paramref name="stage"/> sets the fake up before the window reads it;
    /// <paramref name="callTimeout"/> shortens the card's wait for an answer;
    /// <paramref name="ui"/> is a UI thread to use instead of one of the session's own (it is
    /// then left running when the session ends); <paramref name="page"/> is the page shown from
    /// the start (Overview unless given: the Limits page reads the power policies when shown).
    /// </summary>
    public static async Task<TuningSession> StartAsync(
        Action<TuningSession>? stage = null, TimeSpan? callTimeout = null, UiThread? ui = null, int? page = null)
    {
        var session = new TuningSession(ui);
        try
        {
            stage?.Invoke(session);
            session.Window = await session.Ui.Run(() =>
            {
                var window = new MainViewModel(session.Ui.Post, session.Service.PipeName, session.Overlay, session.UserFolder);
                window.IsElevated = () => session.Elevated;
                window.HasUserRights = () => session.UserRights;
                window.MayTune = () => true;
                if (callTimeout is { } timeout) window.TuningCard.CallTimeout = timeout;
                window.TuningCard.AskDelete = question =>
                {
                    session.Questions.Add(question.Title);
                    session.DeleteQuestions.Add(question);
                    return session.AnswerYes ? Answer.Go : Answer.Cancel;
                };
                window.TuningCard.AskAbove = question =>
                {
                    session.AboveQuestions.Add(question);
                    return session.AboveAnswer ? Answer.Go : Answer.Cancel;
                };
                // Nothing here may start a process with other rights or end the test's application.
                window.TuningCard.IsElevated = () => session.Elevated;
                window.TuningCard.RestartElevated = () =>
                {
                    session.Restarts++;
                    return session.RestartOutcome;
                };
                window.TuningCard.ShutDown = () => session.ShutDowns++;
                window.StartAgain = () => false;
                // Nothing here reads the test process's own place.
                window.TuningCard.ProgramPath = () => session.ProgramPath;
                window.TuningCard.ElevatedFromUnprotectedPlace = () => session.UnprotectedPlace;
                // Ages are counted from the session's clock, not the test machine's.
                window.TuningCard.Clock = () => session.Now;
                window.TestsCard.Clock = () => session.Now;
                // Nothing here starts the command line or loads a GPU.
                window.TestsCard.RunTest = (gpu, kind) =>
                {
                    session.TestsStarted.Add((gpu, kind));
                    return session.TestAnswer(gpu);
                };
                window.AutoTuneCard.Clock = () => session.Now;
                window.AutoTuneCard.RunSearch = (gpu, goal) =>
                {
                    session.SearchesStarted.Add((gpu, goal));
                    return session.SearchAnswer();
                };
                if (page is { } shown) window.SelectedPage = shown;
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

    /// <summary>The row of the limit <paramref name="id"/>, as the card shows it now.</summary>
    public Task<LimitShot> LimitRow(ControlId id) => Ui.Run(() => LimitShot.Of(Card.Limits.Single(row => row.Id == id)));

    /// <summary>Moves a limit's slider as a user would; returns where it came to rest.</summary>
    public Task<double> MoveLimit(ControlId id, double position) => Ui.Run(() =>
    {
        var row = Card.Limits.Single(r => r.Id == id);
        row.Position = position;
        return row.Position;
    });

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

    /// <summary>Pushes the fake's present list of profiles as a <c>profiles</c> event.</summary>
    public Task PushProfilesEventAsync() => FakeService.PushAsync(Connection, Tuning.ProfilesEvent());

    /// <summary>Pushes the fake's present tests as a <c>test</c> event.</summary>
    public Task PushTestEventAsync() => FakeService.PushAsync(Connection, Tuning.TestEvent());

    /// <summary>Pushes the fake's present search as a <c>search</c> event.</summary>
    public Task PushSearchEventAsync() => FakeService.PushAsync(Connection, Tuning.SearchEvent());

    public Task<SectionShot> Section() => Ui.Run(() => SectionShot.Of(Card));

    /// <summary>The row of the profile named <paramref name="name"/>, as the card lists it now.</summary>
    public Task<RowShot> Row(string name) =>
        Ui.Run(() => RowShot.Of(Card.Profiles.Single(row => row.Name == name)));

    private string IdOf(string name) => Card.Profiles.Single(row => row.Name == name).Id;

    /// <summary>Types a name into the box and presses "Save as profile"; waits until the card has finished.</summary>
    public Task SaveProfileAsync(string name) => Ui.RunAsync(() =>
    {
        Card.ProfileName = name;
        return Card.SaveProfileAsync();
    });

    /// <summary>Presses Apply on a profile's row and waits until the card has finished with it.</summary>
    public Task ApplyProfileAsync(string name) => Ui.RunAsync(() => Card.ApplyProfileAsync(IdOf(name)));

    public Task KeepProfileAsync(string name) => Ui.RunAsync(() => Card.KeepProfileAsync(IdOf(name)));

    /// <summary>Presses "Lower by 30 MHz" on a profile's row and waits until the card has finished with it.</summary>
    public Task LowerProfileAsync(string name) => Ui.RunAsync(() => Card.LowerProfileAsync(IdOf(name)));

    /// <summary>Presses Delete on a profile's row; the question is answered with <see cref="AnswerYes"/>.</summary>
    public Task DeleteProfileAsync(string name) => Ui.RunAsync(() => Card.DeleteProfileAsync(IdOf(name)));

    /// <summary>
    /// Clicks a profile's first switch so that it would be on or off: "Plugged in" on the fake, which
    /// is a laptop, or "Start with Windows" after <see cref="WithoutBattery"/>.
    /// </summary>
    public Task SetAtStartAsync(string name, bool applyAtStart) =>
        Ui.RunAsync(() => Card.SetProfileAtStartAsync(IdOf(name), applyAtStart));

    /// <summary>Clicks a profile's switch for the battery.</summary>
    public Task SetOnBatteryAsync(string name, bool on) =>
        Ui.RunAsync(() => Card.SetProfileOnBatteryAsync(IdOf(name), on));

    /// <summary>The PC says that it has no battery.</summary>
    public Task WithoutBattery() =>
        Ui.Run(() => Card.ObserveSystem(new SystemSample(0, true, false, false, false, null, null, false)));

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
