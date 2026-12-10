using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows.Input;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Clocks page (local/briefs/p62-vf-b.md, local/briefs/p63-vf-steps-b.md), against the fake
/// service: the page from the wire examples; no page for a GPU with neither the V/F curve nor the
/// memory clock offset; each slider changing what Apply sends (a shape from the shape mode, points
/// from the points mode); every offset moving in the control's step; the voltage limit at its
/// right end; the mode a curve opens in (an applied shape while its offsets are in force, though
/// the GPU's own curve moved; else the shape the offsets make; a curve of neither shape in the
/// points mode); an offset off the step in force shown as it is; the points mode's rules and keys;
/// the profiles' words for each shape, and what a profile saved from the page holds; the memory
/// clock offset's row on this page and off the Limits page; the states; a refusal in the
/// service's sentence. The renderings are in <see cref="P62RenderingTests"/>.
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

    /// <summary>The offset slider moved to <paramref name="khz"/>, as a drag to that place does: in steps of the curve.</summary>
    private static void Offset(ClocksViewModel c, long khz) => c.OffsetSteps = khz / (double)c.StepKhz;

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
            (true, true, false, true, "+45 MHz", VfText.NoLimit, "Applied · before the GPU's own", TuningViewModel.AppliedWord, ""),
            await Clocks(session, c => (c.HasCurve, c.IsShape, c.IsPoints, c.CanChange, c.OffsetText, c.LimitText, c.Caption, c.Word, c.Note)));
        // The example's five points: the fixed first one, and four with +45 MHz each.
        Assert.Equal(
            [(450.0, 210.0), (460.0, 270.0), (470.0, 285.0), (480.0, 300.0), (490.0, 330.0)],
            await Clocks(session, c => c.Curve.Effective.ToList()));
        Assert.Equal(5, await Clocks(session, c => c.Curve.Stock.Count));
        // A curve of five points has the step 1 MHz: the slider's ends are the range in whole MHz.
        Assert.Equal((1000L, -1000d, 1000d, 3d), await Clocks(session, c => (c.StepKhz, c.OffsetMin, c.OffsetMax, c.LimitMax)));
        // Nothing changed: nothing of the curve is pending, and no memory clock offset is listed.
        Assert.Equal((false, false), await Clocks(session, c => (c.Moved, c.HasMemClock)));
    }

    [Fact]
    public async Task TheShapeWireExampleOpensOnTheShapeItWasAppliedFrom()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeVfExample(shape: true));

        Assert.Equal(
            (true, "+45 MHz", "470 mV", "Applied · before the GPU's own", false),
            await Clocks(session, c => (c.IsShape, c.OffsetText, c.LimitText, c.Caption, c.Moved)));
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

        // The other limits, without the memory clock offset: an older service, which sends no V/F curve either.
        await using (var session = await TuningSession.StartAsync(s =>
                     {
                         s.Tuning.ServeLimits();
                         s.Tuning.RemoveControl("mem_clock_offset");
                     }))
        {
            Assert.False(await session.Ui.Run(() => session.Window.HasClocksPage));
        }

        // The curve unavailable (a table that cannot be read), and no memory clock offset.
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
    public async Task TheOffsetSliderMovesInTheControlsStepAndApplySendsTheShape(
        long step, double position, string text, long khz, string top, string bottom)
    {
        await using var session = await StartAsync(step: step);

        // The real curve with every offset 0: the GPU's own, in the shape mode, nothing pending.
        Assert.Equal(("0 MHz", VfText.NoLimit, true, false), await Clocks(session, c => (c.OffsetText, c.LimitText, c.IsShape, c.Moved)));
        Assert.Equal((step, 125d), await Clocks(session, c => (c.StepKhz, c.LimitMax)));
        Assert.False(await session.Ui.Run(() => session.Card.CanApplyPending));

        // A slider position between two steps rests on one.
        await Do(session, c => c.OffsetSteps = position);
        Assert.Equal((text, true, khz / (double)step), await Clocks(session, c => (c.OffsetText, c.Moved, c.OffsetSteps)));
        Assert.True(await session.Ui.Run(() => session.Card.CanApplyPending));
        // Drawn before the apply as the shape makes it from the curve last read.
        Assert.Equal(VfShapes.OffsetShape(Real(), khz), await Clocks(session, c => c.Curve.Offsets));
        await session.ApplyAsync();

        // The shape, not its points, and nothing else: the temperature limit was not moved.
        var sent = Sent(session)!.AsObject();
        Assert.Equal([FakeTuning.VfKey], sent.Select(field => field.Key));
        Assert.Equal(Shape(khz, null).ToJsonString(), sent[FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal($"Applied and read back: the V/F curve is now offset {text}.", (await session.Shot()).Message);
        Assert.Equal(
            (text, false, "Applied · before the GPU's own", TuningViewModel.AppliedWord),
            await Clocks(session, c => (c.OffsetText, c.Moved, c.Caption, c.Word)));
        // After the apply the page shows what the service reports: the points it wrote.
        Assert.Equal(VfShapes.OffsetShape(Real(), khz), await Clocks(session, c => c.Curve.Offsets));

        // The ends of the slider are the control's range, on its step.
        await Do(session, c => c.OffsetSteps = 5000);
        Assert.Equal(top, await Clocks(session, c => c.OffsetText));
        await Do(session, c => c.OffsetSteps = -5000);
        Assert.Equal(bottom, await Clocks(session, c => c.OffsetText));
        Assert.Equal($"Applied offset {text} · before the GPU's own", await Clocks(session, c => c.Caption));

        // Back at 0 with no limit: the GPU's own curve, sent as that shape.
        await Do(session, c => c.OffsetSteps = 0);
        await session.ApplyAsync();
        Assert.Equal(Shape(0, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal("Applied and read back: the V/F curve is now the GPU's own.", (await session.Shot()).Message);
    }

    [Fact]
    public async Task TheVoltageLimitSliderMakesTheCurveFlatAboveItAndApplySendsTheShape()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            Offset(c, 90000);
            c.LimitPosition = At900Mv;
        });
        Assert.Equal(("+90 MHz", "900 mV"), await Clocks(session, c => (c.OffsetText, c.LimitText)));
        // Drawn flat above the limit: every point above 900 mV at 2250 + 90 MHz.
        Assert.All(
            await Clocks(session, c => c.Curve.Effective.Where(p => p.Mv > 900).ToList()),
            p => Assert.Equal(2340, p.Mhz));
        await session.ApplyAsync();

        // The shape: the offset and the limit's voltage, no points.
        var sent = Setting(Sent(session)![FakeTuning.VfKey]!);
        Assert.Equal(VfSetting.OfShape(new VfShapeSetting(90000, 900000)), sent);
        Assert.Null(sent.Points);
        Assert.Equal("Applied and read back: the V/F curve is now offset +90 MHz, voltage limit 900 mV.", (await session.Shot()).Message);

        // What the service reports as applied: the points it made, every one on the step, and the shape.
        var applied = await Clocks(session, c => session.Card.Clocks.Curve.Offsets);
        Assert.Equal(VfShapes.LimitShape(Real(), 90000, 900000, FakeTuning.LaptopStepKhz), applied);
        Assert.All(applied.Points, p => Assert.Equal(0, p.OffsetKhz % FakeTuning.LaptopStepKhz));
        Assert.Equal(-255000, applied.Points[^1].OffsetKhz);
        // Read again, the curve is that shape: the same sliders, in the shape mode.
        Assert.Equal(("+90 MHz", "900 mV", true, false), await Clocks(session, c => (c.OffsetText, c.LimitText, c.IsShape, c.Moved)));

        // A profile saved from what is applied holds the shape it was made from, not its points.
        await session.SaveProfileAsync("Applied");
        Assert.Equal(Shape(90000, 900000).ToJsonString(), session.Tuning.Stored("Applied")!["values"]![FakeTuning.VfKey]!.ToJsonString());
    }

    [Fact]
    public async Task AtItsRightEndTheVoltageLimitIsNoneAndTheShapeHasNoLimit()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            Offset(c, 45000);
            c.LimitPosition = 10;
        });
        Assert.Equal("520 mV", await Clocks(session, c => c.LimitText));
        await Do(session, c => c.LimitPosition = 1000);
        Assert.Equal((125d, true, VfText.NoLimit), await Clocks(session, c => (c.LimitPosition, c.NoLimit, c.LimitText)));
        // One step left of the end is the last point but one: a limit, in its voltage.
        await Do(session, c => c.LimitPosition = 124);
        Assert.Equal("1235 mV", await Clocks(session, c => c.LimitText));
        await Do(session, c => c.LimitPosition = 125);
        await session.ApplyAsync();
        Assert.Equal(Shape(45000, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
    }

    [Fact]
    public async Task ACurveOfNeitherShapeOpensInThePointsMode()
    {
        // Point 72 (900 mV, 2250 MHz) at +15 MHz, every other point at 0: neither an offset nor a voltage limit.
        await using var session = await StartAsync(s => s.Tuning.ApplyElsewhere(new JsonObject
        {
            [FakeTuning.VfKey] = FakeTuning.RealOffsets(0, (index, _) => index == 72 ? 15000 : 0),
        }));

        Assert.Equal(
            (true, false, true, "900 mV, 2250 MHz, +15 MHz"),
            await Clocks(session, c => (c.IsPoints, c.Options[0].IsChecked, c.Options[1].IsChecked, c.Curve.SelectedText)));
        Assert.Equal(VfShape.Other(1), VfShapes.ShapeOf(Real(), await Clocks(session, c => c.Curve.Offsets), FakeTuning.LaptopStepKhz));
        Assert.False(await Clocks(session, c => c.Moved));

        // Back to the shape: the sliders make the GPU's own curve, a change Apply sends as that shape.
        await Do(session, c => c.Options[0].IsChecked = true);
        Assert.Equal((true, "0 MHz", VfText.NoLimit, true), await Clocks(session, c => (c.IsShape, c.OffsetText, c.LimitText, c.Moved)));
        await session.ApplyAsync();
        Assert.Equal(Shape(0, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
    }

    [Fact]
    public async Task AnAppliedShapeOpensOnItsShapeWhileItsOffsetsAreInForceThoughTheGpusOwnCurveMoved()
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
        // ...and the page opens on the shape all the same, drawn as the service reports it.
        Assert.Equal(
            (true, "+90 MHz", "900 mV", false, "Applied · before the GPU's own"),
            await Clocks(session, c => (c.IsShape, c.OffsetText, c.LimitText, c.Moved, c.Caption)));
        Assert.Equal(written, await Clocks(session, c => c.Curve.Offsets));

        // A change of a slider is drawn as the shape makes it from the curve read now, and sent as the shape.
        await Do(session, c => c.OffsetSteps += 1);
        Assert.Equal("+105 MHz", await Clocks(session, c => c.OffsetText));
        Assert.Equal(
            VfShapes.LimitShape(info.Points, 105000, 900000, FakeTuning.LaptopStepKhz),
            await Clocks(session, c => c.Curve.Offsets));
        // Back to the shape applied: nothing to send.
        await Do(session, c => c.OffsetSteps -= 1);
        Assert.False(await Clocks(session, c => c.Moved));
    }

    [Fact]
    public async Task AnAppliedShapeWhoseOffsetsAreNoLongerInForceIsNamedByTheOffsets()
    {
        // The same applied limit on the moved curve, but the offsets in force are no longer those
        // written: the curve is what its offsets make, here no shape, and opens in the points mode.
        await using (var session = await StartAsync(s =>
                     {
                         s.Tuning.ApplyElsewhere(new JsonObject { [FakeTuning.VfKey] = Shape(90000, 900000) });
                         s.Tuning.ShiftOwnVf(uv => uv >= 925000 ? 15000 : 0);
                         s.Tuning.VfPart(part => part["offsets"] = FakeTuning.RealOffsets(15000));
                     }))
        {
            Assert.True(await Clocks(session, c => c.IsPoints));
        }

        // Applied as points that make a limit, it opens on that limit as before.
        await using (var session = await StartAsync(s => s.Tuning.ApplyElsewhere(new JsonObject
                     {
                         [FakeTuning.VfKey] = JsonSerializer.SerializeToNode(
                             VfSetting.OfPoints(VfShapes.LimitShape(Real(), 45000, 900000, FakeTuning.LaptopStepKhz)), JsonOptions.Wire),
                     })))
        {
            Assert.Equal((true, "+45 MHz", "900 mV"), await Clocks(session, c => (c.IsShape, c.OffsetText, c.LimitText)));
        }
    }

    [Fact]
    public async Task AnOffsetOffTheStepInForceIsShownAsItIsAndTheFirstChangeLandsOnAStep()
    {
        // Another program's +10 MHz at every point: off the step of 15 MHz.
        await using var session = await StartAsync(s => s.Tuning.SetVfElsewhere(FakeTuning.RealOffsets(10000)));

        Assert.Equal(("+10 MHz", true, false), await Clocks(session, c => (c.OffsetText, c.IsShape, c.Moved)));
        Assert.Equal(10000, await Clocks(session, c => c.Curve.OffsetAt(At900Mv)));

        // The slider's arrow up (one step from where it sits) lands on the step above; down on the step below.
        await Do(session, c => c.OffsetSteps += 1);
        Assert.Equal(("+15 MHz", true), await Clocks(session, c => (c.OffsetText, c.Moved)));
        await Do(session, c =>
        {
            c.Rest();
            c.OffsetSteps -= 1;
        });
        Assert.Equal("0 MHz", await Clocks(session, c => c.OffsetText));
        await Do(session, c =>
        {
            c.Rest();
            c.OffsetSteps += ClocksViewModel.OffsetLargeStep;
        });
        Assert.Equal("+75 MHz", await Clocks(session, c => c.OffsetText));

        // The same in the points mode: the point shows +10 MHz, and a key brings it to a step.
        await Do(session, c =>
        {
            c.Rest();
            c.Options[1].IsChecked = true;
            c.Curve.Selected = At900Mv;
        });
        Assert.Equal(("900 mV, 2250 MHz, +10 MHz", false), await Clocks(session, c => (c.Curve.SelectedText, c.Moved)));
        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal("900 mV, 2250 MHz, +15 MHz", await Clocks(session, c => c.Curve.SelectedText));
        await Do(session, c =>
        {
            c.Rest();
            c.Options[1].IsChecked = true;
            c.Curve.Selected = At900Mv;
            c.Curve.Press(Key.Down);
        });
        Assert.Equal("900 mV, 2250 MHz, 0 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // The points sent are as they stand: the other points keep the other program's +10 MHz,
        // which the service refuses as off its step, in its sentence. The window does not judge it.
        await session.ApplyAsync();
        var sent = Setting(Sent(session)![FakeTuning.VfKey]!).Offsets!;
        Assert.Equal((0L, 10000L), (sent.Points[At900Mv].OffsetKhz, sent.Points[0].OffsetKhz));
        var shot = await session.Shot();
        Assert.True(shot.MessageIsError);
        Assert.Equal(
            "Not applied. The V/F curve moves in steps of 15 MHz on this GPU: the offset of point 1 (460 mV), +10 MHz, " +
            "is not one (the nearest are 0 MHz and +15 MHz).",
            shot.Message);

        // In the shape mode the shape replaces every offset: the first change sent is on the step everywhere.
        await Do(session, c =>
        {
            c.Rest();
            c.OffsetSteps += 1;
        });
        await session.ApplyAsync();
        Assert.Equal(Shape(15000, null).ToJsonString(), Sent(session)![FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal("Applied and read back: the V/F curve is now offset +15 MHz.", (await session.Shot()).Message);
    }

    [Fact]
    public async Task InThePointsModeTheKeysMoveTheSelectionAndTheOffsetInTheControlsStep()
    {
        await using var session = await StartAsync();
        await Do(session, c => c.Options[1].IsChecked = true);
        Assert.True(await Clocks(session, c => c.IsPoints));

        await Do(session, c =>
        {
            // The selection starts in the middle of the curve: go to point 72.
            while (c.Curve.Selected < At900Mv) Assert.True(c.Curve.Press(Key.Right));
            while (c.Curve.Selected > At900Mv) Assert.True(c.Curve.Press(Key.Left));
        });
        Assert.Equal("900 mV, 2250 MHz, 0 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // Up and Down: one step of 15 MHz. The next point runs at 2265 MHz, so +15 MHz is as far as it goes.
        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal("900 mV, 2250 MHz, +15 MHz", await Clocks(session, c => c.Curve.SelectedText));
        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal("900 mV, 2250 MHz, +15 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // Page Down, five steps: the point before runs at 2220 MHz, so -30 MHz is as far as it goes.
        await Do(session, c => c.Curve.Press(Key.PageDown));
        Assert.Equal("900 mV, 2250 MHz, -30 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // A drag far away stops where the rules do, on a step; near, it lands on the nearest step.
        Assert.False(await Clocks(session, c => c.Curve.MoveTo(At900Mv, -5_000_400)));
        Assert.True(await Clocks(session, c => c.Curve.MoveTo(At900Mv, 8_000)));
        Assert.Equal(15000, await Clocks(session, c => c.Curve.OffsetAt(At900Mv)));

        // The top point is held up by nothing but the range, brought inward to the step.
        await Do(session, c =>
        {
            c.Curve.Selected = 125;
            for (var i = 0; i < 100; i++) c.Curve.Press(Key.PageUp);
        });
        Assert.Equal("1240 mV, 2595 MHz, +990 MHz", await Clocks(session, c => c.Curve.SelectedText));
        // The point before it cannot go below its own neighbour on the flat top; a key the mode does not use is not taken.
        await Do(session, c =>
        {
            Assert.True(c.Curve.Press(Key.Left));
            Assert.True(c.Curve.Press(Key.Down));
            Assert.False(c.Curve.Press(Key.End));
        });
        Assert.Equal("1235 mV, 2595 MHz, 0 MHz", await Clocks(session, c => c.Curve.SelectedText));

        // The points mode sends the points, not a shape.
        await session.ApplyAsync();
        var sent = Setting(Sent(session)![FakeTuning.VfKey]!);
        Assert.Null(sent.Shape);
        var points = sent.Points!;
        Assert.Equal(Enumerable.Range(1, 126).Select(i => (long)i), points.Select(p => p.Index));
        Assert.Equal((15000L, 990000L), (points[At900Mv].OffsetKhz, points[^1].OffsetKhz));
        Assert.Equal(2, sent.Offsets!.Changed);
        Assert.False((await session.Shot()).MessageIsError);
        Assert.Equal("Applied and read back: the V/F curve is now changed at 2 points.", (await session.Shot()).Message);
        // Read again, the curve is still of neither shape: the page stays in the points mode.
        Assert.True(await Clocks(session, c => c.IsPoints));
    }

    [Fact]
    public async Task OnACurveWithAStepOfOneMegahertzThePointsMoveByOne()
    {
        await using var session = await StartAsync(step: 1000);
        await Do(session, c =>
        {
            c.Options[1].IsChecked = true;
            c.Curve.Selected = At900Mv;
        });

        await Do(session, c => c.Curve.Press(Key.Up));
        Assert.Equal("900 mV, 2250 MHz, +1 MHz", await Clocks(session, c => c.Curve.SelectedText));
        await Do(session, c => c.Curve.Press(Key.PageUp));
        Assert.Equal("900 mV, 2250 MHz, +6 MHz", await Clocks(session, c => c.Curve.SelectedText));
        await Do(session, c =>
        {
            c.Curve.Press(Key.PageUp);
            c.Curve.Press(Key.PageUp);
        });
        Assert.Equal("900 mV, 2250 MHz, +15 MHz", await Clocks(session, c => c.Curve.SelectedText));
        Assert.True(await Clocks(session, c => c.Curve.MoveTo(At900Mv, 7_400)));
        Assert.Equal(7000, await Clocks(session, c => c.Curve.OffsetAt(At900Mv)));
    }

    [Fact]
    public async Task ThePointsCannotBeMovedWhileThePageMayNotChangeTheCurve()
    {
        await using var session = await StartAsync(s => s.Tuning.LimitControl(FakeTuning.VfKey, c =>
        {
            c["state"] = "read_only";
            c["note"] = "this graphics driver offers no way to set the V/F curve";
        }));

        Assert.Equal(
            (true, false, false, "Read-only: this graphics driver offers no way to set the V/F curve."),
            await Clocks(session, c => (c.HasCurve, c.CanChange, c.CanChoose, c.Note)));
        await Do(session, c =>
        {
            c.OffsetSteps = 6;
            c.Options[1].IsChecked = true;
        });
        Assert.Equal(("0 MHz", true, false), await Clocks(session, c => (c.OffsetText, c.IsShape, c.Moved)));
        Assert.False(await Clocks(session, c => c.Curve.MoveTo(10, 15000)));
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
        await Do(session, c => c.OffsetSteps = 2);
        await session.ApplyAsync();
        Assert.Equal(
            "Applied and read back: the V/F curve is now offset +30 MHz. This is the first confirmed change on this GPU and driver.",
            (await session.Shot()).Message);
        Assert.Equal("", await Clocks(session, c => c.FirstChange));
    }

    [Fact]
    public async Task PutBackReturnsTheCurveAndThePageRestsOnIt()
    {
        await using var session = await StartAsync();

        await Do(session, c => Offset(c, 90000));
        await session.ApplyAsync();
        Assert.True((await session.Shot()).CanPutBack);
        await session.PutBackAsync();
        Assert.Equal("Put back: the V/F curve is the GPU's own again, as it was before this app's first change.", (await session.Shot()).Message);
        Assert.Equal(("0 MHz", false, "", TuningViewModel.NotTunedWord), await Clocks(session, c => (c.OffsetText, c.Moved, c.Caption, c.Word)));

        // A pending change goes back on Put back too, as a moved slider does.
        await Do(session, c => Offset(c, 30000));
        await session.ApplyAsync();
        await Do(session, c => Offset(c, 60000));
        await session.PutBackAsync();
        Assert.Equal(("0 MHz", false), await Clocks(session, c => (c.OffsetText, c.Moved)));
    }

    [Fact]
    public async Task ARefusalIsShownInTheServicesSentence()
    {
        await using var session = await StartAsync();

        // A limit at the curve's second point, with +90 MHz: the service makes the shape, and the
        // points above it need more than -990 MHz.
        await Do(session, c =>
        {
            Offset(c, 90000);
            c.LimitPosition = 0;
        });
        Assert.Equal("460 mV", await Clocks(session, c => c.LimitText));
        await session.ApplyAsync();
        var shot = await session.Shot();
        Assert.True(shot.MessageIsError);
        Assert.Equal(
            "Not applied. The offset of point 32 (650 mV), -1005 MHz, is outside the -990 MHz to +990 MHz this GPU allows for the V/F curve.",
            shot.Message);
        // The change stays pending, as a refused slider's does.
        Assert.True(await Clocks(session, c => c.Moved));
        Assert.Equal(TuningViewModel.NotTunedWord, await Clocks(session, c => c.Word));
    }

    [Fact]
    public async Task AProfileHoldsTheShapeAsAskedAndNamesIt()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            Offset(c, 45000);
            c.LimitPosition = At900Mv;
        });
        await session.SaveProfileAsync("Undervolt");
        // Saved from the shape mode: the shape, not its points.
        var stored = session.Tuning.Stored("Undervolt")!;
        Assert.Equal(Shape(45000, 900000).ToJsonString(), stored["values"]![FakeTuning.VfKey]!.ToJsonString());
        Assert.Equal(
            "Saved the profile Undervolt: GPU temperature limit 87 °C, V/F curve offset +45 MHz, voltage limit 900 mV.",
            (await session.Section()).Message);
        Assert.Equal(
            "Temperature 87 °C · V/F curve offset +45 MHz, voltage limit 900 mV",
            await session.Ui.Run(() => session.Card.Profiles.Single(p => p.Name == "Undervolt").ShortValues));
        Assert.Equal("GPU temperature limit 87 °C, V/F curve offset +45 MHz, voltage limit 900 mV", (await session.Row("Undervolt")).Values);
        // A clock: the service does not let it be applied at start.
        Assert.False((await session.Row("Undervolt")).CanSetAtStart);

        // Applied, it is on trial, and the page shows the shape it holds.
        await session.ApplyProfileAsync("Undervolt");
        // (The temperature limit of the example is not yet confirmed: the line goes on to say so.)
        Assert.StartsWith(
            "Applied the profile Undervolt and read back: the GPU temperature limit is now 87 °C and " +
            "the V/F curve is now offset +45 MHz, voltage limit 900 mV. ",
            (await session.Section()).Message);
        Assert.Equal(
            (TuningViewModel.OnTrialWord, "+45 MHz", "900 mV", false),
            await Clocks(session, c => (c.Word, c.OffsetText, c.LimitText, c.Moved)));
    }

    [Fact]
    public async Task AProfileSavedFromThePointsModeHoldsThePoints()
    {
        await using var session = await StartAsync();

        await Do(session, c =>
        {
            c.Options[1].IsChecked = true;
            c.Curve.Selected = At900Mv;
            c.Curve.Press(Key.Up);
        });
        await session.SaveProfileAsync("One point");
        var stored = Setting(session.Tuning.Stored("One point")!["values"]![FakeTuning.VfKey]!);
        Assert.Null(stored.Shape);
        Assert.Equal((126, 1), (stored.Points!.Count, stored.Offsets!.Changed));
        Assert.Equal(15000, stored.Points[At900Mv].OffsetKhz);
        Assert.Equal(
            "Temperature 87 °C · V/F curve changed at 1 point",
            await session.Ui.Run(() => session.Card.Profiles.Single(p => p.Name == "One point").ShortValues));
    }

    [Fact]
    public void TheProfilesWordsNameEachShape()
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
        Assert.Equal("V/F curve offset +45 MHz", Short(ShapeOf(45000, null)));
        Assert.Equal("V/F curve offset +45 MHz, voltage limit 900 mV", Short(ShapeOf(45000, 900000)));
        Assert.Equal("V/F curve voltage limit 950 mV", Short(ShapeOf(0, 950000)));
        // As it was asked, whatever point the service would take it at.
        Assert.Equal("V/F curve offset +45 MHz, voltage limit 905 mV", Short(ShapeOf(45000, 905000)));
        Assert.Equal("V/F curve the GPU's own", Short(ShapeOf(0, null)));
        Assert.Equal("V/F curve offset -30 MHz", Long(ShapeOf(-30000, null)));

        // Points are said as the shape they make on the GPU's curve, on its step: a limit in a flat
        // stretch at the stretch's last point, as the service says it.
        Assert.Equal("V/F curve offset +45 MHz", Short(Points(VfShapes.OffsetShape(real, 45000))));
        Assert.Equal("V/F curve voltage limit 1010 mV", Short(Points(VfShapes.LimitShape(real, 0, 1000000, step))));
        var twelve = VfOffsets.Of(real.Where(p => p.Editable).Select(p => new VfOffset(p.Index, p.Index is > 20 and <= 32 ? 15000 : 0)));
        Assert.Equal("V/F curve changed at 12 points", Short(Points(twelve)));
        Assert.Equal("V/F curve the GPU's own", Short(Points(VfShapes.OffsetShape(real, 0))));

        // Without the curve (another GPU's profile) a voltage limit of points cannot be told from
        // another curve (point 75, at 2295 MHz of its own, keeps 0 MHz); a shape can.
        Assert.Equal("V/F curve changed at 125 points",
            TuningViewModel.ShortProfileValues(Values(Points(VfShapes.LimitShape(real, 45000, 900000, step)))));
        Assert.Equal("V/F curve offset +45 MHz, voltage limit 900 mV", TuningViewModel.ShortProfileValues(Values(ShapeOf(45000, 900000))));
        Assert.Equal("V/F curve offset +45 MHz", TuningViewModel.ShortProfileValues(Values(Points(VfShapes.OffsetShape(real, 45000)))));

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
    public async Task TheMemoryClockOffsetsRowIsOnThisPageAndNotOnTheLimitsPage()
    {
        await using var session = await TuningSession.StartAsync(s => s.Tuning.ServeLimits());

        // The page exists for the memory clock offset alone, without the curve's card.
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
        await session.MoveLimit(ControlId.MemClockOffset, 150000);
        await Do(session, c => Offset(c, 45000));
        await session.ApplyAsync();
        var sent = Sent(session)!.AsObject();
        Assert.Equal([FakeTuning.VfKey, FakeTuning.MemClockOffsetKey], sent.Select(field => field.Key).OrderByDescending(k => k));
        Assert.Equal(
            "Applied and read back: the memory clock offset is now +150 MHz and the V/F curve is now offset +45 MHz. " +
            "This is the first confirmed change of the memory clock offset on this GPU and driver.",
            (await session.Shot()).Message);
    }

    [Fact]
    public async Task AnUnverifiedMemoryClockOffsetSaysItsTestOnThisPageNotOnTheLimitsPage()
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
    public async Task AMemoryClockOffsetThatCannotBeChangedIsALineInItsCard()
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
            (true, false, true, "Memory clock offset: 0 MHz. Read-only: the GPU reports no range for it."),
            await session.Ui.Run(() => (session.Card.Clocks.HasMemClock, session.Card.Clocks.MemClockIsMain,
                session.Card.Clocks.MemClockIsLine, session.Card.Clocks.MemClock!.DetailsLine)));
        // Not among the Limits page's rows, whose Details list the limits that cannot be changed.
        Assert.DoesNotContain(ControlId.MemClockOffset, await session.Ui.Run(() => session.Card.LimitsPageRows.Select(r => r.Id).ToList()));
    }
}
