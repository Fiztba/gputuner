using System.IO;
using System.Xml.Linq;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>The texts that tell the user how to get the service, and where the window shows them.</summary>
public sealed class PanelTextTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";

    /// <summary>The window's frame, where the states without a connection are.</summary>
    private static XDocument MainWindowXaml() => XDocument.Load(
        Path.Combine(FakeService.RepositoryFolder("app"), "GpuTuner.App", "PagesView.xaml"));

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
    public void TheEmptyStateShowsTitleInstructionCommandAndRetryAndKeepsTheRestInItsDetails()
    {
        var state = MainWindowXaml().Descendants()
            .Single(b => ((string?)b.Attribute("Visibility"))?.Contains("IsNotRunning") == true);
        var lines = state.Element(Wpf + "StackPanel")!.Elements()
            .Select(e => (Kind: e.Name.LocalName, Text: (string?)e.Attribute("Text") ?? (string?)e.Attribute("Header") ?? "", Element: e))
            .ToList();

        // The state's icon, its title, the instruction, the command beside its Copy button, how
        // often the window looks again, and the Details, closed.
        Assert.Equal(
            [
                "TextBlock|",
                "TextBlock|{Binding NotRunningTitleText}",
                "TextBlock|{Binding InstallInstructionText}",
                "DockPanel|",
                "TextBlock|{Binding RetryShort}",
                "Expander|Details",
            ],
            lines.Select(l => l.Kind + "|" + l.Text));
        var command = lines[3].Element.Element(Wpf + "TextBox")!;
        Assert.Equal("{Binding InstallCommandText, Mode=OneWay}", (string?)command.Attribute("Text"));
        // The command can be selected and copied but not edited; a button copies it whole.
        Assert.Equal("True", (string?)command.Attribute("IsReadOnly"));
        Assert.Equal("OnCopyCommand", (string?)lines[3].Element.Element(Wpf + "Button")!.Attribute("Click"));
        // The sentences of the service and for development are in the Details.
        Assert.Equal(
            ["{Binding NotRunningReason}", "{Binding DevelopmentNoteText}", "{Binding NoRightsNoteText}"],
            lines[5].Element.Descendants(Wpf + "TextBlock").Select(t => (string?)t.Attribute("Text")));
        // Every sentence may wrap rather than be cut off: the Body and Caption styles wrap.
        Assert.All(
            state.Descendants(Wpf + "TextBlock").Where(t => ((string?)t.Attribute("Text"))?.StartsWith("{Binding", StringComparison.Ordinal) == true),
            t => Assert.Contains((string?)t.Attribute("Style"), new[] { "{StaticResource Body}", "{StaticResource Caption}", "{StaticResource PageTitle}" }));
        Assert.Equal(MainViewModel.NotRunningTitle, new MainViewModel(action => action()).NotRunningTitleText);
        Assert.Equal("Checking again every 3 seconds.", new MainViewModel(action => action()).RetryShort);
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
        var waiting = MainWindowXaml().Descendants(Wpf + "StackPanel")
            .Single(t => ((string?)t.Attribute("Visibility"))?.Contains("IsWaiting") == true);
        var texts = waiting.Elements(Wpf + "TextBlock").Select(t => (string?)t.Attribute("Text")).ToList();

        Assert.Equal(["", "{Binding WaitingTitleText}", "{Binding WaitingReason}"], texts);
        Assert.Equal("{StaticResource Body}", (string?)waiting.Elements(Wpf + "TextBlock").Last().Attribute("Style"));
        Assert.DoesNotContain(
            waiting.Ancestors(),
            b => ((string?)b.Attribute("Visibility"))?.Contains("IsNotRunning") == true);
    }

    [Fact]
    public void ASaveTheServiceCannotStoreSaysItNeedsTheInstalledService()
    {
        Assert.Equal("Not saved: this needs the installed GPUTuner service.", PowerViewModel.ServiceNeedsAdministrator);
    }
}
