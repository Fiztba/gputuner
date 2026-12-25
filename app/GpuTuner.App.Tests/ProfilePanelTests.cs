using System.IO;
using System.Xml.Linq;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// What the Profiles page holds and what each part is bound to (docs/ARCHITECTURE.md, "The
/// window's design (2026-12-02)"): one list with Apply, Keep and Delete and a start-with-Windows
/// switch per profile, the save box, and each profile's values in full in Details.
/// </summary>
public sealed class ProfilePanelTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
    private static readonly XNamespace X = "http://schemas.microsoft.com/winfx/2006/xaml";

    private static XDocument Page() =>
        XDocument.Load(Path.Combine(FakeService.RepositoryFolder("app"), "GpuTuner.App", "ProfilesView.xaml"));

    private static XElement Named(string name) =>
        Page().Descendants().Single(e => (string?)e.Attribute(X + "Name") == name);

    private static XElement Panel() => Named("ProfilesPanel");

    /// <summary>The row of the list on the main level: the template of ProfileList.</summary>
    private static XElement Row() => Named("ProfileList").Descendants(Wpf + "DataTemplate").Single().Elements().Single();

    private static string? Attr(XElement element, XName name) => (string?)element.Attribute(name);

    [Fact]
    public void TheSectionIsBoundToTheTuningCardAndShowsItsPartsInOrder()
    {
        var root = Named("PageRoot");
        Assert.Equal("{Binding TuningCard}", Attr(root, "DataContext"));
        Assert.Equal(
            ["TextBlock|Profiles", "TextBlock|WaitingLine", "StackPanel|ProfilesPanel"],
            root.Elements().Select(e => e.Name.LocalName + "|" + (Attr(e, X + "Name") ?? Attr(e, "Text"))));
        Assert.Equal("{StaticResource PageTitle}", Attr(root.Elements().First(), "Style"));
        Assert.Contains("HasProfilesWaiting", Attr(Named("WaitingLine"), "Visibility"));
        Assert.Contains("ShowProfiles", Attr(Panel(), "Visibility"));

        Assert.Equal(
            [
                "InfoBar|ProblemBar", "StackPanel|EmptyState", "Border|ListCard", "TextBlock|ProfileOutcome",
                "StackPanel|SavePanel", "TrayPart|TrayCard", "TextBlock|Details", "Expander|ValuesDetails", "Expander|AtStartDetails",
            ],
            Panel().Elements().Select(e => e.Name.LocalName + "|" + (Attr(e, X + "Name") ?? Attr(e, "Text"))));
        Assert.Contains("ProfilesNoteIsProblem", Attr(Named("ProblemBar"), "Visibility"));
        Assert.Contains("ShowsNoProfiles", Attr(Named("EmptyState"), "Visibility"));
        Assert.Contains("HasProfiles", Attr(Named("ListCard"), "Visibility"));
        Assert.Contains("ShowProfileSave", Attr(Named("SavePanel"), "Visibility"));

        // The result line takes the problem look when it reports a problem.
        var trigger = Named("ProfileOutcome").Descendants(Wpf + "DataTrigger").Single();
        Assert.Equal("{Binding ProfileMessageIsError}", Attr(trigger, "Binding"));
        Assert.Contains(
            trigger.Elements(Wpf + "Setter"),
            s => Attr(s, "Property") == "Foreground" && Attr(s, "Value") == "{DynamicResource ProblemBrush}");
    }

    [Fact]
    public void EachRowShowsTheNameTheStateWordWhatItSetsInShortAndTheRightsInAFewWords()
    {
        var texts = Row().Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")).ToList();

        Assert.Equal(
            [
                "{Binding Name}", "{Binding ShortValues}",
                "{x:Static ui:StateGlyphs.Attention}", "{Binding RightsNote}",
                "{x:Static ui:StateGlyphs.Attention}", "{Binding TestNote}",
            ],
            texts);
        var badge = Row().Descendants().Single(e => e.Name.LocalName == "StateBadge");
        Assert.Equal("{Binding Badge}", Attr(badge, "Text"));
        Assert.Equal("{Binding BadgeKind}", Attr(badge, "Kind"));
        Assert.Contains("HasBadge", Attr(badge, "Visibility"));
        // The long words are in Details, not in the row.
        Assert.DoesNotContain("ValuesText", Row().ToString());
        Assert.DoesNotContain("StateText", Row().ToString());
        Assert.DoesNotContain("ElevationText", Row().ToString());
    }

    [Fact]
    public void EachRowHasItsButtonsEachBoundToItsOwnSwitchAndNoWayUp()
    {
        var buttons = Row().Descendants(Wpf + "Button").ToList();

        Assert.Equal(
            [
                "{x:Static vm:TuningViewModel.LowerText}|OnLowerProfile|{Binding CanLower}|{Binding LowerLabel}|",
                "Keep|OnKeepProfile|{Binding CanKeep}|{Binding KeepLabel}|{StaticResource PrimaryButton}",
                "Apply|OnApplyProfile|{Binding CanApply}|{Binding ApplyLabel}|",
                "Delete|OnDeleteProfile|{Binding CanDelete}|{Binding DeleteLabel}|",
            ],
            buttons.Select(b =>
                $"{Attr(b, "Content")}|{Attr(b, "Click")}|{Attr(b, "IsEnabled")}|{Attr(b, "AutomationProperties.Name")}|{Attr(b, "Style")}"));
        // Keep shows only on the profile on trial: at most one primary button in the list.
        Assert.Contains("ShowsKeep", Attr(buttons[1], "Visibility"));
        // A lower core clock is offered only by a profile that failed with a raised one.
        Assert.Contains("ShowsLower", Attr(buttons[0], "Visibility"));
        // None is a default button: Enter must not apply or delete anything.
        Assert.DoesNotContain(Page().Descendants(Wpf + "Button"), b => Attr(b, "IsDefault") == "True");
        Assert.DoesNotContain("Elevation.RestartLabel", Page().ToString());
    }

    [Fact]
    public void TheSwitchShowsWhatIsStoredAndAsksOnAClick()
    {
        // One for each power source; the second only on a PC with a battery.
        var boxes = Row().Descendants(Wpf + "CheckBox").ToList();
        Assert.Equal(2, boxes.Count);
        Assert.Equal("{Binding ApplyOnBattery, Mode=OneWay}", Attr(boxes[1], "IsChecked"));
        Assert.Equal("OnProfileOnBattery", Attr(boxes[1], "Click"));
        Assert.Equal("{Binding CanSetOnBattery}", Attr(boxes[1], "IsEnabled"));
        Assert.Equal("{Binding OnBatteryLabel}", Attr(boxes[1], "AutomationProperties.Name"));
        Assert.Equal("{Binding HasBattery, Converter={StaticResource BoolToVisibility}}", Attr(boxes[1], "Visibility"));
        var box = boxes[0];
        Assert.Equal("{StaticResource Switch}", Attr(box, "Style"));
        // One way: the box never writes to the profile. A click asks the service instead.
        Assert.Equal("{Binding ApplyAtStart, Mode=OneWay}", Attr(box, "IsChecked"));
        Assert.Equal("OnProfileAtStart", Attr(box, "Click"));
        Assert.Equal("{Binding CanSetAtStart}", Attr(box, "IsEnabled"));
        Assert.Equal("{Binding AtStartLabel}", Attr(box, "AutomationProperties.Name"));
        // What the switches do is said once, over their column.
        Assert.Contains(Named("ListCard").Descendants(Wpf + "TextBlock"), t => Attr(t, "Text") == "{Binding FirstSwitchHeading}");
    }

    [Fact]
    public void SaveAsProfileHasANameBoxAndOneButtonPrimaryOutsideATrial()
    {
        var save = Named("SavePanel");
        var box = save.Descendants(Wpf + "TextBox").Single();
        var buttons = save.Descendants(Wpf + "Button").ToList();

        Assert.Equal("{Binding ProfileName, UpdateSourceTrigger=PropertyChanged}", Attr(box, "Text"));
        // Following what may be named, not every moment a call runs: typing is not interrupted.
        Assert.Equal("{Binding CanNameProfile}", Attr(box, "IsEnabled"));
        Assert.Equal("Profile name", Attr(box, "AutomationProperties.Name"));
        // The window does not judge a name: one that is too long for the service (64
        // characters) must still fit the box, so that the service's own sentence is shown.
        Assert.True(int.Parse(Attr(box, "MaxLength")!) >= 128);
        Assert.Equal(
            [
                "Save as profile|OnSaveProfile|{Binding CanSaveProfile}|{StaticResource PrimaryButton}|{Binding ApplyIsPrimary, Converter={StaticResource BoolToVisibility}}",
                "Save as profile|OnSaveProfile|{Binding CanSaveProfile}||{Binding HasTrial, Converter={StaticResource BoolToVisibility}}",
            ],
            buttons.Select(b => $"{Attr(b, "Content")}|{Attr(b, "Click")}|{Attr(b, "IsEnabled")}|{Attr(b, "Style")}|{Attr(b, "Visibility")}"));
    }

    [Fact]
    public void TheDetailsHoldEachProfileInFullAndTheRulesForStartingWithWindows()
    {
        var values = Named("ValuesDetails");
        Assert.Equal(
            ["{Binding Name}", "{Binding ValuesText}", "{Binding StateText}", "{Binding ElevationText}"],
            values.Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")));
        var state = values.Descendants(Wpf + "TextBlock").Single(t => Attr(t, "Text") == "{Binding StateText}");
        var trigger = state.Descendants(Wpf + "DataTrigger").Single();
        Assert.Equal("{Binding StateIsCaution}", Attr(trigger, "Binding"));

        Assert.Equal(
            ["{Binding AtStartNoteText}", "{Binding RaisedAtStartNoteText}"],
            Named("AtStartDetails").Descendants(Wpf + "TextBlock").Select(t => Attr(t, "Text")));
    }
}
