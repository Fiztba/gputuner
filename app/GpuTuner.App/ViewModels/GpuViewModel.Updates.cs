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
            Modifications = [];
            BaselineSummary =
                "Baseline: none recorded for this GPU yet. No value is treated as a factory value.";
            return;
        }

        BaselineUnreadable = false;
        Modifications = (baseline.Modifications ?? []).Select(Format.Modification).ToList();
        BaselineUntrusted = !baseline.Trusted;
        BaselineSummary = !baseline.Trusted
            ? "Baseline NOT trusted. This machine does not appear to be at factory state, so the " +
              "defaults it reports are not treated as factory values." +
              (HasModifications ? string.Empty : " The service did not itemise what it found.")
            : HasModifications
                ? "Baseline marked trusted by the service, but it lists the modifications below."
                : TrustedSummary(baseline.Notes);
    }

    /// <summary>
    /// The line for a trusted baseline. Notes are added as the service worded them: they are
    /// worth knowing and do not make the baseline untrusted.
    /// </summary>
    internal static string TrustedSummary(IReadOnlyList<ExternalModification>? notes)
    {
        const string trusted =
            "Baseline trusted: no external modifications were detected when it was recorded.";
        var sentences = (notes ?? [])
            .Where(note => note is not null && !string.IsNullOrWhiteSpace(note.Description))
            .Select(note => Format.WithStop(note.Description))
            .ToList();
        return sentences.Count == 0 ? trusted : trusted + " Noted: " + string.Join(" ", sentences);
    }

    /// <summary>The baseline failed to load: unknown, which is not the same as "not factory state".</summary>
    public void ApplyBaselineError(string message)
    {
        BaselineUntrusted = false;
        BaselineUnreadable = true;
        Modifications = [];
        BaselineSummary =
            "Baseline could not be read (" + message + "). Until it can, reported defaults are " +
            "not treated as factory values.";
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
        SampleNote = sample is null
            ? "No sample available."
            : s is null ? string.Empty
            : s.Late ? "Latest sample arrived late; readings may be stale." : string.Empty;
    }
}
