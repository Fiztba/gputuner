using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// No text typed into a ceiling box can make it throw: a number too large to be sent, however
/// many digits it has, gets the box's "far too large" line, and Check stays off. Before, a number
/// of 26 digits overflowed while the box worked out its error, inside the button's handler.
/// </summary>
public sealed class CeilingInputLimitTests
{
    public static TheoryData<string> HugeNumbers => new()
    {
        "79228162514264337593543951",            // 26 digits: overflows when made thousandths
        "99999999999999999999999999.5",
        "79228162514264337593543950335",         // the largest decimal
        "1000000000000000000000000000000000000000", // beyond any decimal
        "4611686018427388",                       // just past the old bound, in watts
    };

    [Theory]
    [MemberData(nameof(HugeNumbers))]
    public async Task ANumberFarTooLargeGetsItsLineInEveryBox(string text)
    {
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true);

        await session.Type(power: text, core: text, board: text);

        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal("The power ceiling is far too large.", page.PowerInput.Error);
            Assert.Equal("Core rail current ceiling is far too large.", page.CoreInput.Error);
            Assert.Equal("Board input current ceiling is far too large.", page.BoardInput.Error);
            Assert.All([page.PowerInput, page.CoreInput, page.BoardInput], input => Assert.True(input.HasError));
            Assert.False(page.CanCheck);
        });

        // Pressed all the same: nothing throws and nothing is sent.
        await session.Press(p => p.CheckAsync());
        Assert.Equal(0, session.Fake.Count(GpuTuner.Ipc.Methods.PlanOverride));
    }

    [Theory]
    [InlineData("4611686018427387", "The power ceiling is set in whole watts.", "4611686018427387.5")]
    public async Task TheBoundIsWhereItWas(string largestWhole, string notWhole, string notWholeText)
    {
        await using var session = await OverrideSession.StartAsync();

        await session.Type(power: largestWhole);
        Assert.Equal(string.Empty, await session.Read(p => p.PowerInput.Error));
        await session.Type(power: notWholeText);
        Assert.Equal(notWhole, await session.Read(p => p.PowerInput.Error));
    }

    [Theory]
    [InlineData("12.3.4")]
    [InlineData("-5")]
    [InlineData("1e30")]
    [InlineData(".")]
    public async Task TextThatIsNotANumberStaysNotANumber(string text)
    {
        await using var session = await OverrideSession.StartAsync();

        await session.Type(power: text);

        Assert.Equal(
            "Not a number: give the power ceiling in whole watts, for example 200.",
            await session.Read(p => p.PowerInput.Error));
    }
}
