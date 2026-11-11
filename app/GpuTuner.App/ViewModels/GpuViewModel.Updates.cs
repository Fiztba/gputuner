using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class GpuViewModel
{
    public void ApplyBaseline(Baseline? baseline)
    {
        if (baseline is null)
        {
            BaselineUntrusted = false;
            Modifications = [];
            BaselineSummary =
                "Baseline: none recorded for this GPU yet. No value is treated as a factory value.";
            return;
        }

        Modifications = baseline.Modifications.Select(Format.Modification).ToList();
        BaselineUntrusted = !baseline.Trusted;
        BaselineSummary = baseline.Trusted
            ? "Baseline trusted: no external modifications were detected when it was recorded."
            : "Baseline NOT trusted. This machine does not appear to be at factory state, so the " +
              "defaults it reports are not treated as factory values.";
    }

    public void ApplyBaselineError(string message)
    {
        BaselineUntrusted = true;
        Modifications = [];
        BaselineSummary =
            "Baseline could not be read (" + message + "). Until it can, reported defaults are " +
            "not treated as factory values.";
    }

    /// <summary>Must be called on the UI thread. A null sample clears every tile to "n/a".</summary>
    public void ApplySample(TelemetrySample? s)
    {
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

        if (s?.Fans is null)
        {
            Fans.Value = Format.NotAvailable;
            Fans.Detail = string.Empty;
        }
        else if (s.Fans.Count == 0)
        {
            Fans.Value = "No fans reported";
            Fans.Detail = string.Empty;
        }
        else
        {
            Fans.Value = string.Join("  |  ", s.Fans.Select(f => Format.Rpm(f.SpeedRpm)));
            Fans.Detail = "duty " + string.Join("  |  ", s.Fans.Select(f => Format.Percent(f.DutyPercent)));
        }

        if (s?.Limiter is null)
        {
            Limiters.Value = Format.NotAvailable;
            Limiters.Detail = string.Empty;
        }
        else
        {
            Limiters.Value = s.Limiter.Reasons.Count == 0
                ? "No reasons reported"
                : string.Join(", ", s.Limiter.Reasons.Select(r => Format.Words(r.ToString())));
            Limiters.Detail = s.Limiter.RawMask is null
                ? string.Empty
                : "raw mask 0x" + s.Limiter.RawMask.Value.ToString("X", System.Globalization.CultureInfo.InvariantCulture);
        }

        GpuTempLimit = Format.Celsius(s?.TempLimitMc);
        SampleNote = s is null
            ? "No sample available."
            : s.Late ? "Latest sample arrived late; readings may be stale." : string.Empty;
    }
}
