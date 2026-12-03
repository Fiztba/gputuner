using System.Globalization;
using System.IO;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class PowerViewModel
{
    /// <summary>Input sanity bounds from the protocol, not hardware values.</summary>
    public const long MinRatingMw = 20_000;
    public const long MaxRatingMw = 1_000_000;

    private const string Unreachable =
        "The GPUTuner service could not be reached, so the adapter rating was not changed.";

    private const string OutcomeUnknown =
        "The GPUTuner service did not answer in time, so it is not known whether the adapter " +
        "rating was changed. Reconnecting to read what the service has stored.";

    /// <summary>Shown when the service itself lacks the rights to store machine settings.</summary>
    internal const string ServiceNeedsAdministrator =
        "The adapter rating is stored for the whole machine. To save it, the GPUTuner service " +
        "has to be installed: run gputuner service install from an administrator terminal.";

    private ServiceClient? _client;
    private Action<Exception>? _dropConnection;
    private bool _budgetSupported;
    private bool _isBusy;
    private long? _ratingMw;
    private string _ratingText = string.Empty;
    private string _ratingSummary = string.Empty;
    private string _ratingMessage = string.Empty;
    private bool _ratingMessageIsError;
    private string _gpuShare = string.Empty;

    /// <summary>
    /// Raised on the UI thread after the service has stored or cleared the rating through this
    /// card, or answered such a change in a way this version cannot read: the adapter budget's
    /// numbers, and the rating among them, are read again.
    /// </summary>
    public event EventHandler? RatingStored;

    /// <summary>The watts box. Whatever is typed stays until Save or Clear succeeds.</summary>
    public string RatingText { get => _ratingText; set => Set(ref _ratingText, value); }

    public string RatingSummary { get => _ratingSummary; private set => Set(ref _ratingSummary, value); }

    public bool HasRating => _ratingMw is not null;

    /// <summary>The selected GPU's draw as a share of the rating; meaningful only with a rating.</summary>
    public string GpuShare { get => _gpuShare; private set => Set(ref _gpuShare, value); }

    public bool CanEditRating => _client is not null && _budgetSupported && !_isBusy;

    public bool CanClearRating => CanEditRating && HasRating;

    /// <summary>Inline result of the last Save or Clear; empty when there is nothing to say.</summary>
    public string RatingMessage
    {
        get => _ratingMessage;
        private set
        {
            if (!Set(ref _ratingMessage, value)) return;
            Raise(nameof(HasRatingMessage));
        }
    }

    public bool HasRatingMessage => _ratingMessage.Length > 0;

    public bool RatingMessageIsError
    {
        get => _ratingMessageIsError;
        private set => Set(ref _ratingMessageIsError, value);
    }

    /// <summary>
    /// The live connection Save and Clear go through; null when there is none.
    /// <paramref name="dropConnection"/> ends that connection as lost: an unanswered call counts
    /// as a lost connection, and reconnecting re-reads what the service has stored.
    /// </summary>
    public void SetClient(ServiceClient? client, Action<Exception>? dropConnection = null)
    {
        _client = client;
        _dropConnection = client is null ? null : dropConnection;
        RaiseEditState();
    }

    /// <summary>Shows what the service has stored. Null settings: the stored rating is unknown.</summary>
    public void ApplySettings(MachineSettings? settings)
    {
        _ratingMw = settings?.AdapterRatingMw;
        RatingText = _ratingMw is { } mw ? WattsText(mw) : string.Empty;
        UpdateRating();
    }

    /// <summary>
    /// The rating as the adapter budget's state has it, which the service reads from the same
    /// settings: shown here too, so that the budget's page never says two things. The box keeps
    /// whatever was typed into it.
    /// </summary>
    public void ObserveRating(long? ratingMw)
    {
        if (_ratingMw == ratingMw) return;
        var shown = _ratingMw is { } old ? WattsText(old) : string.Empty;
        _ratingMw = ratingMw;
        if (RatingText == shown) RatingText = ratingMw is { } mw ? WattsText(mw) : string.Empty;
        UpdateRating();
    }

    /// <summary>Said beside the rating's box for what cannot be sent.</summary>
    internal const string RatingInputError =
        "Enter the adapter's rating in watts, from 20 to 1000, with \".\" as the decimal point (for example 230 or 65.5).";

    /// <summary>Said when the service answered a change of the rating in a way this version cannot read.</summary>
    internal const string UnreadableAnswer =
        "The GPUTuner service answered in a way this version cannot read, so it is not known whether the " +
        "adapter rating was changed. What the service has stored is read again.";

    public Task SaveRatingAsync()
    {
        if (!TryParseRating(RatingText, out var ratingMw))
        {
            Report(RatingInputError, isError: true);
            return Task.CompletedTask;
        }

        return SendAsync(ratingMw);
    }

    public Task ClearRatingAsync() => SendAsync(null);

    /// <summary>
    /// Whole or decimal watts with a "." as the decimal point, from 20 W to 1000 W once rounded to
    /// the milliwatt: the service's bounds (<c>ADAPTER_RATING_MIN_MW</c> and
    /// <c>ADAPTER_RATING_MAX_MW</c> in <c>crates/gt-core/src/settings.rs</c>).
    /// </summary>
    internal static bool TryParseRating(string? text, out long ratingMw) =>
        BudgetViewModel.TryParseWatts(text, MinRatingMw, MaxRatingMw, out ratingMw);

    private async Task SendAsync(long? ratingMw)
    {
        if (_isBusy) return;
        if (_client is not { } client)
        {
            Report(Unreachable, isError: true);
            return;
        }

        _isBusy = true;
        RaiseEditState();
        try
        {
            // The await keeps the UI context, so everything after it runs on the UI thread.
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.SetAdapterRatingAsync(ratingMw, t), "set_adapter_rating",
                MainViewModel.CallTimeout, CancellationToken.None);
            ApplySettings(result.Settings);
            Report(
                result.Settings.AdapterRatingMw is { } stored
                    ? $"Saved: the service stored {WattsText(stored)} W."
                    : "Cleared: no adapter rating is stored.",
                isError: false);
            RatingStored?.Invoke(this, EventArgs.Empty);
        }
        catch (NotPermittedException)
        {
            Report(
                "Not permitted: the service refused because this Windows account may not change " +
                "machine settings. Only a member of this PC's Administrators group can set the " +
                "adapter rating. Nothing was changed.",
                isError: true);
        }
        catch (ServiceNotElevatedException)
        {
            // The service's technical reason stays in its own log.
            Report(ServiceNeedsAdministrator, isError: true);
        }
        catch (ServiceErrorException ex)
        {
            Report("The service refused the adapter rating: " + ex.Message + " Nothing was changed.", isError: true);
        }
        catch (ServiceDisconnectedException ex) when (TuningViewModel.IsUnreadableAnswer(ex, client))
        {
            // Answered (a reply without its settings among them), so the rating may have changed:
            // the budget, which carries the rating, is read again, as after a change.
            Report(UnreadableAnswer, isError: true);
            RatingStored?.Invoke(this, EventArgs.Empty);
        }
        catch (TimeoutException ex)
        {
            // The request was sent and may still be carried out: neither "changed" nor "not
            // changed" can be claimed. Stop editing on this connection and let it be dropped.
            var drop = _dropConnection;
            SetClient(null);
            Report(OutcomeUnknown, isError: true);
            drop?.Invoke(ex);
        }
        catch (Exception ex) when (ex is IOException or ObjectDisposedException
                                       or OperationCanceledException)
        {
            Report(Unreachable, isError: true);
        }
        finally
        {
            _isBusy = false;
            RaiseEditState();
        }
    }

    private void Report(string message, bool isError)
    {
        RatingMessageIsError = isError;
        RatingMessage = message;
    }

    private static string WattsText(long milliwatts) => (milliwatts / 1000m).ToString("0.###", Inv);

    private void RaiseEditState()
    {
        Raise(nameof(CanEditRating));
        Raise(nameof(CanClearRating));
    }

    private void UpdateRating()
    {
        RatingSummary = _ratingMw is { } mw
            ? $"Stored adapter rating: {WattsText(mw)} W."
            : _budgetSupported
                ? "No adapter rating is stored. Enter the wattage printed on the adapter's label; it is never guessed."
                : "No adapter rating is stored.";
        Raise(nameof(HasRating));
        RaiseEditState();
        UpdateGpuShare();
    }

    private void UpdateGpuShare()
    {
        if (_ratingMw is not { } rating || rating <= 0)
        {
            GpuShare = string.Empty;
            return;
        }

        GpuShare = _gpuPowerMw is { } power
            ? $"Selected GPU draw: {Format.Watts(power)}, " +
              (100.0 * power / rating).ToString("0", Inv) + $" % of the {WattsText(rating)} W adapter rating."
            : _gpuState switch
            {
                // Not read on purpose: "reports no power reading" would be wrong, and so would 0 W.
                GpuState.Resting => "Selected GPU draw: not read while nothing uses it.",
                GpuState.PoweredDown => "Selected GPU draw: not read; Windows has switched it off.",
                GpuState.Other => $"Selected GPU draw: {Format.NotAvailable} (not in the latest sample).",
                _ => $"Selected GPU draw: {Format.NotAvailable} (this GPU reports no power reading).",
            };
    }
}
