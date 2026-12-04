using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class BudgetViewModel
{
    /// <summary>The longest a change may take before its outcome counts as unknown.</summary>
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

    /// <summary>How the measurement's bar waits between two looks at the clock. Tests give their own.</summary>
    internal Func<TimeSpan, Task> Delay { get; set; } = wait => Task.Delay(wait);

    /// <summary>The page's latest read or call, if any; completed otherwise. For tests to wait on.</summary>
    internal Task Busy { get; private set; } = Task.CompletedTask;

    /// <summary>True while nothing of the page's own is in flight. For tests to wait on.</summary>
    internal bool IsIdle => !_calling && !_reading;

    /// <summary>The part of the page a call's outcome line belongs under.</summary>
    private enum Part { Switch, Rating, Limit, Reserve }

    /// <summary>One request of the page: its method, its part, the words for a refusal, how it is sent, and its line when done.</summary>
    private sealed record PageCall(
        string Method,
        Part Part,
        string RefusedPrefix,
        Func<ServiceClient, CancellationToken, Task<BudgetResult>> Send,
        Func<BudgetState, string> Done);

    /// <summary>True while a call may be made: connected, a state of the new service is shown, nothing in flight.</summary>
    private bool CanCall => _client is not null && !_calling && !_reading && HasStateShown;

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
        if (client is null) _editing = BudgetRow.None;
        else
        {
            // A new connection may be to a newer service, and earlier failures are its to repeat.
            _older = false;
            _problem = null;
        }

        Render();
        StartRead();
    }

    /// <summary>The page was opened: it reads the budget. Never throws.</summary>
    internal void ReadOnOpen() => StartRead();

    /// <summary>Reads the budget again after its rating was changed.</summary>
    internal void ReadAfterRating() => StartRead();

    private void StartRead()
    {
        if (_client is not { } client || _older || _reading || _calling) return;
        Busy = ReadAsync(client);
    }

    /// <summary>
    /// One <c>get_budget</c>; a good answer replaces the state whole, unless a <c>budget</c> event
    /// came while it was on its way: the event is the newer. Never throws.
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
                problem = ReadFailed;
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
            problem = ReadFailed + " " + Format.Sentence(ex.Message);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            problem = ReadFailed;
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
            case Part.Rating: _ratingMessage = line; break;
            case Part.Limit: _limitMessage = line; break;
            default: _reserveMessage = line; break;
        }
    }

    /// <summary>Starts one call of the page and remembers it for tests; never throws.</summary>
    private Task Start(PageCall call, bool allowOlder = false)
    {
        if (_client is not { } client || _calling || _reading || !(HasStateShown || (allowOlder && OlderState))) return Task.CompletedTask;
        var run = RunAsync(client, call);
        Busy = run;
        return run;
    }

    /// <summary>
    /// One request, whose answer (the state afterwards) replaces what is shown. A refusal is said
    /// in the service's own sentence and changes nothing. When the outcome cannot be known the
    /// page says so, keeps what it showed, and has the connection dropped, so that the next one
    /// reads what really holds. When a <c>budget</c> event came while the request was out, the
    /// answer is not shown: the budget is read once more instead.
    /// </summary>
    private async Task RunAsync(ServiceClient client, PageCall call)
    {
        _calling = true;
        var events = _events;
        Report(call.Part, string.Empty, isError: false);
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
            catch (ServiceErrorException ex)
            {
                // An answer: the service refused, and says why; or said to come back later.
                // Nothing changed.
                if (ReferenceEquals(_client, client)) Report(call.Part, call.RefusedPrefix + Format.WithStop(ex.Message), isError: true);
                return;
            }
            catch (TimeoutException ex)
            {
                // The request was sent and may still be carried out.
                Abandon(client, call.Part, NoAnswer, ex);
                return;
            }
            catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
            {
                if (ReferenceEquals(_client, client)) Report(call.Part, UnreadableResult, isError: true);
                reread = true;
                return;
            }
            // Deliberately broad. A connection that ended is the usual cause; whatever else it is,
            // the outcome is not known, and the caller is a button's handler that must not be
            // handed an exception.
            catch (Exception ex)
            {
                Abandon(client, call.Part, ConnectionLost, ex);
                return;
            }

            if (!ReferenceEquals(_client, client)) return;
            if (result.State is not { } state)
            {
                Report(call.Part, UnreadableResult, isError: true);
                reread = true;
                return;
            }

            if (_events == events) Show(state);
            else reread = true;
            _fresh = true;
            _problem = null;
            if (call.Method is Methods.SetTotalDrawLimit or Methods.SetSystemReserve) _editing = BudgetRow.None;
            Report(call.Part, call.Done(state), isError: false);
        }
        finally
        {
            _calling = false;
            Render();
            if (reread) StartRead();
        }
    }

    /// <summary>Says that the outcome is not known and has the connection dropped; what was shown stays.</summary>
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

    /// <summary>While a measurement is under way, its bar moves every second.</summary>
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
                Raise(nameof(RunDone));
                Raise(nameof(RunLeft));
            }
        }
        // Deliberately broad: a clock that fails ends the bar's moving, never the window.
        catch (Exception)
        {
        }
        finally
        {
            _ticking = false;
        }
    }

    // The switch.

    /// <summary>The switch "Battery guard": on or off, without a question. Never throws.</summary>
    public Task SetGuardAsync(bool on)
    {
        if (!CanSwitch || on == GuardOn)
        {
            Render();
            return Task.CompletedTask;
        }

        return Start(SwitchCall(on));
    }

    /// <summary>An older service's budget is on: "Switch off". Never throws.</summary>
    public Task SwitchOffOlderAsync() => CanSwitchOffOlder ? Start(SwitchCall(false), allowOlder: true) : Task.CompletedTask;

    private static PageCall SwitchCall(bool on) => new(
        Methods.SetBudgetEnabled, Part.Switch, on ? NotSwitchedOn : NotSwitchedOff,
        (service, ct) => service.SetBudgetEnabledAsync(on, ct),
        state => state.Enabled == on ? string.Empty : on ? StillOff : StillOn);

    // The numbers.

    /// <summary>"Edit" on a row: its value becomes a box with Save and Cancel.</summary>
    public void Edit(BudgetRow row)
    {
        var allowed = row switch
        {
            BudgetRow.Rating => CanEditRating,
            BudgetRow.Reserve => CanEditReserve,
            BudgetRow.Limit => CanEdit,
            _ => false,
        };
        if (!allowed) return;
        _editing = row;
        Report(PartOf(row), string.Empty, isError: false);
        _editText = row switch
        {
            BudgetRow.Rating => _state?.AdapterRatingMw is { } rating ? WattsText(rating) : string.Empty,
            BudgetRow.Limit => _state?.TotalDrawLimitMw is { } limit ? WattsText(limit) : string.Empty,
            _ => _state?.Reserve is { } reserve ? WattsText(reserve.Mw) : string.Empty,
        };
        Render();
    }

    /// <summary>"Cancel" in a row's editor: nothing is sent.</summary>
    public void CancelEdit()
    {
        _editing = BudgetRow.None;
        Render();
    }

    /// <summary>"Save" in a row's editor: an empty box takes the number away. Never throws.</summary>
    public Task SaveAsync()
    {
        if (!CanSave) return Task.CompletedTask;
        var row = _editing;
        var part = PartOf(row);
        long? mw = null;
        if (!string.IsNullOrWhiteSpace(EditText))
        {
            var ok = row switch
            {
                BudgetRow.Rating => PowerViewModel.TryParseRating(EditText, out var r) && Keep(r, out mw),
                BudgetRow.Limit => TryParseLimit(EditText, out var l) && Keep(l, out mw),
                _ => TryParseReserve(EditText, out var s) && Keep(s, out mw),
            };
            if (!ok)
            {
                Report(part, row switch
                {
                    BudgetRow.Rating => RatingInputError,
                    BudgetRow.Limit => LimitInputError,
                    _ => ReserveInputError,
                }, isError: true);
                Render();
                return Task.CompletedTask;
            }
        }

        return row switch
        {
            BudgetRow.Rating => SaveRatingAsync(mw),
            BudgetRow.Limit => Start(LimitCall(mw)),
            _ => Start(new PageCall(
                Methods.SetSystemReserve, Part.Reserve, NotSaved,
                (service, ct) => service.SetSystemReserveAsync(mw, ct),
                _ => Saved)),
        };
    }

    private static bool Keep(long value, out long? kept)
    {
        kept = value;
        return true;
    }

    /// <summary>"Use the rating" in the limit's editor: the user's own limit is forgotten. Never throws.</summary>
    public Task UseRatingAsync() => CanUseRating ? Start(LimitCall(null)) : Task.CompletedTask;

    private static PageCall LimitCall(long? mw) => new(
        Methods.SetTotalDrawLimit, Part.Limit, NotSaved,
        (service, ct) => service.SetTotalDrawLimitAsync(mw, ct),
        _ => Saved);

    /// <summary>
    /// The rating is stored through the dashboard's Power card, which has always kept it; its
    /// outcome is said here in the page's few words, and the budget is read again after it.
    /// </summary>
    private async Task SaveRatingAsync(long? mw)
    {
        if (Rating is not { } rating || !CanSave) return;
        _calling = true;
        Report(Part.Rating, string.Empty, isError: false);
        Render();
        var task = mw is { } value ? rating.SaveRatingWattsAsync(value) : rating.ClearRatingAsync();
        Busy = task;
        try
        {
            await task;
        }
        finally
        {
            _calling = false;
        }

        if (rating.RatingMessageIsError)
        {
            Report(Part.Rating, rating.RatingMessage, isError: true);
        }
        else
        {
            _editing = BudgetRow.None;
            Report(Part.Rating, Saved, isError: false);
        }

        Render();
        // The card's "stored" came while this call was still under way, when no read may start:
        // the budget, whose limit follows the rating, is read now.
        if (!rating.RatingMessageIsError) StartRead();
    }

    private static Part PartOf(BudgetRow row) => row switch
    {
        BudgetRow.Rating => Part.Rating,
        BudgetRow.Limit => Part.Limit,
        _ => Part.Reserve,
    };

    /// <summary>
    /// The least and the most system reserve the service takes from the user, in milliwatts: its
    /// <c>RESERVE_MIN_MW</c> and <c>RESERVE_MAX_MW</c> in <c>crates/gt-core/src/budget.rs</c>.
    /// </summary>
    internal const long ReserveMinMw = 2_000;

    internal const long ReserveMaxMw = 150_000;

    /// <summary>A reserve in watts with a "." as the decimal point, from 2 W to 150 W: the service's bounds.</summary>
    internal static bool TryParseReserve(string? text, out long mw) =>
        TryParseWatts(text, ReserveMinMw, ReserveMaxMw, out mw);

    /// <summary>
    /// A total draw limit in watts, above 0 and at most 1000 W. The service refuses a limit above
    /// the rating or not above the reserve in a sentence of its own, which the page shows.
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

    // Measuring.

    /// <summary>
    /// "Measure..." beside the reserve: asks once, in short with "More details"; without "Measure"
    /// nothing is sent. Never throws.
    /// </summary>
    public Task MeasureAsync()
    {
        if (!CanMeasure) return Task.CompletedTask;
        bool? answer;
        try
        {
            answer = Ask is { } ask ? ask(MeasureQuestion) == Answer.Go : null;
        }
        // Deliberately broad: a dialog that could not be shown asked nothing.
        catch (Exception)
        {
            answer = null;
        }

        if (answer != true)
        {
            Report(Part.Reserve, answer == false ? string.Empty : NotStarted + CouldNotAsk, isError: answer != false);
            Render();
            return Task.CompletedTask;
        }

        // The question may have stood open a while: a measurement must still be possible.
        if (!CanMeasure)
        {
            if (HasStateShown) Report(Part.Reserve, NotStarted + ChangedWhileAsked, isError: false);
            Render();
            return Task.CompletedTask;
        }

        _plugInDue = false;
        return Start(new PageCall(
            Methods.StartCalibration, Part.Reserve, NotStarted,
            (service, ct) => service.StartCalibrationAsync(CalibrationStep.Reserve, ct),
            state => state.Calibration is null ? NoRunStarted : string.Empty));
    }

    /// <summary>"Cancel" beside the measurement's bar. Never throws.</summary>
    public Task CancelMeasureAsync()
    {
        if (!CanCancelMeasure) return Task.CompletedTask;
        return Start(new PageCall(
            Methods.CancelCalibration, Part.Reserve, NotCancelled,
            (service, ct) => service.CancelCalibrationAsync(ct),
            state => state.Calibration is null ? Cancelled : StillMeasuring));
    }
}
