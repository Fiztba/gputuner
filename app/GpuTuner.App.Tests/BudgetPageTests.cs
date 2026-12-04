using System.IO;
using System.Text.Json.Nodes;
using GpuTuner.App.Controls;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The "Power budget" page's view model against the fake service, in every state the schemas'
/// examples give: its state word, its figures and lines, the switch, the three numbers, the
/// reserve's measurement, and what is sent. Nothing here reaches the real service; nothing is
/// switched on or measured anywhere but in the fake's memory.
/// </summary>
public sealed class BudgetPageTests
{
    private static Func<JsonNode, Task<JsonNode?>> Answer(string method, Func<JsonNode, JsonNode> reply) =>
        request => Task.FromResult(request["method"]!.GetValue<string>() == method ? reply(request) : null);

    internal static JsonObject With(JsonObject state, Action<JsonObject> change)
    {
        change(state);
        return state;
    }

    internal static BudgetState Parsed(JsonObject state) =>
        System.Text.Json.JsonSerializer.Deserialize<BudgetState>(state.ToJsonString(), JsonOptions.Wire)!;

    /// <summary><see cref="FakeBudget.Ready"/> with the reserve being measured, 20 s of 90 in.</summary>
    internal static JsonObject Measuring() => With(FakeBudget.Ready(), state => state["calibration"] = new JsonObject
    {
        ["step"] = "reserve",
        ["phase"] = "loaded",
        ["started_at_unix_s"] = 1762790600,
        ["ends_at_unix_s"] = 1762790690,
    });

    /// <summary><see cref="FakeBudget.Ready"/> on a machine the service finds no battery in.</summary>
    internal static JsonObject NoBattery() => With(FakeBudget.Ready(), state => state["missing"] = new JsonArray("No battery found."));

    /// <summary>The holding example above its limit.</summary>
    internal static JsonObject Over() => With(FakeBudget.Holding(), state =>
    {
        state["measured"]!["cpu_mw"] = 92000;
        state["measured"]!["gpus_mw"] = 225000;
        state["measured"]!["total_mw"] = 348000;
    });

    private static string Sentence(JsonNode refusal) => Format.WithStop(refusal["error"]!["message"]!.GetValue<string>());

    // Every state of the schemas' examples: its word, its figures, its lines.

    [Fact]
    public async Task NothingStoredIsOffWithWhatTheTotalNeedsAndTheSwitchCannotBeUsed()
    {
        await using var session = await BudgetSession.StartAsync();

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(BudgetViewModel.Title, page.Heading);
            Assert.True(page.HasState);
            Assert.False(page.HasStatusLine);
            Assert.Equal(("Off", StateKind.Information), (page.PillWord, page.PillKind));
            Assert.False(page.HasTotal);
            Assert.False(page.HasBar);
            // What is missing is said once, by the guard's bar.
            Assert.Equal("No total yet.", page.NeededLine);
            Assert.True(page.ShowsSwitch);
            Assert.False(page.CanSwitch);
            Assert.False(page.GuardOn);
            Assert.Equal(BudgetViewModel.GuardSentence, page.GuardSentenceText);
            Assert.True(page.HasMissingBar);
            Assert.Equal(BudgetViewModel.MissingTitle, page.MissingTitleText);
            Assert.Equal("No adapter rating. No system reserve.", page.MissingMessage);
            Assert.False(page.HasActLine);
            Assert.False(page.HasDrainLine);
            Assert.Equal(["Not set", "Not set", "Not set"], new[] { page.RatingValue, page.LimitValue, page.ReserveValue });
            Assert.True(page.CanEditRating);
            Assert.True(page.CanEdit);
            Assert.True(page.CanMeasure);
            Assert.False(page.HasRun);
            Assert.Equal("Power budget: off.", page.CardLine);
            Assert.Equal(
                ["The total adds the CPU package, every GPU and the system reserve, and is set against the limit.",
                 "There is no limit until the adapter rating is stored."],
                page.CountedLines);
            Assert.Equal(BudgetViewModel.GuardFacts, page.GuardLines);
            Assert.Equal(["Not stored. It is measured on battery in about a minute and a half, or entered by hand."], page.ReserveLines);
        });
    }

    [Fact]
    public async Task OffWithEverythingStoredShowsTheTotalItsPartsAndTheSwitch()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(("Off", StateKind.Information), (page.PillWord, page.PillKind));
            Assert.True(page.HasTotal);
            Assert.Equal("42 W", page.TotalFigure);
            Assert.Equal(" of 330 W", page.TotalOf);
            Assert.True(page.HasBar);
            Assert.False(page.IsOver);
            Assert.Equal(42200.0 / 330000.0, page.BarFill.Value, 6);
            Assert.Equal("CPU 11 W · GPU 0 W · rest of the machine 31 W", page.PartsLine);
            Assert.False(page.HasNeededLine);
            Assert.True(page.CanSwitch);
            Assert.False(page.HasMissingBar);
            Assert.False(page.HasActLine);
            Assert.Equal(["330 W", "The rating", "31 W"], new[] { page.RatingValue, page.LimitValue, page.ReserveValue });
            Assert.Contains("The limit is the adapter's rating, 330 W.", page.CountedLines);
            Assert.StartsWith("Measured ", page.ReserveLines[0]);
            Assert.EndsWith(": 24.0 W idle, 31.0 W with every core busy; the higher is used.", page.ReserveLines[0]);
            Assert.StartsWith("Newest measurement, ", page.ReserveLines[^1]);
        });
    }

    /// <summary>
    /// A hold names its groups as the service does. One from a service that sent the class alone
    /// is named by the processor's rows, and a class those do not have by its number.
    /// </summary>
    [Fact]
    public async Task AHoldNamesItsGroupsByTheServicesWordAndWithoutOneByTheProcessorsRows()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Example("get_budget_holding")));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Efficiency cores held at 2400 MHz, all cores at 1800 MHz.",
                page.HoldLineOf([new ClassMhz(1, 2400, CoreGroupKind.Efficiency), new ClassMhz(0, 1800, CoreGroupKind.All)]));
            // The rows here have class 1 as the middle group.
            Assert.Equal(
                "Middle cores held at 4100 MHz, cores of class 7 at 3000 MHz.",
                page.HoldLineOf([new ClassMhz(1, 4100), new ClassMhz(7, 3000, CoreGroupKind.Other)]));
            Assert.Equal(string.Empty, page.HoldLineOf(null));
        });
    }

    public static TheoryData<string, string, StateKind, string, string, string> GuardStates() => new()
    {
        // example, word, look, total and limit, parts, the line of what the guard does
        { Methods.SetBudgetEnabled, "Watching", StateKind.Fine, "174 W of 330 W", "CPU 64 W · GPU 79 W · rest of the machine 31 W", "" },
        { Methods.SetTotalDrawLimit, "Watching", StateKind.Fine, "174 W of 300 W", "CPU 64 W · GPU 79 W · rest of the machine 31 W", "" },
        {
            "get_budget_stepping_down", "Holding the CPU", StateKind.Attention, "298 W of 330 W", "CPU 92 W · GPU 175 W · rest of the machine 31 W",
            "Performance cores held at 4100 MHz, efficiency cores at 3400 MHz."
        },
        {
            "get_budget_holding", "Holding the CPU", StateKind.Attention, "264 W of 330 W", "CPU 58 W · GPU 175 W · rest of the machine 31 W",
            "Performance cores held at 3300 MHz, efficiency cores at 2600 MHz."
        },
        { "get_budget_rising", "Holding the CPU", StateKind.Attention, "264 W of 330 W", "CPU 61 W · GPU 172 W · rest of the machine 31 W", BudgetViewModel.Rising },
        { "get_budget_cannot_watch", "Cannot watch", StateKind.Information, "", "", "The machine runs on battery." },
        { "get_budget_drain", "Watching", StateKind.Fine, "229 W of 300 W", "CPU 23 W · GPU 175 W · rest of the machine 31 W", "" },
    };

    [Theory]
    [MemberData(nameof(GuardStates))]
    public async Task EachStateOfTheGuardHasItsWordItsFiguresAndItsLine(
        string example, string word, StateKind kind, string total, string parts, string act)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Example(example)));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal((word, kind), (page.PillWord, page.PillKind));
            Assert.Equal(total, page.HasTotal ? page.TotalFigure + page.TotalOf : string.Empty);
            Assert.Equal(parts, page.PartsLine);
            Assert.Equal(act, page.ActLine);
            Assert.True(page.GuardOn);
            Assert.True(page.CanSwitch);
            Assert.False(page.HasMissingBar);
            Assert.Equal($"Power budget: {char.ToLowerInvariant(word[0])}{word[1..]}.", page.CardLine);
            if (example == "get_budget_cannot_watch")
            {
                // No total: what it needs, in one muted line.
                Assert.Equal("Needs a reading of every GPU.", page.NeededLine);
                Assert.Contains("A GPU's draw and its limit are not known, so there is no total.", page.CountedLines);
            }

            if (example == "get_budget_drain")
            {
                Assert.Equal("300 W", page.LimitValue);
                Assert.Contains("One GPU's draw is not read, so it is counted at its power limit.", page.CountedLines);
                Assert.Contains("The limit is the one set here, 300 W; the adapter's rating is 330 W.", page.CountedLines);
                // The one thing the guard did to a GPU is said under Details, after its five lines.
                Assert.Equal(BudgetViewModel.GuardFacts.Count + 1, page.GuardLines.Count);
                Assert.EndsWith(
                    ": the drain went on with the CPU at its floor, so a raised GPU limit was set aside.",
                    page.GuardLines[^1],
                    StringComparison.Ordinal);
            }
            else
            {
                Assert.Equal(BudgetViewModel.GuardFacts, page.GuardLines);
            }
        });
    }

    [Fact]
    public async Task AGuardStateOfANewerServiceIsNotKnownAndNothingElseOfTheGuardIsSaid()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Holding(), state =>
            state["guard"]!["status"] = "a_state_of_a_newer_service")));

        await session.Ui.Run(() =>
        {
            Assert.Equal(("Not known", StateKind.Information), (session.Page.PillWord, session.Page.PillKind));
            Assert.False(session.Page.HasActLine);
            Assert.True(session.Page.HasTotal);
            Assert.True(session.Page.CanSwitch);
        });
    }

    [Fact]
    public async Task AMachineWithoutAReadingOfTheCpuSaysWhatTheTotalNeeds()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Ready(), state =>
        {
            state["measured"]!["cpu_mw"] = null;
            state["measured"]!["total_mw"] = null;
        })));

        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.HasTotal);
            Assert.Equal("Needs a reading of the CPU.", session.Page.NeededLine);
            Assert.Contains("CPU not read", session.Page.CountedLines[1]);
        });
    }

    [Fact]
    public async Task OverTheLimitTheBarIsFullAndInTheAttentionLook()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Over()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("348 W of 330 W", page.TotalFigure + page.TotalOf);
            Assert.True(page.IsOver);
            Assert.Equal(1, page.BarFill.Value);
            Assert.Equal(0, page.BarRest.Value);
            Assert.Equal("CPU 92 W · GPU 225 W · rest of the machine 31 W", page.PartsLine);
        });
    }

    [Fact]
    public async Task TheLastDrainSaysHowLongAgoAndAtWhatTotal()
    {
        await using var session = await BudgetSession.StartAsync(s =>
        {
            s.Fake.State(FakeBudget.Drain());
            s.Clock = DateTimeOffset.FromUnixTimeSeconds(1762791900 + (2 * 86400) + 600);
        });

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("Last drain: 2 days ago, at 281 W.", page.DrainLine);
            Assert.Equal(Format.LocalTime(1762791900) + ": the battery discharged.", page.DrainTip);
        });

        // While it holds, the drain's line stays and the hold is said in the groups' names.
        session.Clock = DateTimeOffset.FromUnixTimeSeconds(1762791200 + 3600);
        await session.PushAsync(FakeBudget.Holding());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Last drain: 1 hour ago, at 297 W.", session.Page.DrainLine);
            Assert.EndsWith(": the battery's voltage sagged.", session.Page.DrainTip);
        });
    }

    [Fact]
    public async Task ANumbersFileTheServiceCouldNotReadIsSaidInPlaceOfOffAndNothingCanBeChanged()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(With(FakeBudget.Ready(), state =>
            state["file_unread"] = "the budget's file cannot be read: it is held by another program")));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(("Not known", StateKind.Problem), (page.PillWord, page.PillKind));
            Assert.True(page.HasFileProblem);
            Assert.Equal("The budget's file cannot be read: it is held by another program.", page.FileProblemText);
            Assert.False(page.HasTotal);
            Assert.False(page.HasNeededLine);
            Assert.False(page.CanSwitch);
            Assert.False(page.CanEdit);
            Assert.False(page.CanMeasure);
            Assert.Equal(BudgetViewModel.CardUnread, page.CardLine);
            Assert.True(page.CardLineIsCaution);
        });
    }

    // The switch: no question.

    [Fact]
    public async Task TheSwitchSwitchesOnAndOffWithoutAQuestion()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Press(p => p.SetGuardAsync(true));
        Assert.Empty(session.Questions);
        var on = Assert.Single(session.Fake.Requests(Methods.SetBudgetEnabled));
        Assert.True(on["params"]!["enabled"]!.GetValue<bool>());
        await session.Ui.Run(() =>
        {
            Assert.True(session.Page.GuardOn);
            Assert.Equal("Watching", session.Page.PillWord);
            Assert.False(session.Page.HasSwitchMessage);
        });

        await session.Press(p => p.SetGuardAsync(false));
        Assert.False(session.Fake.Requests(Methods.SetBudgetEnabled)[^1]["params"]!["enabled"]!.GetValue<bool>());
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.GuardOn);
            Assert.Equal("Off", session.Page.PillWord);
        });

        // The switch as it already stands sends nothing.
        await session.Press(p => p.SetGuardAsync(false));
        Assert.Equal(2, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Empty(session.Questions);
    }

    [Theory]
    [InlineData(true, "unavailable", "the battery's voltage cannot be read", "Not switched on: the battery's voltage cannot be read.")]
    [InlineData(false, "access_denied", "this needs the tuning rights", "Not switched off: this needs the tuning rights.")]
    public async Task ARefusalOfTheSwitchIsTheServicesSentenceAndChangesNothing(bool on, string code, string sentence, string expected)
    {
        await using var session = await BudgetSession.StartAsync(s =>
        {
            s.Fake.State(on ? FakeBudget.Ready() : FakeBudget.Watching());
            s.Fake.Respond = Answer(Methods.SetBudgetEnabled, _ => FakeBudget.Refusal(code, sentence));
        });

        await session.Press(p => p.SetGuardAsync(on));

        await session.Ui.Run(() =>
        {
            Assert.Equal(expected, session.Page.SwitchMessage);
            Assert.True(session.Page.SwitchMessageIsError);
            Assert.Equal(!on, session.Page.GuardOn);
        });
    }

    [Fact]
    public async Task WithSomethingMissingTheSwitchCannotBeSwitchedOnAndSendsNothing()
    {
        await using var session = await BudgetSession.StartAsync();

        await session.Press(p => p.SetGuardAsync(true));

        Assert.Equal(0, session.Fake.Count(Methods.SetBudgetEnabled));
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.CanSwitch);
            Assert.False(session.Page.GuardOn);
            Assert.False(session.Page.HasSwitchMessage);
        });
    }

    // The numbers: Edit, Save, Cancel.

    [Fact]
    public async Task TheLimitIsEditedSavedRefusedAndCancelled()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() =>
        {
            session.Page.Edit(BudgetRow.Limit);
            Assert.True(session.Page.EditingLimit);
            Assert.False(session.Page.NotEditingLimit);
            // No limit of the user's own: an empty box; the others' Edit waits.
            Assert.Equal(string.Empty, session.Page.EditText);
            Assert.False(session.Page.CanEdit);
            Assert.False(session.Page.CanUseRating);
            session.Page.EditText = "280";
        });
        await session.Press(p => p.SaveAsync());
        Assert.Equal(280000, Assert.Single(session.Fake.Requests(Methods.SetTotalDrawLimit))["params"]!["mw"]!.GetValue<long>());
        await session.Ui.Run(() =>
        {
            Assert.Equal(BudgetRow.None, session.Page.Editing);
            Assert.Equal("280 W", session.Page.LimitValue);
            Assert.Equal(BudgetViewModel.Saved, session.Page.LimitMessage);
            Assert.False(session.Page.LimitMessageIsError);
            Assert.Equal("42 W of 280 W", session.Page.TotalFigure + session.Page.TotalOf);
        });

        // Refused: the service's sentence, and the box stays open.
        session.Fake.Respond = Answer(Methods.SetTotalDrawLimit, _ => FakeBudget.Refusal("invalid_params", "the limit is above the adapter's rating"));
        await session.Ui.Run(() =>
        {
            session.Page.Edit(BudgetRow.Limit);
            Assert.Equal("280", session.Page.EditText);
            session.Page.EditText = "400";
        });
        await session.Press(p => p.SaveAsync());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Not saved: the limit is above the adapter's rating.", session.Page.LimitMessage);
            Assert.True(session.Page.LimitMessageIsError);
            Assert.True(session.Page.EditingLimit);
            Assert.Equal("280 W", session.Page.LimitValue);
        });

        // Not watts: said, and nothing sent.
        var sent = session.Fake.Count(Methods.SetTotalDrawLimit);
        await session.Ui.Run(() => session.Page.EditText = "262,5");
        await session.Press(p => p.SaveAsync());
        Assert.Equal(BudgetViewModel.LimitInputError, await session.Read(p => p.LimitMessage));
        Assert.Equal(sent, session.Fake.Count(Methods.SetTotalDrawLimit));

        // Cancel: the box closes and nothing is sent.
        await session.Ui.Run(() => session.Page.CancelEdit());
        await session.Ui.Run(() =>
        {
            Assert.Equal(BudgetRow.None, session.Page.Editing);
            Assert.True(session.Page.CanEdit);
            Assert.Equal("280 W", session.Page.LimitValue);
        });
        Assert.Equal(sent, session.Fake.Count(Methods.SetTotalDrawLimit));
    }

    [Fact]
    public async Task UseTheRatingSendsANullLimit()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Drain()));

        await session.Ui.Run(() =>
        {
            Assert.Equal("300 W", session.Page.LimitValue);
            session.Page.Edit(BudgetRow.Limit);
            Assert.True(session.Page.CanUseRating);
        });
        await session.Press(p => p.UseRatingAsync());

        var request = Assert.Single(session.Fake.Requests(Methods.SetTotalDrawLimit));
        Assert.True(request["params"]!.AsObject().ContainsKey("mw"));
        Assert.Null(request["params"]!["mw"]);
        await session.Ui.Run(() =>
        {
            Assert.Equal("The rating", session.Page.LimitValue);
            Assert.Equal(BudgetRow.None, session.Page.Editing);
            Assert.Equal(BudgetViewModel.Saved, session.Page.LimitMessage);
            // Nothing of the user's own is left to forget.
            session.Page.Edit(BudgetRow.Limit);
            Assert.False(session.Page.CanUseRating);
        });
    }

    [Fact]
    public async Task TheReserveIsEditedSavedRefusedAndCancelled()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() =>
        {
            session.Page.Edit(BudgetRow.Reserve);
            Assert.True(session.Page.EditingReserve);
            Assert.Equal("31", session.Page.EditText);
            session.Page.EditText = "27.5";
        });
        await session.Press(p => p.SaveAsync());
        Assert.Equal(27500, Assert.Single(session.Fake.Requests(Methods.SetSystemReserve))["params"]!["mw"]!.GetValue<long>());
        await session.Ui.Run(() =>
        {
            Assert.Equal("27.5 W", session.Page.ReserveValue);
            Assert.Equal(BudgetViewModel.Saved, session.Page.ReserveMessage);
            Assert.Equal(BudgetRow.None, session.Page.Editing);
            Assert.StartsWith("Entered by hand ", session.Page.ReserveLines[0]);
        });

        // A comma, and a reserve above the service's bound: said, and nothing sent.
        foreach (var text in new[] { "27,5", "160" })
        {
            await session.Ui.Run(() =>
            {
                session.Page.Edit(BudgetRow.Reserve);
                session.Page.EditText = text;
            });
            await session.Press(p => p.SaveAsync());
            Assert.Equal(BudgetViewModel.ReserveInputError, await session.Read(p => p.ReserveMessage));
            Assert.True(await session.Read(p => p.ReserveMessageIsError));
        }

        Assert.Equal(1, session.Fake.Count(Methods.SetSystemReserve));

        // Refused.
        session.Fake.Respond = Answer(Methods.SetSystemReserve, _ => FakeBudget.Refusal("invalid_params", "the reserve leaves no room under the limit"));
        await session.Ui.Run(() => session.Page.EditText = "120");
        await session.Press(p => p.SaveAsync());
        Assert.Equal("Not saved: the reserve leaves no room under the limit.", await session.Read(p => p.ReserveMessage));
        Assert.Equal("27.5 W", await session.Read(p => p.ReserveValue));

        await session.Ui.Run(() => session.Page.CancelEdit());
        Assert.Equal(BudgetRow.None, await session.Read(p => p.Editing));
        Assert.Equal(2, session.Fake.Count(Methods.SetSystemReserve));
    }

    [Fact]
    public async Task TheRatingIsEditedThroughThePowerCardAndTheBudgetIsReadAgain()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        Assert.Same(session.Window.PowerCard, await session.Read(p => p.Rating));
        var reads = session.Fake.Count(Methods.GetBudget);

        await session.Ui.Run(() =>
        {
            session.Page.Edit(BudgetRow.Rating);
            Assert.True(session.Page.EditingRating);
            Assert.Equal("330", session.Page.EditText);
            session.Page.EditText = "300";
        });
        await session.Press(p => p.SaveAsync());
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the budget is read again");
        await session.Settled();

        Assert.Equal(300000, Assert.Single(session.Fake.Requests(Methods.SetAdapterRating))["params"]!["rating_mw"]!.GetValue<long>());
        await session.Ui.Run(() =>
        {
            Assert.Equal(BudgetViewModel.Saved, session.Page.RatingMessage);
            Assert.False(session.Page.RatingMessageIsError);
            Assert.Equal(BudgetRow.None, session.Page.Editing);
        });

        // Refused: the service's sentence after "Not saved: ".
        session.Fake.Respond = Answer(Methods.SetAdapterRating, _ => FakeBudget.Refusal("invalid_params", "the rating is below the system reserve"));
        await session.Ui.Run(() =>
        {
            session.Page.Edit(BudgetRow.Rating);
            session.Page.EditText = "25";
        });
        await session.Press(p => p.SaveAsync());
        await session.Ui.Run(() =>
        {
            Assert.Equal("Not saved: the rating is below the system reserve.", session.Page.RatingMessage);
            Assert.True(session.Page.RatingMessageIsError);
            Assert.True(session.Page.EditingRating);
        });

        // Not watts: said, and nothing sent; Cancel closes the box.
        await session.Ui.Run(() => session.Page.EditText = "65,5");
        await session.Press(p => p.SaveAsync());
        Assert.Equal(BudgetViewModel.RatingInputError, await session.Read(p => p.RatingMessage));
        await session.Ui.Run(() => session.Page.CancelEdit());
        Assert.Equal(BudgetRow.None, await session.Read(p => p.Editing));
        Assert.Equal(2, session.Fake.Count(Methods.SetAdapterRating));
    }

    [Fact]
    public void TheBoxesTakeTheServicesBoundsWithADotAsTheDecimalPoint()
    {
        // The service's bounds: RESERVE_MIN_MW and RESERVE_MAX_MW in crates/gt-core/src/budget.rs
        // (2 W and 150 W), ADAPTER_RATING_MIN_MW and ADAPTER_RATING_MAX_MW in
        // crates/gt-core/src/settings.rs (20 W and 1000 W). A total draw limit has no bound of its
        // own there: at most the rating, so at most 1000 W, and above the reserve, both of which
        // the service refuses in its own sentence.
        Assert.Equal(2_000, BudgetViewModel.ReserveMinMw);
        Assert.Equal(150_000, BudgetViewModel.ReserveMaxMw);
        Assert.Equal(20_000, PowerViewModel.MinRatingMw);
        Assert.Equal(1_000_000, PowerViewModel.MaxRatingMw);
        var core = Path.Combine(FakeService.RepositoryFolder("crates"), "gt-core", "src");
        var budget = File.ReadAllText(Path.Combine(core, "budget.rs"));
        var settings = File.ReadAllText(Path.Combine(core, "settings.rs"));
        Assert.Contains("pub const RESERVE_MIN_MW: u32 = 2_000;", budget);
        Assert.Contains("pub const RESERVE_MAX_MW: u32 = 150_000;", budget);
        Assert.Contains("pub const ADAPTER_RATING_MIN_MW: u32 = 20_000;", settings);
        Assert.Contains("pub const ADAPTER_RATING_MAX_MW: u32 = 1_000_000;", settings);

        static long? Reserve(string text) => BudgetViewModel.TryParseReserve(text, out var mw) ? mw : null;
        static long? Limit(string text) => BudgetViewModel.TryParseLimit(text, out var mw) ? mw : null;
        static long? Rating(string text) => PowerViewModel.TryParseRating(text, out var mw) ? mw : null;

        Assert.Equal(2_000, Reserve("2"));
        Assert.Equal(27_500, Reserve(" 27.5 "));
        Assert.Equal(150_000, Reserve("150"));
        Assert.Null(Reserve("1.9"));
        Assert.Null(Reserve("150.1"));
        Assert.Null(Reserve("0"));
        Assert.Null(Reserve("-3"));
        Assert.Null(Reserve("27,5"));

        Assert.Equal(280_000, Limit("280"));
        Assert.Equal(2_500, Limit("2.5"));
        Assert.Equal(1_000_000, Limit("1000"));
        Assert.Null(Limit("1000.1"));
        Assert.Null(Limit("0"));
        Assert.Null(Limit("262,5"));
        Assert.Null(Limit("99999999999999999999999999"));

        Assert.Equal(20_000, Rating("20"));
        Assert.Equal(65_500, Rating("65.5"));
        Assert.Equal(1_000_000, Rating("1000"));
        Assert.Null(Rating("19.9"));
        Assert.Null(Rating("1000.1"));
        Assert.Null(Rating("65,5"));

        // Each box's sentence gives its bounds and an example with a dot.
        Assert.Equal("Enter watts from 2 to 150, for example 31 or 27.5.", BudgetViewModel.ReserveInputError);
        Assert.Equal("Enter watts, for example 280 or 262.5.", BudgetViewModel.LimitInputError);
        Assert.Equal("Enter watts from 20 to 1000, for example 230 or 65.5.", PowerViewModel.RatingInputError);
    }

    [Theory]
    [InlineData("{}")]
    [InlineData("{\"settings\":null}")]
    public async Task ARatingAnswerWithoutItsSettingsIsSaidAsUnreadAndTheBudgetIsReadAgain(string result)
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.SetAdapterRating, _ => new JsonObject
        {
            ["id"] = 0,
            ["ok"] = true,
            ["result"] = JsonNode.Parse(result),
        });
        var reads = session.Fake.Count(Methods.GetBudget);

        // Saved from the Power card: the card says the answer could not be read, and the budget is read again.
        await session.Ui.Run(() => session.Window.PowerCard.RatingText = "300");
        await session.Ui.RunAsync(() => session.Window.PowerCard.SaveRatingAsync());

        await session.Ui.Run(() =>
        {
            var card = session.Window.PowerCard;
            Assert.Equal(PowerViewModel.UnreadableAnswer, card.RatingMessage);
            Assert.True(card.RatingMessageIsError);
            Assert.True(card.CanEditRating);
            Assert.True(session.Window.IsConnected);
        });
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the budget, with the rating, is read again");
        await session.Settled();
    }

    [Fact]
    public async Task AnEmptyBoxTakesTheNumberAway()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Drain()));

        await session.Ui.Run(() =>
        {
            session.Page.Edit(BudgetRow.Limit);
            session.Page.EditText = "  ";
        });
        await session.Press(p => p.SaveAsync());

        Assert.Null(Assert.Single(session.Fake.Requests(Methods.SetTotalDrawLimit))["params"]!["mw"]);
        Assert.Equal("The rating", await session.Read(p => p.LimitValue));
    }

    // The reserve's measurement.

    [Fact]
    public async Task MeasuringAsksInShortThenSendsTheStepAndShowsTheBar()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Press(p => p.MeasureAsync());

        var question = Assert.Single(session.Questions);
        Assert.Same(BudgetViewModel.MeasureQuestion, question);
        Assert.Equal("Measure the system reserve?", question.Title);
        Assert.Equal(["Unplug the adapter, then press Measure. It takes about a minute and a half."], question.Lines);
        Assert.Equal("Measure", question.GoLabel);
        Assert.Null(question.OtherLabel);
        Assert.Equal("Cancel", question.CancelLabel);
        Assert.True(question.HasDetails);
        Assert.False(question.IsCaution);
        Assert.Equal("reserve", Assert.Single(session.Fake.Requests(Methods.StartCalibration))["params"]!["step"]!.GetValue<string>());
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.HasRun);
            Assert.Equal(BudgetViewModel.Measuring, page.RunText);
            Assert.Equal(20.0 / 90.0, page.RunDone.Value, 6);
            Assert.True(page.CanCancelMeasure);
            Assert.False(page.CanMeasure);
            Assert.False(page.CanEditReserve);
            Assert.False(page.NotEditingReserve);
            Assert.False(page.HasReserveMessage);
        });
    }

    [Fact]
    public async Task ADeclinedMeasurementSaysNothingAndSendsNothing()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Answers.Enqueue(false);

        await session.Press(p => p.MeasureAsync());

        Assert.Single(session.Questions);
        Assert.Equal(0, session.Fake.Count(Methods.StartCalibration));
        Assert.False(await session.Read(p => p.HasReserveMessage));
        Assert.False(await session.Read(p => p.HasRun));
    }

    [Fact]
    public async Task AMeasurementIsCancelledFromItsBar()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()));

        await session.Press(p => p.CancelMeasureAsync());

        Assert.Equal(1, session.Fake.Count(Methods.CancelCalibration));
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.HasRun);
            Assert.Equal(BudgetViewModel.Cancelled, session.Page.ReserveMessage);
            Assert.False(session.Page.ReserveMessageIsError);
            Assert.True(session.Page.CanMeasure);
        });
    }

    [Fact]
    public async Task AMeasurementThatEndsWellAsksForTheAdapterUntilItIsBack()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()));

        await session.PushAsync(FakeBudget.Ready());

        Assert.Equal(BudgetViewModel.PlugInAgain, await session.Read(p => p.ReserveMessage));
        Assert.False(await session.Read(p => p.ReserveMessageIsError));
        await session.Ui.Run(() => session.Page.ObserveSystem(new SystemSample(0, OnAc: true, BatteryPresent: true, null, null, null, null, null)));
        Assert.False(await session.Read(p => p.HasReserveMessage));
    }

    [Fact]
    public async Task AMeasurementThatEndsBadlyIsTheServicesSentence()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()));

        await session.PushAsync(With(FakeBudget.Ready(), state => state["last_calibration"] = new JsonObject
        {
            ["step"] = "reserve",
            ["at_unix_s"] = 1762790650,
            ["stored"] = false,
            ["text"] = "the adapter was plugged in again before the end; nothing was stored",
        }));

        await session.Ui.Run(() =>
        {
            Assert.Equal("The adapter was plugged in again before the end; nothing was stored.", session.Page.ReserveMessage);
            Assert.True(session.Page.ReserveMessageIsError);
            Assert.Contains(session.Page.ReserveLines, l => l.EndsWith(": the adapter was plugged in again before the end; nothing was stored.", StringComparison.Ordinal));
        });
    }

    [Fact]
    public async Task ARefusedMeasurementIsTheServicesSentence()
    {
        await using var session = await BudgetSession.StartAsync(s =>
        {
            s.Fake.State(FakeBudget.Ready());
            s.Fake.Respond = Answer(Methods.StartCalibration, _ => FakeBudget.Refusal("unavailable", "the battery has too little charge"));
        });

        await session.Press(p => p.MeasureAsync());

        Assert.Equal("Not started: the battery has too little charge.", await session.Read(p => p.ReserveMessage));
        Assert.True(await session.Read(p => p.ReserveMessageIsError));
        Assert.False(await session.Read(p => p.HasRun));
    }

    [Fact]
    public async Task AQuestionThatCannotBeAskedIsSaidAsSuchAndNothingIsSent()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));

        await session.Ui.Run(() => session.Page.Ask = null);
        await session.Press(p => p.MeasureAsync());
        Assert.Equal("Not started: the question could not be shown.", await session.Read(p => p.ReserveMessage));
        Assert.True(await session.Read(p => p.ReserveMessageIsError));

        await session.Ui.Run(() => session.Page.Ask = _ => throw new InvalidOperationException("no window to show it over"));
        await session.Press(p => p.MeasureAsync());
        Assert.Equal("Not started: the question could not be shown.", await session.Read(p => p.ReserveMessage));

        Assert.Equal(0, session.Fake.Count(Methods.StartCalibration));
    }

    [Fact]
    public async Task AMeasurementThatCanNoLongerStartAfterItsQuestionSaysSo()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var running = Parsed(Measuring());
        await session.Ui.Run(() => session.Page.Ask = _ =>
        {
            // Another client starts one while the question stands open.
            session.Page.OnBudgetEvent(running);
            return ViewModels.Answer.Go;
        });

        await session.Press(p => p.MeasureAsync());

        Assert.Equal(0, session.Fake.Count(Methods.StartCalibration));
        Assert.Equal("Not started: the budget changed while the question was open.", await session.Read(p => p.ReserveMessage));
    }

    // Reading, events, a lost answer, a reconnect.

    [Fact]
    public async Task ThePageReadsWhenItIsOpenedAndFollowsEvents()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var reads = session.Fake.Count(Methods.GetBudget);

        await session.Ui.Run(() => session.Window.ShowBudgetPage());
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) == reads + 1, "the page reads when opened");
        await session.Settled();

        await session.PushAsync(FakeBudget.Holding());
        Assert.Equal("Holding the CPU", await session.Read(p => p.PillWord));
        await session.PushAsync(FakeBudget.Rising());
        Assert.Equal(BudgetViewModel.Rising, await session.Read(p => p.ActLine));
        Assert.Equal(reads + 1, session.Fake.Count(Methods.GetBudget));
    }

    [Fact]
    public async Task ThePowerCardLeadsToTheBudgetsPage()
    {
        await using var session = await BudgetSession.StartAsync();
        Assert.Equal(0, await session.Ui.Run(() => session.Window.SelectedPage));
        await session.Ui.Run(() => session.Window.ShowBudgetPage());
        Assert.Equal(MainViewModel.BudgetPageIndex, await session.Ui.Run(() => session.Window.SelectedPage));
    }

    [Fact]
    public async Task AReadThatFailsSaysWhyAndKeepsWhatWasShownAsOld()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        session.Fake.Respond = Answer(Methods.GetBudget, _ => FakeBudget.Refusal(
            "unavailable", "the budget's numbers cannot be read: the file is not one the service trusts"));

        await session.Ui.Run(() => session.Window.ShowBudgetPage());
        await session.Ui.Until(() => session.Page.HasStatusLine, "the failure is said");
        await session.Settled();

        await session.Ui.Run(() =>
        {
            Assert.Equal(
                BudgetViewModel.ReadFailed + " The budget's numbers cannot be read: the file is not one the service trusts.",
                session.Page.StatusLine);
            Assert.True(session.Page.HasState);
            Assert.True(session.Page.IsOld);
        });
    }

    [Fact]
    public async Task AChangeThatIsNotAnsweredInTimeSaysSoAndDropsTheConnection()
    {
        await using var session = await BudgetSession.StartAsync(
            s => s.Fake.State(FakeBudget.Ready()), callTimeout: TimeSpan.FromMilliseconds(300));
        var never = new TaskCompletionSource<JsonNode?>(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = request => request["method"]!.GetValue<string>() == Methods.SetBudgetEnabled
            ? never.Task
            : Task.FromResult<JsonNode?>(null);

        await session.Press(p => p.SetGuardAsync(true));

        await session.Ui.Run(() =>
        {
            Assert.Equal(BudgetViewModel.NoAnswer, session.Page.SwitchMessage);
            Assert.True(session.Page.SwitchMessageIsError);
            Assert.True(session.Page.IsOld);
            Assert.Equal(BudgetViewModel.NotConnectedOld, session.Page.StatusLine);
            Assert.False(session.Page.CanSwitch);
            Assert.False(session.Page.CanEdit);
        });
        await session.Ui.Until(() => !session.Window.IsConnected, "the connection is dropped");
        never.TrySetResult(null);
    }

    [Fact]
    public async Task AfterAReconnectThePageReadsAgainAndCanBeUsed()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var reads = session.Fake.Count(Methods.GetBudget);

        await session.Connection.DisposeAsync();
        await session.Ui.Until(() => !session.Window.IsConnected, "the connection is lost");
        await session.Ui.Run(() =>
        {
            Assert.Equal(BudgetViewModel.NotConnectedOld, session.Page.StatusLine);
            Assert.True(session.Page.IsOld);
            Assert.True(session.Page.HasState);
            Assert.False(session.Page.CanSwitch);
            Assert.False(session.Page.CanEdit);
            Assert.False(session.Page.CanMeasure);
        });

        session.Fake.State(FakeBudget.Watching());
        await session.ReconnectAsync();
        await session.Ui.Until(() => session.Page.State is { Enabled: true }, "the budget is read again");

        Assert.True(session.Fake.Count(Methods.GetBudget) > reads);
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.HasStatusLine);
            Assert.False(session.Page.IsOld);
            Assert.True(session.Page.CanSwitch);
            Assert.Equal("Watching", session.Page.PillWord);
        });
    }

    [Fact]
    public async Task AnEventThatCameWhileTheBudgetWasReadIsNotOverwrittenByTheOlderAnswer()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(Measuring()));
        Assert.True(await session.Read(p => p.HasRun));
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var built = Measuring();
        session.Fake.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.GetBudget) return null;
            await release.Task;
            return FakeBudget.Ok(built);
        };
        var reads = session.Fake.Count(Methods.GetBudget);

        // The page is opened: the answer is built while the measurement still runs...
        await session.Ui.Run(() => session.Window.ShowBudgetPage());
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the read is on its way");
        // ...the measurement ends, and its event reaches the window first.
        await session.PushAsync(FakeBudget.Ready());
        release.SetResult();
        await session.Settled();

        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.HasRun);
            Assert.True(session.Page.CanMeasure);
            Assert.False(session.Page.IsOld);
        });
    }

    [Fact]
    public async Task AnAnswerToAChangeThatAnEventOvertookIsNotShownOverItAndTheBudgetIsReadAgain()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Ready()));
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.StartCalibration) return null;
            await release.Task;
            return FakeBudget.Ok(Measuring());
        };

        // The answer to "Measure" says it runs; before it arrives, the event that it has ended is shown.
        await session.Ui.Run(() => { _ = session.Page.MeasureAsync(); });
        await session.Ui.Until(() => session.Fake.Count(Methods.StartCalibration) == 1, "the request is on its way");
        await session.PushAsync(FakeBudget.Ready());
        var reads = session.Fake.Count(Methods.GetBudget);
        release.SetResult();
        await session.Ui.Until(() => session.Fake.Count(Methods.GetBudget) > reads, "the budget is read again");
        await session.Settled();

        Assert.False(await session.Read(p => p.HasRun));
        Assert.Equal(reads + 1, session.Fake.Count(Methods.GetBudget));
    }

    // No battery, an older service.

    [Fact]
    public async Task WithNoBatteryTheGuardIsOneLineAndTheTotalAndTheRowsStay()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(NoBattery()));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.True(page.ShowsNoBattery);
            Assert.Equal(BudgetViewModel.NoBatteryLine, page.NoBatteryText);
            Assert.False(page.ShowsSwitch);
            Assert.False(page.CanSwitch);
            Assert.False(page.ShowsGuardSentence);
            Assert.False(page.HasMissingBar);
            Assert.True(page.HasTotal);
            Assert.Equal("42 W of 330 W", page.TotalFigure + page.TotalOf);
            Assert.Equal(["330 W", "The rating", "31 W"], new[] { page.RatingValue, page.LimitValue, page.ReserveValue });
            Assert.True(page.CanEdit);
        });

        // The latest sample says the same, without the service's sentence.
        await session.PushAsync(FakeBudget.Ready());
        Assert.False(await session.Read(p => p.ShowsNoBattery));
        await session.Ui.Run(() => session.Page.ObserveSystem(new SystemSample(0, OnAc: true, BatteryPresent: false, null, null, null, null, null)));
        Assert.True(await session.Read(p => p.ShowsNoBattery));
        Assert.False(await session.Read(p => p.ShowsSwitch));
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotKnowTheBudgetIsOneLineWithNothingToPress()
    {
        await using var session = await BudgetSession.StartAsync(
            s => s.Fake.Respond = Answer(Methods.GetBudget, _ => FakeService.Error("unknown_method")));

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(BudgetViewModel.OlderService, page.StatusLine);
            Assert.False(page.HasState);
            Assert.False(page.HasPill);
            Assert.False(page.ShowsOlderSwitchOff);
            Assert.Equal(BudgetViewModel.CardOlder, page.CardLine);
            Assert.Null(page.TileWord);
        });
    }

    [Fact]
    public async Task AnOlderServicesBudgetIsOneLineAndMayOnlyBeSwitchedOff()
    {
        await using var session = await BudgetSession.StartAsync(s => s.Fake.State(FakeBudget.Older(enabled: false)));
        await session.Ui.Run(() =>
        {
            Assert.Equal(BudgetViewModel.OlderService, session.Page.StatusLine);
            Assert.False(session.Page.HasState);
            Assert.False(session.Page.ShowsOlderSwitchOff);
            Assert.False(session.Page.CanSwitch);
            Assert.False(session.Page.CanEdit);
        });

        // An older state is not shown as a state, so the push is waited on by what it offers.
        session.Fake.State(FakeBudget.Older(enabled: true));
        await FakeService.PushAsync(session.Connection, session.Fake.Event());
        await session.Ui.Until(() => session.Page.ShowsOlderSwitchOff, "the older budget that is on is shown");
        Assert.True(await session.Read(p => p.CanSwitchOffOlder));

        await session.Press(p => p.SwitchOffOlderAsync());

        Assert.False(Assert.Single(session.Fake.Requests(Methods.SetBudgetEnabled))["params"]!["enabled"]!.GetValue<bool>());
        await session.Ui.Run(() =>
        {
            Assert.False(session.Page.ShowsOlderSwitchOff);
            Assert.Equal(BudgetViewModel.OlderService, session.Page.StatusLine);
        });
        // Nothing else of the page is sent.
        await session.Press(p => p.SetGuardAsync(true));
        await session.Press(p => p.MeasureAsync());
        Assert.Equal(1, session.Fake.Count(Methods.SetBudgetEnabled));
        Assert.Equal(0, session.Fake.Count(Methods.StartCalibration));
        Assert.Empty(session.Questions);
    }
}
