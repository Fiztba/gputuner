using System.IO;
using System.Xml.Linq;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// What the Limits page holds and what each of its parts is bound to (docs/ARCHITECTURE.md, "The
/// window's design (2026-12-02)", and the owner's items 4 to 6): the title with its state word, the
/// one line, the bars, one card of rows, Apply and Put back with the outcome line, the short
/// incident line, and the Details below.
/// </summary>
public sealed class TuningPanelTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
    private static readonly XNamespace X = "http://schemas.microsoft.com/winfx/2006/xaml";

    private static XDocument Page(string name) => XDocument.Load(
        Path.Combine(FakeService.RepositoryFolder("app"), "GpuTuner.App", name + ".xaml"));

    private static XDocument Limits() => Page("LimitsView");

    private static XElement Named(XDocument page, string name) =>
        page.Descendants().Single(e => (string?)e.Attribute(X + "Name") == name);

    private static XElement TuningCard() => Named(Limits(), "TuningPanel");

    private static string? Attr(XElement element, XName name) => (string?)element.Attribute(name);

    [Fact]
    public void ThePageIsBoundToTheTuningCardAndItsPartsAreInOrder()
    {
        var root = Named(Limits(), "PageRoot");
        Assert.Equal("{Binding TuningCard}", Attr(root, "DataContext"));
        var parts = root.Elements()
            .Select(e => e.Name.LocalName + "|" + (Attr(e, X + "Name") ?? Attr(e, "Text") ?? ""))
            .ToList();

        Assert.Equal(
            [
                "WrapPanel|Header",                  // the title and the state word
                "TextBlock|PageLine",                // where the applied values came from
                "TextBlock|RaisedLine",              // the maximums a raise holds, on trial or kept
                "TextBlock|WaitingLine",            // before anything is read
                "InfoBar|ProblemBar",                // not read, or the service is older
                "InfoBar|TrialBar",                  // a profile on trial, with Keep
                "TextBlock|KeepMessageLine",
                "Border|TuningPanel",                // the GPU's rows, the CPU's rows, Apply and Put back
                "TextBlock|IncidentShortLine",
                "StackPanel|CpuWarning",             // the processor stays limited: the plan was not put back
                "TextBlock|Details",
                "Expander|ProblemDetails",
                "Expander|AppliedDetails",
                "Expander|IncidentDetails",
                "Expander|ReadOnlyDetails",
                "Expander|FactoryDetails",
                "Expander|PowerDetails",
                "RaiseDetailsView|RaiseDetailsPanel", // the raise's five closed parts
            ],
            parts);
    }

    [Fact]
    public void TheTitleHasTheStateWordAndTheLineHasItsDateAsTheTip()
    {
        var header = Named(Limits(), "Header");
        Assert.Equal("Limits", Attr(header.Element(Wpf + "TextBlock")!, "Text"));
        var badge = Named(Limits(), "StateBadge");
        Assert.Equal("{Binding PageKind}", Attr(badge, "Kind"));
        Assert.Equal("{Binding PageWord}", Attr(badge, "Text"));
        var line = Named(Limits(), "PageLine");
        Assert.Equal("{Binding PageLine}", Attr(line, "Text"));
        Assert.Equal("{Binding PageLineTip}", Attr(line, "ToolTip"));
        var incident = Named(Limits(), "IncidentShortLine");
        Assert.Equal("{Binding IncidentShort}", Attr(incident, "Text"));
        Assert.Equal("{Binding IncidentTip}", Attr(incident, "ToolTip"));
    }

    [Fact]
    public void TheSliderIsBoundToTheRangeThePositionAndWhetherItMayMove()
    {
        // The temperature limit's slider; the other limits have theirs in the rows of LimitList.
        var slider = TuningCard().Descendants(Wpf + "Slider").Single(s => (string?)s.Attribute(X + "Name") == "TempLimitSlider");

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
        // The theme's slider, which shows by itself when it is off: no style of its own.
        Assert.Null(slider.Element(Wpf + "Slider.Style"));

        // The row: the name with what is applied under it, the value, and the slider. Its ends
        // are not written (the value would say the same number twice); the range is in Details.
        var row = Named(Limits(), "TempRow");
        Assert.Equal("{Binding TempIsMain, Converter={StaticResource BoolToVisibility}}", Attr(row, "Visibility"));
        Assert.Equal(
            ["GPU temperature limit", "{Binding TempCaption}", "{Binding SliderText}"],
            row.Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList());
        Assert.Contains("{Binding TempFactoryText, Mode=OneWay}", Named(Limits(), "FactoryDetails").ToString());
        Assert.Equal("{Binding TempTip}", Attr(Named(Limits(), "TempCaption"), "ToolTip"));
    }

    [Fact]
    public void ApplyPutBackAndKeepAreThePagesOnlyButtonsAndOneIsPrimaryAtATime()
    {
        var buttons = Limits().Descendants(Wpf + "Button")
            .Select(b => $"{Attr(b, "Content")}|{Attr(b, "Click")}|{Attr(b, "IsEnabled")}|{Attr(b, "Style")}|{Attr(b, "Visibility")}")
            .ToList();

        // No way up on the page: administrator rights are asked for in the sidebar's foot only.
        Assert.Equal(
            [
                "Keep|OnKeepTrial|{Binding CanKeepTrial}|{StaticResource PrimaryButton}|",
                "Apply|OnApplyTuning|{Binding CanApply}|{StaticResource PrimaryButton}|{Binding ApplyIsPrimary, Converter={StaticResource BoolToVisibility}}",
                "Apply|OnApplyTuning|{Binding CanApply}||{Binding HasTrial, Converter={StaticResource BoolToVisibility}}",
                "Put back|OnPutBackTuning|{Binding CanPutBack}||",
                // In the bar that says what stands in the way of a raise, when the image is what is missing.
                "{x:Static vm:OverrideViewModel.GiveImageLabel}|OnGiveImage|{Binding CanGiveImage}||{Binding ObstacleShowsImage, Converter={StaticResource BoolToVisibility}}",
            ],
            buttons);
        Assert.Contains(Named(Limits(), "ObstacleImageButton").Ancestors(), a => (string?)a.Attribute(X + "Name") == "ObstacleBar");
        // Keep lives in the trial bar, which shows only during a trial; then Apply is the plain one.
        Assert.Equal(
            "{Binding HasTrial, Converter={StaticResource BoolToVisibility}}",
            Attr(Named(Limits(), "TrialBar"), "Visibility"));
        // No button of the page is the window's default button: Enter must not apply anything.
        Assert.DoesNotContain(Limits().Descendants(Wpf + "Button"), b => Attr(b, "IsDefault") == "True");
        Assert.DoesNotContain("Elevation.RestartLabel", Limits().ToString());
        Assert.DoesNotContain("Read again", Limits().ToString());
    }

    [Fact]
    public void TheOutcomeLineTakesTheProblemLookAndTheRightsNoteSitsBesideTheButtons()
    {
        var outcome = Named(Limits(), "OutcomeLine");
        // The outcome of Apply or Put back, or the step a raise is at (TuningViewModel.Raise).
        Assert.Equal("{Binding OutcomeText}", Attr(outcome, "Text"));
        Assert.Equal("Wrap", Attr(outcome, "TextWrapping"));
        var trigger = outcome.Descendants(Wpf + "DataTrigger").Single();
        Assert.Equal("{Binding OutcomeIsError}", Attr(trigger, "Binding"));
        Assert.Contains(
            trigger.Elements(Wpf + "Setter"),
            s => Attr(s, "Property") == "Foreground" && Attr(s, "Value") == "{DynamicResource ProblemBrush}");

        var page = Limits();
        var rights = Named(page, "RightsLine");
        Assert.Same(Named(page, "ApplyButton").Parent, rights.Parent);
        Assert.Contains("HasRightsNote", Attr(rights, "Visibility"));
        Assert.Contains(rights.Descendants(Wpf + "TextBlock"), t => Attr(t, "Text") == "{Binding RightsNote}");
    }

    [Fact]
    public void TheDetailsHoldTheLongWordsTheInternalsAndThePowerPolicies()
    {
        var page = Limits();
        string? Text(string name) => Attr(Named(page, name), "Text");
        Assert.Equal("{Binding AppliedLine}", Text("AppliedLine"));
        Assert.Equal("{Binding IncidentLine}", Text("IncidentLine"));
        Assert.Equal("{Binding NotesText}", Text("NotesLine"));
        Assert.Equal("{Binding EstimateNote}", Text("EstimateLine"));
        foreach (var name in new[] { "AppliedLine", "IncidentLine", "NotesLine", "EstimateLine", "PowerLimitsPanel", "ReadOnlyList" })
        {
            Assert.Contains(Named(page, name).Ancestors(Wpf + "Expander"), _ => true);
        }

        // What is applied is in the rows: the applied line shows under Details only when it says
        // that what is applied is not known. What is left there is what Apply and Put back do.
        Assert.Equal("Apply and Put back", Attr(Named(page, "AppliedDetails"), "Header"));
        Assert.Equal(
            "{Binding AppliedLineIsCaution, Converter={StaticResource BoolToVisibility}}",
            Attr(Named(page, "AppliedLine"), "Visibility"));
        var applied = Named(page, "AppliedDetails").Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList();
        Assert.Equal(["{Binding AppliedLine}", "{Binding ApplyNoteText}", "{Binding Cpu.KeptLine}"], applied);

        // "Last incident" holds the GPU's and the processor's, and shows for either.
        var incident = Named(page, "IncidentDetails");
        Assert.Equal("{Binding HasIncidentDetails, Converter={StaticResource BoolToVisibility}}", Attr(incident, "Visibility"));
        Assert.Equal(
            ["{Binding IncidentLine}", "{Binding Cpu.IncidentLine}"],
            incident.Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList());

        Assert.Equal("Power limits", Attr(Named(page, "PowerDetails"), "Header"));
        Assert.Equal(
            "{Binding DataContext.PowerLimitsCard, RelativeSource={RelativeSource AncestorType=local:LimitsView}}",
            Attr(Named(page, "PowerLimitsPanel"), "DataContext"));
    }

    [Fact]
    public void TheOldTemperatureDisplayKeepsItsCpuLineInOverviewsDetailsAndItsGpuLineIsOnTheLimitsPage()
    {
        var overview = Page("OverviewView");
        var texts = overview.Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList();

        Assert.Contains("CPU temperature limit (read-only)", texts);
        Assert.Contains("CPU maximum temperature", texts);
        Assert.DoesNotContain("GPU maximum temperature", texts);
        Assert.DoesNotContain("Temperature limits (read-only)", texts);
        Assert.DoesNotContain("GpuTempLimit", overview.ToString());
        // The CPU line still says why there is no value; it is in a closed part.
        var run = overview.Descendants(Wpf + "Run").Single(r => Attr(r, "Text")?.Contains("needs the privileged module") == true);
        Assert.Contains(run.Ancestors(Wpf + "Expander"), e => Attr(e, "Header") == "Power and battery");
        Assert.Contains(TuningCard().Descendants(Wpf + "TextBlock"), t => Attr(t, "Text") == "GPU temperature limit");
    }
}
