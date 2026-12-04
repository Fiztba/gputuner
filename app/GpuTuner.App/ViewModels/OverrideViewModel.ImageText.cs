using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the page's part about the firmware image: its button, the note beside it, and
/// what a file or a sending came to (the question before an image is replaced is in
/// OverrideViewModel.Questions.cs). The meaning is
/// the contract's ("The map", "Sending an image") and the command line's (ceiling/image.rs).
/// </summary>
public sealed partial class OverrideViewModel
{
    public const string GiveImageLabel = "Give a firmware image...";

    internal const string ReplaceImageLabel = "Replace the firmware image...";

    /// <summary>The title of the file chooser, without the dots.</summary>
    public const string GiveImageTitle = "Give a firmware image";

    internal const string ReplaceImageTitle = "Replace the firmware image";

    /// <summary>Beside the picker only: what such a file is, and when it is needed.</summary>
    internal const string ImageNote =
        "A firmware image file is a copy of the GPU's firmware, needed only when the driver does not " +
        "hand the image over; it must be this GPU's, of the firmware version the driver reports.";

    /// <summary>The line while the service reads the image from the driver, where the sending line goes.</summary>
    internal const string ReadingImage = "Reading the firmware image from the driver...";

    internal const string ImageNeededAsFile = "Firmware image: needed as a file.";

    internal const string ImageReadWhenRaised = "Firmware image: read from the driver when you raise a limit.";

    /// <summary>
    /// The image's line on the main level, one of four: held from the driver, held from a file,
    /// none and the read possible, none and the read not possible (with the service's reason when
    /// it gave one). A source a newer service added is not named.
    /// </summary>
    internal static string ImageText(OverrideState state, bool readPossible) => state.Image switch
    {
        { } image => image.SourceOrFile switch
        {
            ImageSource.Driver => $"Firmware image: read from the driver, {Bytes(image.Bytes)}.",
            ImageSource.File => $"Firmware image: from a file, {Bytes(image.Bytes)}.",
            _ => $"Firmware image: {Bytes(image.Bytes)}.",
        },
        null when readPossible => ImageReadWhenRaised,
        null when state.ImageRead?.Reason is { } reason && !string.IsNullOrWhiteSpace(reason) =>
            ImageNeededAsFile + " " + Format.Sentence(reason),
        null => ImageNeededAsFile,
    };

    /// <summary>For Details: the held image's hash, when it was taken and where it is kept.</summary>
    internal static string ImageDetails(FirmwareImageInfo image) =>
        $"SHA-256 {image.Sha256}, taken {Format.LocalTime(image.TakenAtUnixS)}, " +
        (image.Stored ? "kept in the service's data folder." : "held in memory only, not stored.");

    /// <summary>
    /// The line after the service refused the read or it failed, in its own sentence; null for
    /// the refusals every call of the page words alike (administrator, older service, the
    /// service not installed, "come back later").
    /// </summary>
    internal static string? NotRead(ServiceErrorException refusal) => refusal switch
    {
        NotPermittedException or ServiceNotElevatedException or OlderServiceException => null,
        _ when MainViewModel.RetryAfter(refusal.Code) is not null => null,
        _ => "Not read: " + Format.WithStop(refusal.Message),
    };

    internal const string ReplaceDeclined = "Nothing was sent: the service keeps the firmware image it has.";

    internal const string ChooserFailed = "The file chooser could not be opened, so nothing was sent.";

    /// <summary>The first twelve characters of a hash, which tell two images apart at a glance.</summary>
    internal static string ShortHash(string? sha256) =>
        string.IsNullOrEmpty(sha256) ? "not given" : sha256.Length > 12 ? sha256[..12] : sha256;

    internal static string Bytes(long bytes) => bytes == 1 ? "1 byte" : bytes.ToString(Inv) + " bytes";

    internal static string UnreadableFile(string name, string why) =>
        $"The file {name} could not be read, because {why}, so nothing was sent.";

    internal static string EmptyFile(string name) =>
        $"The file {name} is empty, so it holds no firmware image, and nothing was sent.";

    internal static string TooLongFile(string name) =>
        $"The file {name} is longer than a firmware image file may be, at most " +
        $"{Protocol.FirmwareImageMaxBytes.ToString(Inv)} bytes (2 MiB), so nothing was sent.";

    /// <summary>The line while the image is being sent: how much of it has gone.</summary>
    internal static string SendingText(string name, long sent, long total) =>
        $"Sending {name} to the service: {sent.ToString(Inv)} of {Bytes(total)} sent.";

    /// <summary>The line after the service answered the last piece; true when it says something went wrong.</summary>
    internal static (string Text, bool Failed) TakenMessage(OverrideState state) => state.Image is { } image
        ? ($"The service took the firmware image: {Bytes(image.Bytes)}.", false)
        : ("The service answered, but it holds no firmware image for this GPU. " + WhatHoldsNow, true);

    /// <summary>What the service keeps after it refused an image: the one it had before, or none.</summary>
    internal static string ImageStays(FirmwareImageInfo? before) => before is null
        ? "The service still holds no firmware image for this GPU."
        : $"The service keeps the image it had: {Bytes(before.Bytes)}, SHA-256 beginning {ShortHash(before.Sha256)}.";

    /// <summary>
    /// The line after the service refused the image, in its own sentence with what stays; null
    /// for the refusals every call of the page words alike (administrator, older service, the
    /// service not installed, "come back later").
    /// </summary>
    internal static string? NotTaken(ServiceErrorException refusal, FirmwareImageInfo? before) => refusal switch
    {
        NotPermittedException or ServiceNotElevatedException or OlderServiceException => null,
        _ when MainViewModel.RetryAfter(refusal.Code) is not null => null,
        _ => "Not taken: " + Format.WithStop(refusal.Message) + " " + ImageStays(before),
    };
}
