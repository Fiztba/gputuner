using System.Text.Json.Nodes;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Fans page of the window against the fake service: built from the wire example; no page
/// without fans or with an older service; each mode chosen, applied and put back, with what is
/// sent; the target's ends; the profile's words; the guard's line; the asking every two
/// seconds; a refusal; a mode this window does not know. Every call goes to the fake service.
/// </summary>
public sealed class FansPageTests
{
    private static FansViewModel Fans(TuningSession s) => s.Card.Fans;

    /// <summary>Pushes a live sample of the first GPU with the GPU's temperature and each fan's RPM and duty.</summary>
    internal static Task PushSample(TuningSession s, long coreMc, params (long? Rpm, long? Duty)[] fans)
    {
        var message = FakeService.EventExample(Protocol.TelemetryEvent);
        var sample = message["data"]!["sample"]!;
        sample["core_temp_mc"] = coreMc;
        sample["fans"] = new JsonArray(fans.Select((f, i) => (JsonNode)new JsonObject
        {
            ["index"] = i,
            ["speed_rpm"] = f.Rpm,
            ["duty_percent"] = f.Duty,
        }).ToArray());
        return FakeService.PushAsync(s.Connection, message);
    }

    private static Task Choose(TuningSession s, FanMode mode) =>
        s.Ui.Run(() => Fans(s).Options.Single(o => o.Mode == mode).IsChecked = true);

    private static string SentValues(TuningSession s) => s.Tuning.Requests(Methods.Apply)[^1]["params"]!["values"]!.ToJsonString();

    /// <summary>Stages a setting of this app's on the fans, as an apply made elsewhere (another client, the command line).</summary>
    private static void FansApplied(TuningSession s, JsonObject setting) =>
        s.Tuning.ApplyElsewhere(new JsonObject { [FakeTuning.FansKey] = setting });

    [Fact]
    public async Task ThePageIsBuiltFromTheWireExample()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFansExample());
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.True(s.Window.HasFansPage);
            var fans = Fans(s);
            Assert.True(fans.IsShown);
            Assert.Equal(["Automatic", "Fixed", "Max", "Curve", "Target"], fans.Options.Select(o => o.Label));
            Assert.Equal([false, true, false, false, false], fans.Options.Select(o => o.IsChecked));
            Assert.Equal(FanMode.Fixed, fans.Chosen);
            Assert.True(fans.IsFixed);
            Assert.False(fans.IsTarget);
            Assert.False(fans.IsCurve);
            Assert.Equal((30d, 100d), (fans.RangeMin, fans.RangeMax));
            Assert.Equal(60d, fans.FixedPercent);
            Assert.Equal("60 %", fans.FixedText);
            // The service's commanded speed, not the telemetry's 68 %.
            Assert.Equal("60 %", fans.SpeedText);
            // The example's snapshot: fan 0 at 4200 RPM, fan 1 without a reading; 71.5 °C.
            Assert.Equal("4200 RPM", fans.RpmText);
            Assert.Equal("72 °C", fans.TempText);
            Assert.Equal("Applied · before automatic", fans.Caption);
            Assert.Equal((TuningViewModel.AppliedWord, StateKind.Fine), (fans.Word, fans.Kind));
            Assert.False(fans.GuardHolds);
            Assert.False(fans.HasNotGivenBack);
            Assert.False(fans.HasNote);
            Assert.True(fans.CanChoose);
            // Nothing is waiting: Apply on the page is off, Put back is on.
            Assert.False(s.Card.CanApplyPending);
            Assert.True(s.Card.CanPutBack);
            // The other pages are as they were: the fans are no row of the Limits page.
            Assert.DoesNotContain(s.Card.Limits, row => row.Id == ControlId.Fans);
        });
    }

    [Fact]
    public async Task ThereIsNoPageWithoutFans()
    {
        // The owner's laptop: the control is there and unavailable.
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeLimits();
            t.Tuning.ServeFans();
            t.Tuning.LimitControl(FakeTuning.FansKey, c =>
            {
                c["state"] = "unavailable";
                c["reason"] = "this GPU reports no fans of its own";
                c["min"] = null;
                c["max"] = null;
                c["step"] = null;
                c[FakeTuning.FansKey] = null;
            });
        });
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.False(s.Window.HasFansPage);
            Assert.False(Fans(s).IsShown);
            Assert.False(Fans(s).CanChange);
            Assert.DoesNotContain(s.Card.Limits, row => row.Id == ControlId.Fans);
            // Apply sends the temperature limit as before: nothing of the fans.
            Assert.True(s.Card.CanApply);
        });
        await s.ApplyAsync();
        Assert.Equal("{\"gpu_temp_limit_mc\":87000}", SentValues(s));
    }

    [Fact]
    public async Task ThereIsNoPageWithAnOlderService()
    {
        // An older service lists no control "fans" at all.
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeLimits());
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.False(s.Window.HasFansPage);
            Assert.False(Fans(s).IsShown);
            // A request for the page that is not there leaves the window where it was.
            s.Window.SelectedPage = MainViewModel.LimitsPageIndex;
            Assert.False(s.Card.IsPollingFans);
        });
    }

    [Fact]
    public async Task ThePageGoesWhenTheFansDoAndTheWindowShowsLimits()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans(), page: MainViewModel.FansPageIndex);
        await s.Settled();
        Assert.True(await s.Ui.Run(() => s.Window.HasFansPage));
        Assert.Equal(MainViewModel.FansPageIndex, await s.Ui.Run(() => s.Window.SelectedPage));
        s.Tuning.RemoveControl(FakeTuning.FansKey);
        await s.PushTuningEventAsync();
        await s.Ui.Until(() => !s.Window.HasFansPage, "the page went");
        Assert.Equal(MainViewModel.LimitsPageIndex, await s.Ui.Run(() => s.Window.SelectedPage));
    }

    public static TheoryData<FanMode, string, string> Modes() => new()
    {
        { FanMode.Automatic, "{\"fans\":{\"mode\":\"automatic\"}}", "Applied and read back: the fans are now automatic." },
        { FanMode.Fixed, "{\"fans\":{\"mode\":\"fixed\",\"percent\":75}}", "Applied and read back: the fans are now fixed at 75 %." },
        { FanMode.Max, "{\"fans\":{\"mode\":\"max\"}}", "Applied and read back: the fans are now at maximum." },
        {
            FanMode.Curve,
            "{\"fans\":{\"mode\":\"curve\",\"points\":[{\"temp_mc\":40000,\"percent\":30},{\"temp_mc\":55000,\"percent\":53}," +
            "{\"temp_mc\":70000,\"percent\":77},{\"temp_mc\":85000,\"percent\":100}]}}",
            "Applied and read back: the fans now follow a curve of 4 points."
        },
        {
            FanMode.Target, "{\"fans\":{\"mode\":\"target\",\"temp_mc\":70000,\"floor_percent\":30}}",
            "Applied and read back: the fans now hold a target of 70 °C."
        },
    };

    [Theory]
    [MemberData(nameof(Modes))]
    public async Task EachModeIsChosenAppliedAndPutBack(FanMode mode, string sent, string applied)
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeLimits();
            t.Tuning.ServeFans();
            // Automatic is what the fans hold at first; to choose it, something else is applied.
            if (mode == FanMode.Automatic) FansApplied(t, new JsonObject { ["mode"] = "fixed", ["percent"] = 50 });
        });
        await s.Settled();
        Assert.False(await s.Ui.Run(() => s.Card.CanApplyPending));

        await Choose(s, mode);
        if (mode == FanMode.Fixed) await s.Ui.Run(() => Fans(s).FixedPercent = 75);
        await s.Ui.Run(() =>
        {
            Assert.Equal(mode, Fans(s).Chosen);
            Assert.True(s.Card.CanApplyPending);
            Assert.True(s.Card.CanApply);
        });

        await s.ApplyAsync();
        // The fans alone: neither the temperature limit as it stands nor any other limit.
        Assert.Equal(sent, SentValues(s));
        await s.Ui.Run(() =>
        {
            Assert.Equal(applied, s.Card.Message);
            Assert.False(s.Card.MessageIsError);
            Assert.Equal(mode, Fans(s).Chosen);
            // The value from before this app's first change: automatic, also after the fixed speed staged first.
            Assert.Equal("Applied · before automatic", Fans(s).Caption);
            Assert.Equal(TuningViewModel.AppliedWord, Fans(s).Word);
            Assert.False(s.Card.CanApplyPending);
        });

        await s.PutBackAsync();
        Assert.Equal(1, s.Tuning.Count(Methods.Revert));
        await s.Ui.Run(() =>
        {
            Assert.Equal("Put back: the fans are automatic again, as they were before this app's first change.", s.Card.Message);
            Assert.Equal(FanMode.Automatic, Fans(s).Chosen);
            Assert.Equal(string.Empty, Fans(s).Caption);
            Assert.Equal(TuningViewModel.NotTunedWord, Fans(s).Word);
        });
    }

    [Fact]
    public async Task ChoosingTheModeTheFansRestOnAgainIsNoChange()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        await Choose(s, FanMode.Max);
        await s.Ui.Run(() => Assert.Equal("Now automatic", Fans(s).Caption));
        Assert.True(await s.Ui.Run(() => s.Card.CanApplyPending));
        await Choose(s, FanMode.Automatic);
        await s.Ui.Run(() =>
        {
            Assert.False(s.Card.CanApplyPending);
            Assert.Equal(string.Empty, Fans(s).Caption);
        });
    }

    [Fact]
    public async Task AFixedSpeedStartsAtTheSpeedTheFansHave()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        await PushSample(s, 64000, (1850, 45), (1870, 45));
        await s.Ui.Until(() => Fans(s).RpmText == "1850 · 1870 RPM", "the sample is shown");
        await s.Ui.Run(() =>
        {
            Assert.Equal("45 %", Fans(s).SpeedText);
            Assert.Equal("64 °C", Fans(s).TempText);
            Assert.Equal(64, Fans(s).Curve.GpuC);
        });
        await Choose(s, FanMode.Fixed);
        await s.Ui.Run(() => Assert.Equal("45 %", Fans(s).FixedText));
        // The target and its lowest speed start at 70 °C and the card's minimum.
        await Choose(s, FanMode.Target);
        await s.Ui.Run(() =>
        {
            Assert.Equal(("70 °C", "30 %"), (Fans(s).TargetText, Fans(s).FloorText));
            Assert.Equal((30d, 100d), (Fans(s).RangeMin, Fans(s).RangeMax));
        });
    }

    [Fact]
    public async Task ThePendingChangesOfBothPagesGoInOneApply()
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeLimits();
            t.Tuning.ServeFans();
        });
        await s.Settled();
        await s.MoveLimit(ControlId.PowerLimit, 120000);
        await Choose(s, FanMode.Max);
        await s.ApplyAsync();
        // The fans are a field of the values' own type, and so come first on the wire; the order means nothing.
        Assert.Equal("{\"fans\":{\"mode\":\"max\"},\"power_limit_mw\":120000}", SentValues(s));
        Assert.Equal(1, s.Tuning.Count(Methods.Apply));
        await s.Ui.Run(() => Assert.Equal(
            "Applied and read back: the power limit is now 120 W and the fans are now at maximum. " +
            "This is the first confirmed change of the power limit on this GPU and driver.",
            s.Card.Message));
    }

    [Fact]
    public async Task TheTargetsEndsFollowTheTemperatureLimit()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        await Choose(s, FanMode.Target);
        await s.Ui.Run(() =>
        {
            // The limit in force is 87 °C: 40 °C to 77 °C.
            Assert.Equal((40d, 77d), (Fans(s).TargetMin, Fans(s).TargetMax));
            Fans(s).TargetDegrees = 90;
            Assert.Equal("77 °C", Fans(s).TargetText);
            Fans(s).TargetDegrees = 10;
            Assert.Equal("40 °C", Fans(s).TargetText);
            Fans(s).TargetDegrees = 76;
        });

        // The limit is lowered to 80 °C (by this window or another): the end is 70 °C, and the
        // target chosen moves inside it.
        s.Tuning.ApplyElsewhere(80000);
        await s.PushTuningEventAsync();
        await s.Ui.Until(() => Fans(s).TargetMax == 70, "the end follows the limit");
        await s.Ui.Run(() =>
        {
            Assert.Equal(FanMode.Target, Fans(s).Chosen);
            Assert.Equal("70 °C", Fans(s).TargetText);
        });

        Assert.Equal(80, FansViewModel.TargetTop(null));
        Assert.Equal(40, FansViewModel.TargetTop(45000));
        Assert.Equal(77, FansViewModel.TargetTop(87000));
        Assert.Equal(77, FansViewModel.TargetTop(87900));
    }

    [Fact]
    public async Task ACurveIsEditedAndSent()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        await Choose(s, FanMode.Curve);
        await s.Ui.Run(() =>
        {
            var curve = Fans(s).Curve;
            Assert.True(curve.MayAct);
            curve.Selected = 1;
            curve.Press(System.Windows.Input.Key.PageUp);
            curve.Press(System.Windows.Input.Key.Right);
            Assert.Equal("56 °C, 58 %", curve.SelectedText);
            curve.Selected = 3;
            curve.Remove();
            Assert.Equal(3, curve.Count);
        });
        await s.ApplyAsync();
        Assert.Equal(
            "{\"fans\":{\"mode\":\"curve\",\"points\":[{\"temp_mc\":40000,\"percent\":30},{\"temp_mc\":56000,\"percent\":58}," +
            "{\"temp_mc\":70000,\"percent\":77}]}}",
            SentValues(s));
        // Applied, the curve is what the service holds, and a later look shows it so.
        await s.Ui.Run(() =>
        {
            Assert.Equal([(40L, 30L), (56L, 58L), (70L, 77L)], Fans(s).Curve.Values);
            Assert.Equal("Applied and read back: the fans now follow a curve of 3 points.", s.Card.Message);
        });
    }

    public static TheoryData<string, string> ProfileTexts() => new()
    {
        { "{\"mode\":\"target\",\"temp_mc\":70000,\"floor_percent\":30}", "Fans target 70 °C" },
        { "{\"mode\":\"fixed\",\"percent\":60}", "Fans fixed 60 %" },
        {
            "{\"mode\":\"curve\",\"points\":[{\"temp_mc\":40000,\"percent\":30},{\"temp_mc\":55000,\"percent\":50}," +
            "{\"temp_mc\":70000,\"percent\":80},{\"temp_mc\":85000,\"percent\":100}]}",
            "Fans curve, 4 points"
        },
        { "{\"mode\":\"max\"}", "Fans maximum" },
        { "{\"mode\":\"automatic\"}", "Fans automatic" },
        { "{\"mode\":\"turbo\",\"boost\":3}", "Values this window does not show" },
    };

    [Theory]
    [MemberData(nameof(ProfileTexts))]
    public void AProfilesTextNamesItsFanSetting(string setting, string text)
    {
        var values = System.Text.Json.JsonSerializer.Deserialize<TuningValues>("{\"fans\":" + setting + "}", JsonOptions.Wire);
        Assert.Equal(text, TuningViewModel.ShortProfileValues(values));
        var withPower = System.Text.Json.JsonSerializer.Deserialize<TuningValues>(
            "{\"power_limit_mw\":120000,\"fans\":" + setting + "}", JsonOptions.Wire);
        Assert.Equal(
            text.StartsWith("Fans", StringComparison.Ordinal) ? "Power 120 W · " + text : "Power 120 W",
            TuningViewModel.ShortProfileValues(withPower));
    }

    [Fact]
    public async Task AProfileSavedHoldsTheFanSettingChosen()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        await Choose(s, FanMode.Target);
        await s.Ui.Run(() => Fans(s).TargetDegrees = 65);
        await s.SaveProfileAsync("Quiet");
        var draft = s.Tuning.Requests(Methods.PutProfile)[^1]["params"]!["profile"]!;
        Assert.Equal(
            "{\"gpu_temp_limit_mc\":87000,\"fans\":{\"mode\":\"target\",\"temp_mc\":65000,\"floor_percent\":30}}",
            draft["values"]!.ToJsonString());
        var row = await s.Row("Quiet");
        Assert.Equal("GPU temperature limit 87 °C, fans target 65 °C", row.Values);
        await s.Ui.Run(() => Assert.Equal(
            "Temperature 87 °C · Fans target 65 °C", s.Card.Profiles.Single(r => r.Name == "Quiet").ShortValues));
    }

    [Fact]
    public async Task TheGuardsLineComesAndGoes()
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeFans();
            FansApplied(t, new JsonObject { ["mode"] = "fixed", ["percent"] = 60 });
        }, page: MainViewModel.FansPageIndex);
        await s.Settled();
        await s.Ui.Run(() => s.Card.FansDelay = _ => Task.Delay(20));
        // The loop began with the real two seconds' wait; the next ask is after it.
        Assert.False(await s.Ui.Run(() => Fans(s).GuardHolds));

        s.Tuning.FansPart(f =>
        {
            f["guard_holds"] = true;
            f["guard_times"] = 1;
            f["commanded_percent"] = 100;
        });
        await s.Ui.Until(() => Fans(s).GuardHolds, "the guard's line comes");
        await s.Ui.Run(() =>
        {
            Assert.Equal("At maximum: the GPU is near its temperature limit.", Fans(s).GuardLine);
            Assert.Equal("100 %", Fans(s).SpeedText);
            // An ask changes nothing else: the setting chosen stays as it was.
            Assert.Equal(FanMode.Fixed, Fans(s).Chosen);
            Assert.Equal("60 %", Fans(s).FixedText);
        });

        s.Tuning.FansPart(f =>
        {
            f["guard_holds"] = false;
            f["commanded_percent"] = 60;
        });
        await s.Ui.Until(() => !Fans(s).GuardHolds, "the guard's line goes");
        await s.Ui.Run(() => Assert.Equal("60 %", Fans(s).SpeedText));
    }

    [Fact]
    public async Task ThePageAsksEveryTwoSecondsOnlyWhileShownAndWatched()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        var waits = new List<TimeSpan>();
        await s.Ui.Run(() =>
        {
            Assert.Equal(TimeSpan.FromSeconds(2), s.Card.FansPollInterval);
            s.Card.FansDelay = wait =>
            {
                lock (waits) waits.Add(wait);
                return Task.Delay(20);
            };
        });

        int Asked() => s.Tuning.Count(Methods.GetControls);

        // Shown, with nothing of this app's applied (automatic): no asking.
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.FansPageIndex);
        await s.Ui.Run(() => Assert.False(s.Card.IsPollingFans));

        // A fixed speed applied: the asking begins, at two seconds.
        await Choose(s, FanMode.Fixed);
        await s.ApplyAsync();
        await s.Ui.Until(() => s.Card.IsPollingFans, "the asking begins");
        var before = Asked();
        await s.Ui.Until(() => Asked() >= before + 3, "the page asks again and again");
        lock (waits) Assert.All(waits, w => Assert.Equal(TimeSpan.FromSeconds(2), w));

        // Another page: it stops.
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.OverviewPageIndex);
        await s.Ui.Until(() => !s.Card.IsPollingFans, "the asking stops");
        var stopped = Asked();
        await Task.Delay(200);
        Assert.Equal(stopped, Asked());

        // Back on the page: it begins again; put back to automatic: it stops.
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.FansPageIndex);
        await s.Ui.Until(() => s.Card.IsPollingFans, "the asking begins again");
        await s.PutBackAsync();
        await s.Ui.Until(() => !s.Card.IsPollingFans, "the asking stops after the put back");
        stopped = Asked();
        await Task.Delay(200);
        Assert.Equal(stopped, Asked());
    }

    [Fact]
    public async Task ARefusalIsShownInTheServicesSentence()
    {
        await using var s = await TuningSession.StartAsync(t => t.Tuning.ServeFans());
        await s.Settled();
        await Choose(s, FanMode.Fixed);
        await s.Ui.Run(() => Fans(s).FixedPercent = 40);
        // The card's range has changed since the window read it.
        s.Tuning.LimitControl(FakeTuning.FansKey, c => c["min"] = 50);
        await s.ApplyAsync();
        await s.Ui.Run(() =>
        {
            Assert.Equal("Not applied. A fixed speed of 40 % is outside the 50 % to 100 % this GPU allows for its fans.", s.Card.OutcomeText);
            Assert.True(s.Card.OutcomeIsError);
            // The choice stays, inside the range the service now reports, to be applied again.
            Assert.Equal(FanMode.Fixed, Fans(s).Chosen);
            Assert.Equal((50d, "50 %"), (Fans(s).RangeMin, Fans(s).FixedText));
            Assert.True(s.Card.CanApplyPending);
        });
    }

    [Fact]
    public async Task AModeThisWindowDoesNotKnowBreaksNothing()
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeFansExample();
            t.Tuning.FansPart(f =>
            {
                f["setting"] = new JsonObject { ["mode"] = "turbo", ["boost"] = 3 };
                f["applied"] = new JsonObject { ["mode"] = "turbo", ["boost"] = 3 };
            });
            t.Tuning.State(state => state["applied"] = new JsonObject
            {
                [FakeTuning.FansKey] = new JsonObject { ["mode"] = "turbo", ["boost"] = 3 },
            });
        }, page: MainViewModel.FansPageIndex);
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.True(s.Window.HasFansPage);
            var fans = Fans(s);
            Assert.Null(fans.Chosen);
            Assert.All(fans.Options, o => Assert.False(o.IsChecked));
            Assert.False(fans.IsFixed || fans.IsTarget || fans.IsCurve);
            Assert.Equal("Applied · before automatic", fans.Caption);
            Assert.Equal(TuningViewModel.AppliedWord, fans.Word);
            // Not a setting the window knows to watch: no asking.
            Assert.False(s.Card.IsPollingFans);
            Assert.Equal("Applied by this app: values this window does not show, since " +
                         Format.LocalTime(1762790401) + ".", s.Card.AppliedLine);
        });

        // Any mode chosen is a change from it, and is sent as chosen.
        await Choose(s, FanMode.Max);
        await s.ApplyAsync();
        Assert.Equal("{\"fans\":{\"mode\":\"max\"}}", SentValues(s));
    }

    [Fact]
    public async Task ReadOnlyAndUnverifiedAreSaidInTheLimitsPagesWords()
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeFans();
            t.Tuning.LimitControl(FakeTuning.FansKey, c =>
            {
                c["state"] = "read_only";
                c["note"] = "this graphics driver offers no way to set the fans";
            });
        });
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.True(s.Window.HasFansPage);
            Assert.Equal("Read-only: this graphics driver offers no way to set the fans.", Fans(s).Note);
            Assert.False(Fans(s).CanChoose);
            Fans(s).Options.Single(o => o.Mode == FanMode.Max).IsChecked = true;
            Assert.Equal(FanMode.Automatic, Fans(s).Chosen);
            Assert.False(s.Card.CanApplyPending);
        });

        s.Tuning.LimitControl(FakeTuning.FansKey, c =>
        {
            c["state"] = "unverified";
            c["note"] = "not yet confirmed on this GPU model and driver: the first change is a test that is read back and can be put back";
        });
        await s.PushTuningEventAsync();
        await s.Ui.Until(() => Fans(s).CanChoose, "the fans may be changed");
        await s.Ui.Run(() => Assert.Equal(TuningViewModel.FirstChangeShort, Fans(s).Note));
        await Choose(s, FanMode.Max);
        await s.ApplyAsync();
        await s.Ui.Run(() => Assert.Equal(
            "Applied and read back: the fans are now at maximum. " + TuningViewModel.FirstConfirmed, s.Card.Message));
    }

    [Fact]
    public async Task FansNotGivenBackAreSaidInTheServicesSentence()
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeFans();
            t.Tuning.FansPart(f => f["not_given_back"] = "giving fan 0 back to the driver failed: the GPU is lost");
        });
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.True(Fans(s).HasNotGivenBack);
            Assert.Equal("Giving fan 0 back to the driver failed: the GPU is lost.", Fans(s).NotGivenBack);
        });
    }

    [Fact]
    public async Task AProfileOnTrialWithFansIsTheTrialOfBothPages()
    {
        await using var s = await TuningSession.StartAsync(t =>
        {
            t.Tuning.ServeFans();
            t.Tuning.AddProfile("Quiet", new JsonObject
            {
                [FakeTuning.FansKey] = new JsonObject { ["mode"] = "target", ["temp_mc"] = 70000, ["floor_percent"] = 30 },
            });
            t.Tuning.ApplyProfileElsewhere("Quiet");
        });
        await s.Settled();
        await s.Ui.Run(() =>
        {
            Assert.True(s.Card.HasTrial);
            Assert.Equal("Keep the profile Quiet?", s.Card.TrialTitle);
            Assert.Equal((TuningViewModel.OnTrialWord, StateKind.Attention), (Fans(s).Word, Fans(s).Kind));
            Assert.Equal(FanMode.Target, Fans(s).Chosen);
            Assert.Equal("70 °C", Fans(s).TargetText);
            Assert.Equal("Applied · before automatic", Fans(s).Caption);
        });
        await s.Ui.RunAsync(() => s.Card.KeepTrialAsync());
        Assert.Equal(1, s.Tuning.Count(Methods.Keep));
        await s.Ui.Run(() =>
        {
            Assert.False(s.Card.HasTrial);
            Assert.Equal(TuningViewModel.AppliedWord, Fans(s).Word);
        });
    }
}
