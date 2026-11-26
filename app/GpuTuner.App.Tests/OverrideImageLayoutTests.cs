using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;
using static GpuTuner.App.Tests.OverrideLayoutTests;

namespace GpuTuner.App.Tests;

/// <summary>
/// The part of the "Beyond factory limits" page that gives the service a firmware image, as
/// the window really builds it, laid out in memory at the window's smallest and usual sizes:
/// with no image, with one held, while one is sent, and after a refusal. No window or dialog
/// is opened, and nothing reaches the real service, the registry or any hardware.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class OverrideImageLayoutTests
{
    private const string Gpu = FakeOverride.Gpu;

    /// <summary>The texts of the factory values' card, from the image's line to the line before the map.</summary>
    private static List<string> ImagePart(List<string> texts, OverrideViewModel page)
    {
        var from = texts.IndexOf("Factory values");
        var to = texts.IndexOf("In the driver's settings now");
        return texts.Skip(from).Take(to - from).Where(t => t != page.FactoryHeading && !page.FactoryRows.Contains(t)).ToList();
    }

    [Fact]
    public async Task WithNoImageTheButtonAndItsNoteFit()
    {
        await using var session = await OverrideSession.StartAsync(
            s =>
            {
                s.Elevated = true;
                s.Fake.State(FakeOverride.NoMap(Gpu));
            },
            ui: WpfHost.Ui);
        var pages = await ShowAsync(session, tab: 1);

        var shots = await AtEverySize(session, pages, "image-none");

        AssertNothingClipped(shots);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                ["Factory values", OverrideViewModel.NoImage, OverrideViewModel.ImageNote, page.NoMapLine],
                ImagePart(shots[0].Texts, page));
        });
        Assert.Contains(("Give a firmware image...", true), shots[0].Buttons);
    }

    [Fact]
    public async Task WithAnImageHeldAndAfterItWasReplacedTheButtonTheNoteAndTheLineFit()
    {
        using var files = new TempFiles();
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true, ui: WpfHost.Ui);
        var pages = await ShowAsync(session, tab: 1);

        var shots = await AtEverySize(session, pages, "image-held");
        AssertNothingClipped(shots);
        Assert.Contains(("Replace the firmware image...", true), shots[0].Buttons);
        Assert.Contains(OverrideViewModel.ImageNote, shots[0].Texts);

        session.ChosenFile = files.Write("replacement-image-with-a-long-name-for-this-gpu.rom", 900000);
        await session.Press(p => p.GiveImageAsync());
        shots = await AtEverySize(session, pages, "image-taken");
        AssertNothingClipped(shots);
        await session.Ui.Run(() =>
        {
            var page = session.Page;
            Assert.Equal(
                ["Factory values", page.ImageLine, OverrideViewModel.ImageNote,
                    "The service took the firmware image: 900000 bytes."],
                ImagePart(shots[0].Texts, page));
            Assert.True(page.HasMap);
            Assert.False(page.HasUnconfirmed);
        });
        Assert.Equal(shots[0].Texts, shots[1].Texts);
    }

    [Fact]
    public async Task WhileTheImageIsSentTheLineFitsAndEveryActionIsBusy()
    {
        using var files = new TempFiles();
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true, ui: WpfHost.Ui);
        session.ChosenFile = files.Write("firmware-image-for-this-laptop-gpu.rom", Protocol.FirmwareImageMaxBytes);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        session.Fake.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() == Methods.PutFirmwareImage
                && request["params"]!["offset"]!.GetValue<long>() == 3 * Protocol.FirmwarePieceMaxBytes)
            {
                await release.Task;
            }

            return null;
        };
        var pages = await ShowAsync(session, tab: 1);

        var pressing = session.Ui.RunAsync(() => session.Page.GiveImageAsync());
        try
        {
            await session.Ui.Until(
                () => session.Page.ImageProgressLine.Contains(" 786432 of", StringComparison.Ordinal),
                "three pieces are sent");
            var shots = await AtEverySize(session, pages, "image-sending");

            AssertNothingClipped(shots);
            Assert.Contains(
                "Sending firmware-image-for-this-laptop-gpu.rom to the service: 786432 of 2097152 bytes sent.",
                shots[0].Texts);
            Assert.Contains(("Replace the firmware image...", false), shots[0].Buttons);
            Assert.Contains(("Read again", false), shots[0].Buttons);
            Assert.Contains(("Run the proof...", false), shots[0].Buttons);
            Assert.Contains(("Remove the other program's values...", false), shots[0].Buttons);
        }
        finally
        {
            release.TrySetResult();
            await pressing.WaitAsync(TimeSpan.FromSeconds(15));
        }
    }

    [Fact]
    public async Task AfterARefusalTheServicesSentenceAndWhatStaysFit()
    {
        using var files = new TempFiles();
        await using var session = await OverrideSession.StartAsync(s => s.Elevated = true, ui: WpfHost.Ui);
        session.ChosenFile = files.Write("another-gpus-firmware-image.bin", 600000);
        session.Fake.Respond = OverridePageTests.Answer(
            Methods.PutFirmwareImage,
            _ => FakeOverride.Refusal(
                "invalid_params",
                "the firmware image is not this GPU's: it holds the device id 2820 and the firmware version " +
                "95.06.1F.00.11, and this GPU is 2860 with the firmware version 95.06.25.00.4A that the driver reports"));
        await session.Press(p => p.GiveImageAsync());
        var pages = await ShowAsync(session, tab: 1);

        var shots = await AtEverySize(session, pages, "image-refused");

        AssertNothingClipped(shots);
        var message = await session.Read(p => p.ImageMessage);
        Assert.StartsWith("Not taken: the firmware image is not this GPU's", message);
        Assert.EndsWith("The service keeps the image it had: 262148 bytes, SHA-256 beginning 5f2c1d0e9a8b.", message);
        Assert.Contains(message, shots[0].Texts);
        Assert.Contains(("Replace the firmware image...", true), shots[0].Buttons);
        Assert.Equal(shots[0].Texts, shots[1].Texts);
    }

    [Fact]
    public async Task TheReplaceQuestionFitsItsDialogAndCancelIsTheDefault()
    {
        await WpfHost.Ui.RunAsync(async () =>
        {
            var held = new FirmwareImageInfo(new string('a', 64), 2097152, true, 1762790400);
            var question = OverrideViewModel.ReplaceQuestion(held, "firmware-image-for-this-laptop-gpu-newer.rom", 2097152);
            var view = new BudgetQuestionView { DataContext = question };
            var root = new Border
            {
                Child = view,
                Width = 624,
                Background = (System.Windows.Media.Brush)Application.Current.FindResource("WindowBrush"),
                UseLayoutRounding = true,
            };
            System.Windows.Documents.TextElement.SetFontFamily(root, new System.Windows.Media.FontFamily("Segoe UI"));
            System.Windows.Documents.TextElement.SetFontSize(root, 13);
            root.Measure(new Size(624, double.PositiveInfinity));
            root.Arrange(new Rect(root.DesiredSize));
            root.UpdateLayout();
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            root.UpdateLayout();

            var scroller = (ScrollViewer)view.FindName("TextScroller");
            Assert.Equal(question.Text, ((TextBlock)view.FindName("QuestionText")).Text);
            Assert.True(scroller.ExtentHeight <= scroller.ViewportHeight + 0.5);
            var go = (Button)view.FindName("GoButton");
            var cancel = (Button)view.FindName("CancelButton");
            Assert.Equal("Replace", go.Content);
            Assert.Equal("Cancel", cancel.Content);
            Assert.True(cancel.IsDefault && cancel.IsCancel);
            Assert.False(go.IsDefault);
            foreach (var button in new[] { go, cancel })
            {
                Assert.True(button.ActualWidth > 0 && button.ActualHeight > 0);
                Assert.Null(System.Windows.Controls.Primitives.LayoutInformation.GetLayoutClip(button));
            }

            if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
            {
                System.IO.Directory.CreateDirectory(folder);
                var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
                    (int)Math.Ceiling(root.ActualWidth), (int)Math.Ceiling(root.ActualHeight), 96, 96,
                    System.Windows.Media.PixelFormats.Pbgra32);
                bitmap.Render(root);
                var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
                encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
                using var file = System.IO.File.Create(System.IO.Path.Combine(folder, "override-image-replace-question.png"));
                encoder.Save(file);
            }
        });
    }
}
