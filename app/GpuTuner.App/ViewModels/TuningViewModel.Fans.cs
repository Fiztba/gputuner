using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The fans of the selected GPU, for the Fans page (<see cref="FansViewModel"/>). The fan setting
/// is one more value of the GPU's tuning: the page's pending setting goes out with Apply in the
/// same apply as the Limits page's moved sliders (<see cref="Sending"/>, <see cref="FansSending"/>),
/// Put back, the trial, Keep and the profiles are the card's own, and the page rests again
/// wherever the sliders do. While the page is shown and the service runs a setting of this
/// app's that it watches (fixed, curve, target), the card asks <c>get_controls</c> every
/// <see cref="FansPollInterval"/> for the speed and the guard: no event carries them.
/// </summary>
public sealed partial class TuningViewModel
{
    private readonly Dictionary<string, TelemetrySample?> _samples = new(StringComparer.Ordinal);
    private FansViewModel? _fans;
    private bool _fansShown;
    private bool _pollLoop;
    private bool _polling;

    /// <summary>The Fans page's own part.</summary>
    public FansViewModel Fans => _fans ??= new FansViewModel(OnLimitMoved);

    /// <summary>True while the selected GPU has a Fans page.</summary>
    public bool HasFans => Fans.IsShown;

    /// <summary>How often the shown page asks for the fans while the service runs a setting it watches. Tests give their own.</summary>
    internal TimeSpan FansPollInterval { get; set; } = TimeSpan.FromSeconds(2);

    /// <summary>The wait between two asks. Tests give their own.</summary>
    internal Func<TimeSpan, Task> FansDelay { get; set; } = Task.Delay;

    /// <summary>The asking loop, while it runs; completed otherwise. For tests to wait on.</summary>
    internal Task FansPolling { get; private set; } = Task.CompletedTask;

    /// <summary>True while the loop that asks for the fans runs. For tests.</summary>
    internal bool IsPollingFans => _pollLoop;

    /// <summary>
    /// Apply on the Fans page: <see cref="CanApply"/>, and only while a change is waiting, on
    /// either page. With nothing waiting, the Limits page's Apply sends the temperature limit as
    /// it stands; from the Fans page that would be a change nobody asked for there.
    /// </summary>
    public bool CanApplyPending => CanApply && (GpuMoved || CpuMoved);

    /// <summary>The fan setting Apply sends: the page's pending one; null while the fans were not changed.</summary>
    private FanSetting? FansSending() => Fans.Moved ? Fans.Pending : null;

    /// <summary>The window shows the Fans page, or another: the asking follows.</summary>
    internal void SetFansShown(bool shown)
    {
        _fansShown = shown;
        StartFansPoll();
    }

    /// <summary>A GPU's latest live sample: the Fans page's speed, RPM and temperature, and the marks on both curves.</summary>
    internal void ObserveSample(string gpu, TelemetrySample? sample)
    {
        _samples[gpu] = sample;
        if (!string.Equals(gpu, _gpu, StringComparison.Ordinal)) return;
        Fans.ShowSample(sample);
        Clocks.Observe(sample);
    }

    /// <summary>Shows the selected GPU's fans, whole. Makes no call.</summary>
    private void RenderFans(TuningLoad? load)
    {
        var control = load?.Kind == TuningLoadKind.Loaded ? load.Fans : null;
        var sample = _gpu is { } gpu && _samples.TryGetValue(gpu, out var s) ? s : null;
        // The temperature limit in force: the control's value, else the live sample's.
        var limit = (load?.Kind == TuningLoadKind.Loaded ? load.TempLimit?.Current : null) ?? sample?.TempLimitMc;
        var shownBefore = Fans.IsShown;
        Fans.Show(control, load, limit, HasTrial);
        Fans.ShowSample(sample);
        if (shownBefore != Fans.IsShown) Raise(nameof(HasFans));
        StartFansPoll();
    }

    private bool FansPollWanted => _fansShown && _client is not null && _gpu is not null && Fans.Watched;

    private void StartFansPoll()
    {
        if (_pollLoop || !FansPollWanted) return;
        _pollLoop = true;
        FansPolling = PollFansAsync();
    }

    /// <summary>
    /// Asks for the fans every <see cref="FansPollInterval"/> while that is wanted. An ask is
    /// skipped while another read or a call of the card's is out, so that one place asks at a
    /// time; the card's own reads wait for an ask that is out.
    /// </summary>
    private async Task PollFansAsync()
    {
        try
        {
            while (FansPollWanted)
            {
                await FansDelay(FansPollInterval);
                if (!FansPollWanted) break;
                if (_calling || _reading || _client is not { } client || _gpu is not { } gpu) continue;
                await PollFansOnceAsync(client, gpu);
            }
        }
        // Deliberately broad: nobody awaits this loop, and an ask that fails costs only its line.
        catch (Exception)
        {
        }
        finally
        {
            _pollLoop = false;
        }
    }

    /// <summary>
    /// One ask: <c>get_controls</c>, and the fans' part put in place of the one the card holds.
    /// The rest of the answer is not shown from here: a change of what is applied comes with its
    /// own event, and a fans' part whose applied setting changed has the GPU read again whole.
    /// Nothing else on the card changes, the line under the buttons included.
    /// </summary>
    private async Task PollFansOnceAsync(ServiceClient client, string gpu)
    {
        GetControlsResult controls;
        _polling = true;
        try
        {
            controls = await MainViewModel.WithTimeoutAsync(
                t => client.GetControlsAsync(gpu, t), Methods.GetControls, CallTimeout, CancellationToken.None);
        }
        // Deliberately broad: a missed ask is followed by the next; a lost connection is found by
        // the window's own watch.
        catch (Exception)
        {
            return;
        }
        finally
        {
            _polling = false;
            Pump();
        }

        // A call or a read that began meanwhile reads the fans itself, and is newer.
        if (!ReferenceEquals(_client, client) || _calling || _reading
            || !string.Equals(gpu, _gpu, StringComparison.Ordinal)
            || !string.Equals(controls.Gpu, gpu, StringComparison.Ordinal)
            || !_loads.TryGetValue(gpu, out var load) || load.Kind != TuningLoadKind.Loaded)
        {
            return;
        }

        var fans = (controls.Controls ?? []).FirstOrDefault(c => c is { Id: ControlId.Fans });
        if (fans?.Fans is null || fans.State != load.Fans?.State
            || !Equals(fans.Fans.Applied, load.Fans?.Fans?.Applied))
        {
            // The page may go, or what is applied changed: the GPU is read again whole.
            _stale.Add(gpu);
            Pump();
            return;
        }

        _loads[gpu] = load with { Fans = fans };
        RenderFans(_loads[gpu]);
    }
}
