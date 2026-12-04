using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class GpuViewModel
{
    public void ApplyBaseline(Baseline? baseline)
    {
        if (baseline is null)
        {
            BaselineUntrusted = false;
            BaselineUnreadable = false;
            HasModifications = false;
            BaselineFindings = [];
            BaselineLine = BaselineNone;
            return;
        }

        BaselineUnreadable = false;
        var found = Findings(baseline.Modifications);
        HasModifications = (baseline.Modifications ?? []).Count > 0;
        BaselineUntrusted = !baseline.Trusted;
        // A trusted baseline's notes are worth knowing and do not make it untrusted.
        BaselineFindings = found.Count > 0 || !baseline.Trusted ? found : Findings(baseline.Notes);
        BaselineLine = !baseline.Trusted ? BaselineNotFactory
            : HasModifications ? BaselineChanged
            : BaselineFactory;
    }

    /// <summary>
    /// What the service found, one line each, as it worded it: the first letter raised, a
    /// stop at the end. A finding without words is left out.
    /// </summary>
    internal static IReadOnlyList<string> Findings(IReadOnlyList<ExternalModification>? found) =>
        (found ?? [])
            .Where(f => f is not null && !string.IsNullOrWhiteSpace(f.Description))
            .Select(f => Format.Sentence(f.Description))
            .ToList();

    /// <summary>The baseline failed to load: unknown, which is not the same as "not factory state".</summary>
    public void ApplyBaselineError(string message)
    {
        BaselineUntrusted = false;
        BaselineUnreadable = true;
        HasModifications = false;
        BaselineFindings = string.IsNullOrWhiteSpace(message) ? [] : [Format.Sentence(message)];
        BaselineLine = BaselineNotRead;
    }

    /// <summary>
    /// Must be called on the UI thread. A null sample clears every tile to "n/a". A sample that is
    /// not awake has no readings: every tile is cleared as well, so that no number from before
    /// stays, and the page says why in their place (<see cref="StateText"/>).
    /// </summary>
    public void ApplySample(TelemetrySample? sample)
    {
        IsStale = false;
        LatestSample = sample;
        State = sample?.State ?? GpuState.Awake;
        KeptAwakeText = sample is { State: GpuState.Awake } ? KeptAwakeTextOf(sample.KeptAwakeBy) : string.Empty;
        // The contract says such a sample has none; a reading it carried all the same is not shown.
        var s = sample is { State: GpuState.Awake } ? sample : null;
        PowerMw = s?.PowerMw;
        Power.Value = Format.Watts(s?.PowerMw);
        Power.Detail = "limit " + Format.Watts(s?.PowerLimitMw);
        CoreTemp.Value = Format.Celsius(s?.CoreTempMc);
        HotspotTemp.Value = Format.Celsius(s?.HotspotTempMc);
        MemoryTemp.Value = Format.Celsius(s?.MemoryTempMc);
        Clocks.Value = Format.Megahertz(s?.CoreClockKhz);
        Clocks.Detail = "memory " + Format.Megahertz(s?.MemoryClockKhz);
        Voltage.Value = Format.Volts(s?.CoreVoltageUv);
        Utilisation.Value = Format.Percent(s?.GpuUtilPercent);
        Utilisation.Detail =
            $"memory {Format.Percent(s?.MemoryUtilPercent)}, encode {Format.Percent(s?.EncoderUtilPercent)}, " +
            $"decode {Format.Percent(s?.DecoderUtilPercent)}";
        MemoryUse.Value = Format.Mebibytes(s?.MemoryUsedBytes);
        MemoryUse.Detail = "of " + Format.Mebibytes(s?.MemoryTotalBytes);

        // A fan entry that came as null is no fan: it is left out, and costs nothing else.
        var fans = s?.Fans?.Where(f => f is not null).ToList();
        if (fans is null)
        {
            Fans.Value = Format.NotAvailable;
            Fans.Detail = string.Empty;
        }
        else if (fans.Count == 0)
        {
            Fans.Value = "No fans reported";
            Fans.Detail = string.Empty;
        }
        else
        {
            Fans.Value = string.Join("  |  ", fans.Select(f => Format.Rpm(f.SpeedRpm)));
            Fans.Detail = "duty " + string.Join("  |  ", fans.Select(f => Format.Percent(f.DutyPercent)));
        }

        if (s?.Limiter is null)
        {
            Limiters.Value = Format.NotAvailable;
            Limiters.Detail = string.Empty;
        }
        else
        {
            Limiters.Value = s.Limiter.Reasons is not { Count: > 0 } reasons
                ? "No reasons reported"
                : string.Join(", ", reasons.Select(Format.Limiter));
            Limiters.Detail = s.Limiter.RawMask is null
                ? string.Empty
                : "raw mask 0x" + s.Limiter.RawMask.Value.ToString("X", System.Globalization.CultureInfo.InvariantCulture);
        }

        TempLimitMc = s?.TempLimitMc;
        // Overview rounds the sample's numbers itself; it hears of each new one here.
        Raise(nameof(LatestSample));
        SampleNote = sample is null
            ? "No sample available."
            : s is null ? string.Empty
            : s.Late ? "Latest sample arrived late; readings may be stale." : string.Empty;
    }
}
