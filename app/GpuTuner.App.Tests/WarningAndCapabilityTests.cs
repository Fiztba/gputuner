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

    private static Capability Listed(CapabilityId id, CapabilityState state, string? reason = null) =>
        new(id, state) { Reason = reason };

    [Fact]
    public void AboutThisGpuListsOnlyWhatTheGpuDoesNotGiveWithTheReason()
    {
        var gpu = FakeService.Example(Methods.GetSystem)["result"]!.Deserialize<SystemInfo>(JsonOptions.Wire)!.Gpus[0] with
        {
            Capabilities =
            [
                Listed(CapabilityId.Identity, CapabilityState.ReadOnly),
                Listed(CapabilityId.PowerLimit, CapabilityState.ReadOnly),
                Listed(CapabilityId.TempMemory, CapabilityState.Unavailable, "no memory temperature query is used"),
                Listed(CapabilityId.Fans, CapabilityState.Unavailable, "this GPU reports no fans of its own"),
                Listed(CapabilityId.VfCurve, CapabilityState.Available),
                // Its own page says what the override can do here; the list's word for it is not shown.
                Listed(CapabilityId.PowerCeilingOverride, CapabilityState.Unavailable, "not built yet"),
            ],
        };

        var shown = new GpuViewModel(gpu);

        Assert.Equal(
            [
                new MissingRow("Memory temperature", "no memory temperature query is used"),
                new MissingRow("Fans", "this GPU reports no fans of its own"),
            ],
            shown.Missing);
        Assert.True(shown.HasMissing);
        Assert.False(shown.HasUnverified);
        Assert.Equal(string.Empty, shown.UnverifiedNotice);
        // The whole list is still read: the report and the other cards use it.
        Assert.Equal(6, shown.Capabilities.Count);
    }

    [Fact]
    public void AGpuThatGivesEverythingListsNothingAndUnverifiedHardwareIsOneLine()
    {
        var example = FakeService.Example(Methods.GetSystem)["result"]!.Deserialize<SystemInfo>(JsonOptions.Wire)!.Gpus[0];
        var whole = new GpuViewModel(example with { Capabilities = [Listed(CapabilityId.PowerDraw, CapabilityState.ReadOnly)] });
        Assert.Empty(whole.Missing);
        Assert.False(whole.HasMissing);

        var unverified = new GpuViewModel(example with
        {
            Capabilities =
            [
                Listed(CapabilityId.TempHotspot, CapabilityState.Unverified),
                Listed(CapabilityId.VfCurve, CapabilityState.Unverified),
            ],
        });
        Assert.Empty(unverified.Missing);
        Assert.True(unverified.HasUnverified);
        Assert.Equal(
            "Not confirmed on this machine: Hotspot temperature, Voltage and frequency curve. " +
            "These stay disabled; do not rely on their readings.",
            unverified.UnverifiedNotice);
        Assert.InRange(unverified.UnverifiedNotice.Split(". ")[0].Length, 1, DesignRules.LongestSentence);
    }
}
