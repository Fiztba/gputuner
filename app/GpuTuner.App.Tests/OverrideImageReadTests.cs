using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The "Beyond factory limits" page has the fake service read the firmware image "from the
/// driver" when, and only when, the user asks for a plan while no map is held and the state says
/// the read is possible; the image's line in each of its four forms; where the picker stands; and
/// what a refused or failed read leaves. The fake reads nothing from anything; nothing reaches the
/// real service, the registry or any hardware.
/// </summary>
public sealed class OverrideImageReadTests
{
    private const string Gpu = FakeOverride.Gpu;

    private const string Reason = "the driver's settings hold override values, so the image the driver has may not be the factory one";

    private static Task<OverrideSession> StartAsync(JsonObject state, bool elevated = true) =>
        OverrideSession.StartAsync(s =>
        {
            s.Elevated = elevated;
            s.Fake.State(state);
            // A proof that reaches its question is not written.
            s.Picks.Enqueue(Answer.Cancel);
        });

    /// <summary>The override's and the image's requests from the first <paramref name="method"/> on, in order.</summary>
    private static List<string> AskedFrom(OverrideSession session, string method)
    {
        var asked = session.Fake.Asked()
            .Where(m => m.Contains("override", StringComparison.Ordinal) || m.Contains("firmware", StringComparison.Ordinal))
            .ToList();
        var from = asked.IndexOf(method);
        return from < 0 ? [] : asked.Skip(from).ToList();
    }

}
