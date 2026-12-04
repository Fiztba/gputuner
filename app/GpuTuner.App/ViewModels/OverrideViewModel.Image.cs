using System.IO;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The override's part about the firmware image. The service reads it from the driver itself
/// (<c>read_firmware_image</c>) only as the first step of a raise the user asked for with Apply
/// on the Limits page, while no map is held and the state says the read is possible
/// (OverrideViewModel.Raise.cs); never on its own, at a refresh or at an event, so that a
/// sleeping GPU is not woken by a look at the page (the contract's "The service reads the
/// firmware image itself", rules 1 and 8). The fallback is one button that gives the service an
/// image file, or replaces the one it holds: under the Limits page's Details, and in the bar on
/// its main level only while no map is held and the read is not possible, or a read has just
/// been refused or failed. The file is chosen through
/// <see cref="FileChooser"/>, read once and whole off the UI thread, refused before anything is
/// sent when it cannot be read, is empty or is longer than <see cref="Protocol.FirmwareImageMaxBytes"/>,
/// and sent in pieces on the one connection. The service checks that it is this GPU's; the page
/// shows the state it answers with, as every other answer's.
/// </summary>
public sealed partial class OverrideViewModel
{
    /// <summary>The image being sent: for which GPU, from which file, how much of it has gone.</summary>
    private (string Gpu, string Name, long Sent, long Total)? _imageSending;

    /// <summary>The GPU whose image the service is reading from the driver now; null when none is.</summary>
    private string? _imageReading;

    /// <summary>The GPU for which the latest read was refused or failed; null when none was.</summary>
    private string? _readFailed;

    /// <summary>True once the service answered that it does not know <c>read_firmware_image</c>: then it is never possible.</summary>
    private bool _readUnknown;

    /// <summary>Whether the service may be asked for the read now: a missing <c>image_read</c> means it may not.</summary>
    private bool ReadPossible(OverrideState state) => !_readUnknown && state.ImageReadPossible;

    /// <summary>
    /// True while the picker belongs on the main level: no map is held, and the read is not
    /// possible or has just been refused or failed for the GPU shown.
    /// </summary>
    public bool ShowPickerAtMain => Shown is { Map: null } state
        && (!ReadPossible(state) || string.Equals(_readFailed, _gpu, StringComparison.Ordinal));

    /// <summary>
    /// True while no image is held and the service will read one when a limit is first raised:
    /// the image's line says so, and the sentences about a missing map would only repeat it.
    /// </summary>
    public bool ReadAwaits => Shown is { Image: null, Map: null } && !ShowPickerAtMain;

    /// <summary>The line that says why there is no map: not while the read still awaits the user.</summary>
    public bool ShowNoMapLine => HasNoMap && !ReadAwaits;

    /// <summary>True while there is a state and the picker is not on the main level: it is under Details then.</summary>
    public bool ShowPickerInDetails => Shown is not null && !ShowPickerAtMain;

    /// <summary>The held image's hash, when it was taken and where it is kept, for Details; empty without an image.</summary>
    public string ImageDetailsLine => Shown?.Image is { } image ? ImageDetails(image) : string.Empty;

    public bool HasImageDetails => ImageDetailsLine.Length > 0;

    /// <summary>True while the Details part about the image has something to hold.</summary>
    public bool HasImageDetailsPart => HasImageDetails || ShowPickerInDetails;

    /// <summary>
    /// Asks the user for the firmware image file. The window gives WPF's open-file dialog;
    /// tests give their own. Without it nothing is chosen and nothing is sent.
    /// </summary>
    public IImageFileChooser? FileChooser { get; set; }

    /// <summary>True while there is a state to show the button in.</summary>
    public bool ShowImageButton => Shown is not null;

    public string ImageButtonText => Shown?.Image is null ? GiveImageLabel : ReplaceImageLabel;

    /// <summary>The button's name for assistive tools: its label without the dots.</summary>
    public string ImageButtonName => Shown?.Image is null ? GiveImageTitle : ReplaceImageTitle;

    /// <summary>True while an image may be given: as every other call that needs the <c>override</c> level.</summary>
    public bool CanGiveImage => CanChange;

    public string ImageNoteText => ImageNote;

    /// <summary>The line while the selected GPU's image is being read from the driver or sent; empty otherwise.</summary>
    public string ImageProgressLine =>
        _imageReading is { } reading && string.Equals(reading, _gpu, StringComparison.Ordinal) ? ReadingImage
        : _imageSending is { } sending && string.Equals(sending.Gpu, _gpu, StringComparison.Ordinal)
            ? SendingText(sending.Name, sending.Sent, sending.Total)
            : string.Empty;

    public bool HasImageProgress => ImageProgressLine.Length > 0;

    public string ImageMessage => _imageMessage.Text;

    public bool ImageMessageIsError => _imageMessage.IsError;

    public bool HasImageMessage => _imageMessage.Text.Length > 0;

    /// <summary>
    /// "Give a firmware image..." or "Replace the firmware image...": the file chooser, the
    /// file read whole, the question when an image is held, then the image sent in pieces and
    /// the state read again. Declining or choosing no file sends nothing. Never throws.
    /// </summary>
    public Task GiveImageAsync()
    {
        var run = GiveImageFlowAsync();
        Busy = run;
        return run;
    }

    private async Task GiveImageFlowAsync()
    {
        if (!CanGiveImage || _client is not { } client || _gpu is not { } gpu || Shown is not { } shown) return;
        string? path;
        try
        {
            path = FileChooser?.ChooseFile(shown.Image is null ? GiveImageTitle : ReplaceImageTitle);
        }
        // Deliberately broad: the handler of a button must not be handed an exception.
        catch (Exception)
        {
            Report(Part.Image, ChooserFailed, isError: true);
            Render();
            return;
        }

        if (string.IsNullOrEmpty(path)) return;

        // Off the UI thread; meanwhile the page is busy as during every call.
        (byte[]? Bytes, string? Problem) loaded;
        _calling = true;
        Render();
        try
        {
            loaded = await Task.Run(() => LoadImage(path));
        }
        finally
        {
            _calling = false;
            Render();
        }

        // Another GPU, or another session, has taken the page over meanwhile.
        if (!ReferenceEquals(_client, client) || !string.Equals(_gpu, gpu, StringComparison.Ordinal)) return;
        if (loaded.Problem is { } problem || loaded.Bytes is not { } image)
        {
            Report(Part.Image, loaded.Problem ?? UnreadableFile(FileName(path), "Windows could not read it"), isError: true);
            Render();
            return;
        }

        var before = Shown?.Image;
        if (before is not null)
        {
            if (Put(ReplaceQuestion(before, FileName(path), image.Length)) != Answer.Go)
            {
                Report(Part.Image, ReplaceDeclined, isError: false);
                Render();
                return;
            }

            // The question may have stood open for a while.
            if (!CanGiveImage || !ReferenceEquals(_client, client) || !string.Equals(_gpu, gpu, StringComparison.Ordinal))
            {
                return;
            }
        }

        await Start(client, gpu, ImageCall(gpu, FileName(path), image, before));
    }

    /// <summary>put_firmware_image, piece by piece, with the bytes sent shown as they go.</summary>
    private PageCall ImageCall(string gpu, string name, byte[] image, FirmwareImageInfo? before) => new(
        Methods.PutFirmwareImage, Part.Image, "Not taken. ", "the firmware image was taken", Writes: true,
        async (service, ct) =>
        {
            _imageSending = (gpu, name, 0, image.Length);
            Render();
            try
            {
                // Created here, on the UI thread: each report is posted back to it.
                var progress = new Progress<long>(sent =>
                {
                    if (_imageSending is not { } now || !string.Equals(now.Gpu, gpu, StringComparison.Ordinal)) return;
                    _imageSending = now with { Sent = sent };
                    Render();
                });
                var state = await service.SendFirmwareImageAsync(gpu, image, progress, ct);
                if (state is null || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal)) return (UnreadableResult, true);
                if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
                var taken = TakenMessage(state);
                if (!taken.Failed && string.Equals(_readFailed, gpu, StringComparison.Ordinal)) _readFailed = null;
                return taken;
            }
            finally
            {
                _imageSending = null;
                Render();
            }
        })
    {
        OnRefusal = (_, refusal) => Task.FromResult(NotTaken(refusal, before)),
    };

    /// <summary>read_firmware_image, with its line while it runs; an answered read says nothing more.</summary>
    private PageCall ReadImageCall(string gpu) => new(
        Methods.ReadFirmwareImage, Part.Image, "Not read. ", "the firmware image was read", Writes: true,
        async (service, ct) =>
        {
            _imageReading = gpu;
            Render();
            try
            {
                var state = (await service.ReadFirmwareImageAsync(gpu, ct)).State;
                if (state is null || !string.Equals(state.Gpu, gpu, StringComparison.Ordinal))
                {
                    _readFailed = gpu;
                    return (UnreadableResult, true);
                }

                if (ReferenceEquals(_client, service)) Store(gpu, state, _epoch);
                if (string.Equals(_readFailed, gpu, StringComparison.Ordinal)) _readFailed = null;
                return (string.Empty, false);
            }
            finally
            {
                _imageReading = null;
                Render();
            }
        })
    {
        OnRefusal = (service, refusal) =>
        {
            if (ReferenceEquals(_client, service))
            {
                _readFailed = gpu;
                // A service that does not know the method cannot read: the picker is the way.
                if (refusal is OlderServiceException) _readUnknown = true;
            }

            return Task.FromResult(NotRead(refusal));
        },
    };

    /// <summary>The file's name as the page says it: without its folder, which may be long.</summary>
    internal static string FileName(string path)
    {
        var name = Path.GetFileName(path);
        return string.IsNullOrEmpty(name) ? path : name;
    }

    /// <summary>
    /// Reads the file at <paramref name="path"/> once and whole, never more than one byte beyond
    /// <see cref="Protocol.FirmwareImageMaxBytes"/>. Returns its bytes, or the sentence that
    /// says why it is refused: it cannot be read, it is empty, or it is too long.
    /// </summary>
    internal static (byte[]? Bytes, string? Problem) LoadImage(string path)
    {
        var name = FileName(path);
        try
        {
            using var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, 1, FileOptions.SequentialScan);
            var buffer = new byte[Protocol.FirmwareImageMaxBytes + 1];
            var filled = 0;
            while (filled < buffer.Length)
            {
                var read = file.Read(buffer, filled, buffer.Length - filled);
                if (read == 0) break;
                filled += read;
            }

            if (filled == 0) return (null, EmptyFile(name));
            if (filled > Protocol.FirmwareImageMaxBytes) return (null, TooLongFile(name));
            return (buffer[..filled], null);
        }
        catch (Exception ex) when (ex is FileNotFoundException or DirectoryNotFoundException)
        {
            return (null, UnreadableFile(name, "it is not there"));
        }
        catch (UnauthorizedAccessException)
        {
            return (null, UnreadableFile(name, "Windows refused access to it"));
        }
        catch (Exception ex) when (ex is IOException or ArgumentException or NotSupportedException)
        {
            return (null, UnreadableFile(name, "Windows could not read it"));
        }
    }
}
