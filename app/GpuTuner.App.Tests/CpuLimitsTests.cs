using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The CPU limits on the Limits page (rule 22): one row per group of cores under the GPU's rows,
/// sent by the same Apply after the GPU's apply ended well, and taken away by the same Put back.
/// The window runs against the fake service: the tuning side answers the GPU's calls, and a
/// <see cref="FakeBudget"/> the CPU's. Nothing here limits a real processor.
/// </summary>
public sealed class CpuLimitsTests
{
    private static readonly string[] CpuMethods = [Methods.GetCpuCap, Methods.SetCpuCap, Methods.ClearCpuCap];

    /// <summary>A started window on the Limits page, its CPU calls answered by the returned fake, every method asked in order.</summary>
    internal sealed record Started(TuningSession Session, FakeBudget Cpu, List<string> Asked) : IAsyncDisposable
    {
        public CpuCapViewModel Rows => Session.Window.CpuCapCard;

        public TuningViewModel Card => Session.Card;

        public Task<T> Read<T>(Func<CpuCapViewModel, T> read) => Session.Ui.Run(() => read(Rows));

        public Task Move(int index, double mhz) => Session.Ui.Run(() => Rows.Rows[index].Position = mhz);

        public async Task PushAsync(JsonObject state)
        {
            Cpu.Cap(state);
            var expected = state.ToJsonString();
            await FakeService.PushAsync(Session.Connection, Cpu.CapEvent());
            await Session.Ui.Until(
                () => Rows.State is { } shown
                      && JsonNode.DeepEquals(JsonNode.Parse(System.Text.Json.JsonSerializer.Serialize(shown, JsonOptions.Wire)), JsonNode.Parse(expected)),
                "the cpu_cap event is shown");
        }

        public ValueTask DisposeAsync() => Session.DisposeAsync();
    }

    /// <summary>
    /// Starts the window with <paramref name="cap"/> as the CPU limits' state (the example's three
    /// groups unless given). <paramref name="first"/> may answer a request before the fakes do.
    /// </summary>
    internal static async Task<Started> StartAsync(JsonObject? cap = null, Func<JsonNode, JsonNode?>? first = null, UiThread? ui = null)
    {
        var cpu = new FakeBudget();
        if (cap is not null) cpu.Cap(cap);
        var asked = new List<string>();
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.Respond = async request =>
            {
                var method = request["method"]!.GetValue<string>();
                lock (asked) asked.Add(method);
                if (first?.Invoke(request) is { } own) return own;
                return CpuMethods.Contains(method) ? await cpu.AnswerAsync(request) : null;
            };
        }, ui: ui, page: MainViewModel.LimitsPageIndex);
        await session.Ui.Until(
            () => session.Window.CpuCapCard.IsIdle && (session.Window.CpuCapCard.State is not null || session.Window.CpuCapCard.HasNotAvailableLine)
                  && session.Card.Limits.Count > 0 && !session.Card.IsCalling,
            "the Limits page is read");
        return new Started(session, cpu, asked);
    }

    internal static JsonObject Group(int cls, string kind, long? limit = null, long? guard = null) => new()
    {
        ["class"] = cls,
        ["kind"] = kind,
        ["cores"] = 4,
        ["logical_processors"] = new JsonArray(),
        ["limit_mhz"] = limit,
        ["guard_mhz"] = guard,
        ["written_mhz"] = guard ?? limit,
        ["before_mhz"] = 0,
        ["top_mhz"] = 5400,
    };

    /// <summary>The example's state with <paramref name="groups"/> in place of its own.</summary>
    internal static JsonObject Cap(params JsonObject[] groups)
    {
        var state = FakeBudget.CapExample();
        state["groups"] = new JsonArray(groups.Select(g => (JsonNode)g).ToArray());
        if (groups.Any(g => g["limit_mhz"] is not null)) state["status"] = "applied";
        return state;
    }

    /// <summary>Two groups at rest, as a laptop with performance and efficiency cores has them.</summary>
    internal static JsonObject TwoGroups() => Cap(Group(1, "performance"), Group(0, "efficiency"));

    private static Task<List<(string Name, string Value, string Caption)>> RowsOf(Started s) =>
        s.Session.Ui.Run(() => s.Rows.Rows.Select(r => (r.Name, r.ValueText, r.Caption)).ToList());

    private static JsonArray SentLimits(Started s, int index = -1)
    {
        var requests = s.Cpu.Requests(Methods.SetCpuCap);
        return requests[index < 0 ? requests.Count + index : index]["params"]!["limits"]!.AsArray();
    }

    // The rows.

    [Fact]
    public async Task TheExamplesThreeGroupsAreThreeRowsAtNoLimit()
    {
        await using var s = await StartAsync();

        Assert.Equal(
            [("Performance cores", "No limit", ""), ("Middle cores", "No limit", ""), ("Efficiency cores", "No limit", "")],
            (await RowsOf(s)));
        await s.Session.Ui.Run(() =>
        {
            Assert.True(s.Rows.HasRows);
            Assert.Equal(CpuCapViewModel.Heading, "Processor");
            var row = s.Rows.Rows[0];
            Assert.Equal((1000.0, 6000.0, 100.0, 6000.0), (row.SliderMinimum, row.SliderMaximum, row.SliderStep, row.Position));
            Assert.True(row.CanMove);
            Assert.False(row.IsHeld);
            Assert.True(s.Card.ShowsCard);
            Assert.True(s.Card.ShowsButtons);
            Assert.False(s.Rows.HasNotAvailableLine);
            Assert.False(s.Rows.HasKeptLine);
        });
    }

    [Theory]
    [InlineData("performance", "Performance cores")]
    [InlineData("efficiency", "Efficiency cores")]
    [InlineData("middle", "Middle cores")]
    [InlineData("all", "All cores")]
    [InlineData("a_kind_of_a_newer_service", "Cores of class 3")]
    public async Task EachKindOfGroupHasItsName(string kind, string name)
    {
        await using var s = await StartAsync(Cap(Group(3, kind)));

        Assert.Equal([(name, "No limit", "")], (await RowsOf(s)));
    }

    [Fact]
    public async Task OneTwoOrThreeGroupsAreAsManyRowsInTheServicesOrder()
    {
        await using var one = await StartAsync(Cap(Group(0, "all")));
        Assert.Equal(["All cores"], (await RowsOf(one)).Select(r => r.Name));

        await using var two = await StartAsync(TwoGroups());
        Assert.Equal(["Performance cores", "Efficiency cores"], (await RowsOf(two)).Select(r => r.Name));

        await using var three = await StartAsync(Cap(Group(0, "efficiency"), Group(2, "performance"), Group(1, "middle")));
        Assert.Equal(["Efficiency cores", "Performance cores", "Middle cores"], (await RowsOf(three)).Select(r => r.Name));
        // A slider stops at the floor, every step, and the top, which is "No limit".
        await three.Session.Ui.Run(() =>
        {
            var row = three.Rows.Rows[0];
            row.Position = 999;
            Assert.Equal(1000, row.Position);
            row.Position = 4549;
            Assert.Equal(4500, row.Position);
            row.Position = 5380;
            Assert.Equal(5400, row.Position);
            Assert.Equal("No limit", row.ValueText);
        });
    }

    [Fact]
    public async Task AMovedRowSaysWhatIsAppliedAndApplySendsOnlyTheMovedClass()
    {
        await using var s = await StartAsync(TwoGroups());

        await s.Move(0, 4500);
        Assert.Equal([("Performance cores", "4500 MHz", "Now no limit"), ("Efficiency cores", "No limit", "")], (await RowsOf(s)));
        Assert.True(await s.Session.Ui.Run(() => s.Card.CanApply));

        await s.Session.ApplyAsync();

        var sent = Assert.Single(SentLimits(s))!;
        Assert.Equal(1, sent["class"]!.GetValue<int>());
        Assert.Equal(4500, sent["mhz"]!.GetValue<long>());
        Assert.Equal(0, s.Session.Tuning.Count(Methods.Apply));
        Assert.Equal([("Performance cores", "4500 MHz", "Applied"), ("Efficiency cores", "No limit", "")], (await RowsOf(s)));
        await s.Session.Ui.Run(() =>
        {
            Assert.Equal(CpuCapViewModel.AppliedWords, s.Card.OutcomeText);
            Assert.False(s.Card.OutcomeIsError);
            Assert.True(s.Card.CanPutBack);
            Assert.Equal(CpuCapViewModel.Kept, s.Rows.KeptLine);
        });
    }

    [Fact]
    public async Task NoLimitIsSentAsNullAndARowMovedBackIsNotMoved()
    {
        await using var s = await StartAsync(Cap(Group(1, "performance", limit: 4500), Group(0, "efficiency", limit: 3000)));
        Assert.Equal([("Performance cores", "4500 MHz", "Applied"), ("Efficiency cores", "3000 MHz", "Applied")], (await RowsOf(s)));

        await s.Move(0, 5400);
        Assert.Equal(("Performance cores", "No limit", "Now 4500 MHz"), (await RowsOf(s))[0]);
        // Moved back onto what is applied, the row is at rest again.
        await s.Move(1, 3500);
        await s.Move(1, 3000);
        Assert.Equal(("Efficiency cores", "3000 MHz", "Applied"), (await RowsOf(s))[1]);

        await s.Session.ApplyAsync();

        var sent = Assert.Single(SentLimits(s))!.AsObject();
        Assert.Equal(1, sent["class"]!.GetValue<int>());
        Assert.True(sent.ContainsKey("mhz"));
        Assert.Null(sent["mhz"]);
        Assert.Equal([("Performance cores", "No limit", ""), ("Efficiency cores", "3000 MHz", "Applied")], (await RowsOf(s)));
    }

    [Fact]
    public async Task PutBackTakesEveryLimitAway()
    {
        await using var s = await StartAsync(Cap(Group(1, "performance", limit: 4500), Group(0, "efficiency")));
        Assert.True(await s.Session.Ui.Run(() => s.Card.CanPutBack));

        await s.Session.PutBackAsync();

        Assert.Equal(1, s.Cpu.Count(Methods.ClearCpuCap));
        Assert.Equal(0, s.Session.Tuning.Count(Methods.Revert));
        Assert.Equal([("Performance cores", "No limit", ""), ("Efficiency cores", "No limit", "")], (await RowsOf(s)));
        await s.Session.Ui.Run(() =>
        {
            Assert.Equal(CpuCapViewModel.TakenAwayWords, s.Card.OutcomeText);
            Assert.False(s.Card.CanPutBack);
            Assert.False(s.Rows.HasKeptLine);
        });
    }

    [Fact]
    public async Task AfterAGpuApplyThatEndedWellTheCpuLimitsFollowAsOneClause()
    {
        await using var s = await StartAsync(TwoGroups());

        await s.Session.MoveLimit(ControlId.PowerLimit, 90000);
        await s.Move(1, 2500);
        await s.Session.ApplyAsync();

        lock (s.Asked)
        {
            var apply = s.Asked.IndexOf(Methods.Apply);
            Assert.True(apply >= 0 && s.Asked.IndexOf(Methods.SetCpuCap) > apply, string.Join(", ", s.Asked));
        }

        Assert.Equal(0, Assert.Single(SentLimits(s))!["class"]!.GetValue<int>());
        await s.Session.Ui.Run(() =>
        {
            Assert.StartsWith("Applied and read back: ", s.Card.OutcomeText);
            Assert.EndsWith("; processor limits applied.", s.Card.OutcomeText);
            Assert.False(s.Card.OutcomeIsError);
        });
        Assert.Equal(("Efficiency cores", "2500 MHz", "Applied"), (await RowsOf(s))[1]);

        // Put back: the GPU's revert, then the CPU's limits taken away.
        await s.Session.PutBackAsync();
        lock (s.Asked)
        {
            var revert = s.Asked.IndexOf(Methods.Revert);
            Assert.True(revert >= 0 && s.Asked.IndexOf(Methods.ClearCpuCap) > revert, string.Join(", ", s.Asked));
        }

        Assert.EndsWith("; processor limits taken away.", await s.Session.Ui.Run(() => s.Card.OutcomeText));
    }

    [Fact]
    public async Task AfterAGpuApplyThatWasRefusedTheCpuLimitsStayMovedAndUnsent()
    {
        await using var s = await StartAsync(TwoGroups(), first: request =>
            request["method"]!.GetValue<string>() == Methods.Apply ? FakeService.Error("readback_mismatch") : null);

        await s.Session.MoveLimit(ControlId.PowerLimit, 90000);
        await s.Move(0, 4000);
        await s.Session.ApplyAsync();

        Assert.Equal(0, s.Cpu.Count(Methods.SetCpuCap));
        Assert.Equal(("Performance cores", "4000 MHz", "Now no limit"), (await RowsOf(s))[0]);
        await s.Session.Ui.Run(() =>
        {
            Assert.StartsWith("Not applied. ", s.Card.OutcomeText);
            Assert.DoesNotContain("rocessor", s.Card.OutcomeText);
            Assert.True(s.Card.OutcomeIsError);
            Assert.True(s.Card.CanApply);
        });
    }

    [Fact]
    public async Task ARaiseThatWasStoppedSendsNoCpuLimit()
    {
        var cpu = new FakeBudget();
        cpu.Cap(TwoGroups());
        await using var o = await RaiseSequenceTests.StartAsync(more: x =>
        {
            x.RaiseAnswer = false;
            x.Fake.Respond = async request =>
                CpuMethods.Contains(request["method"]!.GetValue<string>()) ? await cpu.AnswerAsync(request) : null;
        });
        await RaiseSequenceTests.Shown(o);
        await o.Ui.Until(() => o.Window.CpuCapCard.HasRows, "the CPU rows are read");
        await RaiseSequenceTests.Move(o, ControlId.PowerLimit, 250000);
        await o.Ui.Run(() => o.Window.CpuCapCard.Rows[0].Position = 4000);

        await RaiseSequenceTests.Apply(o);

        Assert.Single(o.RaiseQuestions);
        Assert.Equal(0, o.TuningFake!.Count(Methods.Apply));
        Assert.Equal(0, cpu.Count(Methods.SetCpuCap));
        await o.Ui.Run(() =>
        {
            Assert.Equal(TuningViewModel.RaiseDeclined, o.Tuning.OutcomeText);
            Assert.Equal("Now no limit", o.Window.CpuCapCard.Rows[0].Caption);
        });
    }

    [Theory]
    [InlineData("access_denied", "this needs the tuning rights")]
    [InlineData("invalid_params", "a limit is below the floor")]
    public async Task ARefusalOfTheCpuLimitsIsTheServicesSentenceAndTheRowStaysMoved(string code, string sentence)
    {
        await using var s = await StartAsync(TwoGroups(), first: request =>
            request["method"]!.GetValue<string>() == Methods.SetCpuCap ? FakeBudget.Refusal(code, sentence) : null);

        await s.Move(0, 4000);
        await s.Session.ApplyAsync();

        await s.Session.Ui.Run(() =>
        {
            Assert.Equal($"Processor limits not applied: {sentence}.", s.Card.OutcomeText);
            Assert.True(s.Card.OutcomeIsError);
        });
        Assert.Equal(("Performance cores", "4000 MHz", "Now no limit"), (await RowsOf(s))[0]);
    }

    [Fact]
    public async Task AGroupTheGuardHoldsSaysSoInTheAttentionLook()
    {
        await using var s = await StartAsync(FakeBudget.CapHeld());

        Assert.Equal(
            [
                ("Performance cores", "4500 MHz", "Held at 2800 MHz by the battery guard"),
                ("Middle cores", "No limit", "Held at 3200 MHz by the battery guard"),
                ("Efficiency cores", "3000 MHz", "Applied"),
            ],
            (await RowsOf(s)));
        Assert.Equal([true, true, false], await s.Read(c => c.Rows.Select(r => r.IsHeld).ToList()));
        Assert.True(await s.Session.Ui.Run(() => s.Card.CanPutBack));
    }

    [Fact]
    public async Task AnEventUpdatesTheRowsAndAMovedRowKeepsItsPosition()
    {
        await using var s = await StartAsync(TwoGroups());
        await s.Move(0, 4000);

        await s.PushAsync(Cap(Group(1, "performance", guard: 3000), Group(0, "efficiency", limit: 2000)));

        Assert.Equal(
            [("Performance cores", "4000 MHz", "Held at 3000 MHz by the battery guard"), ("Efficiency cores", "2000 MHz", "Applied")],
            (await RowsOf(s)));
        await s.Session.Ui.Run(() => Assert.True(s.Rows.HasMoved));
    }

    [Theory]
    [InlineData("unavailable", "the power plan cannot be read", "Processor limits: the power plan cannot be read.")]
    [InlineData("none", null, "Processor limits: the service lists no groups of cores.")]
    public async Task WithoutGroupsThereAreNoRowsAndOneLineUnderDetails(string status, string? reason, string line)
    {
        var cap = Cap();
        cap["status"] = status;
        cap["reason"] = reason;
        await using var s = await StartAsync(cap);

        await s.Session.Ui.Run(() =>
        {
            Assert.False(s.Rows.HasRows);
            Assert.Equal(line, s.Rows.NotAvailableLine);
            Assert.True(s.Card.HasReadOnlyDetails);
        });
    }

    [Fact]
    public async Task AnOlderServiceHasNoRowsAndOneLine()
    {
        var shaped = FakeBudget.CapExample();
        shaped.Remove("groups");
        await using var older = await StartAsync(shaped);
        Assert.Equal(CpuCapViewModel.OlderService, await older.Read(c => c.NotAvailableLine));
        Assert.False(await older.Read(c => c.HasRows));

        await using var unknown = await StartAsync(first: request =>
            request["method"]!.GetValue<string>() == Methods.GetCpuCap ? FakeService.Error("unknown_method") : null);
        Assert.Equal(CpuCapViewModel.OlderService, await unknown.Read(c => c.NotAvailableLine));
        Assert.False(await unknown.Read(c => c.HasRows));
        Assert.True(await unknown.Session.Ui.Run(() => unknown.Card.HasReadOnlyDetails));
    }

    [Fact]
    public async Task APlanThatCouldNotBePutBackIsOneLineAndTheIncidentIsUnderDetails()
    {
        var cap = Cap(Group(1, "performance", limit: 3000), Group(0, "efficiency"));
        cap["last_incident"] = new JsonObject
        {
            ["at_unix_s"] = 1762790520,
            ["kind"] = "put_back_failed",
            ["detail"] = "the power plan could not be written: access is denied",
        };
        await using var s = await StartAsync(cap);

        await s.Session.Ui.Run(() =>
        {
            Assert.Equal(CpuCapViewModel.PutBackFailed, s.Rows.WarningLine);
            Assert.True(s.Rows.HasWarning);
            Assert.Equal(
                $"Processor limits, {Format.LocalTime(1762790520)}, not put back: the power plan could not be written: access is denied.",
                s.Rows.IncidentLine);
            Assert.Equal(CpuCapViewModel.Kept, s.Rows.KeptLine);
            // Details "Last incident" opens for the processor's incident where the GPU has none.
            Assert.False(s.Card.HasIncidentLine);
            Assert.True(s.Card.HasIncidentDetails);
        });

        // An incident the service dropped is said under Details only.
        await s.PushAsync(FakeBudget.CapEventExample());
        await s.Session.Ui.Run(() =>
        {
            Assert.False(s.Rows.HasWarning);
            Assert.StartsWith($"Processor limits, {Format.LocalTime(1762790520)}, dropped: the power plan holds 2600 MHz", s.Rows.IncidentLine);
        });
    }

    [Fact]
    public async Task AReadThatIsRefusedIsOneLineUnderDetails()
    {
        await using var s = await StartAsync(first: request =>
            request["method"]!.GetValue<string>() == Methods.GetCpuCap
                ? FakeBudget.Refusal("unavailable", "the processor's power settings cannot be read")
                : null);

        await s.Session.Ui.Run(() =>
        {
            Assert.False(s.Rows.HasRows);
            Assert.Equal("Processor limits could not be read: the processor's power settings cannot be read.", s.Rows.NotAvailableLine);
            Assert.True(s.Card.HasReadOnlyDetails);
        });
    }

    [Fact]
    public async Task WithoutAConnectionTheRowsCannotBeMovedOrSent()
    {
        await using var s = await StartAsync(TwoGroups());
        await s.Move(0, 4000);

        await s.Session.Connection.DisposeAsync();
        await s.Session.Ui.Until(() => !s.Session.Window.IsConnected, "the connection is lost");

        await s.Session.Ui.Run(() =>
        {
            Assert.All(s.Rows.Rows, r => Assert.False(r.CanMove));
            Assert.False(s.Card.CanApply);
            Assert.False(s.Card.CanPutBack);
        });
        await s.Session.ApplyAsync();
        Assert.Equal(0, s.Cpu.Count(Methods.SetCpuCap));
    }
}
