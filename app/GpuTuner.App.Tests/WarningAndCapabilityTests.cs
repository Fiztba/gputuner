using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The safety warning comes back with the release that brings the "Beyond factory limits"
/// page, and the dashboard's list of capabilities shows a capability this version does not
/// know by its wire name. Files are written only under the system temp folder.
/// </summary>
public sealed class WarningAndCapabilityTests
{
    [Fact]
    public void TheWarningVersionIsRaisedForThePageBeyondFactoryLimits() =>
        Assert.Equal(2, UserSettings.CurrentWarningVersion);

    [Fact]
    public void AnAcknowledgementOfTheOldVersionShowsTheWarningAgain()
    {
        var folder = Path.Combine(Path.GetTempPath(), "gputuner-test-" + Guid.NewGuid().ToString("N"));
        var file = Path.Combine(folder, "settings.json");
        try
        {
            var old = new UserSettings();
            old.AcknowledgeWarning(1, "hw-key");
            Assert.True(old.Save(file));

            var read = UserSettings.Load(file);
            Assert.Equal(1, read.AcknowledgedWarningVersion);
            Assert.False(read.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw-key"));
            Assert.False(read.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, null));

            read.AcknowledgeWarning(UserSettings.CurrentWarningVersion, "hw-key");
            Assert.True(read.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw-key"));
        }
        finally
        {
            if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
        }
    }

    [Fact]
    public void ACapabilityThisVersionDoesNotKnowIsShownByNameWithItsStateAndReason()
    {
        var system = FakeService.Example(Methods.GetSystem)["result"]!;
        system["gpus"]![0]!["capabilities"]!.AsArray().Add(new JsonObject
        {
            ["id"] = "fan_curve_override",
            ["state"] = "unavailable",
            ["reason"] = "not on this machine",
        });
        var gpu = system.Deserialize<SystemInfo>(JsonOptions.Wire)!.Gpus[0];

        var shown = new GpuViewModel(gpu).Capabilities;

        Assert.Equal(new CapabilityRow("fan_curve_override", "Unavailable", "not on this machine", false), shown[^1]);
        // Known ids are shown as before.
        Assert.Equal("Identity", shown[0].Name);
        Assert.Contains(shown, row => row.Name == "Power ceiling override");
    }
}
