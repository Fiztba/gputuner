using System.Text.RegularExpressions;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The parts of the Tuning card that need no service: which values the slider offers, and the
/// sentences the card makes from what the service reports.
/// </summary>
public sealed class TuningTextTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static ControlInfo Control(
        long? min = 75000, long? max = 87000, long? step = 1000, long? current = 87000, long? applied = null,
        CapabilityState state = CapabilityState.Available, string unit = ControlUnits.MillidegreesC,
        string? note = null) =>
        new(ControlId.GpuTempLimit, state, unit, min, max, step, current, applied, ReduceOnly: true, note);

    private static TuningState State(
        TuningStatus status = TuningStatus.None, TuningValues? applied = null, TuningValues? before = null,
        long? appliedAt = null, TuningIncident? incident = null) =>
        new(Gpu, status, applied, before, appliedAt, status == TuningStatus.None ? null : TuningSource.Manual, incident);

    private static TuningValues Limit(long mc) => new() { GpuTempLimitMc = mc };

    /// <summary>Values of a newer service that this window does not know (the memory clock offset is known since P60).</summary>
    private static TuningValues OtherValues(long? limitMc = null) =>
        System.Text.Json.JsonSerializer.Deserialize<TuningValues>(
            limitMc is null
                ? "{\"fan_speed_percent\":60}"
                : "{\"gpu_temp_limit_mc\":" + limitMc + ",\"fan_speed_percent\":60}",
            JsonOptions.Wire)!;

    private static TuningValues Offset(long khz) =>
        System.Text.Json.JsonSerializer.Deserialize<TuningValues>("{\"mem_clock_offset_khz\":" + khz + "}", JsonOptions.Wire)!;

    /// <summary>A card that shows <paramref name="load"/> for the selected GPU, with no connection.</summary>
    private static TuningViewModel Card(TuningLoad load)
    {
        var card = new TuningViewModel();
        card.ShowSession(new Dictionary<string, TuningLoad> { [Gpu] = load });
        card.SetGpu(Gpu);
        return card;
    }

    [Theory]
    [InlineData(75000, 87000, 1000, 75000, 87000, 1000)]   // the development laptop
    [InlineData(74500, 87900, 1000, 75000, 87000, 1000)]   // ends that are not whole degrees move inward
    [InlineData(75000, 87000, 500, 75000, 87000, 1000)]    // half-degree steps: whole degrees only
    [InlineData(75000, 87000, 2000, 76000, 86000, 2000)]   // two-degree steps: whole steps only
    [InlineData(75000, 87000, 1500, 75000, 87000, 3000)]   // every second step is a whole degree
    [InlineData(80000, 80000, 1000, 80000, 80000, 1000)]   // one value
    [InlineData(-5000, 5000, 1000, -5000, 5000, 1000)]
    public void TheSliderOffersWholeDegreesThatAreWholeSteps(
        long min, long max, long step, long lowest, long highest, long stride)
    {
        var range = TempLimitRange.From(Control(min, max, step));

        Assert.Equal(new TempLimitRange(lowest, highest, stride), range);
        Assert.Equal(lowest / 1000.0, range!.Value.MinDegrees);
        Assert.Equal(highest / 1000.0, range.Value.MaxDegrees);
        Assert.Equal(stride / 1000.0, range.Value.StepDegrees);
    }

    [Fact]
    public void WithoutAUsableRangeNothingIsOffered()
    {
        Assert.Null(TempLimitRange.From(null));
        Assert.Null(TempLimitRange.From(Control(min: null)));
        Assert.Null(TempLimitRange.From(Control(max: null)));
        Assert.Null(TempLimitRange.From(Control(step: null)));
        Assert.Null(TempLimitRange.From(Control(step: 0)));
        Assert.Null(TempLimitRange.From(Control(step: -1000)));
        Assert.Null(TempLimitRange.From(Control(min: 87000, max: 75000)));
        Assert.Null(TempLimitRange.From(Control(min: 80100, max: 80900)));          // no whole degree inside
        Assert.Null(TempLimitRange.From(Control(unit: ControlUnits.Milliwatts)));   // not a temperature
        Assert.Null(TempLimitRange.From(Control(unit: "kelvin")));
        Assert.Null(TempLimitRange.From(Control(step: long.MaxValue)));             // would overflow
        // The widest ends there are do not overflow either.
        Assert.NotNull(TempLimitRange.From(Control(min: long.MinValue, max: long.MaxValue)));
    }

    [Fact]
    public void AValueIsMovedToTheNearestOfferedOneAndNeverOutsideTheRange()
    {
        var range = TempLimitRange.From(Control())!.Value;
        Assert.Equal(80000, range.Snap(80000));
        Assert.Equal(80000, range.Snap(80499));
        Assert.Equal(81000, range.Snap(80500));
        Assert.Equal(75000, range.Snap(10000));
        Assert.Equal(87000, range.Snap(88000));   // never above the machine's own value
        Assert.Equal(87000, range.Snap(long.MaxValue));
        Assert.Equal(75000, range.Snap(long.MinValue));
        Assert.Equal(80000, range.SnapDegrees(80.4));
        Assert.Equal(87000, range.SnapDegrees(double.PositiveInfinity));
        Assert.Equal(75000, range.SnapDegrees(double.NegativeInfinity));
        Assert.Equal(87000, range.SnapDegrees(double.NaN));

        var coarse = TempLimitRange.From(Control(step: 2000))!.Value;
        Assert.Equal(86000, coarse.Snap(87000));
        Assert.Equal(78000, coarse.Snap(77000));  // halfway goes up
        Assert.Equal(76000, coarse.Snap(76999));

        var wide = TempLimitRange.From(Control(min: long.MinValue, max: long.MaxValue))!.Value;
        Assert.Equal(0, wide.Snap(499));
        Assert.Equal(wide.MaxMc, wide.Snap(long.MaxValue));
    }

    [Fact]
    public void SetTemperaturesAreShownInWholeDegreesWhereTheyAreWhole()
    {
        Assert.Equal("87 °C", Format.Degrees(87000));
        Assert.Equal("87.5 °C", Format.Degrees(87500));
        Assert.Equal("-5 °C", Format.Degrees(-5000));
        Assert.Equal("0 °C", Format.Degrees(0));
        Assert.Equal("n/a", Format.Degrees(null));       // unknown is never shown as zero
    }

    [Fact]
    public void AServiceMessageBecomesASentence()
    {
        Assert.Equal("The driver was reset.", Format.Sentence("the driver was reset"));
        Assert.Equal("The driver was reset.", Format.Sentence("  the driver was reset.  "));
        Assert.Equal("90.0 C is outside the range.", Format.Sentence("90.0 C is outside the range"));
        Assert.Equal("Is it?", Format.Sentence("is it?"));
        Assert.Equal("The service gave no reason.", Format.Sentence(null));
        Assert.Equal("The service gave no reason.", Format.Sentence("   "));
        Assert.Equal("the driver was reset.", Format.WithStop("the driver was reset"));
        Assert.Equal("the service gave no reason.", Format.WithStop(""));
    }

    [Fact]
    public void AMomentIsShownInLocalTimeAndAnImpossibleOneAsNotAvailable()
    {
        var shown = Format.LocalTime(1762790401);
        Assert.Matches(new Regex(@"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$"), shown);
        Assert.Equal(
            DateTimeOffset.FromUnixTimeSeconds(1762790401).ToLocalTime().ToString(
                "yyyy-MM-dd HH:mm", System.Globalization.CultureInfo.InvariantCulture),
            shown);
        Assert.Equal("n/a", Format.LocalTime(null));
        Assert.Equal("n/a", Format.LocalTime(long.MaxValue));
        Assert.Equal("n/a", Format.LocalTime(long.MinValue));
    }

    [Fact]
    public void TheResultLinesSayWhatTheServiceDid()
    {
        var applied = State(TuningStatus.Applied, Limit(80000), Limit(87000), 1762790401);
        Assert.Equal(
            "Applied and read back: the GPU temperature limit is now 80 °C.",
            TuningViewModel.AppliedMessage(new ApplyResult(applied, [])));
        Assert.Equal(
            "Applied and read back: the GPU temperature limit is now 80 °C. " +
            "This is the first confirmed change on this GPU and driver.",
            TuningViewModel.AppliedMessage(new ApplyResult(applied, [ControlId.GpuTempLimit])));
        // Another control confirmed for the first time is not this card's to announce.
        Assert.Equal(
            "Applied and read back: the GPU temperature limit is now 80 °C.",
            TuningViewModel.AppliedMessage(new ApplyResult(applied, [ControlId.MemClockOffset])));
        // A service that leaves parts out is not made to say more than it did.
        Assert.Equal("Applied and read back.", TuningViewModel.AppliedMessage(new ApplyResult(State(), null!)));
        Assert.Equal("Applied and read back.", TuningViewModel.AppliedMessage(new ApplyResult(null!, null!)));

        Assert.Equal(
            "Put back: the GPU temperature limit is 87 °C again, as it was before this app's first change.",
            TuningViewModel.RestoredMessage(new RevertResult(State(), Limit(87000))));
        Assert.Equal(
            "Put back: the values from before this app's first change are in force again.",
            TuningViewModel.RestoredMessage(new RevertResult(State(), OtherValues())));
        // The memory clock offset, in MHz with its sign, applied and put back.
        Assert.Equal(
            "Applied and read back: the memory clock offset is now -200 MHz. " +
            "This is the first confirmed change on this GPU and driver.",
            TuningViewModel.AppliedMessage(
                new ApplyResult(State(TuningStatus.Applied, Offset(-200000), Offset(0)), [ControlId.MemClockOffset]),
                [LimitKinds.MemClockOffset]));
        Assert.Equal(
            "Applied and read back: the memory clock offset is now +150 MHz.",
            TuningViewModel.AppliedMessage(
                new ApplyResult(State(TuningStatus.Applied, Offset(150000), Offset(0)), []), [LimitKinds.MemClockOffset]));
        Assert.Equal(
            "Put back: the memory clock offset is 0 MHz again, as it was before this app's first change.",
            TuningViewModel.RestoredMessage(new RevertResult(State(), Offset(0))));
        Assert.Equal(TuningViewModel.NothingToPutBack, TuningViewModel.RestoredMessage(new RevertResult(State(), null)));
        Assert.Equal(
            TuningViewModel.NothingToPutBack,
            TuningViewModel.RestoredMessage(new RevertResult(State(), new TuningValues())));
    }

    [Fact]
    public void ARefusalIsGivenInTheServicesWordsExceptWhereTheWindowKnowsBetter()
    {
        string Refused(bool isApply, ErrorCode code, string message) =>
            TuningViewModel.RefusedMessage(isApply, ServiceErrorException.Create("apply", code, message));

        Assert.Equal("Not applied. It is too hot.", Refused(true, ErrorCode.OutOfRange, "it is too hot"));
        Assert.Equal("Not put back. It is too hot.", Refused(false, ErrorCode.ReadbackMismatch, "it is too hot"));
        Assert.Equal(TuningViewModel.NotPermitted, Refused(true, ErrorCode.AccessDenied, "no"));
        Assert.Equal(TuningViewModel.NotPermitted, Refused(false, ErrorCode.AccessDenied, "no"));
        Assert.Equal(
            "Not put back. " + TuningViewModel.NeedsInstalledService,
            Refused(false, ErrorCode.ServiceNotElevated, "no"));
        Assert.Equal(
            "Not applied. The GPUTuner service is busy: every slot is taken. Nothing was changed.",
            Refused(true, ErrorCode.Busy, "every slot is taken"));
        Assert.Equal(
            "Not put back. " + MainViewModel.StartingMessage + " Nothing was changed.",
            Refused(false, ErrorCode.Starting, "still starting"));
        // No refusal tells the user to repair anything.
        foreach (var code in Enum.GetValues<ErrorCode>())
        {
            Assert.DoesNotContain("repair", Refused(true, code, "x"), StringComparison.OrdinalIgnoreCase);
        }
    }

    [Fact]
    public void WhatIsAppliedIsSaidWithItsValueSinceWhenAndWhatPutBackRestores()
    {
        var since = Format.LocalTime(1762790401);

        Assert.Equal(
            $"Applied by this app: GPU temperature limit 80 °C, since {since}. Put back returns the " +
            "limit to 87 °C, the value from before this app's first change.",
            Card(TuningLoad.Loaded(Control(current: 80000, applied: 80000),
                State(TuningStatus.Applied, Limit(80000), Limit(87000), 1762790401))).AppliedLine);

        // Without a time or a "before", neither is made up.
        Assert.Equal(
            "Applied by this app: GPU temperature limit 80 °C.",
            Card(TuningLoad.Loaded(Control(), State(TuningStatus.Applied, Limit(80000)))).AppliedLine);

        // Values of a newer service that this window cannot show are at least mentioned.
        Assert.Equal(
            $"Applied by this app: GPU temperature limit 80 °C and values this window does not show, since {since}.",
            Card(TuningLoad.Loaded(Control(), State(TuningStatus.Applied, OtherValues(80000), null, 1762790401)))
                .AppliedLine);
        Assert.Equal(
            "Applied by this app: values this window does not show.",
            Card(TuningLoad.Loaded(Control(), State(TuningStatus.Applied, OtherValues()))).AppliedLine);
        Assert.Equal(
            "Applied by this app: values the service did not name.",
            Card(TuningLoad.Loaded(Control(), State(TuningStatus.Applied))).AppliedLine);

        Assert.Equal(TuningViewModel.NothingApplied, Card(TuningLoad.Loaded(Control(), State())).AppliedLine);
        // "None" settles it, whatever else a state still lists.
        Assert.Equal(
            TuningViewModel.NothingApplied,
            Card(TuningLoad.Loaded(Control(), State(TuningStatus.None, Limit(80000), Limit(87000)))).AppliedLine);
        Assert.Equal(string.Empty, Card(TuningLoad.OlderService).AppliedLine);
        Assert.Equal(string.Empty, Card(TuningLoad.Unreadable("No.")).AppliedLine);
    }

    [Fact]
    public void OnlyWhatTheServiceSaysIsInForceCountsAsApplied()
    {
        Assert.True(TuningLoad.Loaded(Control(), State(TuningStatus.Applied, Limit(80000))).IsApplied);
        Assert.True(TuningLoad.Loaded(Control(), State(TuningStatus.Applied)).IsApplied);
        // A status of a newer service counts when values come with it, so Put back stays reachable.
        Assert.True(TuningLoad.Loaded(Control(), State(TuningStatus.Other, Limit(80000))).IsApplied);
        Assert.False(TuningLoad.Loaded(Control(), State(TuningStatus.Other)).IsApplied);
        Assert.False(TuningLoad.Loaded(Control(), State(TuningStatus.None)).IsApplied);
        Assert.False(TuningLoad.Loaded(Control(), State(TuningStatus.None, Limit(80000))).IsApplied);
        Assert.False(TuningLoad.OlderService.IsApplied);
        Assert.False(TuningLoad.Unreadable("No.").IsApplied);
        Assert.True(TuningLoad.Unreadable("No.", State(TuningStatus.Applied, Limit(80000))).IsApplied);
    }

    [Fact]
    public void TheLastIncidentIsGivenWithItsTimeInTheServicesWords()
    {
        var at = Format.LocalTime(1762790000);
        var dropped = new TuningIncident(1762790000, TuningIncidentKind.Dropped,
            "the GPU temperature limit reads 87.0 C where 80.0 C was applied");
        Assert.Equal(
            $"Last incident, {at}: the GPU temperature limit reads 87.0 C where 80.0 C was applied.",
            Card(TuningLoad.Loaded(Control(), State(incident: dropped))).IncidentLine);

        // A service that gives no detail still gets a sentence, by the kind where it is known.
        Assert.Equal(
            $"Last incident, {at}: what this app had applied was dropped: the driver was reset or " +
            "another program changed it.",
            Card(TuningLoad.Loaded(Control(), State(incident: dropped with { Detail = " " }))).IncidentLine);
        Assert.Equal(
            $"Last incident, {at}: the service recorded an incident without a description.",
            Card(TuningLoad.Loaded(Control(),
                State(incident: new TuningIncident(1762790000, TuningIncidentKind.Other, null!)))).IncidentLine);
        Assert.Equal(string.Empty, Card(TuningLoad.Loaded(Control(), State())).IncidentLine);
    }

    [Fact]
    public void TheNoteUnderTheHeadingFollowsTheControlsState()
    {
        string Note(ControlInfo? control) => Card(TuningLoad.Loaded(control, State())).StateNote;

        // Unverified: the service's own note, or the window's when the service sends none.
        Assert.Equal(
            "Not yet confirmed here: the first change is a test.",
            Note(Control(state: CapabilityState.Unverified, note: "not yet confirmed here: the first change is a test")));
        Assert.Equal(
            "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
            "read back and can be put back.",
            Note(Control(state: CapabilityState.Unverified)));
        // Available: nothing to say, unless the service has a remark.
        Assert.Equal(string.Empty, Note(Control()));
        Assert.Equal("Confirmed on this driver.", Note(Control(note: "confirmed on this driver")));
        Assert.Equal(TuningViewModel.NoControl, Note(null));
        Assert.Equal(string.Empty, new TuningViewModel().StateNote);   // nothing known yet

        var older = Card(TuningLoad.OlderService);
        Assert.Equal(TuningViewModel.OlderService, older.StateNote);
        Assert.True(older.StateNoteIsCaution);
        Assert.False(Card(TuningLoad.Loaded(Control(state: CapabilityState.Unverified), State())).StateNoteIsCaution);
    }

    [Fact]
    public void TheCurrentValueIsTheControlsOwnAndTheLiveReadingOnlyWhereItHasNone()
    {
        var card = Card(TuningLoad.Loaded(Control(current: 80000, applied: 80000), State()));
        card.ObserveLimit(Gpu, 87000);
        Assert.Equal("Now: 80 °C", card.CurrentText);     // what the service read for the control
        Assert.False(card.HasAppliedText);                 // the same as what was applied

        // When the two differ, both are shown: something changed the value after it was applied.
        card = Card(TuningLoad.Loaded(Control(current: 87000, applied: 80000), State()));
        Assert.Equal("Now: 87 °C", card.CurrentText);
        Assert.Equal("Applied by this app: 80 °C", card.AppliedText);
        Assert.True(card.HasAppliedText);

        // No value for the control: the live reading stands in, and "n/a" when there is none.
        card = Card(TuningLoad.OlderService);
        Assert.Equal("Now: n/a", card.CurrentText);
        card.ObserveLimit(Gpu, 87000);
        Assert.Equal("Now: 87 °C", card.CurrentText);
        card.ObserveLimit("another-gpu", 60000);
        Assert.Equal("Now: 87 °C", card.CurrentText);
        card.ObserveLimit(Gpu, null);
        Assert.Equal("Now: n/a", card.CurrentText);        // a reading that stopped is not kept
        card.SetGpu(null);
        Assert.Equal("Now: n/a", card.CurrentText);
    }

    [Fact]
    public void WithNoConnectionNothingCanBePressedAndPressingDoesNothing()
    {
        var card = Card(TuningLoad.Loaded(Control(current: 80000, applied: 80000),
            State(TuningStatus.Applied, Limit(80000), Limit(87000))));

        Assert.False(card.CanMoveSlider);
        Assert.False(card.CanApply);
        Assert.False(card.CanPutBack);
        card.SliderDegrees = 77;
        Assert.Equal(80, card.SliderDegrees);
        Assert.True(card.ApplyAsync().IsCompletedSuccessfully);
        Assert.True(card.PutBackAsync().IsCompletedSuccessfully);
        Assert.Equal(string.Empty, card.Message);
        Assert.Equal(
            "The temperature limit can only be lowered from the machine's own value, never raised.",
            card.ReduceOnlyNoteText);
    }
}
