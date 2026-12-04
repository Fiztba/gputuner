using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A removal whose question was answered says so in one line when the state it was about
/// changed meanwhile. (The plan's own guards went with the page "Beyond factory limits": a raise
/// is planned and written by the Limits page's sequence, RaiseSequenceTests.) Nothing here
/// reaches the real service, the registry or any hardware.
/// </summary>
public sealed class OverrideSelectionTests
{
    [Fact]
    public async Task ARemovalWhoseConnectionWentWhileTheQuestionWasOpenSaysNothingWasRemoved()
    {
        await using var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            s.Fake.State(FakeOverride.Example(Methods.KeepOverride));
        });
        Assert.True(await session.Read(p => p.CanRemove));
        await session.Ui.Run(() => session.Page.Ask = _ =>
        {
            session.Page.SetClient(null);
            return Answer.Go;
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
}
