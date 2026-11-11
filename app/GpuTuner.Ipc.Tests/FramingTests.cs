using System.Text;
using Xunit;

namespace GpuTuner.Ipc.Tests;

public sealed class FramingTests
{
    [Fact]
    public async Task WritesLittleEndianLengthThenUtf8()
    {
        using var stream = new MemoryStream();
        var payload = Encoding.UTF8.GetBytes("{\"a\":\"é\"}");

        await Framing.WriteFrameAsync(stream, payload);

        var bytes = stream.ToArray();
        Assert.Equal(new byte[] { (byte)payload.Length, 0, 0, 0 }, bytes[..4]);
        Assert.Equal(payload, bytes[4..]);
    }

    [Fact]
    public async Task ReadsBackSeveralFramesThenCleanEnd()
    {
        using var stream = new MemoryStream();
        await Framing.WriteFrameAsync(stream, "{\"n\":1}"u8.ToArray());
        await Framing.WriteFrameAsync(stream, "{\"n\":22}"u8.ToArray());
        stream.Position = 0;

        Assert.Equal("{\"n\":1}", Encoding.UTF8.GetString((await Framing.ReadFrameAsync(stream))!));
        Assert.Equal("{\"n\":22}", Encoding.UTF8.GetString((await Framing.ReadFrameAsync(stream))!));
        Assert.Null(await Framing.ReadFrameAsync(stream));
    }

    [Fact]
    public async Task JsonHelperUsesWireNaming()
    {
        using var stream = new MemoryStream();
        await Framing.WriteJsonAsync(stream, new Request<HelloParams>(1, Methods.Hello, new HelloParams(1, null)));
        stream.Position = 0;

        var text = Encoding.UTF8.GetString((await Framing.ReadFrameAsync(stream))!);
        Assert.Equal("{\"id\":1,\"method\":\"hello\",\"params\":{\"protocol_version\":1,\"client\":null}}", text);
    }

    [Fact]
    public async Task AcceptsExactlyTheCapAndRejectsOneMore()
    {
        using var stream = new MemoryStream();
        await Framing.WriteFrameAsync(stream, new byte[Framing.MaxFrameBytes]);
        stream.Position = 0;
        Assert.Equal(Framing.MaxFrameBytes, (await Framing.ReadFrameAsync(stream))!.Length);

        await Assert.ThrowsAsync<FramingException>(
            () => Framing.WriteFrameAsync(new MemoryStream(), new byte[Framing.MaxFrameBytes + 1]));
    }

    [Fact]
    public async Task RejectsOversizedIncomingLengthWithoutReadingIt()
    {
        // 0x00100001 = 1 MiB + 1, little-endian.
        using var stream = new MemoryStream(new byte[] { 0x01, 0x00, 0x10, 0x00, 1, 2, 3 });
        await Assert.ThrowsAsync<FramingException>(() => Framing.ReadFrameAsync(stream));
        Assert.Equal(4, stream.Position);
    }

    [Fact]
    public async Task RejectsEmptyFrames()
    {
        await Assert.ThrowsAsync<FramingException>(
            () => Framing.WriteFrameAsync(new MemoryStream(), ReadOnlyMemory<byte>.Empty));
        await Assert.ThrowsAsync<FramingException>(
            () => Framing.ReadFrameAsync(new MemoryStream(new byte[4])));
    }

    [Theory]
    [InlineData(new byte[] { 5, 0 })]
    [InlineData(new byte[] { 5, 0, 0, 0, (byte)'{', (byte)'}' })]
    public async Task TruncatedFrameThrows(byte[] bytes)
    {
        using var stream = new MemoryStream(bytes);
        await Assert.ThrowsAsync<FramingException>(() => Framing.ReadFrameAsync(stream));
    }
}
