using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The Limits and Profiles pages in the window's real frame, in every state the slice is judged
/// in, light and dark, at the window's smallest and usual sizes: laid out in memory and put
/// through the design's rules (<see cref="DesignRules"/>: no sentence over 110 characters on
/// the main level, nothing said twice, no internals outside Details, at most one primary
/// button), the contrast check and the layout check. Nothing is shown; the window connects only
/// to the fake service.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have every page saved whole
/// in its subfolder "p50" for a look by eye.
/// </remarks>
[Collection(ThemedCollection.Name)]
public sealed class LimitsProfilesRenderingTests
{
    private static readonly Size[] Sizes = [LaidOutPages.Smallest, LaidOutPages.Usual];

    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p50") : null;

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static string Name(Size size) => size.Width < 900 ? "720" : "1100";

    private static void Incident(TuningSession s)
    {
        s.Tuning.State(state => state["last_incident"] =
            FakeService.Example(Methods.GetTuningState)["result"]!["state"]!["last_incident"]!.DeepClone());
        s.Now = 1762790000 + 3 * 86400 + 600;
    }

    /// <summary>Starts a session in <paramref name="state"/> on the page it is about.</summary>
    private static async Task<TuningSession> Start(string state)
    {
        var page = state.StartsWith("profiles", StringComparison.Ordinal) ? MainViewModel.ProfilesPageIndex : MainViewModel.LimitsPageIndex;
        var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            switch (state)
            {
                case "limits-applied-kept":
                case "limits-details-open":
                    s.Tuning.AddProfile("Quiet", new JsonObject { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 100000 }, state: "kept");
                    s.Tuning.ApplyProfileElsewhere("Quiet");
                    if (state == "limits-details-open") Incident(s);
                    break;
                case "limits-on-trial":
                    s.Tuning.AddProfile("Quiet", new JsonObject { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 100000 });
                    s.Tuning.ApplyProfileElsewhere("Quiet");
                    break;
                case "limits-above-factory":
                    CurrentEstimateTests.Stage(s);
                    break;
                case "limits-not-known":
                    s.Tuning.State(t =>
                    {
                        t["status"] = "unknown";
                        t["last_incident"] = new JsonObject
                        {
                            ["at_unix_s"] = 1762790000, ["kind"] = "journal_unreadable",
                            ["detail"] = "the tuning journal cannot be read: it is not valid JSON",
                        };
                    });
                    break;
                case "limits-incident":
                    Incident(s);
                    break;
                case "profiles-listed":
                    s.Tuning.AddProfile("Quiet", 80000, "kept", applyAtStart: true);
                    s.Tuning.AddProfile("Evening", new JsonObject { ["gpu_temp_limit_mc"] = 84000, ["power_limit_mw"] = 120000 });
                    s.Tuning.AddProfile("Cool and quiet for long calls", 76000, "kept");
                    s.Tuning.ApplyProfileElsewhere("Quiet");
                    break;
                case "profiles-suspect":
                    s.Tuning.AddProfile("Quiet", 80000, "kept");
                    s.Tuning.AddProfile(
                        "Raised", new JsonObject { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 145000 },
                        state: "suspect", canApplyAtStart: true,
                        detail: "it was found applied with nobody watching it when the service started, and has to be applied and kept again by hand");
                    break;
            }
        }, ui: WpfHost.Ui, page: page);
        await session.Ui.Run(() => session.Window.IsElevated = () => false);
        if (state == "limits-above-factory")
        {
            Assert.Equal(250000, await session.MoveLimit(ControlId.PowerLimit, 250000));
        }

        if (page == MainViewModel.LimitsPageIndex)
        {
            await session.Ui.Until(() => session.Window.PowerLimitsCard.Reading.IsCompleted && session.Window.PowerLimitsCard.HasReading,
                "the power policies are read");
        }

        return session;
    }

    private static async Task<LaidOutPages> LayOut(MainViewModel window, Size size, bool details)
    {
        var pages = new LaidOutPages(window, size);
        pages.Layout();
        await Idle();
        pages.Layout();
        if (details)
        {
            foreach (var expander in Logical(pages.View.LimitsPage).OfType<Expander>()) expander.IsExpanded = true;
            foreach (var expander in Logical(pages.View.ProfilesPage).OfType<Expander>()) expander.IsExpanded = true;
        }

        await Idle();
        pages.Layout();
        return pages;
    }

    private static IEnumerable<DependencyObject> Logical(DependencyObject root)
    {
        foreach (var child in LogicalTreeHelper.GetChildren(root).OfType<DependencyObject>())
        {
            yield return child;
            foreach (var below in Logical(child)) yield return below;
        }
    }

    [Theory]
    [InlineData("limits-nothing-applied")]
    [InlineData("limits-applied-kept")]
    [InlineData("limits-on-trial")]
    [InlineData("limits-above-factory")]
    [InlineData("limits-not-known")]
    [InlineData("limits-incident")]
    [InlineData("limits-details-open")]
    [InlineData("profiles-empty")]
    [InlineData("profiles-listed")]
    [InlineData("profiles-suspect")]
    public async Task EachStateKeepsTheRulesLightAndDarkAtBothSizes(string state)
    {
        await using var session = await Start(state);
        var details = state.EndsWith("details-open", StringComparison.Ordinal);
        foreach (var (theme, themeName) in new[] { (Light, "light"), (Dark, "dark") })
        {
            foreach (var size in Sizes)
            {
                var (broken, problems, texts) = await WpfHost.Ui.RunAsync(async () =>
                {
                    WpfHost.UseTheme(theme);
                    try
                    {
                        var pages = await LayOut(session.Window, size, details);
                        var broken = DesignRules.Broken(pages.PageRoot);
                        var problems = pages.Problems();
                        problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                        var texts = DesignRules.Texts(pages.PageRoot);
                        // With Details open, what they hold is read too.
                        if (details) texts = LaidOutPages.TextsUnder(pages.PageRoot);
                        if (Folder is { } folder) pages.SavePage(folder, $"{state}-{themeName}-{Name(size)}", size.Width);
                        return (broken, problems, texts);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                });

                var at = $"{state}, {themeName}, {size.Width:0} wide";
                Assert.True(broken.Count == 0, $"{at}: {string.Join("; ", broken)}");
                Assert.True(problems.Count == 0, $"{at}: {string.Join("; ", problems)}");
                Expect(state, texts, at);
            }
        }
    }

    /// <summary>What each state must say, on the main level (or in Details where they are open).</summary>
    private static void Expect(string state, List<string> texts, string at)
    {
        void Has(string text) => Assert.True(texts.Contains(text), $"{at}: \"{text}\" is not shown. Shown: {string.Join(" | ", texts)}");
        void HasNot(string text) => Assert.False(texts.Contains(text), $"{at}: \"{text}\" is shown.");
        switch (state)
        {
            case "limits-nothing-applied":
                Has(TuningViewModel.NotTunedWord);
                Has("Power limit");
                HasNot(TuningViewModel.ApplyNote);
                break;
            case "limits-applied-kept":
                Has(TuningViewModel.AppliedWord);
                Has("From the profile Quiet · 2 hours ago");
                Has("Applied · before 115 W");
                break;
            case "limits-on-trial":
                Has(TuningViewModel.OnTrialWord);
                // The bar's title and message are one text.
                Has("Keep the profile Quiet? " + TuningViewModel.TrialMessage);
                break;
            case "limits-above-factory":
                Has("250 W needs about 17.8 A");
                Has(TuningViewModel.AboveNeedsRights);
                break;
            case "limits-not-known":
                Has(TuningViewModel.NotKnownWord);
                Has(TuningViewModel.NotKnownLine);
                break;
            case "limits-incident":
                Has("Last incident, 3 days ago: applied values were dropped.");
                break;
            case "limits-details-open":
                Has(TuningViewModel.ApplyNote);
                Has("Power limit in force");
                Has("Power policies");
                Has("policy_16: channel 40 is not among the channels the driver describes.");
                break;
            case "profiles-empty":
                Has("No profile is stored for this GPU model yet.");
                Has(TuningViewModel.HowToSave);
                break;
            case "profiles-listed":
                Has("Apply automatically");
                Has("Plugged in");
                Has("On battery");
                Has("Temperature 84 °C · Power 120 W");
                break;
            case "profiles-suspect":
                Has("Suspect");
                Has("Needs administrator rights");
                break;
        }
    }
}
