using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The fans on the wire: the setting in its five modes, the fans' part of the control
/// <c>fans</c>, and <c>fans</c> in a set of values, against the examples in <c>schemas/</c> and a
/// pipe the test serves itself. Nothing here reaches a real service or any hardware.
/// </summary>
public sealed class FanClientTests
{
    private const string Gpu = "pci-10de-2860-0100";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    private static FanSetting Read(string json) => JsonSerializer.Deserialize<FanSetting>(json, JsonOptions.Wire)!;

    private static string Write(FanSetting setting) => JsonSerializer.Serialize(setting, JsonOptions.Wire);

    [Theory]
    [InlineData("{\"mode\":\"automatic\"}", FanMode.Automatic)]
    [InlineData("{\"mode\":\"fixed\",\"percent\":60}", FanMode.Fixed)]
    [InlineData("{\"mode\":\"max\"}", FanMode.Max)]
    [InlineData("{\"mode\":\"curve\",\"points\":[{\"temp_mc\":40000,\"percent\":30},{\"temp_mc\":80000,\"percent\":100}]}", FanMode.Curve)]
    [InlineData("{\"mode\":\"target\",\"temp_mc\":70000,\"floor_percent\":30}", FanMode.Target)]
    [InlineData("{\"mode\":\"target\",\"temp_mc\":70000}", FanMode.Target)]
    public void EachModeIsReadAndWrittenAsItIsOnTheWire(string wire, FanMode mode)
    {
        var setting = Read(wire);
        Assert.Equal(mode, setting.Kind);
        Assert.Equal(wire, Write(setting));
    }

    [Fact]
    public void TheFactoriesWriteTheWireForms()
    {
        Assert.Equal("{\"mode\":\"automatic\"}", Write(FanSetting.Automatic()));
        Assert.Equal("{\"mode\":\"fixed\",\"percent\":60}", Write(FanSetting.Fixed(60)));
        Assert.Equal("{\"mode\":\"max\"}", Write(FanSetting.Max()));
        Assert.Equal(
            "{\"mode\":\"curve\",\"points\":[{\"temp_mc\":40000,\"percent\":30},{\"temp_mc\":60000,\"percent\":55}]}",
            Write(FanSetting.Curve([new FanPoint(40000, 30), new FanPoint(60000, 55)])));
        Assert.Equal("{\"mode\":\"target\",\"temp_mc\":70000,\"floor_percent\":30}", Write(FanSetting.Target(70000, 30)));
        // The floor may be left out: the card's minimum.
        Assert.Equal("{\"mode\":\"target\",\"temp_mc\":70000}", Write(FanSetting.Target(70000, null)));
    }

    [Fact]
    public void ASettingsEqualityIsItsWireFormPointsIncluded()
    {
        Assert.Equal(FanSetting.Curve([new FanPoint(40000, 30)]), FanSetting.Curve([new FanPoint(40000, 30)]));
        Assert.NotEqual(FanSetting.Curve([new FanPoint(40000, 30)]), FanSetting.Curve([new FanPoint(41000, 30)]));
        Assert.Equal(FanSetting.Fixed(60).GetHashCode(), Read("{\"mode\":\"fixed\",\"percent\":60}").GetHashCode());
        Assert.NotEqual(FanSetting.Fixed(60), FanSetting.Fixed(61));
    }

    [Theory]
    // A mode of a newer service, with a field this version does not know.
    [InlineData("{\"mode\":\"silent\",\"below_c\":50}")]
    // A known mode without what it needs, and a setting without any mode.
    [InlineData("{\"mode\":\"fixed\"}")]
    [InlineData("{\"mode\":\"curve\",\"points\":[]}")]
    [InlineData("{\"mode\":\"target\",\"floor_percent\":30}")]
    [InlineData("{\"percent\":60}")]
    public void AModeThisVersionDoesNotKnowIsReadAsOtherAndKeptWhole(string wire)
    {
        var setting = Read(wire);
        Assert.Equal(FanMode.Other, setting.Kind);
        // Sent back unchanged, as a profile that holds it is.
        Assert.Equal(wire, Write(setting));
    }

    [Fact]
    public void AProfileOfANewerServiceWithAnUnknownFanModeIsReadAndSentBackUnchanged()
    {
        var values = JsonSerializer.Deserialize<TuningValues>(
            "{\"power_limit_mw\":120000,\"fans\":{\"mode\":\"silent\",\"below_c\":50}}", JsonOptions.Wire)!;
        Assert.Equal(FanMode.Other, values.Fans!.Kind);
        Assert.Equal("silent", values.Fans.Mode);
        Assert.False(values.IsEmpty);
        Assert.True(JsonNode.DeepEquals(
            JsonNode.Parse("{\"power_limit_mw\":120000,\"fans\":{\"mode\":\"silent\",\"below_c\":50}}"),
            JsonNode.Parse(JsonSerializer.Serialize(values, JsonOptions.Wire))));
    }

    [Fact]
    public void ValuesWithOnlyAFanSettingAreNotEmptyAndWithoutOneHaveNoFansField()
    {
        Assert.False(new TuningValues { Fans = FanSetting.Max() }.IsEmpty);
        Assert.Equal("{\"fans\":{\"mode\":\"max\"}}", JsonSerializer.Serialize(new TuningValues { Fans = FanSetting.Max() }, JsonOptions.Wire));
        Assert.Equal("{\"gpu_temp_limit_mc\":80000}", JsonSerializer.Serialize(new TuningValues { GpuTempLimitMc = 80000 }, JsonOptions.Wire));
    }

    [Fact]
    public async Task GetControlsReadsTheFansPartOfTheExample()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.GetControlsAsync(Gpu);
        await TuningClientTests.AnswerAsync(server, "get_controls.request.json", TuningClientTests.Example("get_controls_fans.response.json"));
        var result = await call.WaitAsync(Patience);

        var fans = Assert.Single(result.Controls);
        Assert.Equal(ControlId.Fans, fans.Id);
        Assert.Equal(CapabilityState.Available, fans.State);
        Assert.Equal(ControlUnits.Percent, fans.Unit);
        Assert.Equal((30L, 100L, 1L), (fans.Min, fans.Max, fans.Step));
        Assert.Null(fans.Current);
        Assert.Null(fans.Applied);
        var info = fans.Fans!;
        Assert.Equal(FanSetting.Fixed(60), info.Setting);
        Assert.Equal(FanSetting.Fixed(60), info.Applied);
        Assert.Equal([0L, 1L], info.Fans!.Select(f => f.Index));
        Assert.All(info.Fans!, f => Assert.Equal("manual", f.Policy!.Value.GetString()));
        Assert.All(info.Fans!, f => Assert.Equal(60, f.TargetPercent));
        Assert.Equal(60, info.CommandedPercent);
        Assert.False(info.GuardHolds);
        Assert.Equal(0, info.GuardTimes);
        Assert.Null(info.GuardLastAtUnixS);
        Assert.Null(info.NotGivenBack);
    }

    [Fact]
    public void AnOlderFansPartWithoutTheLoopsFieldsIsReadAndAPolicyTheServiceDoesNotKnowIsKept()
    {
        // Slice A's form: no commanded speed, no guard; a fan whose policy the library gave as a number.
        var control = JsonSerializer.Deserialize<ControlInfo>(
            "{\"id\":\"fans\",\"state\":\"unverified\",\"unit\":\"percent\",\"min\":30,\"max\":100,\"step\":1," +
            "\"current\":null,\"applied\":null,\"reduce_only\":false,\"note\":null,\"fans\":{\"setting\":null," +
            "\"applied\":null,\"fans\":[{\"index\":0,\"policy\":{\"unknown\":7},\"target_percent\":null}]}}",
            JsonOptions.Wire)!;
        var info = control.Fans!;
        Assert.Null(info.Setting);
        Assert.Null(info.CommandedPercent);
        Assert.False(info.GuardHolds);
        Assert.Equal(JsonValueKind.Object, info.Fans![0].Policy!.Value.ValueKind);
        Assert.Contains("\"policy\":{\"unknown\":7}", info.Wire());
    }

    [Fact]
    public void AControlWithoutFansWritesNoFansField()
    {
        var control = new ControlInfo(ControlId.PowerLimit, CapabilityState.Available, ControlUnits.Milliwatts,
            35000, 140000, 1000, 115000, null, false, null);
        Assert.DoesNotContain("\"fans\"", JsonSerializer.Serialize(control, JsonOptions.Wire));
    }

    [Fact]
    public async Task ApplySendsTheFanSettingAsTheExampleHasIt()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ApplyAsync(Gpu, new TuningValues { Fans = FanSetting.Fixed(60) });
        await TuningClientTests.AnswerAsync(server, "apply_fans.request.json", TuningClientTests.Example("apply_fans.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal(FanSetting.Fixed(60), result.State.Applied!.Fans);
        Assert.Equal(FanSetting.Automatic(), result.State.Before!.Fans);
        Assert.Equal([ControlId.Fans], result.FirstConfirmed);
    }

    [Fact]
    public async Task AProfileWithACurveIsSentAsTheExampleHasIt()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var values = JsonSerializer.Deserialize<TuningValues>("{\"power_limit_mw\":120000}", JsonOptions.Wire)! with
        {
            Fans = FanSetting.Curve([new FanPoint(40000, 30), new FanPoint(60000, 55), new FanPoint(80000, 100)]),
        };
        var call = client.PutProfileAsync(new ProfileDraft(null, "Quiet curve", Gpu, values, ApplyAtStart: false));
        var reply = TuningClientTests.Example("put_profile.response.json");
        await TuningClientTests.AnswerAsync(server, "put_profile_fans.request.json", reply);
        await call.WaitAsync(Patience);
    }
}
