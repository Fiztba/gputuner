namespace GpuTuner.App.ViewModels;

/// <summary>
/// The CPU limits on the Limits page (docs/ARCHITECTURE.md, rule 22): rows under the GPU's, sent by
/// the same Apply after the GPU's apply ended well, and taken away by the same Put back. No
/// question and no trial.
/// </summary>
public sealed partial class TuningViewModel
{
    private CpuCapViewModel? _cpu;

    /// <summary>The CPU limits shown under the GPU rows; set once by the window.</summary>
    public CpuCapViewModel? Cpu
    {
        get => _cpu;
        set
        {
            if (ReferenceEquals(_cpu, value)) return;
            if (_cpu is not null) _cpu.Changed -= OnCpuChanged;
            _cpu = value;
            if (value is not null) value.Changed += OnCpuChanged;
            Raise(nameof(Cpu));
            OnCpuChanged();
        }
    }

    private bool CpuMoved => _cpu?.HasMoved == true;

    private bool CpuApplied => _cpu?.AnyApplied == true;

    private bool CpuCalling => _cpu?.IsCalling == true;

    private bool CpuHasRows => _cpu?.HasRows == true;

    /// <summary>True while a GPU slider was moved, another fan setting chosen or the V/F curve changed, and not yet sent.</summary>
    private bool GpuMoved => _sliderMoved || MovedLimits().Count > 0 || Fans.Moved || Clocks.Moved;

    /// <summary>The card shows while it has GPU rows, its one line, or CPU rows.</summary>
    public bool ShowsCard => ShowsLimitCard || CpuHasRows;

    /// <summary>Apply and Put back show while there are rows of either kind.</summary>
    public bool ShowsButtons => HasMainRows || CpuHasRows;

    /// <summary>Details "Limits that cannot be changed" opens for a GPU limit or the CPU's line.</summary>
    public bool HasReadOnlyDetails => HasDetailsRows || _cpu?.HasNotAvailableLine == true;

    /// <summary>Details "Last incident" opens for the GPU's newest incident or the processor's.</summary>
    public bool HasIncidentDetails => HasIncidentLine || _cpu?.HasIncidentLine == true;

    private void OnCpuChanged()
    {
        Raise(nameof(ShowsCard));
        Raise(nameof(ShowsButtons));
        Raise(nameof(HasReadOnlyDetails));
        Raise(nameof(HasIncidentDetails));
        RaiseEnabled();
    }

    /// <summary>
    /// The CPU's call after the GPU's: the moved limits, or with <paramref name="clear"/> every
    /// limit taken away. <paramref name="gpuLine"/> is the GPU's line when its call ran; when both
    /// ended well the CPU's outcome is one clause of it, else a sentence after it.
    /// </summary>
    private async Task CpuAsync(bool clear, string? gpuLine, bool gpuDone = true)
    {
        if (_cpu is not { } cpu) return;
        _calling = true;
        _raiseLine = null;
        if (gpuLine is null) _refusedForRights = false;
        RaiseOutcome();
        RaiseEnabled();
        try
        {
            var outcome = clear ? await cpu.ClearAsync() : await cpu.SendLimitsAsync();
            if (outcome is null) return;
            if (outcome.ForRights) _refusedForRights = true;
            Report(CpuCapViewModel.Join(gpuLine, outcome.Line, outcome.Done && gpuDone), isError: !outcome.Done || !gpuDone);
        }
        finally
        {
            _calling = false;
            RaiseEnabled();
            Pump();
        }
    }
}
