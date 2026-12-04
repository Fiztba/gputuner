using System.IO;
using System.Text.Json.Nodes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Files for one test, in a fresh folder under the system temp directory that is deleted with
/// them. Their bytes are made in memory; no firmware image is ever read from or written into
/// the repository.
/// </summary>
internal sealed class TempFiles : IDisposable
{
    public string Folder { get; } = Path.Combine(Path.GetTempPath(), "gputuner-image-tests-" + Guid.NewGuid().ToString("N"));

    public TempFiles() => Directory.CreateDirectory(Folder);

    /// <summary>Bytes that differ from one to the next, of the length given.</summary>
    public static byte[] Bytes(int length)
    {
        var bytes = new byte[length];
        for (var i = 0; i < length; i++) bytes[i] = (byte)(i * 13 + i / 1000);
        return bytes;
    }

    /// <summary>Writes a file of <paramref name="length"/> made-up bytes and returns its full path.</summary>
    public string Write(string name, int length)
    {
        var path = Path.Combine(Folder, name);
        File.WriteAllBytes(path, Bytes(length));
        return path;
    }

    /// <summary>A path in the folder where no file is.</summary>
    public string Missing(string name) => Path.Combine(Folder, name);

    public void Dispose()
    {
        try { Directory.Delete(Folder, recursive: true); }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }
}

/// <summary>
/// The "Beyond factory limits" page hands a firmware image to the fake service: the button and
/// its words, the file chooser (always the test's own), the file read and refused before
/// anything is sent, the question before an image is replaced, the pieces, the bytes sent
/// while they go, the state answered, and every refusal. Nothing here opens a dialog, reaches
/// the real service, the registry or any hardware.
/// </summary>
public sealed class OverrideImageTests
{
    private const string Gpu = FakeOverride.Gpu;

    private const string Held = "5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d";

    private static Task<OverrideSession> StartAsync(bool image, bool elevated = true) =>
        OverrideSession.StartAsync(s =>
        {
            s.Elevated = elevated;
            if (!image) s.Fake.State(FakeOverride.NoMap(Gpu));
        });

    private static List<JsonNode> Pieces(OverrideSession session) => session.Fake.Requests(Methods.PutFirmwareImage);

    [Fact]
    public async Task WithAnImageHeldTheQuestionComesFirstInTheStatesFiguresAndCancelSendsNothing()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: true);
        session.ChosenFile = files.Write("newer.bin", 600000);
        Assert.Equal("Replace the firmware image...", await session.Read(p => p.ImageButtonText));

        session.Answers.Enqueue(false);
        await session.Press(p => p.GiveImageAsync());

        var question = Assert.Single(session.GoOnQuestions);
        Assert.Equal("Replace the firmware image?", question.Title);
        Assert.Equal("Replace", question.GoLabel);
        Assert.Null(question.OtherLabel);
        Assert.Equal("Cancel", question.CancelLabel);
        Assert.False(question.IsCaution);
        Assert.Equal(
            [
                $"The service holds one for this GPU, taken {Format.LocalDate(1762790400)}.",
                "A file that is not this GPU's firmware is refused, and the held one stays.",
            ],
            question.Lines);
        Assert.Equal(
            "Held: 262148 bytes, SHA-256 5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d.\n\n" +
            "New: newer.bin, 600000 bytes.",
            question.Details);
        Assert.Empty(Pieces(session));
        Assert.Equal(
            "Nothing was sent: the service keeps the firmware image it has.", await session.Read(p => p.ImageMessage));
        Assert.False(await session.Read(p => p.ImageMessageIsError));

        // "Replace": three pieces, and the new image is the one shown.
        await session.Press(p => p.GiveImageAsync());
        Assert.Equal(2, session.GoOnQuestions.Count);
        Assert.Equal(["Replace the firmware image", "Replace the firmware image"], session.ChooserTitles);
        Assert.Equal([0L, 262144L, 524288L], Pieces(session).Select(p => p["params"]!["offset"]!.GetValue<long>()));
        Assert.Equal("The service took the firmware image: 600000 bytes.", await session.Read(p => p.ImageMessage));
        Assert.Equal("Firmware image: from a file, 600000 bytes.", await session.Read(p => p.ImageLine));
    }

    [Fact]
    public async Task AQuestionThatCannotBeShownOrThrowsIsACancelAndTheHeldImageStays()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: true);
        session.ChosenFile = files.Write("newer.bin", 600000);

        foreach (Func<Question, Answer>? ask in
                 new Func<Question, Answer>?[] { null, _ => throw new InvalidOperationException("no window to show it over") })
        {
            await session.Ui.Run(() => session.Page.Ask = ask);
            await session.Press(p => p.GiveImageAsync());

            Assert.Empty(Pieces(session));
            Assert.Equal(
                "Nothing was sent: the service keeps the firmware image it has.", await session.Read(p => p.ImageMessage));
            Assert.False(await session.Read(p => p.ImageMessageIsError));
        }
    }

    [Fact]
    public async Task AFileThatCannotBeReadIsEmptyOrIsTooLongIsSaidAndNothingIsSent()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: true);

        var cases = new (string Path, string Line)[]
        {
            (files.Missing("gone.rom"),
                "The file gone.rom could not be read, because it is not there, so nothing was sent."),
            (files.Write("empty.rom", 0),
                "The file empty.rom is empty, so it holds no firmware image, and nothing was sent."),
            (files.Write("huge.bin", Protocol.FirmwareImageMaxBytes + 1),
                "The file huge.bin is longer than a firmware image file may be, at most 2097152 bytes (2 MiB), " +
                "so nothing was sent."),
            (Path.Combine(files.Folder, "no-such-folder", "x.rom"),
                "The file x.rom could not be read, because it is not there, so nothing was sent."),
        };
        foreach (var (path, line) in cases)
        {
            session.ChosenFile = path;
            await session.Press(p => p.GiveImageAsync());
            Assert.Equal(line, await session.Read(p => p.ImageMessage));
            Assert.True(await session.Read(p => p.ImageMessageIsError));
        }

        Assert.Empty(Pieces(session));
        Assert.Empty(session.GoOnQuestions);
        Assert.Equal("Firmware image: from a file, 262148 bytes.", await session.Read(p => p.ImageLine));
    }

    [Fact]
    public void TheFileIsReadWholeUpToTheLargestImageAndNoFurther()
    {
        using var files = new TempFiles();
        var largest = OverrideViewModel.LoadImage(files.Write("largest.rom", Protocol.FirmwareImageMaxBytes));
        Assert.Null(largest.Problem);
        Assert.Equal(TempFiles.Bytes(Protocol.FirmwareImageMaxBytes), largest.Bytes);

        var one = OverrideViewModel.LoadImage(files.Write("one.rom", 1));
        Assert.Equal(TempFiles.Bytes(1), one.Bytes);

        var longer = OverrideViewModel.LoadImage(files.Write("longer.rom", 3 * Protocol.FirmwareImageMaxBytes));
        Assert.Null(longer.Bytes);
        Assert.StartsWith("The file longer.rom is longer than", longer.Problem);

        // A folder is not a file.
        var folder = OverrideViewModel.LoadImage(files.Folder);
        Assert.Null(folder.Bytes);
        Assert.EndsWith("could not be read, because Windows refused access to it, so nothing was sent.", folder.Problem);
    }

    [Fact]
    public async Task ChoosingNoFileSendsNothingAndSaysNothing()
    {
        await using var session = await StartAsync(image: false);
        session.ChosenFile = null;

        await session.Press(p => p.GiveImageAsync());

        Assert.Single(session.ChooserTitles);
        Assert.Empty(Pieces(session));
        Assert.False(await session.Read(p => p.HasImageMessage));
    }

    [Fact]
    public async Task ARefusalInTheMiddleIsShownInTheServicesSentenceWithTheImageThatStays()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: true);
        session.ChosenFile = files.Write("other.rom", 700000);
        const string Sentence = "the firmware image is for the device id 2820, and this GPU's is 2860";
        session.Fake.Respond = request => Task.FromResult<JsonNode?>(
            request["method"]!.GetValue<string>() == Methods.PutFirmwareImage
            && request["params"]!["offset"]!.GetValue<long>() > 0
                ? FakeOverride.Refusal("invalid_params", Sentence)
                : null);

        await session.Press(p => p.GiveImageAsync());

        // The second piece was refused: no third was sent.
        Assert.Equal([0L, 262144L], Pieces(session).Select(p => p["params"]!["offset"]!.GetValue<long>()));
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                "Not taken: the firmware image is for the device id 2820, and this GPU's is 2860. The service " +
                "keeps the image it had: 262148 bytes, SHA-256 beginning 5f2c1d0e9a8b.",
                page.ImageMessage);
            Assert.True(page.ImageMessageIsError);
            Assert.False(page.HasImageProgress);
            Assert.Contains(Held, page.ImageDetailsLine);
            Assert.True(page.CanGiveImage);
        });
        // The state was read again after the refusal.
        var asked = session.Fake.Asked();
        Assert.Equal(Methods.GetOverride, asked[asked.LastIndexOf(Methods.PutFirmwareImage) + 1]);
    }

    [Fact]
    public async Task ARefusalWithNoImageHeldSaysThatNoneStays()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: false);
        session.ChosenFile = files.Write("wrong.rom", 1000);
        session.Fake.Respond = OverridePageTests.Answer(
            Methods.PutFirmwareImage,
            _ => FakeOverride.Refusal("invalid_params", "the file holds no PC-compatible image for NVIDIA"));

        await session.Press(p => p.GiveImageAsync());

        Assert.Equal(
            "Not taken: the file holds no PC-compatible image for NVIDIA. The service still holds no firmware " +
            "image for this GPU.",
            await session.Read(p => p.ImageMessage));
        Assert.Equal("Give a firmware image...", await session.Read(p => p.ImageButtonText));
    }

    [Fact]
    public async Task ALostConnectionBeforeTheLastAnswerSaysThatWhetherItWasTakenIsNotKnown()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: true);
        session.Answers.Enqueue(true);
        session.ChosenFile = files.Write("gpu.rom", 1000);
        session.Fake.HangUpOnce.Add(Methods.PutFirmwareImage);

        await session.Press(p => p.GiveImageAsync());

        Assert.Equal(
            "The connection to the GPUTuner service was lost before it answered, so it is not known whether the " +
            "firmware image was taken. The window reads what holds when it reconnects.",
            await session.Read(p => p.ImageMessage));
        Assert.True(await session.Read(p => p.ImageMessageIsError));
    }

    [Fact]
    public async Task SelectingAnotherGpuClearsTheLineAboutTheImage()
    {
        using var files = new TempFiles();
        await using var session = await StartAsync(image: true);
        session.ChosenFile = files.Missing("gone.rom");
        await session.Press(p => p.GiveImageAsync());
        Assert.True(await session.Read(p => p.HasImageMessage));

        await session.Ui.Run(() => session.Window.SelectedGpu = session.Window.Gpus[1]);
        await session.Settled();
        Assert.False(await session.Read(p => p.HasImageMessage));
        Assert.Equal("Give a firmware image...", await session.Read(p => p.ImageButtonText));
    }
}
