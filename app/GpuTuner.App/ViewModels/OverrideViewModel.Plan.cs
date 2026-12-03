using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The plan the page shows, and the request it answers. A plan belongs to one GPU: it is kept
/// only while that GPU is the one the page shows, it is shown only for it, and a request to
/// write is built only from a plan whose GPU is the GPU it is sent for. Every place that sets
/// the plan goes through <see cref="KeepPlan"/>; every place that takes it away goes through
/// <see cref="ForgetPlan"/>, which also makes every answer asked for before it too late to be kept.
/// </summary>
public sealed partial class OverrideViewModel
{
    private OverridePlan? _plan;
    private OverrideRequest? _planRequest;

    /// <summary>Counts the times the plan was taken away: an answer asked for before the latest is not kept.</summary>
    private long _planGeneration;

    /// <summary>True when <paramref name="plan"/> is about <paramref name="gpu"/>.</summary>
    private static bool IsFor(OverridePlan plan, string? gpu) =>
        gpu is not null && string.Equals(plan.Gpu, gpu, StringComparison.Ordinal);

    /// <summary>Takes the plan away: the GPU or what was typed changed.</summary>
    private void ForgetPlan()
    {
        _plan = null;
        _planRequest = null;
        _planGeneration++;
    }

    /// <summary>
    /// Keeps <paramref name="plan"/>, the answer for <paramref name="gpu"/> to
    /// <paramref name="request"/>, as the page's plan, unless it is about another GPU, the page
    /// shows another GPU now, or the plan was taken away since it was asked for
    /// (<paramref name="generation"/>). Returns whether it was kept.
    /// </summary>
    private bool KeepPlan(string gpu, OverridePlan plan, OverrideRequest request, long generation)
    {
        if (generation != _planGeneration || !IsFor(plan, gpu) || !string.Equals(_gpu, gpu, StringComparison.Ordinal))
        {
            return false;
        }

        _plan = plan;
        _planRequest = request;
        return true;
    }
}
