using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class BudgetViewModel
{
    /// <summary>The longest a change may take before its outcome counts as unknown: switching sets the cap.</summary>
    internal static readonly TimeSpan DefaultWriteTimeout = TimeSpan.FromSeconds(20);

    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _calling;
    private bool _reading;
    private bool _ticking;

    /// <summary>
    /// How many <c>budget</c> events have been shown. A read or a call that sees it change while
    /// its request was out cannot tell whether its answer or the event is the newer.
    /// </summary>
    private long _events;

    /// <summary>Longest wait for a read; anything but the window's default is for tests.</summary>
    internal TimeSpan CallTimeout { get; set; } = MainViewModel.CallTimeout;

    /// <summary>Longest wait for a change; anything but the default is for tests.</summary>
    internal TimeSpan WriteTimeout { get; set; } = DefaultWriteTimeout;

    /// <summary>How the countdown of a measurement waits between two looks at the clock. Tests give their own.</summary>
    internal Func<TimeSpan, Task> Delay { get; set; } = wait => Task.Delay(wait);

    /// <summary>The page's latest read or call, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Busy { get; private set; } = Task.CompletedTask;

    /// <summary>True while nothing of the page's own is in flight. For tests to wait on.</summary>
    internal bool IsIdle => !_calling && !_reading;

    /// <summary>The section of the page a call's outcome line belongs under.</summary>
    private enum Part { Switch, Limit, Reserve, Measure, Guard }

    /// <summary>
    /// One request of the page: its method, the line it reports under, the words for a refusal
    /// and for an outcome that cannot be known, how it is sent, and what its answer comes to.
    /// </summary>
    private sealed record PageCall(
        string Method,
        Part Part,
        string RefusedPrefix,
        string What,
        Func<ServiceClient, CancellationToken, Task<BudgetResult>> Send,
        Func<BudgetState, string> Done);

    /// <summary>True while a call may be made: connected, the service knows the budget, a state is shown, nothing in flight.</summary>
    private bool CanCall => _client is not null && !_calling && !_reading && HasStateShown;

    /// <summary>True while "Read again" may be pressed.</summary>
    public bool CanReadAgain => _client is not null && !_older && !_calling && !_reading;

    /// <summary>
    /// The live connection the page reads and calls through; null when there is none. A new
    /// connection reads the budget at once. <paramref name="dropConnection"/> ends that
    /// connection as lost: an unanswered call counts as a lost connection.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        if (ReferenceEquals(_client, client)) return;
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        // Whatever was read belongs to the connection before; it stays on the page as old.
        _fresh = false;
        _reading = false;
        if (client is not null)
        {
            // A new connection may be to a newer service, and earlier failures are its to repeat.
            _older = false;
            _problem = null;
        }

        Render();
        StartRead();
    }

    /// <summary>"Read again": reads the budget. Reports its outcome on the page; never throws.</summary>
    public Task ReadAgainAsync()
    {
        StartRead();
        return Busy;
    }

    /// <summary>Reads the budget again after its rating was changed on the dashboard's Power card.</summary>
    internal void ReadAfterRating() => StartRead();

    private void StartRead()
    {
        if (_client is not { } client || _older || _reading) return;
        Busy = ReadAsync(client);
    }

    /// <summary>
    /// One <c>get_budget</c>; a good answer replaces the state whole, unless a <c>budget</c> event
    /// came while it was on its way: the event is the newer, as the CPU cap's block takes it.
    /// Never throws.
    /// </summary>
    private async Task ReadAsync(ServiceClient client)
    {
        _reading = true;
        var events = _events;
        Render();
        string? problem = null;
        Exception? unanswered = null;
        try
        {
            // The awaits keep the UI context, so everything after them runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.GetBudgetAsync(t), Methods.GetBudget, CallTimeout, CancellationToken.None);
            if (!ReferenceEquals(_client, client)) return;
            if (result.State is not { } state)
            {
                problem = ReadFailed + UnreadableAnswer;
            }
            else
            {
                if (_events == events) Show(state);
                _fresh = true;
            }
        }
        catch (OlderServiceException)
        {
            if (ReferenceEquals(_client, client)) _older = true;
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            problem = ReadFailed + Format.Sentence(ex.Message);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            problem = ReadFailed + UnreadableAnswer;
        }
        catch (TimeoutException ex)
        {
            problem = NoAnswer;
            unanswered = ex;
        }
        // Deliberately broad: a connection that ended is the usual cause, and the window notices
        // that by itself; "come back later" is the session's to handle.
        catch (Exception)
        {
            problem = ConnectionLost;
        }
        finally
        {
            if (ReferenceEquals(_client, client)) _reading = false;
        }

        if (!ReferenceEquals(_client, client)) return;
        _problem = problem;
        if (problem is not null) _fresh = false;
        Render();
        if (unanswered is not null) _dropConnection?.Invoke(unanswered);
    }

    private void Report(Part part, string text, bool isError)
    {
        var line = (text, isError);
        switch (part)
        {
            case Part.Switch: _switchMessage = line; break;
            case Part.Limit: _limitMessage = line; break;
            case Part.Reserve: _reserveMessage = line; break;
            case Part.Guard: _guardMessage = line; break;
            default: _measureMessage = line; break;
        }
    }

    /// <summary>Starts one call of the page and remembers it for tests; never throws.</summary>
    private Task Start(PageCall call)
    {
        if (!CanCall || _client is not { } client) return Task.CompletedTask;
        var run = RunAsync(client, call);
        Busy = run;
        return run;
    }

    /// <summary>
    /// One request, whose answer (the state afterwards) replaces what is shown. A refusal is
    /// said in the service's own sentence and changes nothing. When the outcome cannot be known
    /// the page says so, keeps what it showed, and has the connection dropped, so that the next
    /// one reads what really holds. When a <c>budget</c> event came while the request was out,
    /// the answer is not shown: the event may have been sent before the change or after it, and
    /// the two cannot be told apart, so the budget is read once more instead.
    /// </summary>
    private async Task RunAsync(ServiceClient client, PageCall call)
    {
        _calling = true;
        var events = _events;
        Render();
        var reread = false;
        try
        {
            BudgetResult result;
            try
            {
                result = await MainViewModel.WithTimeoutAsync(
                    t => call.Send(client, t), call.Method, WriteTimeout, CancellationToken.None);
            }
            catch (OlderServiceException)
            {
                if (ReferenceEquals(_client, client)) _older = true;
                return;
            }
            catch (ServiceErrorException ex) when (MainViewModel.IsComeBackLater(ex))
            {
                // The service did not look at the request: nothing changed.
                if (ReferenceEquals(_client, client)) Report(call.Part, call.RefusedPrefix + Format.Sentence(ex.Message), isError: true);
                return;
            }
            catch (ServiceErrorException ex)
            {
                // An answer: the service refused, and says why. Nothing changed.
                if (ReferenceEquals(_client, client)) Report(call.Part, Refused(call.RefusedPrefix, ex), isError: true);
                return;
            }
            catch (TimeoutException ex)
            {
                // The request was sent and may still be carried out.
                Abandon(client, call.Part, Unanswered(call.What), ex);
                return;
            }
            catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
            {
                // Answered, but not in words this version knows. A read shows what holds.
                if (ReferenceEquals(_client, client)) Report(call.Part, UnreadableResult, isError: true);
                reread = true;
                return;
            }
            // Deliberately broad. A connection that ended is the usual cause; whatever else it is,
            // the outcome is not known, and the caller is a button's handler that must not be
            // handed an exception.
            catch (Exception ex)
            {
                Abandon(client, call.Part, LostBefore(call.What), ex);
                return;
            }

            if (!ReferenceEquals(_client, client)) return;
            if (result.State is not { } state)
            {
                Report(call.Part, UnreadableResult, isError: true);
                reread = true;
                return;
            }

            if (call.Part == Part.Limit) _limitEdited = false;
            if (call.Part == Part.Reserve) _reserveEdited = false;
            if (_events == events) Show(state);
            else reread = true;
            _fresh = true;
            _problem = null;
            Report(call.Part, call.Done(state), isError: false);
        }
        finally
        {
            _calling = false;
            Render();
            if (reread) StartRead();
        }
    }

    /// <summary>Says that the outcome is not known and has the connection dropped; what was shown stays, marked old.</summary>
    private void Abandon(ServiceClient client, Part part, string message, Exception cause)
    {
        if (ReferenceEquals(_client, client))
        {
            var drop = _dropConnection;
            SetClient(null);
            Report(part, message, isError: true);
            drop?.Invoke(cause);
        }
        else if (_client is null)
        {
            Report(part, message, isError: true);
        }
    }

    /// <summary>While a measurement is under way, the time left is said again every second.</summary>
    private void StartTicking()
    {
        if (_ticking) return;
        _ticking = true;
        _ = TickAsync();
    }

    private async Task TickAsync()
    {
        try
        {
            while (_client is not null && HasRun)
            {
                await Delay(TimeSpan.FromSeconds(1));
                Raise(nameof(RunLine));
            }
        }
        // Deliberately broad: a clock that fails ends the countdown, never the window.
        catch (Exception)
        {
        }
        finally
        {
            _ticking = false;
        }
    }

    // The buttons.

    /// <summary>
    /// Asks <paramref name="question"/> and returns true only for its "go on" answer. Any other
    /// outcome is said under <paramref name="part"/>, after <paramref name="notDone"/> ("Not
    /// switched on" and the like): a cancel as the user's choice, and a question that could not
    /// be asked at all (no way to ask was given, or the dialog failed) as just that, never as if
    /// the user had said no.
    /// </summary>
    private bool GoOn(BudgetQuestion question, Part part, string notDone)
    {
        bool? answer;
        try
        {
            answer = Ask is { } ask ? ask(question) : null;
        }
        // Deliberately broad: a dialog that could not be shown asked nothing, and a button's
        // handler must not be handed an exception.
        catch (Exception)
        {
            answer = null;
        }

        if (answer == true) return true;
        if (answer == false) Report(part, notDone + ". " + Declined, isError: false);
        else Report(part, notDone + ": " + CouldNotAsk, isError: true);
        Render();
        return false;
    }

    /// <summary>
    /// "Switch on..." or "Switch off": switching on asks once, in this machine's figures, and
    /// sends nothing without "Switch on"; switching off asks nothing. Never throws.
    /// </summary>
    public Task SwitchAsync()
    {
        if (!CanSwitch || _state is not { } state) return Task.CompletedTask;
        if (state.Enabled) return Start(SwitchCall(false));
        var question = SwitchOnQuestion(state);
        if (!GoOn(question, Part.Switch, "Not switched on")) return Task.CompletedTask;

        // The question may have stood open a while: it must still be the budget that was off,
        // and every figure it named (the standing cap, the CPU's share, the limit in use) must
        // still be the state's. Its words are worked from the state, so the same words are the
        // same figures.
        var changed = !CanSwitch || _state is not { Enabled: false } now ? SwitchChangedWhileAsked
            : SwitchOnQuestion(now) != question ? ChangedWhileAsked
            : null;
        if (changed is not null)
        {
            if (HasStateShown) Report(Part.Switch, "Not switched on: " + changed, isError: false);
            Render();
            return Task.CompletedTask;
        }

        return Start(SwitchCall(true));
    }

    private PageCall SwitchCall(bool on) => new(
        Methods.SetBudgetEnabled, Part.Switch, on ? "Not switched on: " : "Not switched off: ",
        on ? "the budget was switched on" : "the budget was switched off",
        (service, ct) => service.SetBudgetEnabledAsync(on, ct),
        state => (on, state.Enabled) switch
        {
            (true, true) => "Switched on.",
            (false, false) => "Switched off: the cap is taken away.",
            (true, false) => "The service answered, but the budget is off.",
            _ => "The service answered, but the budget is still on.",
        });

    /// <summary>"Save" beside the total draw limit: stores what the box says. Never throws.</summary>
    public Task SaveLimitAsync()
    {
        if (!CanEditLimit) return Task.CompletedTask;
        if (!TryParseLimit(LimitText, out var mw))
        {
            Report(Part.Limit, LimitInputError, isError: true);
            Render();
            return Task.CompletedTask;
        }

        return Start(new PageCall(
            Methods.SetTotalDrawLimit, Part.Limit, "Not saved: ", "the total draw limit was changed",
            (service, ct) => service.SetTotalDrawLimitAsync(mw, ct),
            state => state.TotalDrawLimitMw is { } stored
                ? $"Saved: the total draw limit is {Format.Watts(stored)}."
                : "The service answered, but no limit of its own is stored."));
    }

    /// <summary>"Use the rating": forgets the user's own limit, so that the adapter's rating is used. Never throws.</summary>
    public Task UseRatingAsync()
    {
        if (!CanUseRating) return Task.CompletedTask;
        return Start(new PageCall(
            Methods.SetTotalDrawLimit, Part.Limit, "Not changed: ", "the total draw limit was changed",
            (service, ct) => service.SetTotalDrawLimitAsync(null, ct),
            state => state.TotalDrawLimitMw is null
                ? "Saved: the adapter's rating is the total draw limit."
                : "The service answered, but a limit of its own is still stored."));
    }

    /// <summary>"Save" beside the system reserve: stores what the box says, as entered by hand. Never throws.</summary>
    public Task SaveReserveAsync()
    {
        if (!CanEditReserve) return Task.CompletedTask;
        if (!TryParseReserve(ReserveText, out var mw))
        {
            Report(Part.Reserve, ReserveInputError, isError: true);
            Render();
            return Task.CompletedTask;
        }

        return Start(new PageCall(
            Methods.SetSystemReserve, Part.Reserve, "Not saved: ", "the system reserve was changed",
            (service, ct) => service.SetSystemReserveAsync(mw, ct),
            state => state.Reserve is { Origin: ReserveOrigin.Entered } stored
                ? $"Saved: the system reserve is {Format.Watts(stored.Mw)}, entered by hand."
                : "The service answered, but no reserve entered by hand is stored."));
    }

    /// <summary>
    /// The least and the most system reserve the service takes from the user, in milliwatts: its
    /// <c>RESERVE_MIN_MW</c> and <c>RESERVE_MAX_MW</c> in <c>crates/gt-core/src/budget.rs</c>.
    /// </summary>
    internal const long ReserveMinMw = 2_000;

    internal const long ReserveMaxMw = 150_000;

    /// <summary>
    /// A reserve in watts with a "." as the decimal point, from 2 W to 150 W once rounded to the
    /// milliwatt: the service's bounds.
    /// </summary>
    internal static bool TryParseReserve(string? text, out long mw) =>
        TryParseWatts(text, ReserveMinMw, ReserveMaxMw, out mw);

    /// <summary>
    /// A total draw limit in watts with a "." as the decimal point, above 0 and at most 1000 W. The
    /// service takes any limit up to the adapter's rating (itself at most 1000 W) and above the
    /// system reserve, and refuses the rest in a sentence of its own, which the page shows.
    /// </summary>
    internal static bool TryParseLimit(string? text, out long mw) =>
        TryParseWatts(text, 1, PowerViewModel.MaxRatingMw, out mw);

    /// <summary>Watts with a "." as the decimal point, rounded to the milliwatt, within <paramref name="minMw"/>..<paramref name="maxMw"/>.</summary>
    internal static bool TryParseWatts(string? text, long minMw, long maxMw, out long mw)
    {
        mw = 0;
        const System.Globalization.NumberStyles styles = System.Globalization.NumberStyles.AllowLeadingWhite
            | System.Globalization.NumberStyles.AllowTrailingWhite | System.Globalization.NumberStyles.AllowDecimalPoint;
        // Compared before it is multiplied, so that no number of many digits can overflow.
        if (!decimal.TryParse(text, styles, Inv, out var watts) || watts > maxMw / 1000m + 1) return false;
        var rounded = (long)Math.Round(watts * 1000m, MidpointRounding.AwayFromZero);
        if (rounded < minMw || rounded > maxMw) return false;
        mw = rounded;
        return true;
    }

    /// <summary>"Measure..." beside the CPU's curve. Never throws.</summary>
    public Task MeasureCurveAsync() => MeasureAsync(CalibrationStep.CpuMinimum);

    /// <summary>"Measure..." beside the system reserve. Never throws.</summary>
    public Task MeasureReserveAsync() => MeasureAsync(CalibrationStep.Reserve);

    /// <summary>
    /// Asks once what the measurement does, how long it takes and what to do first; without
    /// "Measure" nothing is sent. The page starts nothing by itself. Never throws.
    /// </summary>
    private Task MeasureAsync(CalibrationStep step)
    {
        if (!CanMeasure) return Task.CompletedTask;
        if (!GoOn(MeasureQuestion(step), Part.Measure, "Not started")) return Task.CompletedTask;

        // The question names no figure of the state, only the step: what must still hold is
        // that a measurement may be started.
        if (!CanMeasure)
        {
            if (HasStateShown) Report(Part.Measure, "Not started: " + MeasureChangedWhileAsked, isError: false);
            Render();
            return Task.CompletedTask;
        }

        _plugInDue = false;
        return Start(new PageCall(
            Methods.StartCalibration, Part.Measure, "Not started: ", "the measurement was started",
            (service, ct) => service.StartCalibrationAsync(step, ct),
            state => state.Calibration is { } run && run.Step == step
                ? $"Started: measuring {StepWords(step)}."
                : "The service answered, but no measurement is under way."));
    }

    /// <summary>"Cancel the measurement": ends the one under way, wherever it was started. Never throws.</summary>
    public Task CancelMeasureAsync()
    {
        if (!CanCancelMeasure) return Task.CompletedTask;
        return Start(new PageCall(
            Methods.CancelCalibration, Part.Measure, "Not cancelled: ", "the measurement was cancelled",
            (service, ct) => service.CancelCalibrationAsync(ct),
            state => state.Calibration is null
                ? "Cancelled."
                : "The service answered, but the measurement is still under way."));
    }
}
