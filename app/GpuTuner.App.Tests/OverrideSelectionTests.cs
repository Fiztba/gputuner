using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A plan belongs to the GPU it was checked for. When another GPU is selected while the
/// answer is on its way, the answer must not be shown under the other GPU, and nothing may be
/// written from it. And a write or a removal whose questions were all answered says so in one
/// line when the state they were about changed meanwhile. Nothing here reaches the real
/// service, the registry or any hardware.
/// </summary>
public sealed class OverrideSelectionTests
{
    private const string Gpu = FakeOverride.Gpu;

    /// <summary>Holds the answer of <paramref name="method"/> until <paramref name="release"/> completes.</summary>
    private static Func<JsonNode, Task<JsonNode?>> HoldThen(
        TaskCompletionSource release, string method, Func<JsonNode> answer, Func<JsonNode, JsonNode?>? others = null) =>
        async request =>
        {
            var asked = request["method"]!.GetValue<string>();
            if (asked == method)
            {
                await release.Task;
                return answer();
            }

            return others?.Invoke(request);
        };

    private static async Task SelectOtherGpu(OverrideSession session)
    {
        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        Assert.Equal("GPU: Intel(R) UHD Graphics", await session.Read(p => p.GpuLine));
    }

    private static async Task AssertNoPlanShown(OverrideSession session) => await session.Ui.Run(() =>
    {
        var page = session.Page;
        Assert.False(page.HasPlan);
        Assert.Empty(page.PlanValueLines);
        Assert.Empty(page.PlanWarningLines);
        Assert.Equal(string.Empty, page.PlanVerdictLine);
        Assert.False(page.CanWrite);
    });

    [Fact]
    public async Task APlanThatArrivesAfterAnotherGpuWasSelectedIsNotShownAndCannotBeWritten()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = HoldThen(release, Methods.PlanOverride, OverridePageTests.PlanWithOnlyWarnings);
        await session.Type(power: "230");

        await session.Ui.Run(() => { _ = session.Page.CheckAsync(); });
        await session.Ui.Until(() => session.Fake.Count(Methods.PlanOverride) == 1, "the plan was asked for");
        await SelectOtherGpu(session);
        release.SetResult();
        await session.Settled();

        await AssertNoPlanShown(session);
        Assert.False(await session.Read(p => p.HasPlanMessage));

        // Pressed all the same: nothing is asked and nothing is sent, for either GPU.
        await session.Press(p => p.WriteAsync());
        Assert.Empty(session.Questions);
        Assert.Equal(0, session.Fake.Count(Methods.ApplyOverride));
    }

    [Fact]
    public async Task APlanCheckedAgainAfterARefusalIsNotShownUnderAnotherGpu()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.PlanWithOnlyWarnings());
        await session.Type(power: "230");
        await session.Press(p => p.CheckAsync());
        Assert.True(await session.Read(p => p.CanWrite));

        // The write is refused for a warning that was not named; the page checks the plan again.
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = HoldThen(
            release, Methods.ApplyOverride,
            () => FakeOverride.Refusal("unacknowledged_warning", "a warning was not acknowledged"),
            request => request["method"]!.GetValue<string>() == Methods.PlanOverride
                ? OverridePageTests.PlanWithOnlyWarnings()
                : null);
        await session.Ui.Run(() => { _ = session.Page.WriteAsync(); });
        await session.Ui.Until(() => session.Fake.Count(Methods.ApplyOverride) == 1, "the write was sent");
        await SelectOtherGpu(session);
        release.SetResult();
        await session.Settled();

        Assert.Equal(2, session.Fake.Count(Methods.PlanOverride));
        await AssertNoPlanShown(session);
        var questions = session.Questions.Count;
        await session.Press(p => p.WriteAsync());
        Assert.Equal(questions, session.Questions.Count);
        Assert.Equal(1, session.Fake.Count(Methods.ApplyOverride));
    }

    [Fact]
    public async Task APlanIsShownOnlyForTheGpuItWasCheckedFor()
    {
        // A service that answers with another GPU's plan: refused as before, and not shown.
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ =>
        {
            var answer = OverridePageTests.PlanWithOnlyWarnings();
            answer["result"]!["plan"]!["gpu"] = FakeOverride.OtherGpu;
            return answer;
        });
        await session.Type(power: "230");

        await session.Press(p => p.CheckAsync());

        await AssertNoPlanShown(session);
        Assert.Equal(
            "The service answered about a different GPU than the one it was asked about.",
            await session.Read(p => p.PlanMessage));
    }

    [Fact]
    public async Task AWriteWhoseConnectionWentWhileTheQuestionsWereOpenSaysNothingWasWritten()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.PlanWithOnlyWarnings());
        await session.Type(power: "230");
        await session.Press(p => p.CheckAsync());
        // The last question is answered "now"; while it stood open, the connection went.
        await session.Ui.Run(() => session.Page.Choose = _ =>
        {
            session.Page.SetClient(null);
            return LoadChoice.Now;
        });

        await session.Press(p => p.WriteAsync());

        Assert.Equal(0, session.Fake.Count(Methods.ApplyOverride));
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "Nothing was written: the connection to the GPUTuner service, the GPU shown or the plan changed " +
                "while the questions were open. Check the request again.",
                session.Page.PlanMessage);
            Assert.True(session.Page.PlanMessageIsError);
        });
    }

    [Fact]
    public async Task AWriteWhoseGpuChangedWhileTheQuestionsWereOpenSaysNothingWasWritten()
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.PlanWithOnlyWarnings());
        await session.Type(power: "230");
        await session.Press(p => p.CheckAsync());
        await session.Ui.Run(() => session.Page.Choose = _ =>
        {
            session.Window.SelectedGpu = session.Window.Gpus[1];
            return LoadChoice.AtRestart;
        });

        await session.Press(p => p.WriteAsync());

        Assert.Equal(0, session.Fake.Count(Methods.ApplyOverride));
        Assert.StartsWith("Nothing was written: ", await session.Read(p => p.PlanMessage));
    }

    [Fact]
    public async Task ARemovalWhoseConnectionWentWhileTheQuestionWasOpenSaysNothingWasRemoved()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
        });
        Assert.True(await session.Read(p => p.CanRemove));
        await session.Ui.Run(() => session.Page.Choose = _ =>
        {
            session.Page.SetClient(null);
            return LoadChoice.Now;
        });

        await session.Press(p => p.RemoveAsync());

        Assert.Equal(0, session.Fake.Count(Methods.RemoveOverride));
        await session.Ui.Run(() =>
        {
            Assert.Equal(
                "Nothing was removed: the connection to the GPUTuner service, the GPU shown or the override's " +
                "state changed while the question was open.",
                session.Page.KeepRemoveMessage);
            Assert.True(session.Page.KeepRemoveMessageIsError);
        });
    }

    [Fact]
    public async Task AWriteStillGoesToTheGpuItWasCheckedFor()
    {
        // The guard costs nothing where nothing changed: the plan of the GPU shown is written to it.
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.PlanWithOnlyWarnings());
        await session.Type(power: "230");
        await session.Press(p => p.CheckAsync());

        await session.Press(p => p.WriteAsync());

        var apply = Assert.Single(session.Fake.Requests(Methods.ApplyOverride));
        Assert.Equal(Gpu, apply["params"]!["gpu"]!.GetValue<string>());
        Assert.Equal(230000, apply["params"]!["request"]!["power_ceiling_mw"]!.GetValue<long>());
    }
}
