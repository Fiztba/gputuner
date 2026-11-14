using System.IO;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Threading;
using System.Xml.Linq;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Power limits card's words and numbers, and its XAML: read-only, with automation names on
/// its toggle and its button, and real controls that bind and lay out without anything clipped.
/// </summary>
public sealed class PowerLimitsTextTests
{
    private static readonly XNamespace Wpf = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";

    [Theory]
    [InlineData(175000L, "175.0 W")]
    [InlineData(150500L, "150.5 W")]
    [InlineData(5000L, "5.0 W")]
    public void WattsHaveOneDecimal(long milliwatts, string text)
    {
        Assert.Equal(text, PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Milliwatt, milliwatts));
        Assert.Equal(text, Format.Watts(milliwatts));
    }

    [Fact]
    public void APolicysWattsAreExactSoOneMilliwattIsNotZero()
    {
        Assert.Equal("0.001 W", PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Milliwatt, 1L));
        Assert.Equal("12.434 W", PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Milliwatt, 12434L));
        Assert.Equal("0.0 W", Format.Watts(1L));
    }

    [Theory]
    [InlineData(12434L, "12.434 A")]
    [InlineData(12430L, "12.43 A")]
    [InlineData(189000L, "189.0 A")]
    [InlineData(9800L, "9.8 A")]
    [InlineData(1L, "0.001 A")]
    [InlineData(0L, "0.0 A")]
    public void AmperesHaveUpToThreeDecimalsAndAtLeastOne(long milliamperes, string text)
    {
        Assert.Equal(text, PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Milliampere, milliamperes));
        Assert.Equal(text, Format.Amperes(milliamperes));
    }

    [Fact]
    public void AMissingValueIsNotAvailableInEveryUnitAndAnUnknownUnitIsShownRaw()
    {
        Assert.Equal("n/a", PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Milliwatt, null));
        Assert.Equal("n/a", PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Milliampere, null));
        Assert.Equal("n/a", PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Other, null));
        Assert.Equal("n/a", Format.Amperes(null));
        Assert.Equal("210000 (unit not known)", PowerLimitsViewModel.PolicyValue(PowerPolicyUnit.Other, 210000));
    }

    [Theory]
    [InlineData(PowerLimitSource.Management, "Read from the driver's power management limit.")]
    [InlineData(PowerLimitSource.PlatformController, "Read from the platform controller's GPU target.")]
    [InlineData(PowerLimitSource.Policy, "Read from the total board power policy.")]
    [InlineData(PowerLimitSource.Enforced, "Read from the limit the driver enforces.")]
    [InlineData(PowerLimitSource.Other, "Read from a source this version of the window does not know.")]
    public void EachSourceOfTheLimitIsSaidInWords(PowerLimitSource source, string text)
    {
        Assert.Equal(text, PowerLimitsViewModel.Source(150000, source));
        // Without a limit there is nothing to say where it came from.
        Assert.Equal("", PowerLimitsViewModel.Source(null, source));
        Assert.Equal("not known", PowerLimitsViewModel.LimitInForce(null));
    }

    [Fact]
    public void EachRoleIsSaidInWords()
    {
        Assert.Equal(
            ["Total board power", "Board input current", "Core rail", "Memory rail", "No role"],
            Enum.GetValues<PowerPolicyRole>().Select(PowerLimitsViewModel.Role));
    }

    [Fact]
    public void TheCardHasNoControlThatChangesAnythingAndNamesItsToggleAndButton()
    {
        var xaml = XDocument.Load(Path.Combine(
            FakeService.RepositoryFolder("app"), "GpuTuner.App", "PowerLimitsView.xaml"));

        Assert.Empty(xaml.Descendants(Wpf + "Slider"));
        Assert.Empty(xaml.Descendants(Wpf + "TextBox"));
        var button = Assert.Single(xaml.Descendants(Wpf + "Button"));
        Assert.Equal("Read again", (string?)button.Attribute("Content"));
        Assert.Equal("Read the power limits again", (string?)button.Attribute("AutomationProperties.Name"));
        var toggle = Assert.Single(xaml.Descendants(Wpf + "CheckBox"));
        Assert.Equal("Show the power policies", (string?)toggle.Attribute("AutomationProperties.Name"));
        Assert.Equal("Show the power policies", PowerLimitsViewModel.ShowPoliciesText);
    }

    [Fact]
    public async Task TheRealCardBindsALaptopReadingAndLaysItOutWithoutClipping()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        await session.Ui.Until(
            () => session.Window.PowerLimitsCard is { HasReading: true, CanReadAgain: true }, "the card has a reading");

        var (texts, toggleName, buttonEnabled, clipped) = await session.Ui.RunAsync(async () =>
        {
            var card = session.Window.PowerLimitsCard;
            card.ShowPolicies = true;
            var view = new PowerLimitsView { DataContext = card, Width = 704 };
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            view.Measure(new Size(704, 2000));
            view.Arrange(new Rect(0, 0, 704, view.DesiredSize.Height));
            view.UpdateLayout();
            var shown = new List<string>();
            var clips = new List<string>();
            Walk(view, shown, clips);
            var toggle = (CheckBox)view.FindName("PoliciesToggle");
            var button = (Button)view.FindName("ReadAgainButton");
            return (shown, AutomationProperties.GetName(toggle), button.IsEnabled, clips);
        });

        Assert.Contains("Power limits", texts);
        Assert.Contains("115.0 W and 140.0 W", texts);
        Assert.Contains(PowerLimitsViewModel.TargetBoundsNote, texts);
        Assert.Contains("none of its own", texts);
        Assert.Contains("Placeholders, meaning no limit: 0.", texts);
        Assert.Contains("policy_16: channel 40 is not among the channels the driver describes.", texts);
        Assert.Equal("Show the power policies", toggleName);
        Assert.True(buttonEnabled);
        Assert.Empty(clipped);
    }

    /// <summary>Collects the texts that are shown, and every shown text that layout had to clip.</summary>
    private static void Walk(DependencyObject at, List<string> texts, List<string> clipped)
    {
        if (at is UIElement { Visibility: not Visibility.Visible }) return;
        if (at is TextBlock { Text.Length: > 0 } text)
        {
            texts.Add(text.Text);
            if (System.Windows.Controls.Primitives.LayoutInformation.GetLayoutClip(text) is not null)
            {
                clipped.Add(text.Text);
            }
        }

        for (var i = 0; i < System.Windows.Media.VisualTreeHelper.GetChildrenCount(at); i++)
        {
            Walk(System.Windows.Media.VisualTreeHelper.GetChild(at, i), texts, clipped);
        }
    }
}
