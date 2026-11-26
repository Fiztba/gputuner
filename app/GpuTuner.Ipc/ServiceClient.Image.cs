using System.Security.Cryptography;

namespace GpuTuner.Ipc;

public sealed partial class ServiceClient
{
    /// <summary>
    /// Sends one piece of a firmware image file for one GPU. Pieces come in order on this one
    /// connection; a piece that starts at 0 starts over. The answer to the last piece carries
    /// the override's state, as <c>get_override</c> gives it; the answers before it carry none.
    /// Throws <see cref="NotPermittedException"/> for a client without the <c>override</c>
    /// level, and <see cref="ServiceErrorException"/> with <c>invalid_params</c> (an image that
    /// is not this GPU's, a piece out of order, a size or hash that does not match) with the
    /// service's sentence; the service then keeps the image it held before.
    /// </summary>
    public Task<PutFirmwareImageResult> PutFirmwareImageAsync(
        PutFirmwareImageParams piece, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(piece);
        return CallAsync<PutFirmwareImageParams, PutFirmwareImageResult>(Methods.PutFirmwareImage, piece, ct);
    }

    /// <summary>
    /// Sends the whole firmware image <paramref name="image"/> for <paramref name="gpu"/>, in
    /// pieces of at most <see cref="Protocol.FirmwarePieceMaxBytes"/> bytes, in order, each with
    /// the size of the whole file and its SHA-256, and returns the override's state from the
    /// answer to the last piece (null when that answer carries none). After each answered piece
    /// <paramref name="sent"/> is told how many bytes of the file have been sent. A refusal of
    /// any piece is thrown as <see cref="PutFirmwareImageAsync"/> throws it, and nothing more is
    /// sent. An empty image, or one longer than <see cref="Protocol.FirmwareImageMaxBytes"/>,
    /// is refused with <see cref="ArgumentException"/> before anything is sent.
    /// </summary>
    public async Task<OverrideState?> SendFirmwareImageAsync(
        string gpu, ReadOnlyMemory<byte> image, IProgress<long>? sent = null, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(gpu);
        if (image.IsEmpty) throw new ArgumentException("A firmware image cannot be empty.", nameof(image));
        if (image.Length > Protocol.FirmwareImageMaxBytes)
        {
            throw new ArgumentException(
                $"A firmware image is at most {Protocol.FirmwareImageMaxBytes} bytes.", nameof(image));
        }

        var sha256 = Sha256Hex(image.Span);
        PutFirmwareImageResult? last = null;
        for (var offset = 0; offset < image.Length; offset += Protocol.FirmwarePieceMaxBytes)
        {
            var length = Math.Min(Protocol.FirmwarePieceMaxBytes, image.Length - offset);
            var piece = new PutFirmwareImageParams(
                gpu, image.Length, offset, LowerHex(image.Span.Slice(offset, length)), sha256);
            last = await PutFirmwareImageAsync(piece, ct).ConfigureAwait(false);
            sent?.Report(offset + length);
        }

        return last?.State;
    }

    /// <summary>The SHA-256 of <paramref name="bytes"/> as lower-case hexadecimal, as the wire carries it.</summary>
    public static string Sha256Hex(ReadOnlySpan<byte> bytes) => LowerHex(SHA256.HashData(bytes));

    /// <summary><paramref name="bytes"/> as lower-case hexadecimal text, two characters a byte.</summary>
    public static string LowerHex(ReadOnlySpan<byte> bytes) => Convert.ToHexString(bytes).ToLowerInvariant();
}
