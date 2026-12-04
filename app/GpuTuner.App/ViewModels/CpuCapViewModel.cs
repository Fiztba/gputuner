using System.Collections.ObjectModel;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The CPU limits on the Limits page (docs/ARCHITECTURE.md, rule 22): one row per group of cores,
/// from one <c>get_cpu_cap</c> answer or <c>cpu_cap</c> event, and the two calls that change them,
/// <c>set_cpu_cap</c> in its <c>limits</c> form and <c>clear_cpu_cap</c>. The Limits page's Apply
/// and Put back make those calls through <see cref="TuningViewModel"/>, after the GPU's. It reads
/// when the connection comes up and follows every event. Every member must be used on the UI thread.
/// </summary>
/// <remarks>The calls are in CpuCapViewModel.Calls.cs, the words in CpuCapViewModel.Text.cs.</remarks>
public sealed partial class CpuCapViewModel : ObservableObject
{
    private CpuCapState? _state;
    private bool _older;
    private string? _problem;
    private bool _mayAct;

    /// <summary>One row per group of cores, in the service's order. Rows stay the same objects while their group is listed.</summary>
    public ObservableCollection<CpuLimitRowViewModel> Rows { get; } = [];

    /// <summary>Told after every move of a row and every new state, so that Apply and Put back follow.</summary>
    internal event Action? Changed;

    /// <summary>True while the page shows the caption "Processor" and the rows.</summary>
    public bool HasRows => Rows.Count > 0;

    /// <summary>True while a row was moved and is not yet sent.</summary>
    internal bool HasMoved => Rows.Any(row => row.Moved);

    /// <summary>True while the service holds a limit of the user's on any group: Put back takes it away.</summary>
    internal bool AnyApplied => !_older && _state?.Groups is { } groups && groups.Any(g => g?.LimitMhz is not null);

    /// <summary>True while a call of the CPU limits is on its way.</summary>
    internal bool IsCalling { get; private set; }

    /// <summary>
    /// The line under Details "Limits that cannot be changed" when there are no rows: no groups,
    /// the service's reason, an older service, or a read that failed. Empty with rows, and before
    /// anything was read.
    /// </summary>
    public string NotAvailableLine
    {
        get
        {
            if (HasRows) return string.Empty;
            if (_older) return OlderService;
            if (_state is { } state)
            {
                if (state.IsFromOlderService) return OlderService;
                if (state.Status == CpuCapStatus.Unavailable || !string.IsNullOrWhiteSpace(state.Reason))
                {
                    return Prefix + Format.WithStop(state.Reason ?? NoGroupsWords);
                }

                return Prefix + Format.WithStop(NoGroupsWords);
            }

            return _problem ?? string.Empty;
        }
    }

    public bool HasNotAvailableLine => NotAvailableLine.Length > 0;

    /// <summary>Under Details "What is applied" while a limit is applied.</summary>
    public string KeptLine => AnyApplied ? Kept : string.Empty;

    public bool HasKeptLine => KeptLine.Length > 0;

    /// <summary>The newest incident to the limits, in one line with its time, for Details; empty without one.</summary>
    public string IncidentLine => _older || _state?.LastIncident is not { } incident ? string.Empty : IncidentWords(incident);

    public bool HasIncidentLine => IncidentLine.Length > 0;

    /// <summary>The plan could not be put back: the processor stays limited. One short line on the main level.</summary>
    public string WarningLine =>
        !_older && _state?.LastIncident is { Kind: CpuCapIncidentKind.PutBackFailed } ? PutBackFailed : string.Empty;

    public bool HasWarning => WarningLine.Length > 0;

    /// <summary>The state shown, for tests and the budget page; null when none is.</summary>
    internal CpuCapState? State => _older ? null : _state;

    /// <summary>The name of a group in the middle of a sentence ("efficiency cores"), by class; null for a class not listed.</summary>
    internal string? LowerNameOf(int cls) => Rows.FirstOrDefault(row => row.Class == cls)?.LowerName
        ?? (_state?.Groups?.FirstOrDefault(g => g?.Class == cls) is { } group
            ? CpuLimitRowViewModel.NameOf(group.Kind, group.Class).ToLowerInvariant()
            : null);

    /// <summary>A <c>cpu_cap</c> event: its state replaces what is shown. A moved row keeps its position.</summary>
    internal void OnCpuCapEvent(CpuCapState? state)
    {
        if (state is null) return;
        _events++;
        Show(state);
    }

    /// <summary>Whether the page is idle and connected, so that the rows may be moved.</summary>
    internal void Allow(bool mayAct)
    {
        _mayAct = mayAct;
        foreach (var row in Rows) row.Allow(mayAct && _client is not null && !IsCalling);
    }

    /// <summary>Puts <paramref name="state"/> in place: the rows follow its groups, in its order.</summary>
    private void Show(CpuCapState state)
    {
        _state = state;
        _problem = null;
        var groups = state.Status == CpuCapStatus.Unavailable || state.IsFromOlderService
            ? []
            : state.Groups!.Where(g => g is not null).GroupBy(g => g.Class).Select(g => g.First()).ToList();
        for (var i = Rows.Count - 1; i >= 0; i--)
        {
            if (groups.All(g => g.Class != Rows[i].Class)) Rows.RemoveAt(i);
        }

        for (var i = 0; i < groups.Count; i++)
        {
            var group = groups[i];
            var at = Rows.ToList().FindIndex(row => row.Class == group.Class);
            if (at < 0)
            {
                Rows.Insert(i, new CpuLimitRowViewModel(group, state.FloorMhz, state.StepMhz, OnMoved));
            }
            else
            {
                if (at != i) Rows.Move(at, i);
                Rows[i].Show(group, state.FloorMhz, state.StepMhz);
            }
        }

        Allow(_mayAct);
        Render();
    }

    private void OnMoved() => Changed?.Invoke();

    /// <summary>Shows everything again: every property is worked out from the state kept.</summary>
    private void Render()
    {
        Raise(string.Empty);
        Changed?.Invoke();
    }
}
