using System.Text.Json;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The cap's state on a Windows that has the setting for some efficiency classes only, and as an
/// older service sends it (without the list of absent classes).
/// </summary>
public sealed class CpuCapStateTests
{
    private const string Windows10 = """
        {"status":"applied","reason":null,"plan":"381b4222-f694-41f0-9685-ff5bb260df2e",
         "mains_mhz":[3000,3000,0],"applied_mhz":3000,"before_mhz":[0,0,0],
         "applied_at_unix_s":1762790460,"floor_mhz":1000,"step_mhz":100,"highest_mhz":null,
         "last_incident":null,"absent_classes":[2]}
        """;

    [Fact]
    public void AnAbsentClassIsListed()
    {
        var state = JsonSerializer.Deserialize<CpuCapState>(Windows10, JsonOptions.Wire)!;
        Assert.Equal(new long[] { 2 }, state.AbsentClasses);
        Assert.Equal(new long[] { 3000, 3000, 0 }, state.MainsMhz);
        var written = JsonSerializer.Serialize(state, JsonOptions.Wire);
        Assert.Contains("\"absent_classes\":[2]", written);
    }

    [Fact]
    public void AnOlderServiceSendsNoListAndEveryClassIsThere()
    {
        var older = Windows10.Replace(",\"absent_classes\":[2]", string.Empty);
        Assert.DoesNotContain("absent_classes", older);
        var state = JsonSerializer.Deserialize<CpuCapState>(older, JsonOptions.Wire)!;
        Assert.Null(state.AbsentClasses);
        Assert.Equal(CpuCapStatus.Applied, state.Status);
    }
}
