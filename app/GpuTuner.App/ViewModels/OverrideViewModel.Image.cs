using System.IO;
using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

/// <summary>
/// The page's part about the firmware image: one button that gives the service an image, or
/// replaces the one it holds. The file is chosen through <see cref="FileChooser"/>, read once
/// and whole off the UI thread, refused before anything is sent when it cannot be read, is
/// empty or is longer than <see cref="Protocol.FirmwareImageMaxBytes"/>, and sent in pieces on
/// the one connection. The service checks that it is this GPU's; the page shows the state it
/// answers with, as every other answer's.
/// </summary>
public sealed partial class OverrideViewModel
{
    /// <summary>The image being sent: for which GPU, from which file, how much of it has gone.</summary>
    private (string Gpu, string Name, long Sent, long Total)? _imageSending;

    /// <summary>
    /// Asks the user for the firmware image file. The window gives WPF's open-file dialog;
    /// tests give their own. Without it nothing is chosen and nothing is sent.
    /// </summary>
    public IImageFileChooser? FileChooser { get; set; }

    /// <summary>
    /// Asks the user one question with two answers, go on or cancel, and returns true for go on.
    /// The window shows its question dialog with "Cancel" as the default; tests give their own.
    /// Without it an image the service holds is never replaced.
    /// </summary>
    public Func<BudgetQuestion, bool>? AskToGoOn { get; set; }

    /// <summary>True while there is a state to show the button in.</summary>
    public bool ShowImageButton => Shown is not null;

    public string ImageButtonText => Shown?.Image is null ? GiveImageLabel : ReplaceImageLabel;

    /// <summary>The button's name for assistive tools: its label without the dots.</summary>
    public string ImageButtonName => Shown?.Image is null ? GiveImageTitle : ReplaceImageTitle;

    /// <summary>True while an image may be given: as every other call that needs the <c>override</c> level.</summary>
    public bool CanGiveImage => CanChange;

    public string ImageNoteText => ImageNote;

    /// <summary>The line while an image is being sent for the selected GPU; empty otherwise.</summary>
    public string ImageProgressLine => _imageSending is { } sending && string.Equals(sending.Gpu, _gpu, StringComparison.Ordinal)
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
            if (AskToGoOn?.Invoke(ReplaceQuestion(before, FileName(path), image.Length)) != true)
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
                return TakenMessage(state);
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
