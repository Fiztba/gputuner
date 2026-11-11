using System.Buffers.Binary;
using System.Text.Json;

namespace GpuTuner.Ipc;

/// <summary>Thrown when a frame breaks the wire rules (too large, empty, or cut short).</summary>
public sealed class FramingException : IOException
{
    public FramingException(string message) : base(message) { }
}

/// <summary>4-byte little-endian length followed by UTF-8 JSON, at most 1 MiB.</summary>
public static class Framing
{
    public const int MaxFrameBytes = 1024 * 1024;

    private const int HeaderBytes = 4;

    /// <summary>Writes one frame. The header and payload go out in a single write.</summary>
    public static async Task WriteFrameAsync(
        Stream stream, ReadOnlyMemory<byte> payload, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(stream);
        if (payload.Length == 0)
        {
            throw new FramingException("Refusing to send an empty frame.");
        }

        if (payload.Length > MaxFrameBytes)
        {
            throw new FramingException(
                $"Frame of {payload.Length} bytes exceeds the {MaxFrameBytes} byte limit.");
        }

        var buffer = new byte[HeaderBytes + payload.Length];
        BinaryPrimitives.WriteUInt32LittleEndian(buffer, (uint)payload.Length);
        payload.CopyTo(buffer.AsMemory(HeaderBytes));
        await stream.WriteAsync(buffer, cancellationToken).ConfigureAwait(false);
        await stream.FlushAsync(cancellationToken).ConfigureAwait(false);
    }

    /// <summary>Serialises a value with the wire options and writes it as one frame.</summary>
    public static Task WriteJsonAsync<T>(
        Stream stream, T value, CancellationToken cancellationToken = default)
    {
        var payload = JsonSerializer.SerializeToUtf8Bytes(value, JsonOptions.Wire);
        return WriteFrameAsync(stream, payload, cancellationToken);
    }

    /// <summary>
    /// Reads one frame. Returns null when the stream ends cleanly before a new frame starts;
    /// throws <see cref="FramingException"/> when it ends part-way through one.
    /// </summary>
    public static async Task<byte[]?> ReadFrameAsync(
        Stream stream, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(stream);
        var header = new byte[HeaderBytes];
        var got = await ReadFullyAsync(stream, header, cancellationToken).ConfigureAwait(false);
        if (got == 0)
        {
            return null;
        }

        if (got < HeaderBytes)
        {
            throw new FramingException("Stream ended inside a frame header.");
        }

        var length = BinaryPrimitives.ReadUInt32LittleEndian(header);
        if (length == 0)
        {
            throw new FramingException("Received an empty frame.");
        }

        if (length > MaxFrameBytes)
        {
            throw new FramingException(
                $"Incoming frame of {length} bytes exceeds the {MaxFrameBytes} byte limit.");
        }

        var payload = new byte[length];
        got = await ReadFullyAsync(stream, payload, cancellationToken).ConfigureAwait(false);
        if (got < payload.Length)
        {
            throw new FramingException("Stream ended inside a frame payload.");
        }

        return payload;
    }

    private static async Task<int> ReadFullyAsync(
        Stream stream, Memory<byte> buffer, CancellationToken cancellationToken)
    {
        var total = 0;
        while (total < buffer.Length)
        {
            var read = await stream.ReadAsync(buffer[total..], cancellationToken).ConfigureAwait(false);
            if (read == 0)
            {
                break;
            }

            total += read;
        }

        return total;
    }
}
