using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// "Run the whole proof now" against the fake service: write, reload, wait; when the proof has
/// passed, remove, reload, wait until the state is <c>none</c>. Each place the chain can stop,
/// a step whose connection is lost before its answer, and the line per step. The fake only
/// answers; nothing here reaches the real service, the registry or any hardware.
/// </summary>
public sealed class OverrideProofChainTests
{
    private static async Task<OverrideSession> Start(Action<OverrideSession> stage)
    {
        var session = await OverrideSession.StartAsync(s =>
        {
            s.Elevated = true;
            // No other program's values in the key, as the remove example has it.
            s.Fake.State(OverrideReloadTests.Closed("none"));
            s.Fake.RemoveLeavesPending = true;
            stage(s);
        });
        session.Fake.Respond = OverridePageTests.Answer(Methods.PlanOverride, _ => OverridePageTests.ProofPlan());
        session.KeepServing();
        session.Picks.Enqueue(Answer.Go);
        return session;
    }

    private static List<string> Steps(OverrideSession session) => session.Fake.Asked()
        .Where(m => m is Methods.ApplyOverride or Methods.RemoveOverride or Methods.ReloadDriver)
        .ToList();

    private const string Written = "1. Written to the driver's settings: the proof, which raises nothing.";

    private const string Passed = "2. Reload of the graphics driver: the proof passed.";

    public static TheoryData<string, string[], string[], string> Stops() => new()
    {
        {
            "the first reload ends ineffective",
            [Methods.ApplyOverride, Methods.ReloadDriver],
            [Written, "2. Reload of the graphics driver: closed as ineffective."],
            "What came of the reload: closed as ineffective. The maximum the values set did not move, so the override " +
            "does not work on this machine; the service deleted the values. The proof stopped at step 2: that step did " +
            "not end as it should. The override is now closed as ineffective. The service has already deleted the " +
            "value; where the driver still reports it, a restart of Windows brings the factory value back."
        },
        {
            "Windows asks for a restart at the first reload",
            [Methods.ApplyOverride, Methods.ReloadDriver],
            [Written, "2. Reload of the graphics driver: Windows asks for a restart of Windows."],
            "Windows answered that it cannot restart the display adapter now: this machine needs a restart of Windows " +
            "for the driver to load again. Nothing else was done, and the override stays written, and not loaded by " +
            "the driver. The proof stopped at step 2: that step did not end as it should. The override is now " +
            "written, and not loaded by the driver. Remove... on this page takes the value away."
        },
        {
            "the removal is refused",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride],
            [Written, Passed, "3. Removal of the value: refused."],
            "Not removed. The journal cannot be written. The proof stopped at step 3: that step did not end as it " +
            "should. The override is now in force, on trial. Remove... on this page takes the value away."
        },
        {
            "the removal leaves nothing pending",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride],
            [Written, Passed, "3. Removal of the value: not there."],
            "The proof stopped at step 3: that step did not end as it should. The override is now not there. Nothing " +
            "of GPUTuner's is left to take away."
        },
        {
            "the second reload leaves the removal pending",
            [Methods.ApplyOverride, Methods.ReloadDriver, Methods.RemoveOverride, Methods.ReloadDriver],
            [Written, Passed, "3. Removal of the value: removal pending.", "4. Reload of the graphics driver: removal pending."],
            "What came of the reload: still waiting. The driver loaded again but still reports the values that were " +
            "deleted, so the removal is still pending. The proof stopped at step 4: that step did not end as it " +
            "should. The override is now removal pending. The value is deleted; the driver lets go of it when it " +
            "loads again: Reload the graphics driver now... on this page, or a restart of Windows."
        },
    };

}
