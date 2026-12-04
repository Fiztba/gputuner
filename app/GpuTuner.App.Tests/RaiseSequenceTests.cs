using System.ComponentModel;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The raise on the Limits page (docs/ARCHITECTURE.md, "Raising above factory, on the Limits
/// page"): how far the sliders reach for each state of the override, and the one sequence Apply
/// runs above the maximum in force, against the fake service only. Every call goes to the fake:
/// nothing here reloads a driver, writes a registry value or raises a limit.
/// </summary>
public sealed class RaiseSequenceTests
{
    internal const long PowerFactory = 175000;
    internal const long CoreFactory = 189000;
    internal const long InputFactory = 12434;
    internal const long PowerEnd = 262000;
    internal const long CoreEnd = 283000;
    internal const long InputEnd = 18700;

    /// <summary>
    /// A session whose first GPU has the development laptop's factory maximums (175 W, 189 A,
    /// 12.434 A), no ceiling raised, and an override with a map and nothing in the key.
    /// </summary>
    internal static Task<OverrideSession> StartAsync(
        Action<OverrideSession>? more = null, bool elevated = true, bool proofPassed = false, bool allow = false,
        JsonObject? state = null, UiThread? ui = null, TimeSpan? callTimeout = null) =>
        OverrideSession.StartAsync(s =>
        {
            s.Elevated = elevated;
            s.Fake.Auto = true;
            s.Fake.State(state ?? FakeOverride.Clean(proofPassed));
            s.Fake.Allow = allow;
            s.TuningFake = Laptop();
            more?.Invoke(s);
        }, callTimeout: callTimeout, ui: ui);

    /// <summary>The tuning side with the development laptop's factory maximums.</summary>
    internal static FakeTuning Laptop()
    {
        var tuning = new FakeTuning { OverrideLevel = true };
        tuning.ServeLimits();
        tuning.LimitControl("power_limit", c =>
        {
            c["state"] = "available";
            c["note"] = null;
            c["max"] = PowerFactory;
            c["current"] = PowerFactory;
            c["ceiling"] = null;
        });
        tuning.LimitControl("core_rail_current_limit", c =>
        {
            c["max"] = CoreFactory;
            c["current"] = CoreFactory;
        });
        tuning.AddControl(new JsonObject
        {
            ["id"] = "input_current_limit", ["state"] = "available", ["unit"] = "milliamperes", ["min"] = 1000,
            ["max"] = InputFactory, ["step"] = 100, ["current"] = InputFactory, ["applied"] = null, ["reduce_only"] = false,
            ["note"] = null, ["ceiling"] = null,
        });
        return tuning;
    }

    internal static LimitRowViewModel Row(OverrideSession s, ControlId id) => s.Tuning.Limits.Single(r => r.Id == id);

    /// <summary>Waits until the Limits page shows what the override's state says, on a connection.</summary>
    internal static Task Shown(OverrideSession s) =>
        s.Ui.Until(() => s.Window.IsConnected && s.Page.IsIdle && s.Tuning.Limits.Count >= 3 && !s.Tuning.IsCalling, "the Limits page is read");

    /// <summary>Moves the power slider to <paramref name="value"/>, as the user would.</summary>
    internal static Task Move(OverrideSession s, ControlId id, long value) =>
        s.Ui.Run(() => Row(s, id).Position = value);

    /// <summary>Presses Apply and waits until the raise and the apply after it have ended.</summary>
    internal static async Task Apply(OverrideSession s)
    {
        s.KeepServing();
        await s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        await s.Ui.RunAsync(() => s.Tuning.Raising);
        await s.Ui.Until(() => s.Tuning.Phase == RaisePhase.Idle && !s.Tuning.IsCalling && s.Window.IsConnected, "the raise has ended");
        await s.Settled();
    }

    /// <summary>Every line the outcome line showed, in order, while <paramref name="run"/> ran.</summary>
    internal static async Task<List<string>> Lines(OverrideSession s, Func<Task> run)
    {
        var lines = new List<string>();
        PropertyChangedEventHandler handler = (_, e) =>
        {
            if (e.PropertyName != nameof(TuningViewModel.OutcomeText)) return;
            var text = s.Tuning.OutcomeText;
            if (text.Length > 0 && (lines.Count == 0 || lines[^1] != text)) lines.Add(text);
        };
        await s.Ui.Run(() => s.Tuning.PropertyChanged += handler);
        try
        {
            await run();
        }
        finally
        {
            await s.Ui.Run(() => s.Tuning.PropertyChanged -= handler);
        }

        return lines;
    }

    /// <summary>The override methods that change something, in the order they were asked.</summary>
    internal static List<string> Changes(OverrideSession s) => s.Fake.Asked()
        .Where(m => m is Methods.ApplyOverride or Methods.RemoveOverride or Methods.ReloadDriver or Methods.KeepOverride
            or Methods.SetAllowUnvalidatedOverrides or Methods.ReadFirmwareImage or Methods.PutFirmwareImage
            or Methods.RemoveForeignOverride)
        .ToList();

    private static long Ceiling(JsonNode request, string field) => request["params"]!["request"]![field]!.GetValue<long>();

    // The sliders' ends, for each state of the override.

    [Fact]
    public async Task WithNoRaiseTheSlidersReachTheEndsOfRuleOne()
    {
        await using var s = await StartAsync();
        await Shown(s);
        await s.Ui.Run(() =>
        {
            Assert.Equal(PowerEnd, Row(s, ControlId.PowerLimit).SliderMaximum);
            Assert.Equal(CoreEnd, Row(s, ControlId.CoreRailCurrentLimit).SliderMaximum);
            Assert.Equal(InputEnd, Row(s, ControlId.InputCurrentLimit).SliderMaximum);
            // The maximum in force is still the factory's; nothing above it is applied as it is.
            Assert.Equal(PowerFactory, Row(s, ControlId.PowerLimit).InForce);
            Assert.False(s.Tuning.HasObstacle);
            Assert.False(s.Tuning.HasRaisedLine);
            Assert.False(s.Tuning.HasRightsNote);
        });
    }

    public static TheoryData<string, long, long, bool> States() => new()
    {
        // status, power slider's top, input current's top, whether something stands in the way of a move above
        { "on trial at the ends", PowerEnd, InputEnd, false },
        { "on trial lower", 250000, 17000, false },
        { "kept", PowerEnd, InputEnd, false },
        { "written and waiting", PowerEnd, InputEnd, true },
        { "removal pending", PowerEnd, InputEnd, true },
        { "failed proof", PowerFactory, InputFactory, false },
        { "another program's values", PowerEnd, InputEnd, true },
        { "state not read", PowerFactory, InputFactory, false },
    };

    private static JsonObject StateFor(string name)
    {
        switch (name)
        {
            case "on trial at the ends": return FakeOverride.Raised("on_trial", PowerEnd, CoreEnd, InputEnd);
            case "on trial lower": return FakeOverride.Raised("on_trial", 250000, null, 17000);
            case "kept": return FakeOverride.Raised("kept", PowerEnd, CoreEnd, InputEnd);
            case "written and waiting":
            {
                var state = FakeOverride.Raised("written", PowerEnd);
                state["own"]!["restart_needed"] = true;
                return state;
            }

            case "removal pending":
            {
                var state = FakeOverride.Clean(proofPassed: true);
                state["status"] = "removal_pending";
                return state;
            }

            case "failed proof":
            {
                var state = FakeOverride.Clean();
                state["proof"] = new JsonObject { ["passed"] = false, ["at_unix_s"] = 1763470920, ["text"] = "the maximum did not move" };
                return state;
            }

            case "another program's values": return FakeOverride.Example(Methods.GetOverride);
            default: return FakeOverride.Clean();
        }
    }

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfTheOverrideDecidesHowFarTheSlidersReach(string name, long powerTop, long inputTop, bool inTheWay)
    {
        await using var s = await StartAsync(more: x =>
        {
            if (name == "state not read")
            {
                x.Fake.Respond = request => Task.FromResult<JsonNode?>(
                    request["method"]!.GetValue<string>() == Methods.GetOverride ? FakeOverride.Refusal("not_found", "no such GPU") : null);
            }
        }, state: StateFor(name));
        if (name is "on trial at the ends" or "on trial lower" or "kept") await s.Ui.Run(() => s.Tuning.ReadAgain(FakeOverride.Gpu));
        await Shown(s);
        await s.Ui.Until(() => Row(s, ControlId.PowerLimit).SliderMaximum == powerTop, $"the power slider reaches {powerTop}");
        await s.Ui.Run(() => Assert.Equal(inputTop, Row(s, ControlId.InputCurrentLimit).SliderMaximum));

        // A move to the top, whatever it is: something in the way shows only when the top lies above what is in force.
        await Move(s, ControlId.PowerLimit, powerTop);
        await s.Ui.Run(() =>
        {
            Assert.Equal(inTheWay, s.Tuning.HasObstacle);
            if (inTheWay) Assert.False(s.Tuning.CanApply);
            if (name == "on trial lower") Assert.True(s.Page.HasLowerRaiseLine);
            if (name.StartsWith("on trial", StringComparison.Ordinal))
            {
                Assert.False(s.Tuning.HasRaisedLine);
                Assert.StartsWith("Maximums raised to ", s.Tuning.TrialTitle, StringComparison.Ordinal);
            }

            if (name == "kept") Assert.True(s.Tuning.HasRaisedLine);
        });
    }

    [Fact]
    public async Task NotElevatedTheSlidersStillReachButApplyIsOffAndTheLineSaysSo()
    {
        await using var s = await StartAsync(elevated: false);
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);
        await s.Ui.Run(() =>
        {
            Assert.Equal(PowerEnd, Row(s, ControlId.PowerLimit).SliderMaximum);
            Assert.Equal(TuningViewModel.AboveNeedsRights, s.Tuning.RightsNote);
            Assert.False(s.Tuning.CanApply);
        });
        await s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        Assert.Empty(Changes(s));
        Assert.Equal(0, s.Fake.Count(Methods.PlanOverride));
        Assert.Empty(s.RaiseQuestions);
    }

    // The sequence.

    [Fact]
    public async Task TheFirstRaiseProvesThenRaisesThenApplies()
    {
        await using var s = await StartAsync();
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);
        await s.Ui.Run(() => Assert.Equal(TuningViewModel.RaiseReloadsNote, s.Tuning.RightsNote));

        var lines = await Lines(s, () => Apply(s));

        // One question, the reload and the proof's minute in it.
        var question = Assert.Single(s.RaiseQuestions);
        Assert.Equal("Raise the factory maximum?", question.Title);
        Assert.Equal("Raise and reload", question.GoLabel);
        Assert.Contains("The power limit goes to 250 W, above its factory maximum of 175 W.", question.Text);
        Assert.Contains(TuningViewModel.FirstTimeWords, question.Text);
        Assert.True(question.HasDetails);
        // Where Apply begins the raise's sequence, the raise's question is the only one.
        Assert.Empty(s.AboveQuestions);

        // The switch, the proof (two reloads and the removal), the raise (the third), in that order.
        Assert.Equal(
            [
                Methods.SetAllowUnvalidatedOverrides, Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride,
                Methods.ReloadDriver, Methods.ApplyOverride, Methods.ReloadDriver,
            ],
            Changes(s));
        var applies = s.Fake.Requests(Methods.ApplyOverride);
        Assert.True(applies[0]["params"]!["request"]!["proof"]!.GetValue<bool>());
        Assert.Equal(PowerEnd, Ceiling(applies[1], "power_ceiling_mw"));
        Assert.Equal(CoreEnd, Ceiling(applies[1], "core_rail_ceiling_ma"));
        Assert.Equal(InputEnd, Ceiling(applies[1], "input_current_ceiling_ma"));

        // The ordinary apply of the moved limit, after the raise.
        var apply = s.TuningFake!.Requests(Methods.Apply).Last();
        Assert.Equal(250000, apply["params"]!["values"]!["power_limit_mw"]!.GetValue<long>());

        Assert.Contains(TuningViewModel.ProvingLine(1), lines);
        Assert.Contains(TuningViewModel.ProvingLine(2), lines);
        Assert.Contains(TuningViewModel.RaisingWithProofLine, lines);
        Assert.Contains(TuningViewModel.ApplyingLine, lines);
        Assert.True(lines.IndexOf(TuningViewModel.ProvingLine(1)) < lines.IndexOf(TuningViewModel.RaisingWithProofLine));
        await s.Ui.Run(() =>
        {
            // Said once, in the trial bar; the line under the title waits until it is kept.
            Assert.Equal(string.Empty, s.Tuning.RaisedLine);
            Assert.True(s.Tuning.HasTrial);
            Assert.Equal("Maximums raised to 262 W, 283.0 A and 18.7 A.", s.Tuning.TrialTitle);
            Assert.False(s.Tuning.OutcomeIsError);
        });
    }

    [Fact]
    public async Task AfterTheRaiseALimitAboveFactoryButWithinTheRaisedMaximumIsNotAskedAgain()
    {
        await using var s = await StartAsync(proofPassed: true, allow: true);
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);
        await Apply(s);
        Assert.Single(s.RaiseQuestions);
        var sent = s.TuningFake!.Count(Methods.Apply);

        await Move(s, ControlId.PowerLimit, 240000);
        await Apply(s);

        Assert.Single(s.RaiseQuestions);
        Assert.Empty(s.AboveQuestions);
        Assert.Equal(sent + 1, s.TuningFake!.Count(Methods.Apply));
    }

    [Fact]
    public async Task ALaterRaiseAsksWithoutTheProofAndReloadsOnce()
    {
        await using var s = await StartAsync(proofPassed: true, allow: true);
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        var lines = await Lines(s, () => Apply(s));

        var question = Assert.Single(s.RaiseQuestions);
        Assert.DoesNotContain(TuningViewModel.FirstTimeWords, question.Text);
        Assert.Equal([Methods.ApplyOverride, Methods.ReloadDriver], Changes(s));
        Assert.Contains(TuningViewModel.RaisingLine, lines);
        Assert.DoesNotContain(lines, l => l.Contains("of 3", StringComparison.Ordinal));
        Assert.Equal(250000, s.TuningFake!.Requests(Methods.Apply).Last()["params"]!["values"]!["power_limit_mw"]!.GetValue<long>());
    }

    [Fact]
    public async Task WithNoImageTheImageIsReadFirst()
    {
        await using var s = await StartAsync(proofPassed: true, allow: true, state: Withproof(FakeOverride.NoImage(FakeOverride.Gpu, possible: true)));
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        var lines = await Lines(s, () => Apply(s));

        Assert.Equal([Methods.ReadFirmwareImage, Methods.ApplyOverride, Methods.ReloadDriver], Changes(s));
        Assert.Equal(OverrideViewModel.ReadingImage, lines[0]);
    }

    private static JsonObject Withproof(JsonObject state)
    {
        state["proof"] = FakeOverride.ProofPassed();
        return state;
    }

    [Fact]
    public async Task SoftLimitsAreAskedAboutInAFewWordsWithTheServicesSentenceInTheDetailsAndAcknowledged()
    {
        const string text = "a power ceiling of 262.0 W is 1.5 times the factory maximum of 175.0 W";
        await using var s = await StartAsync(proofPassed: true, allow: true, more: x => x.Fake.PlanWarnings.Add(("far_above_factory", text)));
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        await Apply(s);

        var question = Assert.Single(s.RaiseQuestions);
        Assert.Contains(TuningViewModel.SoftLimitWords(OverrideWarningId.FarAboveFactory), question.Lines);
        Assert.DoesNotContain(Format.Sentence(text), question.Lines);
        Assert.StartsWith(Format.Sentence(text) + "\n\n", question.Details, StringComparison.Ordinal);
        var request = Assert.Single(s.Fake.Requests(Methods.ApplyOverride))["params"]!["request"]!;
        Assert.Equal("far_above_factory", Assert.Single(request["acknowledged"]!.AsArray())!.GetValue<string>());
    }

    [Fact]
    public async Task CancelMakesNoChangingCall()
    {
        await using var s = await StartAsync(more: x => x.RaiseAnswer = false);
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        await Apply(s);

        Assert.Single(s.RaiseQuestions);
        Assert.Empty(Changes(s));
        Assert.Equal(0, s.TuningFake!.Count(Methods.Apply));
        await s.Ui.Run(() =>
        {
            Assert.Equal(TuningViewModel.RaiseDeclined, s.Tuning.OutcomeText);
            Assert.False(s.Tuning.OutcomeIsError);
        });
    }

    public static TheoryData<string> Failures() =>
    [
        Methods.ReadFirmwareImage, Methods.PlanOverride, Methods.SetAllowUnvalidatedOverrides, "proof apply", "proof reload",
        Methods.RemoveOverride, "raise apply", "raise reload",
    ];

    [Theory]
    [MemberData(nameof(Failures))]
    public async Task EachStepThatIsRefusedStopsTheSequenceThereWithTheServicesWords(string step)
    {
        const string sentence = "the service refused this for a reason of its own";
        var proofApplies = 0;
        var reloads = 0;
        await using var s = await StartAsync(state: FakeOverride.NoImage(FakeOverride.Gpu, possible: true), more: x =>
            x.Fake.Respond = request =>
            {
                var method = request["method"]!.GetValue<string>();
                var refuse = method == step
                    || (method == Methods.ApplyOverride && ++proofApplies == (step == "proof apply" ? 1 : step == "raise apply" ? 2 : 0))
                    || (method == Methods.ReloadDriver && ++reloads == (step == "proof reload" ? 1 : step == "raise reload" ? 3 : 0));
                return Task.FromResult<JsonNode?>(refuse ? FakeOverride.Refusal("invalid_params", sentence) : null);
            });
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        await Apply(s);

        var asked = Changes(s);
        var last = step switch
        {
            "proof apply" or "raise apply" => Methods.ApplyOverride,
            "proof reload" or "raise reload" => Methods.ReloadDriver,
            _ => step,
        };
        if (step != Methods.PlanOverride) Assert.Equal(last, asked[^1]);
        else Assert.Equal([Methods.ReadFirmwareImage], asked);
        Assert.Equal(0, s.TuningFake!.Count(Methods.Apply));
        await s.Ui.Run(() =>
        {
            Assert.True(s.Tuning.OutcomeIsError);
            Assert.Contains(sentence, s.Tuning.OutcomeText, StringComparison.OrdinalIgnoreCase);
            // The step's own words, said once.
            Assert.DoesNotContain("The limits were not changed", s.Tuning.OutcomeText, StringComparison.Ordinal);
            Assert.DoesNotContain("Not changed.", s.Tuning.OutcomeText, StringComparison.Ordinal);
        });
    }

    [Fact]
    public async Task AReloadWindowsCannotDoNowStopsTheSequenceAndNothingIsTriedAgain()
    {
        await using var s = await StartAsync(proofPassed: true, allow: true, more: x => x.Fake.ReloadAnswer = "windows_restart_needed");
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        await Apply(s);

        Assert.Equal([Methods.ApplyOverride, Methods.ReloadDriver], Changes(s));
        await s.Ui.Run(() => Assert.StartsWith("Windows answered that it cannot restart the display adapter now", s.Tuning.OutcomeText, StringComparison.Ordinal));
    }

    [Fact]
    public async Task AnAnswerThatNeverComesIsSaidAsNotKnown()
    {
        await using var s = await StartAsync(proofPassed: true, allow: true, more: x => x.Fake.HangUpOnce.Add(Methods.ApplyOverride));
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);

        await Apply(s);

        Assert.Equal([Methods.ApplyOverride], Changes(s));
        await s.Ui.Run(() =>
        {
            Assert.Contains("not known", s.Tuning.OutcomeText, StringComparison.Ordinal);
            Assert.True(s.Tuning.OutcomeIsError);
        });
    }

    [Fact]
    public async Task ASecondApplyWhileTheSequenceRunsDoesNothing()
    {
        var release = new TaskCompletionSource();
        await using var s = await StartAsync(proofPassed: true, allow: true, more: x => x.Fake.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() == Methods.PlanOverride) await release.Task;
            return null;
        });
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);
        s.KeepServing();
        var first = s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        await s.Ui.Until(() => s.Tuning.Phase == RaisePhase.Checking, "the plan is asked for");
        await s.Ui.Run(() => Assert.False(s.Tuning.CanApply));
        await s.Ui.RunAsync(() => s.Tuning.ApplyAsync());
        release.SetResult();
        await first;
        await s.Ui.RunAsync(() => s.Tuning.Raising);
        await s.Settled();

        // One sequence: its plan before the question and its plan again before the raise.
        Assert.Equal(2, s.Fake.Count(Methods.PlanOverride));
        Assert.Single(s.RaiseQuestions);
        Assert.Single(s.Fake.Requests(Methods.ApplyOverride));
        Assert.Single(s.TuningFake!.Requests(Methods.Apply));
    }

    [Fact]
    public async Task OpeningRefreshingAndEventsNeverReadTheImageOrBeginARaise()
    {
        await using var s = await StartAsync(state: FakeOverride.NoImage(FakeOverride.Gpu, possible: true));
        await Shown(s);
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.LimitsPageIndex);
        await Move(s, ControlId.PowerLimit, 250000);
        await s.PushEventAsync();
        await s.Press(p => p.ReadAgainAsync());
        await s.Ui.Run(() => s.Tuning.ReadAgain(FakeOverride.Gpu));
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.OverviewPageIndex);
        await s.Ui.Run(() => s.Window.SelectedPage = MainViewModel.LimitsPageIndex);
        await Shown(s);

        Assert.Equal(0, s.Fake.Count(Methods.ReadFirmwareImage));
        Assert.Equal(0, s.Fake.Count(Methods.PlanOverride));
        Assert.Empty(Changes(s));
        Assert.Empty(s.RaiseQuestions);
    }

    // After the raise: Keep on the main level, with the override's wait.

    [Fact]
    public async Task TheRaiseOnTrialIsKeptFromTheTrialBarOnceTheWaitIsOver()
    {
        await using var s = await StartAsync(proofPassed: true, allow: true, more: x => x.Fake.KeepWaitS = 120);
        await Shown(s);
        await Move(s, ControlId.PowerLimit, 250000);
        await Apply(s);

        await s.Ui.Run(() =>
        {
            Assert.True(s.Tuning.HasTrial);
            Assert.False(s.Tuning.CanKeepTrial);
            Assert.Matches(@"^Keep is possible at \d\d:\d\d:\d\d\.$", s.Tuning.TrialText);
        });

        // The two minutes are over: the service names no wait.
        s.Fake.State(state => state.Remove("keep_possible_in_s"));
        await s.PushEventAsync();
        await s.Ui.Until(() => s.Tuning.CanKeepTrial, "Keep is possible");
        await s.Ui.Run(() => Assert.Equal(TuningViewModel.RaiseTrialMessage, s.Tuning.TrialText));

        await s.Ui.RunAsync(() => s.Tuning.KeepTrialAsync());
        await s.Settled();

        Assert.Equal(1, s.Fake.Count(Methods.KeepOverride));
        await s.Ui.Run(() =>
        {
            Assert.Equal("Kept: GPUTuner's override stays in place, and it is no longer on trial.", s.Tuning.KeepMessage);
        });
    }

    [Fact]
    public async Task TheRaisedLineSaysKeptOnceKept()
    {
        await using var s = await StartAsync(state: FakeOverride.Raised("kept", PowerEnd, CoreEnd, InputEnd));
        await Shown(s);
        await s.Ui.Until(() => s.Tuning.HasRaisedLine, "the raised line shows");
        await s.Ui.Run(() =>
        {
            Assert.Equal("Maximums raised to 262 W, 283.0 A and 18.7 A.", s.Tuning.RaisedLine);
            Assert.False(s.Tuning.HasTrial);
        });
    }

    // Nobody is sent to the page that is gone.

    [Fact]
    public void NoTextOfTheWindowNamesThePageThatIsGone()
    {
        var found = new List<string>();
        foreach (var type in typeof(MainViewModel).Assembly.GetTypes())
        {
            foreach (var field in type.GetFields(System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.Public
                         | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly))
            {
                if (field.FieldType == typeof(string) && field.IsLiteral && field.GetRawConstantValue() is string text
                    && text.Contains("Beyond factory limits", StringComparison.Ordinal))
                {
                    found.Add(type.Name + "." + field.Name);
                }
            }
        }

        Assert.Empty(found);
    }
}
