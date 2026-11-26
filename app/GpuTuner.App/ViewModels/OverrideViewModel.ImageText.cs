using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The words of the page's part about the firmware image: its button, the note beside it, the
/// question before an image is replaced, and what a file or a sending came to. The meaning is
/// the contract's ("The map", "Sending an image") and the command line's (ceiling/image.rs).
/// </summary>
public sealed partial class OverrideViewModel
{
    internal const string GiveImageLabel = "Give a firmware image...";

    internal const string ReplaceImageLabel = "Replace the firmware image...";

    /// <summary>The title of the file chooser and of the question, without the dots.</summary>
    internal const string GiveImageTitle = "Give a firmware image";

    internal const string ReplaceImageTitle = "Replace the firmware image";

    internal const string ReplaceLabel = "Replace";

    internal const string ImageNote =
        "A firmware image file is a copy of the GPU's own firmware, in which its factory limits " +
        "are written; GPUTuner does not read it out of the GPU, so you provide the file, and it " +
        "has to be this GPU's, of the firmware version the driver reports.";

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

    /// <summary>The question before an image the service holds is replaced, in the state's own figures.</summary>
    internal static BudgetQuestion ReplaceQuestion(FirmwareImageInfo held, string name, long bytes) => new(
        ReplaceImageTitle,
        $"The service keeps a firmware image for this GPU now: {Bytes(held.Bytes)}, SHA-256 beginning " +
        $"{ShortHash(held.Sha256)}, taken {Format.LocalTime(held.TakenAtUnixS)}.\n\n" +
        $"Replace it with {name}, {Bytes(bytes)}?\n\n" +
        "The service refuses a file that is not this GPU's firmware, and then keeps the image it has now.",
        ReplaceLabel);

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
