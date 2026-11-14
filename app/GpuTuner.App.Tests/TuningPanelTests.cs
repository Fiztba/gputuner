using System.IO;
using System.Xml.Linq;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>Where the dashboard puts the Tuning card and what each of its parts is bound to.</summary>
public sealed class TuningPanelTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
    private static readonly XNamespace X = "http://schemas.microsoft.com/winfx/2006/xaml";

    private static XDocument Dashboard() => XDocument.Load(
        Path.Combine(FakeService.RepositoryFolder("app"), "GpuTuner.App", "DashboardView.xaml"));

    private static XElement TuningCard() => Dashboard().Descendants(Wpf + "Border")
        .Single(b => (string?)b.Attribute("DataContext") == "{Binding TuningCard}");

    private static string? Attr(XElement element, string name) => (string?)element.Attribute(name);

    [Fact]
    public void TheTuningCardSitsUnderThePowerCardAndAboveTheSelectedGpu()
    {
        var page = Dashboard().Descendants(Wpf + "ScrollViewer").Single().Element(Wpf + "StackPanel")!;
        var parts = page.Elements()
            .Select(e => e.Name.LocalName + "|" + (Attr(e, "DataContext") ?? ""))
            .ToList();

        Assert.Equal(
            [
                "StackPanel|",                          // the GPU selector
                "Border|{Binding PowerCard}",
                "Border|{Binding TuningCard}",
                "PowerLimitsView|{Binding PowerLimitsCard}",
                "StackPanel|{Binding SelectedGpu}",
            ],
            parts);
        Assert.Equal("Tuning", Attr(TuningCard().Descendants(Wpf + "TextBlock").First(), "Text"));
    }

    [Fact]
    public void TheSliderIsBoundToTheRangeThePositionAndWhetherItMayMove()
    {
        var slider = TuningCard().Descendants(Wpf + "Slider").Single();

        Assert.Equal("{Binding SliderMinimum, Mode=OneWay}", Attr(slider, "Minimum"));
        Assert.Equal("{Binding SliderMaximum, Mode=OneWay}", Attr(slider, "Maximum"));
        Assert.Equal("{Binding SliderDegrees, Mode=TwoWay}", Attr(slider, "Value"));
        Assert.Equal("{Binding CanMoveSlider}", Attr(slider, "IsEnabled"));
        // Whole steps only, by mouse and by keyboard.
        Assert.Equal("True", Attr(slider, "IsSnapToTickEnabled"));
        Assert.Equal("{Binding SliderStep, Mode=OneWay}", Attr(slider, "TickFrequency"));
        Assert.Equal("{Binding SliderStep, Mode=OneWay}", Attr(slider, "SmallChange"));
        Assert.Equal("{Binding SliderStep, Mode=OneWay}", Attr(slider, "LargeChange"));
        // The ends are set before the position, which the slider keeps between them.
        var order = slider.Attributes().Select(a => a.Name.LocalName).ToList();
        Assert.True(order.IndexOf("Minimum") < order.IndexOf("Value"));
        Assert.True(order.IndexOf("Maximum") < order.IndexOf("Value"));
        // A screen reader is told what the slider is.
        Assert.Equal("GPU temperature limit", Attr(slider, "AutomationProperties.Name"));

        // The value is shown as it moves, and the current and applied values sit beside it.
        var row = slider.Ancestors(Wpf + "WrapPanel").Single();
        var texts = row.Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList();
        Assert.Equal(
            [
                "GPU temperature limit", "{Binding MinimumText}", "{Binding MaximumText}",
                "{Binding SliderText}", "{Binding CurrentText}", "{Binding AppliedText}",
            ],
            texts);
        var applied = row.Descendants(Wpf + "TextBlock").Last();
        Assert.Contains("HasAppliedText", Attr(applied, "Visibility"));
    }

    [Fact]
    public void ApplyAndPutBackAreTheOnlyButtonsOfTheLimitAndEachIsBoundToItsOwnSwitch()
    {
        // The profile section below has buttons of its own (see ProfilePanelTests).
        var buttons = TuningCard().Descendants(Wpf + "Button")
            .Where(b => !b.Ancestors(Wpf + "Border").Any(a => (string?)a.Attribute(X + "Name") == "ProfilesPanel"))
            .Select(b => $"{Attr(b, "Content")}|{Attr(b, "Click")}|{Attr(b, "IsEnabled")}")
            .ToList();

        Assert.Equal(
            ["Apply|OnApplyTuning|{Binding CanApply}", "Put back|OnPutBackTuning|{Binding CanPutBack}"],
            buttons);
        // No button of the card is the window's default button: Enter must not apply anything.
        Assert.DoesNotContain(TuningCard().Descendants(Wpf + "Button"), b => Attr(b, "IsDefault") == "True");
    }

    [Fact]
    public void TheLinesOfTheCardAreInOrderMayWrapAndUseTheCautionColourForErrors()
    {
        var lines = TuningCard().Element(Wpf + "StackPanel")!.Elements()
            .Select(e => (Kind: e.Name.LocalName, Text: Attr(e, "Text") ?? "", Element: e))
            .ToList();

        Assert.Equal(
            [
                "TextBlock|Tuning",
                "TextBlock|{Binding StateNote}",
                "WrapPanel|",
                "TextBlock|{Binding ReduceOnlyNoteText}",
                "StackPanel|",                           // Apply and Put back
                "TextBlock|{Binding Message}",
                "TextBlock|{Binding AppliedLine}",
                "TextBlock|{Binding IncidentLine}",
                "Border|",                               // the profiles, under the temperature limit
            ],
            lines.Select(l => l.Kind + "|" + l.Text));

        // Every sentence may wrap rather than be cut off.
        Assert.All(
            lines.Where(l => l.Kind == "TextBlock" && l.Text.StartsWith("{Binding", StringComparison.Ordinal)),
            l => Assert.Equal("Wrap", Attr(l.Element, "TextWrapping")));
        // The line under the slider is muted.
        Assert.Equal("{StaticResource MutedTextBrush}", Attr(lines[3].Element, "Foreground"));

        // The result line and the note turn to the caution colour when they report a problem,
        // and so does the line about what is applied when the service does not know it.
        foreach (var (index, flag) in new[]
                 {
                     (5, "MessageIsError"), (1, "StateNoteIsCaution"), (6, "AppliedLineIsCaution"),
                 })
        {
            var trigger = lines[index].Element.Descendants(Wpf + "DataTrigger").Single();
            Assert.Equal($"{{Binding {flag}}}", Attr(trigger, "Binding"));
            Assert.Contains(
                trigger.Elements(Wpf + "Setter"),
                s => Attr(s, "Property") == "Foreground" && Attr(s, "Value") == "{StaticResource CautionBrush}");
        }

        // Lines with nothing to say take no room.
        foreach (var (index, flag) in new[] { (1, "HasStateNote"), (5, "HasMessage"), (6, "HasAppliedLine"), (7, "HasIncidentLine") })
        {
            Assert.Contains(flag, Attr(lines[index].Element, "Visibility"));
        }
    }

    [Fact]
    public void TheOldTemperatureDisplayKeepsItsCpuLineAndItsGpuLineIsOnTheTuningCard()
    {
        var xaml = Dashboard();
        var texts = xaml.Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList();

        Assert.Contains("CPU temperature limit (read-only)", texts);
        Assert.Contains("CPU maximum temperature", texts);
        Assert.DoesNotContain("GPU maximum temperature", texts);
        Assert.DoesNotContain("Temperature limits (read-only)", texts);
        Assert.DoesNotContain("GpuTempLimit", xaml.ToString());
        // The CPU line still says why there is no value.
        Assert.Contains(
            xaml.Descendants(Wpf + "Run"),
            r => Attr(r, "Text")?.Contains("needs the privileged module") == true);
        Assert.Equal("TuningPanel", (string?)TuningCard().Attribute(X + "Name"));
    }
}
