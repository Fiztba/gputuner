using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows.Input;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Clocks page (contract, "The owner on the Clocks page"), against the fake service: the page
/// from the wire examples; no page for a GPU with neither the V/F curve nor the memory clock; each
/// row changing what Apply sends (the core clock and the limit as a shape, a curve pulled by hand
/// as its points); every value moving in the control's step; the voltage limit at both its ends;
/// what a curve rests on (an applied shape while its offsets are in force, though the GPU's own
/// curve moved; else what the offsets make; a curve of neither kind as a custom one); an offset
/// off the step in force shown as it is; the keys on the curve; the profiles' words, and what a
/// profile saved from the page holds; the memory clock's row on this page and off the Limits page;
/// the states; a refusal in the service's sentence. The renderings are in
/// <see cref="P62RenderingTests"/>, the plan's own rules in <see cref="VfPlanTests"/>, the rows' in
/// <see cref="StepRowTests"/>.
/// </summary>
public sealed class ClocksPageTests
{
    /// <summary>The changeable point of the real curve at 900 mV (point 72), counted from 0 among the changeable points.</summary>
    private const int At900Mv = 71;

    private static Task<TuningSession> StartAsync(Action<TuningSession>? stage = null, int? page = null, long step = FakeTuning.LaptopStepKhz) =>
        TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeVfCurve(stepKhz: step);
            stage?.Invoke(s);
        }, page: page);

    private static JsonNode? Sent(TuningSession session) => session.Tuning.Requests(Methods.Apply)[^1]["params"]!["values"];

    private static Task<T> Clocks<T>(TuningSession session, Func<ClocksViewModel, T> read) => session.Ui.Run(() => read(session.Card.Clocks));

    private static Task Do(TuningSession session, Action<ClocksViewModel> act) => session.Ui.Run(() => act(session.Card.Clocks));

    /// <summary>The core clock's slider moved to <paramref name="khz"/>, as a drag to that place does: in steps of the curve.</summary>
    private static void Core(ClocksViewModel c, long khz) => c.CoreClock.Position = khz / (double)c.Plan.Step;

    /// <summary>The two values of the curve as the page shows them.</summary>
    private static (string Core, string Limit) Shown(ClocksViewModel c) => (c.CoreClock.ValueText, c.VoltageLimit.ValueText);

    /// <summary>The real curve's points, as the service lists them.</summary>
    private static List<VfPointNow> Real() =>
        FakeTuning.RealCurve.Select(p => new VfPointNow(p[0], p[1], p[2], p[0] == 0 ? null : 0, p[0] != 0)).ToList();

    private static VfSetting Setting(JsonNode node) => JsonSerializer.Deserialize<VfSetting>(node.ToJsonString(), JsonOptions.Wire)!;

    /// <summary>A shape as the wire has it.</summary>
    private static JsonNode Shape(long offsetKhz, long? limitUv) =>
        JsonSerializer.SerializeToNode(VfSetting.OfShape(new VfShapeSetting(offsetKhz, limitUv)), JsonOptions.Wire)!;

    [Fact]
    public async Task TheWireExampleIsShownOnThePage()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeVfExample());

        Assert.True(await session.Ui.Run(() => session.Window.HasClocksPage));
        Assert.Equal(
            (true, true, "+45 MHz", VfText.NoLimit, "", TuningViewModel.AppliedWord, ""),
            await Clocks(session, c => (c.HasCurve, c.CanChange, c.CoreClock.ValueText, c.VoltageLimit.ValueText, c.CoreClock.Note, c.Word, c.Note)));
        // The example's five points: the fixed first one, and four with +45 MHz each.
        Assert.Equal(
            [(450.0, 210.0), (460.0, 270.0), (470.0, 285.0), (480.0, 300.0), (490.0, 330.0)],
            await Clocks(session, c => c.Curve.Effective.ToList()));
        Assert.Equal(5, await Clocks(session, c => c.Curve.Stock.Count));
        // A curve of five points has the step 1 MHz. The slider spans what is commonly used of the range.
        Assert.Equal((1000L, -300d, 300d), await Clocks(session, c => (c.Plan.Step, c.CoreClock.Minimum, c.CoreClock.Maximum)));
        // Nothing changed: nothing of the curve is pending, and no memory clock is listed.
        Assert.Equal((false, false), await Clocks(session, c => (c.Moved, c.HasMemClock)));
    }

    [Fact]
    public async Task TheShapeWireExampleRestsOnTheTwoValuesItWasAppliedFrom()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeVfExample(shape: true));

        Assert.Equal(("+45 MHz", "470 mV"), await Clocks(session, Shown));
        Assert.Equal((false, TuningViewModel.AppliedWord), await Clocks(session, c => (c.Moved, c.Word)));
        // Drawn as the service reports it: the points written.
        Assert.Equal(
            [(450.0, 210.0), (460.0, 270.0), (470.0, 285.0), (480.0, 285.0), (490.0, 285.0)],
            await Clocks(session, c => c.Curve.Effective.ToList()));
    }

    [Fact]
    public async Task AGpuWithNeitherControlHasNoPage()
    {
        // The temperature limit alone.
        await using (var session = await TuningSession.StartAsync())
        {
            Assert.Equal((false, false), await session.Ui.Run(() => (session.Window.HasClocksPage, session.Card.Clocks.HasCurve)));
        }

        // The other limits, without the memory clock: an older service, which sends no V/F curve either.
        await using (var session = await TuningSession.StartAsync(s =>
                     {
                         s.Tuning.ServeLimits();
                         s.Tuning.RemoveControl("mem_clock_offset");
                     }))
        {
            Assert.False(await session.Ui.Run(() => session.Window.HasClocksPage));
        }

        // The curve unavailable (a table that cannot be read), and no memory clock.
        await using (var session = await StartAsync(s => s.Tuning.LimitControl(FakeTuning.VfKey, c =>
                     {
                         c["state"] = "unavailable";
                         c["reason"] = "this graphics driver does not offer the calls that read the V/F curve";
                     })))
        {
            Assert.False(await session.Ui.Run(() => session.Window.HasClocksPage));
        }

        // An older service, whose answer the window cannot use at all: no page.
        await using (var session = await TuningSession.StartAsync(s =>
                     {
                         s.Tuning.ServeVfCurve();
                         s.Tuning.Respond = request => Task.FromResult<JsonNode?>(
                             request["method"]!.GetValue<string>() == Methods.GetControls ? FakeService.Error("unknown_method") : null);
                     }))
        {
            Assert.False(await session.Ui.Run(() => session.Window.HasClocksPage));
        }
    }

    [Theory]
    [InlineData(15000, 6.4, "+90 MHz", 90000, "+990 MHz", "-990 MHz")]
    [InlineData(1000, 100.4, "+100 MHz", 100000, "+1000 MHz", "-1000 MHz")]
    public async Task TheCoreClockMovesInTheControlsStepAndApplySendsTheShape(
        long step, double position, string text, long khz, string top, string bottom)
    {
        await using var session = await StartAsync(step: step);

        // The real curve with every offset 0: the GPU's own, nothing pending.
        Assert.Equal(("+0 MHz", VfText.NoLimit), await Clocks(session, Shown));
        Assert.Equal((step, false, false, TuningViewModel.NotTunedWord),
            await Clocks(session, c => (c.Plan.Step, c.Moved, c.Curve.IsChanged, c.Word)));
        Assert.False(await session.Ui.Run(() => session.Card.CanApplyPending));

        // A slider position between two steps rests on one, and the page says that it is not applied.
        await Do(session, c => c.CoreClock.Position = position);
        Assert.Equal(
            (text, true, khz / (double)step, VfText.NotAppliedYet, StateKind.Information),
            await Clocks(session, c => (c.CoreClock.ValueText, c.Moved, c.CoreClock.Position, c.Word, c.Kind)));
        Assert.True(await session.Ui.Run(() => session.Card.CanApplyPending));
        // Drawn before the apply as the shape makes it from the curve last read.
        Assert.Equal(VfShapes.OffsetShape(Real(), khz), await Clocks(session, c => c.Curve.Offsets));
        await session.ApplyAsync();

        // The shape, not its points, and nothing else: the temperature limit was not moved.
        var sent = Sent(session)!.AsObject();
        Assert.Equal([FakeTuning.VfKey], sent.Select(field => field.Key));
        Assert.Equal(Shape(khz, null).ToJsonString(), sent[FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal($"Applied and read back: the core clock is now {text}.", (await session.Shot()).Message);
        Assert.Equal(
            (text, false, "", TuningViewModel.AppliedWord),
            await Clocks(session, c => (c.CoreClock.ValueText, c.Moved, c.CoreClock.Note, c.Word)));
        // After the apply the page shows what the service reports: the points it wrote.
        Assert.Equal(VfShapes.OffsetShape(Real(), khz), await Clocks(session, c => c.Curve.Offsets));

        // The value ends at the control's range, on its step; the row says what is applied meanwhile.
        await Do(session, c => c.CoreClock.Position = 5000);
        Assert.Equal((top, "applied: " + text), await Clocks(session, c => (c.CoreClock.ValueText, c.CoreClock.Note)));
        await Do(session, c => c.CoreClock.Position = -5000);
        Assert.Equal((bottom, "applied: " + text), await Clocks(session, c => (c.CoreClock.ValueText, c.CoreClock.Note)));

        // Reset with no limit: the GPU's own curve, sent as that shape.
        await Do(session, c => c.CoreClock.Reset());
        await session.ApplyAsync();
        Assert.Equal(Shape(0, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal("Applied and read back: the core clock is now the GPU's own.", (await session.Shot()).Message);
    }

    [Fact]
    public async Task TheVoltageLimitMakesTheCurveFlatAboveItAndApplySendsTheShape()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            Core(c, 90000);
            c.VoltageLimit.Position = At900Mv;
        });
        Assert.Equal(("+90 MHz", "900 mV"), await Clocks(session, Shown));
        // Drawn flat above the limit: every point above 900 mV at 2250 + 90 MHz.
        Assert.All(
            await Clocks(session, c => c.Curve.Effective.Where(p => p.Mv > 900).ToList()),
            p => Assert.Equal(2340, p.Mhz));
        await session.ApplyAsync();

        // The shape: the offset and the limit's voltage, no points.
        var sent = Setting(Sent(session)![FakeTuning.VfKey]!);
        Assert.Equal(VfSetting.OfShape(new VfShapeSetting(90000, 900000)), sent);
        Assert.Null(sent.Points);
        Assert.Equal("Applied and read back: the core clock is now +90 MHz with a voltage limit of 900 mV.", (await session.Shot()).Message);

        // What the service reports as applied: the points it made, every one on the step, and the shape.
        var applied = await Clocks(session, c => session.Card.Clocks.Curve.Offsets);
        Assert.Equal(VfShapes.LimitShape(Real(), 90000, 900000, FakeTuning.LaptopStepKhz), applied);
        Assert.All(applied.Points, p => Assert.Equal(0, p.OffsetKhz % FakeTuning.LaptopStepKhz));
        Assert.Equal(-255000, applied.Points[^1].OffsetKhz);
        // Read again, the curve is that shape: the same two values.
        Assert.Equal(("+90 MHz", "900 mV"), await Clocks(session, Shown));
        Assert.False(await Clocks(session, c => c.Moved));

        // A profile saved from what is applied holds the shape it was made from, not its points.
        await session.SaveProfileAsync("Applied");
        Assert.Equal(Shape(90000, 900000).ToJsonString(), session.Tuning.Stored("Applied")!["values"]![FakeTuning.VfKey]!.ToJsonString());

        // The core clock alone reset: the limit stays, and the limit alone says so in its sentence.
        await Do(session, c => c.CoreClock.Reset());
        Assert.Equal(("+0 MHz", "900 mV"), await Clocks(session, Shown));
        await session.ApplyAsync();
        Assert.Equal("Applied and read back: the voltage limit is now 900 mV.", (await session.Shot()).Message);
        await Do(session, c => c.VoltageLimit.Reset());
        Assert.Equal((VfText.NoLimit, "applied: 900 mV"), await Clocks(session, c => (c.VoltageLimit.ValueText, c.VoltageLimit.Note)));
    }

    [Fact]
    public async Task TheVoltageLimitGoesFromTheLowestPossibleToNone()
    {
        await using var session = await StartAsync();

        // Its left end: under 720 mV the top of the curve would have to come down by more than the
        // -990 MHz the control takes. With +90 MHz it can be lower.
        await Do(session, c => c.VoltageLimit.Position = 10);
        Assert.Equal(("720 mV", 42d, 42d), await Clocks(session, c => (c.VoltageLimit.ValueText, c.VoltageLimit.Position, c.VoltageLimit.Minimum)));
        await Do(session, c =>
        {
            Core(c, 90000);
            c.VoltageLimit.Position = 10;
        });
        Assert.Equal("700 mV", await Clocks(session, c => c.VoltageLimit.ValueText));

        // Its right end is no limit; one step before it is the voltage at which the GPU's own curve
        // is at its top (1075 mV), as the drawing ends just above it.
        await Do(session, c => c.VoltageLimit.Position = 1000);
        Assert.Equal((100d, 100d, VfText.NoLimit), await Clocks(session, c => (c.VoltageLimit.Position, c.VoltageLimit.Maximum, c.VoltageLimit.ValueText)));
        await Do(session, c => c.VoltageLimit.Step(-1));
        Assert.Equal((99d, "1075 mV"), await Clocks(session, c => (c.VoltageLimit.Position, c.VoltageLimit.ValueText)));
        await Do(session, c => c.VoltageLimit.Step(1));
        await session.ApplyAsync();
        Assert.Equal(Shape(90000, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
    }

    [Fact]
    public async Task ACurveOfNeitherKindIsACustomOneAndResetsToTheGpusOwn()
    {
        // Point 72 (900 mV, 2250 MHz) at +15 MHz, every other point at 0: neither an offset nor a voltage limit.
        await using var session = await StartAsync(s => s.Tuning.ApplyElsewhere(new JsonObject
        {
            [FakeTuning.VfKey] = FakeTuning.RealOffsets(0, (index, _) => index == 72 ? 15000 : 0),
        }));

        Assert.Equal(("+0 MHz", VfText.NoLimit), await Clocks(session, Shown));
        Assert.Equal((VfText.Custom, true, false), await Clocks(session, c => (c.CoreClock.Note, c.CoreClock.IsChanged, c.Moved)));
        Assert.Equal(VfShape.Other(1), VfShapes.ShapeOf(Real(), await Clocks(session, c => c.Curve.Offsets), FakeTuning.LaptopStepKhz));

        // The core clock moves the curve with what was pulled.
        await Do(session, c => Core(c, 30000));
        Assert.Equal((45000L, 30000L), await Clocks(session, c => (c.Curve.OffsetAt(At900Mv), c.Curve.OffsetAt(At900Mv + 1))));
        Assert.Equal((VfText.Custom + " · applied: custom curve", true), await Clocks(session, c => (c.CoreClock.Note, c.Moved)));

        // Reset: the GPU's own curve, a change Apply sends as that shape.
        await Do(session, c => c.CoreClock.Reset());
        Assert.Equal(("applied: custom curve", true, false), await Clocks(session, c => (c.CoreClock.Note, c.Moved, c.Curve.IsChanged)));
        await session.ApplyAsync();
        Assert.Equal(Shape(0, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
    }

    [Fact]
    public async Task AnAppliedShapeKeepsItsTwoValuesWhileItsOffsetsAreInForceThoughTheGpusOwnCurveMoved()
    {
        // +90 MHz flat from 900 mV, applied from that shape; then the GPU's own curve moves a step
        // up from 925 mV, as the laptop's did between two days. The offsets in force stay those written.
        static long Up(long uv) => uv >= 925000 ? 15000 : 0;
        await using var session = await StartAsync(s =>
        {
            s.Tuning.ApplyElsewhere(new JsonObject { [FakeTuning.VfKey] = Shape(90000, 905000) });
            s.Tuning.ShiftOwnVf(Up);
        });

        VfCurveInfo? listed = null;
        session.Tuning.VfPart(part => listed = part.Deserialize<VfCurveInfo>(JsonOptions.Wire));
        var info = listed!;
        var written = info.Applied!.Offsets!;
        Assert.Equal(written, info.Offsets);
        Assert.Equal(new VfShapeSetting(90000, 900000), info.Applied.Shape);
        // The port no longer finds a voltage limit in those offsets on the curve read now...
        Assert.Equal(VfShapeKind.Other, VfShapes.ShapeOf(info.Points, written, FakeTuning.LaptopStepKhz).Kind);
        // ...and the page rests on the two values all the same, drawn as the service reports it.
        Assert.Equal(("+90 MHz", "900 mV"), await Clocks(session, Shown));
        Assert.Equal((false, ""), await Clocks(session, c => (c.Moved, c.CoreClock.Note)));
        Assert.Equal(written, await Clocks(session, c => c.Curve.Offsets));

        // A change is drawn as the shape makes it from the curve read now, and sent as the shape.
        await Do(session, c => c.CoreClock.Step(1));
        Assert.Equal("+105 MHz", await Clocks(session, c => c.CoreClock.ValueText));
        Assert.Equal(
            VfShapes.LimitShape(info.Points, 105000, 900000, FakeTuning.LaptopStepKhz),
            await Clocks(session, c => c.Curve.Offsets));
        // Back to the shape applied: nothing to send.
        await Do(session, c => c.CoreClock.Step(-1));
        Assert.Equal((false, TuningViewModel.AppliedWord), await Clocks(session, c => (c.Moved, c.Word)));
    }

    [Fact]
    public async Task AnAppliedShapeWhoseOffsetsAreNoLongerInForceIsNamedByTheOffsets()
    {
        // The same applied limit on the moved curve, but the offsets in force are no longer those
        // written: the curve is what its offsets make, here neither kind.
        await using (var session = await StartAsync(s =>
                     {
                         s.Tuning.ApplyElsewhere(new JsonObject { [FakeTuning.VfKey] = Shape(90000, 900000) });
                         s.Tuning.ShiftOwnVf(uv => uv >= 925000 ? 15000 : 0);
                         s.Tuning.VfPart(part => part["offsets"] = FakeTuning.RealOffsets(15000));
                     }))
        {
            Assert.Equal((VfText.Custom, "+90 MHz", false), await Clocks(session, c => (c.CoreClock.Note, c.CoreClock.ValueText, c.Moved)));
        }

        // Applied as points that make a limit, it rests on that limit as before.
        await using (var session = await StartAsync(s => s.Tuning.ApplyElsewhere(new JsonObject
                     {
                         [FakeTuning.VfKey] = JsonSerializer.SerializeToNode(
                             VfSetting.OfPoints(VfShapes.LimitShape(Real(), 45000, 900000, FakeTuning.LaptopStepKhz)), JsonOptions.Wire),
                     })))
        {
            Assert.Equal(("+45 MHz", "900 mV"), await Clocks(session, Shown));
        }
    }

    [Fact]
    public async Task AnOffsetOffTheStepInForceIsShownAsItIsAndTheFirstChangeLandsOnAStep()
    {
        // Another program's +10 MHz at every point: off the step of 15 MHz.
        await using var session = await StartAsync(s => s.Tuning.SetVfElsewhere(FakeTuning.RealOffsets(10000)));

        Assert.Equal(("+10 MHz", false), await Clocks(session, c => (c.CoreClock.ValueText, c.Moved)));
        Assert.Equal(10000, await Clocks(session, c => c.Curve.OffsetAt(At900Mv)));

        // One step up lands on the step above; down on the step below.
        await Do(session, c => c.CoreClock.Step(1));
        Assert.Equal(("+15 MHz", true), await Clocks(session, c => (c.CoreClock.ValueText, c.Moved)));
        await Do(session, c =>
        {
            c.Rest();
            c.CoreClock.Step(-1);
        });
        Assert.Equal("+0 MHz", await Clocks(session, c => c.CoreClock.ValueText));
        await Do(session, c =>
        {
            c.Rest();
            c.CoreClock.Step(StepRowViewModel.LargeSteps);
        });
        Assert.Equal("+75 MHz", await Clocks(session, c => c.CoreClock.ValueText));

        // The same on the curve: the point shows +10 MHz, and a key brings it to a step.
        await Do(session, c =>
        {
            c.Rest();
            c.Curve.Selected = At900Mv;
        });
        Assert.Equal(("900 mV, 2260 MHz, +10 MHz", false), await Clocks(session, c => (c.Curve.SelectedText, c.Moved)));
        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal("900 mV, 2265 MHz, +15 MHz", await Clocks(session, c => c.Curve.SelectedText));
        await Do(session, c =>
        {
            c.Rest();
            c.Curve.Selected = At900Mv;
            c.Curve.Press(Key.Down);
        });
        Assert.Equal("900 mV, 2250 MHz, +0 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // The other points came to the step nearest to theirs: the service takes no other.
        await session.ApplyAsync();
        var sent = Setting(Sent(session)![FakeTuning.VfKey]!).Offsets!;
        Assert.Equal((0L, 15000L), (sent.Points[At900Mv].OffsetKhz, sent.Points[0].OffsetKhz));
        var shot = await session.Shot();
        Assert.False(shot.MessageIsError);
        Assert.Equal("Applied and read back: the core clock is now a custom curve.", shot.Message);
    }

    [Fact]
    public async Task TheKeysChooseAPointAndMoveItWithWhatIsInItsWay()
    {
        await using var session = await StartAsync();

        // Without a chosen point the keys do nothing here: they are the window's.
        Assert.False(await Clocks(session, c => c.Curve.Press(Key.Up)));
        await Do(session, c =>
        {
            // Reached with the keyboard, the choice starts in the middle of what is drawn: 850 mV.
            c.Curve.SelectForKeys();
            Assert.Equal("850 mV, 2085 MHz, +0 MHz", c.Curve.SelectedText);
            while (c.Curve.Selected < At900Mv) Assert.True(c.Curve.Press(Key.Right));
        });
        Assert.Equal("900 mV, 2250 MHz, +0 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // Up: one step of 15 MHz each. The next points run at 2265 and 2280 MHz and come along from the third.
        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal(("900 mV, 2265 MHz, +15 MHz", 1), await Clocks(session, c => (c.Curve.SelectedText, c.Curve.Offsets.Changed)));
        await Do(session, c =>
        {
            c.Curve.Press(Key.Up);
            c.Curve.Press(Key.Up);
        });
        Assert.Equal(("900 mV, 2295 MHz, +45 MHz", 3), await Clocks(session, c => (c.Curve.SelectedText, c.Curve.Offsets.Changed)));
        Assert.Equal((30000L, 15000L, 0L), await Clocks(session, c => (c.Curve.OffsetAt(At900Mv + 1), c.Curve.OffsetAt(At900Mv + 2), c.Curve.OffsetAt(At900Mv + 3))));

        // Page Down, five steps, now to -30 MHz: what came along goes back, and the point before (2220 MHz) is not in the way yet.
        await Do(session, c => c.Curve.Press(Key.PageDown));
        Assert.Equal(("900 mV, 2220 MHz, -30 MHz", 1), await Clocks(session, c => (c.Curve.SelectedText, c.Curve.Offsets.Changed)));
        // One further takes the point before along, downward.
        await Do(session, c => c.Curve.Press(Key.Down));
        Assert.Equal(("900 mV, 2205 MHz, -45 MHz", -15000L), await Clocks(session, c => (c.Curve.SelectedText, c.Curve.OffsetAt(At900Mv - 1))));

        // Once another point is chosen, what is there stays, and the next pull starts from it.
        await Do(session, c =>
        {
            Assert.True(c.Curve.Press(Key.Left));
            Assert.True(c.Curve.Press(Key.Up));
            Assert.False(c.Curve.Press(Key.End));
        });
        Assert.Equal(("895 mV, 2220 MHz, +0 MHz", -30000L), await Clocks(session, c => (c.Curve.SelectedText, c.Curve.OffsetAt(At900Mv))));

        // A curve pulled by hand is sent as its points, not as a shape.
        Assert.Equal(("+0 MHz", VfText.Custom), await Clocks(session, c => (c.CoreClock.ValueText, c.CoreClock.Note)));
        await session.ApplyAsync();
        var sent = Setting(Sent(session)![FakeTuning.VfKey]!);
        Assert.Null(sent.Shape);
        var points = sent.Points!;
        Assert.Equal(Enumerable.Range(1, 126).Select(i => (long)i), points.Select(p => p.Index));
        Assert.Equal((-30000L, 1), (points[At900Mv].OffsetKhz, sent.Offsets!.Changed));
        Assert.False((await session.Shot()).MessageIsError);
        Assert.Equal("Applied and read back: the core clock is now a custom curve.", (await session.Shot()).Message);
        // Read again, it is still that curve; Escape lets go of the point.
        Assert.Equal((VfText.Custom, false), await Clocks(session, c => (c.CoreClock.Note, c.Moved)));
        await Do(session, c =>
        {
            c.Curve.Selected = 0;
            Assert.True(c.Curve.Press(Key.Escape));
        });
        Assert.Equal((-1, ""), await Clocks(session, c => (c.Curve.Selected, c.Curve.SelectedText)));
    }

    [Fact]
    public async Task OnACurveWithAStepOfOneMegahertzAPointMovesByOne()
    {
        await using var session = await StartAsync(step: 1000);
        await Do(session, c => c.Curve.Selected = At900Mv);

        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal("900 mV, 2251 MHz, +1 MHz", await Clocks(session, c => c.Curve.SelectedText));
        await Do(session, c => c.Curve.Press(Key.PageUp));
        Assert.Equal("900 mV, 2256 MHz, +6 MHz", await Clocks(session, c => c.Curve.SelectedText));
        // A drag lands on the nearest step.
        await Do(session, c => c.Curve.PullTo(2257.4));
        Assert.Equal(7000, await Clocks(session, c => c.Curve.OffsetAt(At900Mv)));
    }

    [Fact]
    public async Task NothingOfTheCurveMovesWhereItCannotBeChanged()
    {
        await using var session = await StartAsync(s => s.Tuning.LimitControl(FakeTuning.VfKey, c =>
        {
            c["state"] = "read_only";
            c["note"] = "this graphics driver offers no way to set the V/F curve";
        }));

        Assert.Equal(
            (true, false, false, "Read-only: this graphics driver offers no way to set the V/F curve."),
            await Clocks(session, c => (c.HasCurve, c.CanChange, c.CanMove, c.Note)));
        await Do(session, c =>
        {
            c.CoreClock.Position = 6;
            c.CoreClock.Step(1);
            Assert.False(c.CoreClock.Type("90"));
            c.VoltageLimit.Position = At900Mv;
            c.Curve.Selected = At900Mv;
            c.Curve.PullTo(2400);
            Assert.False(c.Curve.Press(Key.Up));
        });
        Assert.Equal(("+0 MHz", VfText.NoLimit), await Clocks(session, Shown));
        Assert.Equal((false, false), await Clocks(session, c => (c.Moved, c.Curve.IsChanged)));
        Assert.False(await session.Ui.Run(() => session.Card.CanApplyPending));
    }

    [Fact]
    public async Task AnUnverifiedCurveSaysOnceThatTheFirstChangeIsATest()
    {
        await using var session = await StartAsync(s => s.Tuning.LimitControl(FakeTuning.VfKey, c =>
        {
            c["state"] = "unverified";
            c["note"] = "not yet confirmed on this GPU model and driver: the first change is a test that is read back and can be put back";
        }));

        Assert.Equal((TuningViewModel.FirstChangeShort, ""), await Clocks(session, c => (c.FirstChange, c.Note)));
        await Do(session, c => c.CoreClock.Step(2));
        await session.ApplyAsync();
        Assert.Equal(
            "Applied and read back: the core clock is now +30 MHz. This is the first confirmed change on this GPU and driver.",
            (await session.Shot()).Message);
        Assert.Equal("", await Clocks(session, c => c.FirstChange));
    }

    [Fact]
    public async Task PutBackReturnsTheCurveAndThePageRestsOnIt()
    {
        await using var session = await StartAsync();

        await Do(session, c => Core(c, 90000));
        await session.ApplyAsync();
        Assert.True((await session.Shot()).CanPutBack);
        await session.PutBackAsync();
        Assert.Equal("Put back: the core clock is the GPU's own again, as it was before this app's first change.", (await session.Shot()).Message);
        Assert.Equal(
            ("+0 MHz", false, "", TuningViewModel.NotTunedWord),
            await Clocks(session, c => (c.CoreClock.ValueText, c.Moved, c.CoreClock.Note, c.Word)));

        // A pending change goes back on Put back too, as a moved slider does.
        await Do(session, c => Core(c, 30000));
        await session.ApplyAsync();
        await Do(session, c => Core(c, 60000));
        await session.PutBackAsync();
        Assert.Equal(("+0 MHz", false), await Clocks(session, c => (c.CoreClock.ValueText, c.Moved)));
    }

    [Fact]
    public async Task ARefusalIsShownInTheServicesSentence()
    {
        await using var session = await StartAsync();

        // The lowest limit, and then a core clock under the GPU's own: the service makes the shape,
        // and the points above it need more than -990 MHz.
        await Do(session, c =>
        {
            c.VoltageLimit.Position = 0;
            Core(c, -15000);
        });
        Assert.Equal(("-15 MHz", "720 mV"), await Clocks(session, Shown));
        await session.ApplyAsync();
        var shot = await session.Shot();
        Assert.True(shot.MessageIsError);
        Assert.Equal(
            "Not applied. The offset of point 100 (1075 mV), -1005 MHz, is outside the -990 MHz to +990 MHz this GPU allows for the V/F curve.",
            shot.Message);
        // The change stays pending, as a refused slider's does.
        Assert.Equal((true, VfText.NotAppliedYet), await Clocks(session, c => (c.Moved, c.Word)));
    }

    [Fact]
    public async Task AProfileHoldsTheShapeAsAskedAndNamesIt()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            Core(c, 45000);
            c.VoltageLimit.Position = At900Mv;
        });
        await session.SaveProfileAsync("Undervolt");
        // Saved from the two values: the shape, not its points.
        var stored = session.Tuning.Stored("Undervolt")!;
        Assert.Equal(Shape(45000, 900000).ToJsonString(), stored["values"]![FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal(
            "Saved the profile Undervolt: GPU temperature limit 87 °C, core clock +45 MHz, voltage limit 900 mV.",
            (await session.Section()).Message);
        Assert.Equal(
            "Temperature 87 °C · Core clock +45 MHz, voltage limit 900 mV",
            await session.Ui.Run(() => session.Card.Profiles.Single(p => p.Name == "Undervolt").ShortValues));
        Assert.Equal("GPU temperature limit 87 °C, core clock +45 MHz, voltage limit 900 mV", (await session.Row("Undervolt")).Values);
        // A clock: the service does not let it be applied at start.
        Assert.False((await session.Row("Undervolt")).CanSetAtStart);

        // Applied, it is on trial, and the page shows the two values it holds.
        await session.ApplyProfileAsync("Undervolt");
        // (The temperature limit of the example is not yet confirmed: the line goes on to say so.)
        Assert.StartsWith(
            "Applied the profile Undervolt and read back: the GPU temperature limit is now 87 °C and " +
            "the core clock is now +45 MHz with a voltage limit of 900 mV. ",
            (await session.Section()).Message);
        Assert.Equal(("+45 MHz", "900 mV"), await Clocks(session, Shown));
        Assert.Equal((TuningViewModel.OnTrialWord, false), await Clocks(session, c => (c.Word, c.Moved)));
    }

    [Fact]
    public async Task AProfileSavedFromACurvePulledByHandHoldsItsPoints()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            c.Curve.Selected = At900Mv;
            c.Curve.Press(Key.Up);
        });
        await session.SaveProfileAsync("One point");
        var stored = Setting(session.Tuning.Stored("One point")!["values"]![FakeTuning.VfKey]!);
        Assert.Null(stored.Shape);
        Assert.Equal((126, 1), (stored.Points!.Count, stored.Offsets!.Changed));
        Assert.Equal(15000, stored.Points[At900Mv].OffsetKhz);
        Assert.Equal(
            "Temperature 87 °C · Custom curve",
            await session.Ui.Run(() => session.Card.Profiles.Single(p => p.Name == "One point").ShortValues));
    }

    [Fact]
    public void TheProfilesWordsNameEachKindOfCurve()
    {
        var control = JsonSerializer.Deserialize<ControlInfo>(Control().ToJsonString(), JsonOptions.Wire)!;
        ControlInfo? Controls(ControlId id) => id == ControlId.VfCurve ? control : null;
        string Short(VfSetting setting) => TuningViewModel.ShortProfileValues(Values(setting), Controls);
        string Long(VfSetting setting) => TuningViewModel.DescribeProfileValues(Values(setting), Controls);
        VfSetting ShapeOf(long offsetKhz, long? limitUv) => VfSetting.OfShape(new VfShapeSetting(offsetKhz, limitUv));
        VfSetting Points(VfOffsets offsets) => VfSetting.OfPoints(offsets);
        const long step = FakeTuning.LaptopStepKhz;

        // A shape is said as itself.
        var real = Real();
        Assert.Equal("Core clock +45 MHz", Short(ShapeOf(45000, null)));
        Assert.Equal("Core clock +45 MHz, voltage limit 900 mV", Short(ShapeOf(45000, 900000)));
        Assert.Equal("Voltage limit 950 mV", Short(ShapeOf(0, 950000)));
        // As it was asked, whatever point the service would take it at.
        Assert.Equal("Core clock +45 MHz, voltage limit 905 mV", Short(ShapeOf(45000, 905000)));
        Assert.Equal("Core clock +0 MHz", Short(ShapeOf(0, null)));
        Assert.Equal("Core clock -30 MHz", Long(ShapeOf(-30000, null)));

        // Points are said as the shape they make on the GPU's curve, on its step: a limit in a flat
        // stretch at the stretch's last point, as the service says it.
        Assert.Equal("Core clock +45 MHz", Short(Points(VfShapes.OffsetShape(real, 45000))));
        Assert.Equal("Voltage limit 1010 mV", Short(Points(VfShapes.LimitShape(real, 0, 1000000, step))));
        var twelve = VfOffsets.Of(real.Where(p => p.Editable).Select(p => new VfOffset(p.Index, p.Index is > 20 and <= 32 ? 15000 : 0)));
        Assert.Equal("Custom curve", Short(Points(twelve)));
        Assert.Equal("Core clock +0 MHz", Short(Points(VfShapes.OffsetShape(real, 0))));

        // Without the curve (another GPU's profile) a voltage limit of points cannot be told from
        // another curve (point 75, at 2295 MHz of its own, keeps 0 MHz); a shape can.
        Assert.Equal("Custom curve",
            TuningViewModel.ShortProfileValues(Values(Points(VfShapes.LimitShape(real, 45000, 900000, step)))));
        Assert.Equal("Core clock +45 MHz, voltage limit 900 mV", TuningViewModel.ShortProfileValues(Values(ShapeOf(45000, 900000))));
        Assert.Equal("Core clock +45 MHz", TuningViewModel.ShortProfileValues(Values(Points(VfShapes.OffsetShape(real, 45000)))));

        // A profile without the curve says nothing of it.
        Assert.Equal("Temperature 80 °C", TuningViewModel.ShortProfileValues(
            JsonSerializer.Deserialize<TuningValues>("{\"gpu_temp_limit_mc\":80000}", JsonOptions.Wire), Controls));
    }

    private static TuningValues Values(VfSetting setting) =>
        JsonSerializer.Deserialize<TuningValues>(
            new JsonObject { [FakeTuning.VfKey] = JsonSerializer.SerializeToNode(setting, JsonOptions.Wire) }.ToJsonString(), JsonOptions.Wire)!;

    /// <summary>The control as <see cref="FakeTuning.ServeVfCurve"/> lists it.</summary>
    private static JsonObject Control()
    {
        var tuning = new FakeTuning();
        tuning.ServeVfCurve();
        JsonObject? control = null;
        tuning.VfPart(part => control = (JsonObject)part.Parent!);
        return control!;
    }

    [Fact]
    public async Task TheMemoryClocksRowIsOnThisPageAndNotOnTheLimitsPage()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeLimits());

        // The page exists for the memory clock alone, without the curve's card.
        Assert.Equal(
            (true, false, true, true),
            await session.Ui.Run(() => (session.Window.HasClocksPage, session.Card.Clocks.HasCurve, session.Card.Clocks.HasMemClock,
                session.Card.Clocks.MemClockIsMain)));
        // The same row object the card owns and Apply sends; not one of the Limits page's rows.
        Assert.True(await session.Ui.Run(() =>
            ReferenceEquals(session.Card.Clocks.MemClock, session.Card.Limits.Single(r => r.Id == ControlId.MemClockOffset))));
        Assert.Equal(
            [ControlId.PowerLimit, ControlId.CoreRailCurrentLimit, ControlId.PlatformEnvelope],
            await session.Ui.Run(() => session.Card.LimitsPageRows.Select(r => r.Id).ToList()));

        // Moved on this page, it goes with the curve in one apply.
        session.Tuning.ServeVfCurve();
        await session.PushTuningEventAsync();
        await session.Ui.Until(() => session.Card.Clocks.HasCurve, "the curve is listed");
        await Do(session, c => c.MemoryClock.Position = 150000);
        // The page says it of its memory clock as of its curve.
        Assert.Equal((true, VfText.NotAppliedYet), await Clocks(session, c => (c.MemClock!.Moved, c.Word)));
        await Do(session, c => Core(c, 45000));
        await session.ApplyAsync();
        var sent = Sent(session)!.AsObject();
        Assert.Equal([FakeTuning.VfKey, FakeTuning.MemClockOffsetKey], sent.Select(field => field.Key).OrderByDescending(k => k));
        Assert.Equal(
            "Applied and read back: the memory clock is now +150 MHz and the core clock is now +45 MHz. " +
            "This is the first confirmed change of the memory clock on this GPU and driver.",
            (await session.Shot()).Message);
    }

    [Fact]
    public async Task AnUnverifiedMemoryClockSaysItsTestOnThisPageNotOnTheLimitsPage()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.Control(c => { c["state"] = "available"; c["note"] = null; });
            s.Tuning.LimitControl("power_limit", c => { c["state"] = "available"; c["note"] = null; });
        });

        Assert.Equal(
            ("", "", TuningViewModel.FirstChangeShort),
            await session.Ui.Run(() => (session.Card.FirstChangeNote, session.Card.TestNote, session.Card.Clocks.FirstChange)));
        await session.MoveLimit(ControlId.MemClockOffset, 150000);
        await session.ApplyAsync();
        Assert.Equal("", await Clocks(session, c => c.FirstChange));
    }

    [Fact]
    public async Task AMemoryClockThatCannotBeChangedIsALineInItsCard()
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.LimitControl("mem_clock_offset", c =>
            {
                c["state"] = "read_only";
                c["min"] = 0; c["max"] = 0; c["note"] = "the GPU reports no range for it";
            });
        });

        Assert.Equal(
            (true, false, true, "Memory clock: +0 MHz. Read-only: the GPU reports no range for it."),
            await session.Ui.Run(() => (session.Card.Clocks.HasMemClock, session.Card.Clocks.MemClockIsMain,
                session.Card.Clocks.MemClockIsLine, session.Card.Clocks.MemClock!.DetailsLine)));
        // Not among the Limits page's rows, whose Details list the limits that cannot be changed.
        Assert.DoesNotContain(ControlId.MemClockOffset, await session.Ui.Run(() => session.Card.LimitsPageRows.Select(r => r.Id).ToList()));
    }
}
