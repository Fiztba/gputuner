using System.IO;
using System.Xml.Linq;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>Where the Tuning card puts the profiles and what each part of the section is bound to.</summary>
public sealed class ProfilePanelTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
    private static readonly XNamespace X = "http://schemas.microsoft.com/winfx/2006/xaml";

    private static XElement Panel() => XDocument
        .Load(Path.Combine(FakeService.RepositoryFolder("app"), "GpuTuner.App", "DashboardView.xaml"))
        .Descendants(Wpf + "Border")
        .Single(b => (string?)b.Attribute(X + "Name") == "ProfilesPanel");

    private static XElement Row() => Panel().Descendants(Wpf + "DataTemplate").Single().Elements().Single();

    private static string? Attr(XElement element, string name) => (string?)element.Attribute(name);

    private static XElement Trigger(XElement element, string flag)
    {
        var trigger = element.Descendants(Wpf + "DataTrigger").Single();
        Assert.Equal($"{{Binding {flag}}}", Attr(trigger, "Binding"));
        return trigger;
    }

    private static void AssertTurnsCaution(XElement element, string flag) => Assert.Contains(
        Trigger(element, flag).Elements(Wpf + "Setter"),
        s => Attr(s, "Property") == "Foreground" && Attr(s, "Value") == "{StaticResource CautionBrush}");

    [Fact]
    public void TheSectionIsTheLastPartOfTheTuningCardAndShowsItsPartsInOrder()
    {
        var panel = Panel();
        // Inside the Tuning card, after everything about the temperature limit.
        var card = panel.Parent!.Parent!;
        Assert.Equal("{Binding TuningCard}", Attr(card, "DataContext"));
        Assert.Same(panel, panel.Parent!.Elements().Last());
        Assert.Contains("ShowProfiles", Attr(panel, "Visibility"));

        var parts = panel.Element(Wpf + "StackPanel")!.Elements()
            .Select(e => (Kind: e.Name.LocalName, Text: Attr(e, "Text") ?? Attr(e, "ItemsSource") ?? "", Element: e))
            .ToList();
        Assert.Equal(
            [
                "TextBlock|Profiles",
                "TextBlock|{Binding ProfilesNote}",
                "ItemsControl|{Binding Profiles}",
                "WrapPanel|",                             // Save as profile
                "TextBlock|{Binding SaveProfileNote}",    // why Save is off: nothing to store
                "TextBlock|{Binding ProfileMessage}",
                "TextBlock|{Binding AtStartNoteText}",
                "TextBlock|{Binding RaisedAtStartNoteText}",   // a profile above the factory maximum
            ],
            parts.Select(p => p.Kind + "|" + p.Text));

        // Every sentence may wrap rather than be cut off, and one with nothing to say takes no room.
        Assert.All(
            parts.Where(p => p.Kind == "TextBlock" && p.Text.StartsWith("{Binding", StringComparison.Ordinal)),
            p => Assert.Equal("Wrap", Attr(p.Element, "TextWrapping")));
        Assert.Contains("HasProfilesNote", Attr(parts[1].Element, "Visibility"));
        Assert.Contains("ShowProfileSave", Attr(parts[3].Element, "Visibility"));
        // Why Save is off is said muted, as the other reasons of the card are, only while it is.
        Assert.Contains("HasSaveProfileNote", Attr(parts[4].Element, "Visibility"));
        Assert.Equal("{StaticResource MutedTextBrush}", Attr(parts[4].Element, "Foreground"));
        Assert.Contains("HasProfileMessage", Attr(parts[5].Element, "Visibility"));
        // The rule for the box is said once, muted, and only while there is a box to tick.
        Assert.Contains("HasProfiles", Attr(parts[6].Element, "Visibility"));
        Assert.Equal("{StaticResource MutedTextBrush}", Attr(parts[6].Element, "Foreground"));
        // The rule for a profile above the factory maximum only where one is listed.
        Assert.Contains("HasRaisedProfile", Attr(parts[7].Element, "Visibility"));
        Assert.Equal("{StaticResource MutedTextBrush}", Attr(parts[7].Element, "Foreground"));

        // The note and the result line turn to the caution colour when they report a problem.
        AssertTurnsCaution(parts[1].Element, "ProfilesNoteIsCaution");
        AssertTurnsCaution(parts[5].Element, "ProfileMessageIsError");
    }

    [Fact]
    public void EachRowShowsTheNameTheMarkWhatItSetsAndItsState()
    {
        var texts = Row().Descendants(Wpf + "TextBlock").ToList();

        Assert.Equal(
            [
                "{Binding Name}", "Applied now", "{Binding ValuesText}", "{Binding StateText}",
                // A profile above the factory maximum: why it needs the window run as
                // administrator, and what came of the way up.
                "{Binding ElevationText}",
                "{Binding DataContext.RestartMessage, RelativeSource={RelativeSource AncestorType=ItemsControl}}",
            ],
            texts.Select(t => Attr(t, "Text")));
        Assert.Contains("NeedsElevation", Attr(texts[4].Parent!, "Visibility"));
        Assert.Equal("Wrap", Attr(texts[4], "TextWrapping"));
        // The mark shows only on the profile that is applied now.
        Assert.Contains("IsApplied", Attr(texts[1], "Visibility"));
        Assert.Equal("{StaticResource AccentBrush}", Attr(texts[1], "Foreground"));
        // A long name, and the service's sentence about a failed profile, wrap.
        Assert.All(new[] { texts[0], texts[2], texts[3] }, t => Assert.Equal("Wrap", Attr(t, "TextWrapping")));
        // Failed and suspect are in the caution colour.
        AssertTurnsCaution(texts[3], "StateIsCaution");
    }

    [Fact]
    public void EachRowHasApplyKeepAndDeleteEachBoundToItsOwnSwitch()
    {
        var buttons = Row().Descendants(Wpf + "Button").ToList();

        Assert.Equal(
            [
                "Apply|OnApplyProfile|{Binding CanApply}|{Binding ApplyLabel}",
                "Keep|OnKeepProfile|{Binding CanKeep}|{Binding KeepLabel}",
                "Delete|OnDeleteProfile|{Binding CanDelete}|{Binding DeleteLabel}",
                "{x:Static local:Elevation.RestartLabel}|OnRestartElevated||",
            ],
            buttons.Select(b =>
                $"{Attr(b, "Content")}|{Attr(b, "Click")}|{Attr(b, "IsEnabled")}|{Attr(b, "AutomationProperties.Name")}"));
        // None is a default button: Enter must not apply or delete anything.
        Assert.DoesNotContain(Panel().Descendants(Wpf + "Button"), b => Attr(b, "IsDefault") == "True");
        // The buttons keep their place at the right; the name wraps in what is left.
        var strip = buttons[0].Parent!;
        Assert.Equal("Right", Attr(strip, "DockPanel.Dock"));
        Assert.Equal("DockPanel", strip.Parent!.Name.LocalName);
    }

    [Fact]
    public void TheBoxShowsWhatIsStoredAndAsksOnAClick()
    {
        var box = Row().Descendants(Wpf + "CheckBox").Single();

        Assert.Equal("Apply when Windows starts", Attr(box, "Content"));
        // One way: the box never writes to the profile. A click asks the service instead.
        Assert.Equal("{Binding ApplyAtStart, Mode=OneWay}", Attr(box, "IsChecked"));
        Assert.Equal("OnProfileAtStart", Attr(box, "Click"));
        Assert.Equal("{Binding CanSetAtStart}", Attr(box, "IsEnabled"));
        Assert.Equal("{Binding AtStartLabel}", Attr(box, "AutomationProperties.Name"));
    }

    [Fact]
    public void SaveAsProfileHasANameBoxAndAButton()
    {
        var save = Panel().Element(Wpf + "StackPanel")!.Elements(Wpf + "WrapPanel").Single();
        var box = save.Elements(Wpf + "TextBox").Single();
        var button = save.Elements(Wpf + "Button").Single();

        Assert.Equal("Save these limits as a profile named", Attr(save.Elements(Wpf + "TextBlock").Single(), "Text"));
        Assert.Equal("{Binding ProfileName, UpdateSourceTrigger=PropertyChanged}", Attr(box, "Text"));
        // Following what may be named, not every moment a call runs: typing is not interrupted.
        Assert.Equal("{Binding CanNameProfile}", Attr(box, "IsEnabled"));
        Assert.Equal("Profile name", Attr(box, "AutomationProperties.Name"));
        // The window does not judge a name: one that is too long for the service (64
        // characters) must still fit the box, so that the service's own sentence is shown.
        Assert.True(int.Parse(Attr(box, "MaxLength")!) >= 128);
        Assert.Equal("Save as profile|OnSaveProfile|{Binding CanSaveProfile}",
            $"{Attr(button, "Content")}|{Attr(button, "Click")}|{Attr(button, "IsEnabled")}");
    }
}
