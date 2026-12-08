using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The limits under the temperature limit on the Tuning card, against the fake service with
/// the controls of the <c>get_controls</c> example: one row each, what an Apply sends and what
/// the card says about it.
/// </summary>
public sealed class TuningLimitsTests
{
    private const string FirstChangeNote =
        "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
        "read back and can be put back.";

    private static Task<TuningSession> StartAsync(Action<TuningSession>? stage = null) =>
        TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            stage?.Invoke(s);
        });

    private static JsonNode? Sent(TuningSession session, int index = -1)
    {
        var requests = session.Tuning.Requests(Methods.Apply);
        return requests[index < 0 ? requests.Count + index : index]["params"]!["values"];
    }

    [Fact]
    public void ARowOfTheWireExampleShowsEveryPartOfIt()
    {
        // Under the temperature limit, in the order of the service's answer; see the tests below.
        var example = FakeService.Example(Methods.GetControls)["result"]!["controls"]!.AsArray();
        Assert.Equal(
            // Each control after the temperature limit has its row, the memory clock offset last
            // (the test below shows each row).
            ["gpu_temp_limit", "power_limit", "core_rail_current_limit", "platform_envelope", "mem_clock_offset"],
            example.Select(c => c!["id"]!.GetValue<string>()));
    }

    [Fact]
    public async Task EachLimitOfTheExampleHasItsRowInTheServicesOrder()
    {
        await using var session = await StartAsync();

        Assert.Equal(
            [ControlId.PowerLimit, ControlId.CoreRailCurrentLimit, ControlId.PlatformEnvelope, ControlId.MemClockOffset],
            await session.Ui.Run(() => session.Card.Limits.Select(row => row.Id).ToList()));

        Assert.Equal(
            new LimitShot(
                Name: "Power limit", IsUnavailable: false, UnavailableText: "", HasSlider: true,
                Minimum: 35000, Maximum: 150000, Position: 115000, ValueText: "115 W",
                MinimumText: "35 W", MaximumText: "150 W", CurrentText: "Now: 115 W", AppliedText: "",
                Note: "", CanMove: true, HasRaise: true,
                CautionFrom: (double)(105000m / 115000m), CautionTo: 1,
                FactoryMaximumText: "Factory maximum 140 W", IsAboveFactory: false),
            await session.LimitRow(ControlId.PowerLimit));
        Assert.Equal(
            new LimitShot(
                Name: "Core rail current limit", IsUnavailable: false, UnavailableText: "", HasSlider: true,
                Minimum: 1, Maximum: 120000, Position: 120000, ValueText: "120.0 A",
                MinimumText: "0.001 A", MaximumText: "120.0 A", CurrentText: "Now: 120.0 A", AppliedText: "",
                Note: "", CanMove: true, HasRaise: false, CautionFrom: 1, CautionTo: 1,
                FactoryMaximumText: "", IsAboveFactory: false),
            await session.LimitRow(ControlId.CoreRailCurrentLimit));
        // Unavailable: one muted line with the service's reason, and no slider.
        var envelope = await session.LimitRow(ControlId.PlatformEnvelope);
        Assert.True(envelope.IsUnavailable);
        Assert.False(envelope.HasSlider);
        Assert.Equal(
            "Platform power budget: not available on this GPU: this machine has no platform power controller.",
            envelope.UnavailableText);
        Assert.False(envelope.CanMove);
        // The memory clock offset: from the service's minimum to its maximum in its step, at 0,
        // every value in MHz with its sign; no factory maximum, so none of the raise's parts.
        Assert.Equal(
            new LimitShot(
                Name: "Memory clock offset", IsUnavailable: false, UnavailableText: "", HasSlider: true,
                Minimum: -2000000, Maximum: 6000000, Position: 0, ValueText: "0 MHz",
                MinimumText: "-2000 MHz", MaximumText: "+6000 MHz", CurrentText: "Now: 0 MHz", AppliedText: "",
                Note: "", CanMove: true, HasRaise: false, CautionFrom: 1, CautionTo: 1,
                FactoryMaximumText: "", IsAboveFactory: false),
            await session.LimitRow(ControlId.MemClockOffset));
        var (step, large, factory, isMain, caption, testNote) = await session.Ui.Run(() =>
        {
            var row = session.Card.Limits.Single(r => r.Id == ControlId.MemClockOffset);
            return (row.SliderStep, row.SliderLargeStep, row.FactoryText, row.IsMain, row.AppliedCaption, row.TestNote);
        });
        Assert.Equal(1000, step);
        Assert.Equal(10000, large);
        Assert.Equal("-2000 MHz to +6000 MHz", factory);
        Assert.True(isMain);
        Assert.Equal("", caption);
        // Unverified, with the service's note, which is the power limit's: said once for the page.
        Assert.Equal(FirstChangeNote, testNote);

        // The temperature limit and the power limit both say the first change is a test: the
        // note at the top says it, and it is not said again.
        var shot = await session.Shot();
        Assert.Equal(FirstChangeNote, shot.StateNote);
        Assert.Equal("", await session.Ui.Run(() => session.Card.TestNote));
        Assert.True(await session.Ui.Run(() => session.Card.HasApplyNote));
        Assert.True(shot.CanApply);
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }

    [Fact]
    public async Task EachStateOfALimitIsShownAsItIs()
    {
        await using var session = await StartAsync(s =>
        {
            // The temperature limit is confirmed; two limits are not, with the same note.
            s.Tuning.Control(c => { c["state"] = "available"; c["note"] = null; });
            s.Tuning.LimitControl("core_rail_current_limit", c =>
            {
                c["state"] = "unverified";
                c["note"] = "not yet confirmed on this GPU model and driver: the first change is a test that is read back and can be put back";
            });
            s.Tuning.AddControl(new JsonObject
            {
                ["id"] = "input_current_limit", ["state"] = "read_only", ["unit"] = "milliamperes",
                ["min"] = 1000, ["max"] = 12434, ["step"] = 100, ["current"] = 12434, ["applied"] = null,
                ["reduce_only"] = false, ["note"] = "this driver offers no way to set it", ["ceiling"] = null,
            });
            s.Tuning.AddControl(new JsonObject
            {
                ["id"] = "memory_rail_current_limit", ["state"] = "available", ["unit"] = "milliamperes",
                ["min"] = 1000, ["max"] = 30000, ["step"] = null, ["current"] = 20000, ["applied"] = null,
                ["reduce_only"] = false, ["note"] = null, ["ceiling"] = null,
            });
            s.Tuning.LimitControl("platform_envelope", c => c["reason"] = null);
        });

        // Unverified: the note is said once for the card.
        Assert.Equal("", (await session.Shot()).StateNote);
        Assert.Equal(FirstChangeNote, await session.Ui.Run(() => session.Card.TestNote));
        Assert.Equal("", (await session.LimitRow(ControlId.PowerLimit)).Note);
        Assert.Equal("", (await session.LimitRow(ControlId.CoreRailCurrentLimit)).Note);

        // Read-only: the value, the service's note, and a slider that cannot be moved.
        var input = await session.LimitRow(ControlId.InputCurrentLimit);
        Assert.True(input.HasSlider);
        Assert.False(input.CanMove);
        Assert.Equal("12.434 A", input.ValueText);
        Assert.Equal("Now: 12.434 A", input.CurrentText);
        Assert.Equal("Read-only: this driver offers no way to set it.", input.Note);
        Assert.Equal(12434, await session.MoveLimit(ControlId.InputCurrentLimit, 5000));

        // No usable range: no slider, as the temperature limit is shown without one.
        var memory = await session.LimitRow(ControlId.MemoryRailCurrentLimit);
        Assert.False(memory.HasSlider);
        Assert.False(memory.CanMove);
        Assert.Equal("n/a", memory.ValueText);
        Assert.Equal("Now: 20.0 A", memory.CurrentText);
        Assert.Equal(LimitRowViewModel.NoUsableRange, memory.Note);

        // Unavailable without a reason.
        Assert.Equal(
            "Platform power budget: not available on this GPU.",
            (await session.LimitRow(ControlId.PlatformEnvelope)).UnavailableText);
    }

    [Fact]
    public async Task ApplySendsExactlyTheMovedSlidersAndTheCardSaysWhatEachCameTo()
    {
        await using var session = await StartAsync();

        Assert.Equal(100000, await session.MoveLimit(ControlId.PowerLimit, 100400));
        Assert.Equal(100000, await session.MoveLimit(ControlId.CoreRailCurrentLimit, 100030));
        await session.ApplyAsync();

        // The temperature limit was not moved, so it is not sent.
        Assert.Equal(
            "{\"power_limit_mw\":100000,\"core_rail_current_limit_ma\":100000}",
            Sent(session)!.ToJsonString());
        var shot = await session.Shot();
        Assert.Equal(
            "Applied and read back: the power limit is now 100 W and the core rail current limit is now " +
            "100.0 A. This is the first confirmed change of the power limit on this GPU and driver.",
            shot.Message);
        Assert.False(shot.MessageIsError);
        Assert.Equal(
            $"Applied by this app: power limit 100 W, core rail current limit 100.0 A, since " +
            $"{Format.LocalTime(1762790401)}. Put back returns the power limit to 115 W and the core rail " +
            "current limit to 120.0 A, the values from before this app's first change.",
            shot.AppliedLine);

        // Every slider rests on what is applied now.
        var power = await session.LimitRow(ControlId.PowerLimit);
        Assert.Equal(100000, power.Position);
        Assert.Equal("Now: 100 W", power.CurrentText);
        Assert.Equal("", power.AppliedText);

        // With no slider moved, Apply does what it did before: the temperature limit's value.
        // What was applied to the others stays applied: the outcome is one line about what was
        // sent, and each row says what is applied on it (the owner's item 5).
        await session.ApplyAsync();
        Assert.Equal("{\"gpu_temp_limit_mc\":87000}", Sent(session)!.ToJsonString());
        Assert.Equal(
            "Applied and read back: the GPU temperature limit is now 87 °C. This is the first confirmed " +
            "change on this GPU and driver.",
            (await session.Shot()).Message);
        Assert.Equal(
            ["Applied · before 115 W", "Applied · before 120.0 A"],
            await session.Ui.Run(() => session.Card.Limits
                .Where(row => row.Id is ControlId.PowerLimit or ControlId.CoreRailCurrentLimit)
                .Select(row => row.AppliedCaption).ToList()));

        // The temperature limit moved together with a limit: both are sent, in one apply.
        await session.MoveSlider(80);
        await session.MoveLimit(ControlId.PowerLimit, 90000);
        await session.ApplyAsync();
        Assert.Equal("{\"gpu_temp_limit_mc\":80000,\"power_limit_mw\":90000}", Sent(session)!.ToJsonString());
        Assert.Equal(3, session.Tuning.Count(Methods.Apply));

        // Put back is unchanged and puts everything back.
        await session.PutBackAsync();
        Assert.Equal(
            "Put back: the GPU temperature limit is 87 °C, the power limit is 115 W and the core rail " +
            "current limit is 120.0 A again, as they were before this app's first change.",
            (await session.Shot()).Message);
        Assert.Equal(115000, (await session.LimitRow(ControlId.PowerLimit)).Position);
    }

    [Fact]
    public async Task ARefusalIsGivenInTheServicesWordsAndTheMovedValueStays()
    {
        await using var session = await StartAsync();
        session.Tuning.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.Apply
                ? FakeService.Error("readback_mismatch")
                : null);

        await session.MoveLimit(ControlId.PowerLimit, 90000);
        await session.ApplyAsync();

        var shot = await session.Shot();
        Assert.True(shot.MessageIsError);
        Assert.StartsWith("Not applied. ", shot.Message);
        Assert.Equal(
            "Not applied. " + Format.Sentence(FakeService.Error("readback_mismatch")["error"]!["message"]!.GetValue<string>()),
            shot.Message);
        var power = await session.LimitRow(ControlId.PowerLimit);
        Assert.Equal(90000, power.Position);
        Assert.Equal("Now: 115 W", power.CurrentText);

        // Pressed again, the same moved value goes out again.
        session.Tuning.Respond = null;
        await session.ApplyAsync();
        Assert.Equal("{\"power_limit_mw\":90000}", Sent(session)!.ToJsonString());
    }

    [Fact]
    public async Task AMovedValueStaysAcrossAReadAndTheTextsFollowTheService()
    {
        await using var session = await StartAsync();

        await session.MoveLimit(ControlId.PowerLimit, 90000);
        // Someone else applies a power limit; the service says so.
        session.Tuning.ApplyElsewhere(new JsonObject { ["power_limit_mw"] = 120000 });
        await session.PushTuningEventAsync();
        await session.Ui.Until(
            () => session.Card.Limits[0].CurrentText == "Now: 120 W", "the row shows the new value");

        var power = await session.LimitRow(ControlId.PowerLimit);
        Assert.Equal(90000, power.Position);
        Assert.Equal("90 W", power.ValueText);
        Assert.Equal("", power.AppliedText); // applied and current are the same

        // The hardware moved away from what was applied: both are said.
        session.Tuning.LimitControl("power_limit", c => c["current"] = 110000);
        await session.PushTuningEventAsync();
        await session.Ui.Until(
            () => session.Card.Limits[0].CurrentText == "Now: 110 W", "the row shows the value now");
        power = await session.LimitRow(ControlId.PowerLimit);
        Assert.Equal("Applied by this app: 120 W", power.AppliedText);
        Assert.Equal(90000, power.Position);

        // Another GPU and back: the choice that was not applied went with the selection.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Empty(await session.Ui.Run(() => session.Card.Limits.ToList()));
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        Assert.Equal(120000, (await session.LimitRow(ControlId.PowerLimit)).Position);
    }

    [Fact]
    public async Task AControlThisVersionDoesNotKnowIsNotOfferedAndCostsNothing()
    {
        await using var session = await StartAsync(s =>
        {
            JsonObject Unknown(string id) => new()
            {
                ["id"] = id, ["state"] = "available", ["unit"] = "kilohertz", ["min"] = 0, ["max"] = 100,
                ["step"] = 1, ["current"] = 0, ["applied"] = null, ["reduce_only"] = false, ["note"] = null,
                ["ceiling"] = null,
            };
            s.Tuning.AddControl(Unknown("fan_curve_v2"));
            s.Tuning.AddControl(Unknown("vf_curve"));
            // The same limit twice: the first one counts.
            var again = FakeService.Example(Methods.GetControls)["result"]!["controls"]![1]!.DeepClone().AsObject();
            again["current"] = 50000;
            s.Tuning.AddControl(again);
        });

        Assert.Equal(
            [ControlId.PowerLimit, ControlId.CoreRailCurrentLimit, ControlId.PlatformEnvelope, ControlId.MemClockOffset],
            await session.Ui.Run(() => session.Card.Limits.Select(row => row.Id).ToList()));
        Assert.Equal("Now: 115 W", (await session.LimitRow(ControlId.PowerLimit)).CurrentText);
        var shot = await session.Shot();
        Assert.Equal(FirstChangeNote, shot.StateNote);
        Assert.True(shot.CanApply);
        Assert.Equal("Nothing is applied by this app.", shot.AppliedLine);
    }

    [Fact]
    public async Task WhileACallRunsNoSliderMoves()
    {
        await using var session = await StartAsync();
        var answer = new TaskCompletionSource<JsonNode?>(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Tuning.Respond = request => request["method"]!.GetValue<string>() == Methods.Apply
            ? answer.Task
            : Task.FromResult<JsonNode?>(null);

        await session.MoveLimit(ControlId.PowerLimit, 90000);
        var applying = session.ApplyAsync();
        await session.Ui.Until(() => !session.Card.Limits[0].CanMove, "the sliders are held");
        Assert.Equal(90000, await session.MoveLimit(ControlId.PowerLimit, 60000));
        answer.SetResult(null);
        await applying;
        await session.Ui.Until(() => session.Card.Limits[0].CanMove, "the sliders are free again");
    }
}
