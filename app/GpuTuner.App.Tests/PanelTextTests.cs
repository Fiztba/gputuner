using System.IO;
using System.Xml.Linq;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>The texts that tell the user how to get the service, and where the window shows them.</summary>
public sealed class PanelTextTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";

    private static XDocument MainWindowXaml() => XDocument.Load(
        Path.Combine(FakeService.RepositoryFolder("app"), "GpuTuner.App", "MainWindow.xaml"));

    [Fact]
    public void TheNotRunningPanelSaysToInstallTheService()
    {
        var window = new MainViewModel(action => action());

        Assert.Equal("Install it once from an administrator terminal with:", window.InstallInstructionText);
        Assert.Equal("gputuner service install", window.InstallCommandText);
        Assert.Equal(
            "For development you can instead run gputuner-service.exe --console.",
            window.DevelopmentNoteText);
        Assert.Equal("The GPUTuner service is not running.", window.NotRunningReason);
        Assert.True(window.IsNotRunning);
        Assert.False(window.IsWaiting);
    }

    [Fact]
    public void ThePanelShowsInstructionCommandAndDevelopmentNoteInThatOrder()
    {
        var panel = MainWindowXaml().Descendants(Wpf + "Border")
            .Single(b => ((string?)b.Attribute("Visibility"))?.Contains("IsNotRunning") == true);
        var lines = panel.Element(Wpf + "StackPanel")!.Elements()
            .Select(e => (Kind: e.Name.LocalName, Text: (string?)e.Attribute("Text") ?? "", Element: e))
            .ToList();

        Assert.Equal(
            [
                "TextBlock|The service is not running",
                "TextBlock|{Binding NotRunningReason}",
                "TextBlock|{Binding InstallInstructionText}",
                "TextBox|{Binding InstallCommandText, Mode=OneWay}",
                "TextBlock|{Binding DevelopmentNoteText}",
                "TextBlock|{Binding RetryNote}",
            ],
            lines.Select(l => l.Kind + "|" + l.Text));

        // The command can be selected and copied but not edited.
        Assert.Equal("True", (string?)lines[3].Element.Attribute("IsReadOnly"));
        // The development note is in the muted style and may wrap rather than be cut off.
        Assert.Equal("{StaticResource MutedTextBrush}", (string?)lines[4].Element.Attribute("Foreground"));
        Assert.All(
            lines.Where(l => l.Kind == "TextBlock" && l.Text.StartsWith("{Binding", StringComparison.Ordinal)),
            l => Assert.Equal("Wrap", (string?)l.Element.Attribute("TextWrapping")));
    }

    [Fact]
    public void TheOldAdviceToStartTheServiceByHandIsGone()
    {
        var xaml = MainWindowXaml().ToString();

        Assert.DoesNotContain("Start it from", xaml);
        Assert.DoesNotContain("StartCommandText", xaml);
        Assert.DoesNotContain("IsNotConnected", xaml);
    }

    [Fact]
    public void WaitingForTheServiceHasItsOwnPlaceApartFromTheNotRunningPanel()
    {
        var waiting = MainWindowXaml().Descendants(Wpf + "TextBlock")
            .Single(t => ((string?)t.Attribute("Visibility"))?.Contains("IsWaiting") == true);

        Assert.Equal("{Binding WaitingReason}", (string?)waiting.Attribute("Text"));
        Assert.Equal("Wrap", (string?)waiting.Attribute("TextWrapping"));
        Assert.DoesNotContain(
            waiting.Ancestors(Wpf + "Border"),
            b => ((string?)b.Attribute("Visibility"))?.Contains("IsNotRunning") == true);
    }

    [Fact]
    public void ASaveTheServiceCannotStoreSaysToInstallTheService()
    {
        Assert.Equal(
            "The adapter rating is stored for the whole machine. To save it, the GPUTuner service " +
            "has to be installed: run gputuner service install from an administrator terminal.",
            PowerViewModel.ServiceNeedsAdministrator);
    }
}
