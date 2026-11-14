using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>Everything the Power limits card shows, taken in one go on the UI thread.</summary>
internal sealed record PowerShot(
    string Status,
    bool StatusIsCaution,
    bool HasReading,
    bool IsOld,
    string Limit,
    string Source,
    string Enforced,
    bool HasPlatform,
    string Envelope,
    string Target,
    string Bounds,
    string PlatformNote,
    string Rows,
    string Placeholders,
    string PoliciesNote,
    bool HasAnyPolicy,
    bool Expanded,
    string Errors,
    bool CanReadAgain)
{
    public static PowerShot Of(PowerLimitsViewModel card) => new(
        card.StatusLine, card.StatusIsCaution, card.HasReading, card.IsOld, card.LimitText,
        card.LimitSourceText, card.EnforcedText, card.HasPlatform, card.EnvelopeText, card.TargetText,
        card.TargetBoundsText, card.PlatformNote,
        string.Join(" | ", card.Policies.Select(r =>
            $"{r.Index}; {r.Role}; {r.Minimum}; {r.Default}; {r.Maximum}; {r.InForce}")),
        card.PlaceholderLine, card.PoliciesNote, card.HasAnyPolicy, card.PoliciesExpanded,
        string.Join(" | ", card.ErrorLines), card.CanReadAgain);
}

/// <summary>
/// The Power limits card against the fake service: what it shows for a laptop and a desktop
/// reading, without policies, with a unit or items it cannot read, from an older service, when
/// a read fails, when it reads again and when another GPU is selected. Nothing here reaches
/// the real service or any hardware, and nothing on the card changes anything.
/// </summary>
public sealed class PowerLimitsCardTests
{
    private const string Gpu = FakeTuning.Gpu;
    private const string OtherGpu = FakeTuning.OtherGpu;

    private static JsonNode Ok(JsonNode result) =>
        new JsonObject { ["id"] = 0, ["ok"] = true, ["result"] = result };

    private static JsonObject ExampleResult() =>
        FakeService.Example(Methods.GetPowerPolicies)["result"]!.DeepClone().AsObject();

    private static JsonObject Policy(
        long index, string unit, string role, long? min, long? def, long? max, long? current,
        bool placeholder = false) => new()
    {
        ["index"] = index, ["policy_type"] = 0, ["unit"] = unit,
        ["min_raw"] = min, ["default_raw"] = def, ["max_raw"] = max, ["current_raw"] = current,
        ["channel"] = 0, ["monitor_kind"] = 1, ["monitor_id"] = 245,
        ["role"] = role, ["placeholder"] = placeholder,
    };

    /// <summary>A desktop card: a management limit in force, no platform controller.</summary>
    private static JsonObject DesktopResult(string gpu = Gpu) => new()
    {
        ["gpu"] = gpu,
        ["power"] = new JsonObject
        {
            ["policies"] = new JsonArray(
                Policy(0, "milliwatt", "total_board_power", 100000, 320000, 400000, 300000)),
            ["platform"] = null,
            ["limit_mw"] = 300000,
            ["limit_source"] = "management",
            ["enforced_limit_mw"] = 290500,
        },
        ["errors"] = new JsonArray(),
    };

    /// <summary>The <c>get_system</c> example with one capability of the first GPU replaced.</summary>
    private static JsonNode SystemWith(string id, string state, string? reason)
    {
        var system = FakeService.Example(Methods.GetSystem);
        var capabilities = system["result"]!["gpus"]![0]!["capabilities"]!.AsArray();
        foreach (var capability in capabilities)
        {
            if (capability!["id"]!.GetValue<string>() != id) continue;
            capability["state"] = state;
            if (reason is not null) capability["reason"] = reason;
        }

        return system;
    }

    /// <summary>
    /// Has the fake answer <c>get_power_policies</c> with <paramref name="answer"/> (null for the
    /// example), and <c>get_system</c> with <paramref name="system"/> when it is given.
    /// </summary>
    private static void Answer(TuningSession session, Func<JsonNode, JsonNode?> answer, JsonNode? system = null) =>
        session.Tuning.Respond = request => Task.FromResult(request["method"]!.GetValue<string>() switch
        {
            Methods.GetPowerPolicies => answer(request),
            Methods.GetSystem => system?.DeepClone(),
            _ => null,
        });

    private static string GpuOf(JsonNode request) => request["params"]!["gpu"]!.GetValue<string>();

    private static PowerLimitsViewModel Card(TuningSession session) => session.Window.PowerLimitsCard;

    private static Task<PowerShot> Shot(TuningSession session) => session.Ui.Run(() => PowerShot.Of(Card(session)));

    /// <summary>Waits until the card has no read of its own in flight.</summary>
    private static async Task Settled(TuningSession session)
    {
        await session.Ui.RunAsync(() => Card(session).Reading);
        await session.Ui.Until(() => Card(session).Reading.IsCompleted, "the card has finished reading");
    }

    /// <summary>Starts the window, and waits until the card has read the selected GPU once.</summary>
    private static async Task<TuningSession> StartAsync(Action<TuningSession>? stage = null)
    {
        var session = await TuningSession.StartAsync(stage);
        await session.Ui.Until(
            () => session.Tuning.Count(Methods.GetPowerPolicies) > 0, "the card has asked for the power limits");
        await Settled(session);
        return session;
    }

    private static Task ReadAgain(TuningSession session) => session.Ui.RunAsync(() => Card(session).ReadAgainAsync());

    [Fact]
    public async Task ALaptopReadingShowsTheTargetInForceTheBudgetAndTheTableCollapsed()
    {
        await using var session = await StartAsync();

        Assert.Equal(
            new PowerShot(
                Status: "",
                StatusIsCaution: false,
                HasReading: true,
                IsOld: false,
                Limit: "115.0 W",
                Source: "Read from the platform controller's GPU target.",
                Enforced: "115.0 W",
                HasPlatform: true,
                Envelope: "190.0 W",
                Target: "115.0 W",
                Bounds: "115.0 W and 140.0 W",
                PlatformNote: "",
                // The total board power policy has a role and no limit of its own.
                Rows: "2; Total board power; 35.0 W; 115.0 W; 140.0 W; none of its own" +
                      " | 9; Board input current; 1.0 A; 9.8 A; 9.8 A; 9.8 A" +
                      " | 13; Core rail; 0.001 A; 150.0 A; 150.0 A; 150.0 A" +
                      " | 16; No role; 10000 (unit not known); 210000 (unit not known); " +
                      "320000 (unit not known); 210000 (unit not known)",
                // Policy 0 is a placeholder: not a row.
                Placeholders: "Placeholders, meaning no limit: 0.",
                PoliciesNote: "",
                HasAnyPolicy: true,
                Expanded: false,
                Errors: "policy_16: channel 40 is not among the channels the driver describes.",
                CanReadAgain: true),
            await Shot(session));
        Assert.Equal(Gpu, GpuOf(Assert.Single(session.Tuning.Requests(Methods.GetPowerPolicies))));

        // The toggle opens the table; it changes nothing else.
        await session.Ui.Run(() => Card(session).ShowPolicies = true);
        Assert.True((await Shot(session)).Expanded);
        Assert.Equal(1, session.Tuning.Count(Methods.GetPowerPolicies));
    }

    [Fact]
    public async Task PlaceholdersAreListedByIndexInOneLine()
    {
        var result = ExampleResult();
        var policies = result["power"]!["policies"]!.AsArray();
        policies.Add(Policy(3, "milliwatt", "other", 1, 5001000, 5001000, 5001000, placeholder: true));
        policies.Add(Policy(4, "milliampere", "other", 1, 5001000, 5001000, 5001000, placeholder: true));
        await using var session = await StartAsync(s => Answer(s, _ => Ok(result)));

        var shot = await Shot(session);
        Assert.Equal("Placeholders, meaning no limit: 0, 3, 4.", shot.Placeholders);
        Assert.DoesNotContain("5001", shot.Rows);
    }

    [Fact]
    public async Task ADesktopReadingShowsTheManagementLimitAndWhyThereIsNoPlatformBudget()
    {
        await using var session = await StartAsync(s => Answer(
            s, _ => Ok(DesktopResult()),
            SystemWith("platform_power_budget", "unavailable", "no platform controller on this machine")));

        var shot = await Shot(session);
        Assert.Equal("300.0 W", shot.Limit);
        Assert.Equal("Read from the driver's power management limit.", shot.Source);
        Assert.Equal("290.5 W", shot.Enforced);
        Assert.False(shot.HasPlatform);
        Assert.Equal("No platform power budget: no platform controller on this machine.", shot.PlatformNote);
        Assert.Equal("0; Total board power; 100.0 W; 320.0 W; 400.0 W; 300.0 W", shot.Rows);
        Assert.Equal("", shot.Placeholders);
        Assert.Equal("", shot.Errors);
        Assert.Equal("", shot.Status);
    }

    [Fact]
    public async Task NoPoliciesAndNoLimitShowTheCapabilitysReasonAndNotKnown()
    {
        var result = DesktopResult();
        result["power"] = new JsonObject
        {
            ["policies"] = new JsonArray(),
            ["platform"] = null,
            ["limit_mw"] = null,
            ["limit_source"] = null,
            ["enforced_limit_mw"] = null,
        };
        await using var session = await StartAsync(s => Answer(
            s, _ => Ok(result),
            SystemWith("power_policies", "unavailable", "the driver does not describe its power policies")));

        var shot = await Shot(session);
        Assert.Equal("not known", shot.Limit);
        Assert.Equal("", shot.Source);
        // Missing is "n/a", never zero.
        Assert.Equal("n/a", shot.Enforced);
        Assert.Equal("No power policies: the driver does not describe its power policies.", shot.PoliciesNote);
        Assert.False(shot.HasAnyPolicy);
        Assert.Equal("", shot.Rows);
        // The example's platform_power_budget is read-only: the budget was simply not read.
        Assert.Equal("The platform power budget was not read this time.", shot.PlatformNote);

        await session.Ui.Run(() => Card(session).ShowPolicies = true);
        Assert.False((await Shot(session)).Expanded);
    }

    [Fact]
    public async Task EachItemThatCouldNotBeReadIsALineOfItsOwn()
    {
        var result = DesktopResult();
        result["errors"] = new JsonArray(
            new JsonObject
            {
                ["item"] = "platform",
                ["error"] = new JsonObject { ["kind"] = "other", ["message"] = "the controller did not answer" },
            },
            new JsonObject { ["item"] = "policy_control", ["error"] = new JsonObject { ["kind"] = "timeout" } });
        await using var session = await StartAsync(s => Answer(s, _ => Ok(result)));

        Assert.Equal(
            ["platform: the controller did not answer.", "policy_control: timeout."],
            await session.Ui.Run(() => Card(session).ErrorLines.ToList()));
    }

    [Fact]
    public async Task AnOlderServiceGetsTheOlderServiceLineAndTheRestOfTheWindowKeepsWorking()
    {
        await using var session = await StartAsync(s => Answer(s, _ => FakeService.Error("unknown_method")));

        var shot = await Shot(session);
        Assert.Equal(TuningViewModel.OlderService, shot.Status);
        Assert.True(shot.StatusIsCaution);
        Assert.False(shot.HasReading);
        Assert.False(shot.CanReadAgain);

        // The window stays connected, and the Tuning card still shows its control.
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));
        var tuning = await session.Shot();
        Assert.NotEqual(TuningViewModel.OlderService, tuning.StateNote);
        Assert.Equal("Now: 87 °C", tuning.CurrentText);

        // Selecting another GPU does not ask the older service again.
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal(1, session.Tuning.Count(Methods.GetPowerPolicies));
    }

    [Fact]
    public async Task AFailedReadSaysSoAndKeepsTheLastReadingMarkedAsOld()
    {
        var fail = false;
        await using var session = await StartAsync(s => Answer(
            s, _ => fail ? FakeService.Error("not_available") : null));
        var before = await Shot(session);

        fail = true;
        await ReadAgain(session);

        var message = (string)FakeService.Error("not_available")["error"]!["message"]!;
        Assert.Equal(
            before with
            {
                Status = "The power limits could not be read. " + Format.Sentence(message) + " " +
                         "The values below are from an earlier reading and may be out of date.",
                StatusIsCaution = true,
                IsOld = true,
            },
            await Shot(session));
        Assert.True(await session.Ui.Run(() => session.Window.IsConnected));

        // The next good read is fresh again.
        fail = false;
        await ReadAgain(session);
        Assert.Equal(before, await Shot(session));
    }

    [Fact]
    public async Task AFailedFirstReadShowsOnlyTheLine()
    {
        await using var session = await StartAsync(s => Answer(s, _ => FakeService.Error("internal")));

        var shot = await Shot(session);
        Assert.StartsWith("The power limits could not be read. ", shot.Status);
        Assert.DoesNotContain("earlier reading", shot.Status);
        Assert.True(shot.StatusIsCaution);
        Assert.False(shot.HasReading);
        Assert.True(shot.CanReadAgain);
    }

    [Fact]
    public async Task AnAnswerAboutAnotherGpuIsNotShown()
    {
        await using var session = await StartAsync(s => Answer(s, _ => Ok(DesktopResult(OtherGpu))));

        var shot = await Shot(session);
        Assert.False(shot.HasReading);
        Assert.Equal(
            "The power limits could not be read. The service answered about a different GPU than the one it was asked about.",
            shot.Status);
    }

    [Fact]
    public async Task ReadAgainAsksOnceMoreAndShowsTheNewReading()
    {
        var limit = 115000L;
        await using var session = await StartAsync(s => Answer(s, _ =>
        {
            var result = ExampleResult();
            result["power"]!["limit_mw"] = limit;
            return Ok(result);
        }));
        Assert.Equal("115.0 W", (await Shot(session)).Limit);

        limit = 100500;
        await ReadAgain(session);

        Assert.Equal("100.5 W", (await Shot(session)).Limit);
        Assert.Equal(2, session.Tuning.Count(Methods.GetPowerPolicies));
        // Nothing polls: without a press or a selection nothing more is asked.
        await Task.Delay(300);
        Assert.Equal(2, session.Tuning.Count(Methods.GetPowerPolicies));
    }

    [Fact]
    public async Task SwitchingGpusReadsTheSelectedOneAndShowsItsOwnReading()
    {
        await using var session = await StartAsync(s => Answer(
            s, request => GpuOf(request) == OtherGpu ? Ok(DesktopResult(OtherGpu)) : null));
        Assert.Equal("115.0 W", (await Shot(session)).Limit);

        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        await Settled(session);

        var other = await Shot(session);
        Assert.Equal("300.0 W", other.Limit);
        // The second GPU of the get_system example lists neither capability.
        Assert.Equal("The service does not say whether this GPU has a platform power budget.", other.PlatformNote);
        Assert.Equal(
            [Gpu, OtherGpu], session.Tuning.Requests(Methods.GetPowerPolicies).Select(GpuOf));

        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[0]);
        await Settled(session);
        Assert.Equal("115.0 W", (await Shot(session)).Limit);
        Assert.Equal(3, session.Tuning.Count(Methods.GetPowerPolicies));
    }

    [Fact]
    public async Task ALostConnectionKeepsTheReadingMarkedAsOld()
    {
        await using var session = await StartAsync();

        await session.Connection.DisposeAsync();
        await session.Ui.Until(() => !session.Window.IsConnected, "the window notices the lost connection");

        var shot = await Shot(session);
        Assert.Equal(
            "Not connected to the GPUTuner service. The values below are from an earlier reading and may be out of date.",
            shot.Status);
        Assert.True(shot.IsOld);
        Assert.True(shot.HasReading);
        Assert.Equal("115.0 W", shot.Limit);
        Assert.False(shot.CanReadAgain);
    }

    [Fact]
    public async Task AnUnansweredReadDropsTheConnectionAndSaysSo()
    {
        var hang = false;
        await using var session = await TuningSession.StartAsync(s =>
            s.Tuning.Respond = async request =>
            {
                if (request["method"]!.GetValue<string>() != Methods.GetPowerPolicies || !hang) return null;
                await Task.Delay(TimeSpan.FromSeconds(3));
                return null;
            });
        await session.Ui.Until(() => Card(session).HasReading, "the first reading is shown");
        await session.Ui.Run(() => Card(session).CallTimeout = TimeSpan.FromMilliseconds(200));

        hang = true;
        await ReadAgain(session);

        await session.Ui.Until(() => !session.Window.IsConnected, "the window drops the connection");
        var shot = await Shot(session);
        Assert.Equal(
            "The GPUTuner service did not answer in time, so the power limits could not be read. Reconnecting. " +
            "The values below are from an earlier reading and may be out of date.",
            shot.Status);
        Assert.True(shot.IsOld);
    }
}
