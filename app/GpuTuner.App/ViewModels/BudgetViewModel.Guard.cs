using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The page's part "Drain guard": what the guard is doing, the limit it learned with the one
/// button that forgets it, the newest sag and the newest proof not learned from. Every line is
/// the state's own; the page never forgets a learned limit but through "Forget what was
/// learned" and its question.
/// </summary>
public sealed partial class BudgetViewModel
{
    private (string Text, bool IsError) _guardMessage = (string.Empty, false);

    private GuardState? Guard => HasStateShown ? _state!.Guard : null;

    /// <summary>True when the service gives the guard: an older one does not, and the part is not shown.</summary>
    public bool HasGuard => Guard is not null;

    /// <summary>True when the guard's state is one this window knows: only then is more than its status said.</summary>
    private bool GuardKnown => Guard is { Status: not GuardStatus.Other };

    public string GuardHeadingText => GuardHeading;

    public string GuardStatusLine => HasGuard ? GuardStatusOf(_state!) : string.Empty;

    public bool GuardStatusIsCaution => IsGuardCaution(Guard?.Status);

    public bool ShowGuardDetail => GuardKnown;

    /// <summary>The learned limit's lines, or that nothing was learned.</summary>
    public IReadOnlyList<string> LearnedLines => GuardKnown ? LearnedLinesOf(_state!) : [];

    public bool HasLearned => GuardKnown && Guard!.Learned is not null;

    public string ForgetText => ForgetLabel;

    /// <summary>Under the rating's box while a learned limit stands: what saving another rating does to it.</summary>
    public string RatingForgetsNote => HasStateShown ? RatingForgetsOf(_state!) : string.Empty;

    /// <summary>True while that note has something to say.</summary>
    public bool HasRatingForgetsNote => RatingForgetsNote.Length > 0;

    /// <summary>True while "Forget what was learned" may be pressed.</summary>
    public bool CanForget => CanCall && HasLearned;

    public string GuardMessage => _guardMessage.Text;

    public bool GuardMessageIsError => _guardMessage.IsError;

    public bool HasGuardMessage => _guardMessage.Text.Length > 0;

    public IReadOnlyList<string> SagLines => GuardKnown && Guard!.LastSag is { } sag ? SagLinesOf(sag) : [];

    public bool HasSag => SagLines.Count > 0;

    public string SagNoteText => SagTeaches;

    /// <summary>
    /// The newest setting aside the safeguard made for the battery, in one sentence; empty when
    /// there was none since the service started, and from an older service.
    /// </summary>
    public string BatteryAsideLine => GuardKnown && Guard!.BatteryAside is { } aside ? BatteryAsideOf(aside) : string.Empty;

    public bool HasBatteryAside => BatteryAsideLine.Length > 0;

    /// <summary>True while the limit set aside may still be in place: its put-back keeps failing.</summary>
    public bool BatteryAsideIsCaution => GuardKnown && Guard!.BatteryAside is { PutBack: false };

    public IReadOnlyList<string> NotLearnedLines =>
        GuardKnown && Guard!.NotLearned is { } proof ? NotLearnedLinesOf(proof) : [];

    public bool HasNotLearned => NotLearnedLines.Count > 0;

    /// <summary>
    /// "Forget what was learned": asks once, in the state's figures, and sends
    /// <c>forget_learned_limit</c> only after "Forget". Nothing else on the page forgets it.
    /// Never throws.
    /// </summary>
    public Task ForgetAsync()
    {
        if (!CanForget || _state?.Guard?.Learned is not { } learned) return Task.CompletedTask;
        if (!Asked(ForgetQuestion(_state)))
        {
            Report(Part.Guard, "Not forgotten. " + Declined, isError: false);
            Render();
            return Task.CompletedTask;
        }

        // The question may have stood open a while: it must still be the limit it named.
        if (!CanForget || _state?.Guard?.Learned != learned)
        {
            if (HasStateShown) Report(Part.Guard, "Not forgotten: what was learned changed while the question was open. " + Declined, isError: false);
            Render();
            return Task.CompletedTask;
        }

        return Start(new PageCall(
            Methods.ForgetLearnedLimit, Part.Guard, "Not forgotten: ", "the learned limit was forgotten",
            (service, ct) => service.ForgetLearnedLimitAsync(ct),
            ForgottenOf));
    }
}
