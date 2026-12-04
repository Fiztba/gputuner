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
    public async Task TheReplaceQuestionFitsItsDialogAndCancelIsTheDefault()
    {
        // A long file name and the largest image: the name and the hash are only under More details.
        var held = new FirmwareImageInfo(new string('a', 64), 2097152, true, 1762790400);
        var question = OverrideViewModel.ReplaceQuestion(held, "firmware-image-for-this-laptop-gpu-newer.rom", 2097152);
        Assert.Equal(["Replace", "Cancel"], new[] { question.GoLabel!, question.CancelLabel });
        foreach (var open in new[] { false, true })
        {
            await WpfHost.Ui.RunAsync(() => QuestionLayout.AssertFits(
                question, open,
                Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? folder : null,
                "override-image-replace-question" + (open ? "-details" : string.Empty)));
        }
    }
}
