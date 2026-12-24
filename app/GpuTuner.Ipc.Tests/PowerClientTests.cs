using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// <c>get_power_policies</c>, the power reading in the report and the two new capability ids,
/// against a pipe the test serves itself. Nothing here reaches a real service or any hardware.
/// </summary>
public sealed class PowerClientTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    [Fact]
    public async Task GetPowerPoliciesSendsTheGpuAndReadsEveryField()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetPowerPoliciesAsync(Gpu);
        await TuningClientTests.AnswerAsync(
            server, "get_power_policies.request.json",
            TuningClientTests.Example("get_power_policies.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal(Gpu, result.Gpu);
        var power = result.Power!;
        Assert.Equal([0L, 2, 9, 13, 16], power.Policies!.Select(p => p.Index));
        Assert.Equal(
            [PowerPolicyRole.Other, PowerPolicyRole.TotalBoardPower, PowerPolicyRole.BoardInputCurrent,
             PowerPolicyRole.CoreRail, PowerPolicyRole.Other],
            power.Policies!.Select(p => p.Role));
        Assert.Equal(
            [PowerPolicyUnit.Milliwatt, PowerPolicyUnit.Milliwatt, PowerPolicyUnit.Milliampere,
             PowerPolicyUnit.Milliampere, PowerPolicyUnit.Other],
            power.Policies!.Select(p => p.Unit));

        var placeholder = power.Policies![0];
        Assert.True(placeholder.Placeholder);
        Assert.Equal(14, placeholder.PolicyType);

        // The total board power policy holds no limit of its own: null, never zero.
        var board = power.Policies![1];
        Assert.False(board.Placeholder);
        Assert.Equal(35000, board.MinRaw);
        Assert.Equal(115000, board.DefaultRaw);
        Assert.Equal(140000, board.MaxRaw);
        Assert.Null(board.CurrentRaw);
        Assert.Equal(0, board.Channel);
        Assert.Equal(1, board.MonitorKind);
        Assert.Equal(245, board.MonitorId);

        var unknown = power.Policies![4];
        Assert.Null(unknown.MonitorKind);
        Assert.Null(unknown.MonitorId);

        Assert.Equal(new PlatformPowerReading(190000, 115000, 115000, 140000), power.Platform);
        Assert.Equal(115000, power.LimitMw);
        Assert.Equal(PowerLimitSource.PlatformController, power.LimitSource);
        Assert.Equal(115000, power.EnforcedLimitMw);

        var error = Assert.Single(result.Errors!);
        Assert.Equal("policy_16", error.Item);
        Assert.Equal("other", error.Error.Kind);
        Assert.Equal(
            "channel 40 is not among the channels the driver describes",
            error.Error.Details!["message"].GetString());
    }

    [Fact]
    public async Task AnOlderServiceThatDoesNotKnowTheMethodLeavesTheConnectionUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetPowerPoliciesAsync(Gpu);
        await TuningClientTests.AnswerAsync(
            server, "get_power_policies.request.json", TuningClientTests.Example("error.response.json"));

        var ex = await Assert.ThrowsAsync<OlderServiceException>(() => call.WaitAsync(Patience));
        Assert.Equal(Methods.GetPowerPolicies, ex.Method);
        Assert.True(client.IsConnected);
    }

    [Theory]
    [InlineData("\"management\"", PowerLimitSource.Management)]
    [InlineData("\"platform_controller\"", PowerLimitSource.PlatformController)]
    [InlineData("\"policy\"", PowerLimitSource.Policy)]
    [InlineData("\"enforced\"", PowerLimitSource.Enforced)]
    [InlineData("\"something_newer\"", PowerLimitSource.Other)]
    public void EverySourceOfTheLimitReadsByItsWireName(string wire, PowerLimitSource source) =>
        Assert.Equal(source, JsonSerializer.Deserialize<PowerLimitSource>(wire, JsonOptions.Wire));

    [Fact]
    public void AUnitOrRoleThisVersionDoesNotKnowReadsAsOther()
    {
        var entry = TuningClientTests.Example("get_power_policies.response.json")
            ["result"]!["power"]!["policies"]![1]!.DeepClone();
        entry["unit"] = "microwatt";
        entry["role"] = "fan_power";

        var read = entry.Deserialize<PowerPolicyEntry>(JsonOptions.Wire)!;

        Assert.Equal(PowerPolicyUnit.Other, read.Unit);
        Assert.Equal(PowerPolicyRole.Other, read.Role);
    }

    [Theory]
    [InlineData("index")]
    [InlineData("unit")]
    [InlineData("role")]
    [InlineData("placeholder")]
    public void AnEntryWithoutAFieldThatHasNoNeutralValueIsNotRead(string field)
    {
        var entry = TuningClientTests.Example("get_power_policies.response.json")
            ["result"]!["power"]!["policies"]![0]!.DeepClone().AsObject();
        entry.Remove(field);

        Assert.Throws<JsonException>(() => entry.Deserialize<PowerPolicyEntry>(JsonOptions.Wire));
    }

    [Fact]
    public void TheNewCapabilityIdsHaveTheirWireNames()
    {
        Assert.Equal("\"power_policies\"", JsonSerializer.Serialize(CapabilityId.PowerPolicies, JsonOptions.Wire));
        Assert.Equal(
            "\"power_ceiling_override\"",
            JsonSerializer.Serialize(CapabilityId.PowerCeilingOverride, JsonOptions.Wire));

        var system = TuningClientTests.Example("get_system.response.json")["result"]!
            .Deserialize<SystemInfo>(JsonOptions.Wire)!;
        var ids = system.Gpus[0].Capabilities.Select(c => c.Id).ToList();
        Assert.Contains(CapabilityId.PowerPolicies, ids);
        Assert.Contains(CapabilityId.PowerCeilingOverride, ids);
    }

    [Fact]
    public void TheReportCarriesEachGpusPowerReadingAndAnOlderReportHasNone()
    {
        var report = TuningClientTests.Example("get_report.response.json")["result"]!;

        var read = report.Deserialize<GetReportResult>(JsonOptions.Wire)!.Report;
        Assert.Equal(PowerLimitSource.PlatformController, read.Gpus[0].Power!.LimitSource);
        Assert.Equal(2, Assert.Single(read.Gpus[0].Power!.Policies!).Index);
        Assert.Empty(read.Gpus[1].Power!.Policies!);
        Assert.Null(read.Gpus[1].Power!.Platform);
        Assert.Null(read.Gpus[1].Power!.LimitMw);
        Assert.Null(read.Gpus[1].Power!.LimitSource);

        foreach (var gpu in report["report"]!["gpus"]!.AsArray()) gpu!.AsObject().Remove("power");
        var older = report.Deserialize<GetReportResult>(JsonOptions.Wire)!.Report;
        Assert.All(older.Gpus, gpu => Assert.Null(gpu.Power));
    }

    [Fact]
    public void TheReportCarriesControlsReadingsAndTheIncidentAndAnOlderReportHasNone()
    {
        var report = TuningClientTests.Example("get_report.response.json")["result"]!;

        var read = report.Deserialize<GetReportResult>(JsonOptions.Wire)!.Report;
        Assert.Equal([ControlId.GpuTempLimit, ControlId.PowerLimit], read.Gpus[0].Controls!.Select(c => c.Id));
        Assert.Equal(TuningIncidentKind.Dropped, read.Gpus[0].LastIncident!.Kind);
        Assert.Equal(2, read.Gpus[0].Samples!.Count);
        Assert.Equal(109_800, read.Gpus[0].Samples![0].PowerMw);
        Assert.Empty(read.Gpus[1].Controls!);
        Assert.Null(read.Gpus[1].LastIncident);
        Assert.Empty(read.Gpus[1].Samples!);
        Assert.Equal(43_070, read.SystemSample!.CpuPackagePowerMw);

        report["report"]!.AsObject().Remove("system_sample");
        foreach (var gpu in report["report"]!["gpus"]!.AsArray())
            foreach (var field in (string[])["controls", "last_incident", "samples"])
                Assert.True(gpu!.AsObject().Remove(field));
        var older = report.Deserialize<GetReportResult>(JsonOptions.Wire)!.Report;
        Assert.Null(older.SystemSample);
        Assert.All(older.Gpus, gpu => Assert.True(gpu is { Controls: null, LastIncident: null, Samples: null }));
    }
}
