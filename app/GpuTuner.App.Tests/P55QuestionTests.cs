using System.IO;
using System.Text.RegularExpressions;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// Brief P55: every question the window can ask, in its one dialog, held to the design's rules
/// for questions (docs/ARCHITECTURE.md, "The questions"), and laid out light and dark with More
/// details closed and open. Set GPUTUNER_TEST_SHOTS to a folder to have each rendering saved in
/// its subfolder "p55". Nothing is shown on the screen; every call goes to the fake service.
/// </summary>
[Collection(ThemedCollection.Name)]
public sealed partial class P55QuestionTests
{
    private static readonly ThemeChoice Light = new(ThemeMode.Light, Theme.FallbackAccent, HighContrast: false);

    private static readonly ThemeChoice Dark = new(ThemeMode.Dark, Theme.FallbackAccent, HighContrast: false);

    private static readonly (ThemeChoice Theme, string Name)[] Themes = [(Light, "light"), (Dark, "dark")];

    private static string? Folder =>
        Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p55") : null;

    /// <summary>A GPU at work: the reload's details then say how busy it is.</summary>
    private static readonly TelemetrySample Busy = new(
        0, false, null, null, null, null, null, null, null, null, null, 97, 40, 12, 5, null, null, null, null, null);

    private const string Gpu = "pci-10de-2860-0100";

    private static OverrideState WithStatus(OverrideStatus status) => new(Gpu, status, null, null, null, null, null, null, null, null);

    /// <summary>
    /// Every question that is built without a session, by its rendering's name, with how many of
    /// its short lines are per-limit or per-warning lines.
    /// </summary>
    private static IEnumerable<(string Name, Question Question, int PerLimit)> Built()
    {
        yield return ("a-delete", TuningViewModel.DeleteQuestion("Cooler", atStart: false), 0);
        yield return ("a-delete-at-start", TuningViewModel.DeleteQuestion("Quiet", atStart: true), 0);
        yield return ("b-above-one", TuningViewModel.AboveQuestion([(LimitKinds.Power, 145000, 140000)]), 1);
        yield return ("b-above-two", TuningViewModel.AboveQuestion(
            [(LimitKinds.Power, 145000, 140000), (LimitKinds.CoreRail, 125000, 120000)]), 2);
        yield return ("d-remove", OverrideViewModel.RemoveQuestion(Busy, WithStatus(OverrideStatus.Written)), 0);
        yield return ("d-remove-what-is-left", OverrideViewModel.RemoveQuestion(Busy, WithStatus(OverrideStatus.RemovedExternally)), 0);
        yield return ("e-reload-written", OverrideViewModel.ReloadQuestion(WithStatus(OverrideStatus.Written), Busy), 0);
        yield return ("e-reload-removal", OverrideViewModel.ReloadQuestion(WithStatus(OverrideStatus.RemovalPending), Busy), 0);
        yield return ("f-foreign", OverrideViewModel.ForeignQuestion(
            [new KeyValue("romOverride00", "00", null, false, null), new KeyValue("romOverride01", "00", null, false, null)]), 0);
        yield return ("g-switch", OverrideViewModel.AllowQuestion, 0);
        yield return ("h-replace", OverrideViewModel.ReplaceQuestion(
            new FirmwareImageInfo(new string('a', 64), 2097152, true, 1762790400), "firmware-image-for-this-laptop-gpu-newer.rom", 2097152), 0);
        yield return ("i-measure", BudgetViewModel.MeasureQuestion, 0);
    }

    /// <summary>The notice: one button, "Close".</summary>
    private static Question Notice => PagesView.ExportFailed("Access to the path 'D:\\GPUTuner report.html' is denied.");

    /// <summary>
    /// The service's sentence where no adapter rating is stored, as every new installation has
    /// it (crates/gt-engine/src/ceiling/plan.rs): the one soft limit the window's raise meets.
    /// </summary>
    private const string SoftLimit =
        "no power adapter rating is stored for this machine, so it cannot be told whether a power ceiling of " +
        "262.0 W fits the power adapter; the rating on the adapter's label is stored with \"gputuner adapter set <watts>\"";

    /// <summary>
    /// The raise's question as Apply asks it, the first time (with the proof) or later; with
    /// <paramref name="soft"/>, the plan passes the adapter's soft limit, which is one more line of it.
    /// </summary>
    private static async Task<Question> RaiseQuestionAsync(bool later, bool soft = false)
    {
        await using var s = await RaiseSequenceTests.StartAsync(
            more: x =>
            {
                x.RaiseAnswer = false;
                if (soft) x.Fake.PlanWarnings.Add(("adapter_rating", SoftLimit));
            },
            proofPassed: later, allow: later, ui: WpfHost.Ui);
        await RaiseSequenceTests.Shown(s);
        await RaiseSequenceTests.Move(s, ControlId.PowerLimit, 250000);
        await RaiseSequenceTests.Apply(s);
        Assert.Empty(s.AboveQuestions);
        return Assert.Single(s.RaiseQuestions);
    }

    [GeneratedRegex(@"\b[0-9A-Fa-f]{16,}\b|\b\d+ bytes?\b|\bSHA-256\b")]
    private static partial Regex HashOrBytes();

    private static readonly string[] Caution = ["b-above-one", "b-above-two", "c-raise", "d-remove", "d-remove-what-is-left", "e-reload-written", "e-reload-removal", "g-switch"];

    private static void AssertTheRules(string name, Question question, int perLimit)
    {
        Assert.True(question.Title.EndsWith('?'), $"{name}: \"{question.Title}\" does not end with \"?\".");
        Assert.True(question.Lines.Count - perLimit <= 3, $"{name}: {question.Lines.Count - perLimit} short lines.");
        var measured = question.Lines.ToList();
        Assert.True(measured.All(l => l.Length <= DesignRules.LongestSentence), $"{name}: a short line over {DesignRules.LongestSentence}.");
        Assert.Empty(DesignRules.TooLong(measured));
        Assert.Empty(DesignRules.Internals(question.Lines.Append(question.Title)));
        Assert.DoesNotContain(question.Lines.Append(question.Title), l => HashOrBytes().IsMatch(l));
        foreach (var label in new[] { question.GoLabel, question.OtherLabel, question.CancelLabel }.OfType<string>())
        {
            Assert.DoesNotContain(label, new[] { "Yes", "No", "OK", "Ok" });
        }

        Assert.Equal("Cancel", question.CancelLabel);
        Assert.True(question.HasGo, $"{name}: no button goes on.");
        Assert.Equal(Caution.Contains(name.StartsWith("c-raise", StringComparison.Ordinal) ? "c-raise" : name), question.IsCaution);
    }

    [Fact]
    public async Task EveryQuestionKeepsTheRulesForQuestions()
    {
        foreach (var (name, question, perLimit) in Built()) AssertTheRules(name, question, perLimit);
        foreach (var later in new[] { false, true })
        {
            var raise = await RaiseQuestionAsync(later);
            // One per-limit line: the power limit.
            AssertTheRules(later ? "c-raise-later" : "c-raise-first", raise, 1);
        }

        // With a soft limit, the first time: the power limit's line and the soft limit's, one
        // each. The service's sentence, with its numbers and its command, is in the details.
        var warned = await RaiseQuestionAsync(later: false, soft: true);
        Assert.Equal(TuningViewModel.SoftLimitWords(OverrideWarningId.AdapterRating), warned.Lines[^1]);
        Assert.StartsWith(Format.Sentence(SoftLimit) + "\n\n", warned.Details, StringComparison.Ordinal);
        AssertTheRules("c-raise-soft", warned, 2);

        // Every kind of soft limit the window knows has words that keep the rules by themselves.
        var kinds = new[] { OverrideWarningId.AdapterRating, OverrideWarningId.FarAboveFactory, OverrideWarningId.CurrentBeyondProportion };
        var words = kinds.Select(TuningViewModel.SoftLimitWords).ToList();
        Assert.Equal(kinds.Length, words.Distinct().Count());
        Assert.Empty(DesignRules.TooLong(words));
        Assert.Empty(DesignRules.Internals(words));

        // The notice is not a question: one button, "Close", and the information look.
        var notice = Notice;
        Assert.Equal("The report could not be exported", notice.Title);
        Assert.Equal(["Access to the path 'D:\\GPUTuner report.html' is denied."], notice.Lines);
        Assert.Null(notice.GoLabel);
        Assert.Null(notice.OtherLabel);
        Assert.Equal("Close", notice.CancelLabel);
        Assert.False(notice.HasDetails);
        Assert.False(notice.IsCaution);
    }

    [Fact]
    public void OneAndTwoButtonsThatGoOnBeforeCancel()
    {
        var two = Built().Where(b => b.Question.HasOther).Select(b => b.Name).ToList();
        Assert.Equal(["d-remove", "d-remove-what-is-left"], two);
        var withoutDetails = Built().Where(b => !b.Question.HasDetails).Select(b => b.Name).ToList();
        Assert.Equal(["a-delete", "a-delete-at-start"], withoutDetails);
    }

    [Fact]
    public async Task CancelIsTheDefaultWithOneOrTwoButtonsAndMoreDetailsIsClosedAtFirstOrAbsent()
    {
        // QuestionLayout checks Cancel as the default and the cancel button, and More details
        // closed at first, or collapsed where the question has none.
        Question[] questions =
        [
            TuningViewModel.DeleteQuestion("Cooler", atStart: false),
            OverrideViewModel.AllowQuestion,
            OverrideViewModel.RemoveQuestion(null),
            Notice,
        ];
        foreach (var question in questions)
        {
            await WpfHost.Ui.RunAsync(() => QuestionLayout.AssertFits(question, detailsOpen: false));
        }
    }

    [Fact]
    public async Task EveryQuestionFitsItsDialogLightAndDarkWithMoreDetailsClosedAndOpen()
    {
        var all = Built().Select(b => (b.Name, b.Question)).ToList();
        all.Add(("c-raise-first", await RaiseQuestionAsync(later: false)));
        all.Add(("c-raise-later", await RaiseQuestionAsync(later: true)));
        all.Add(("c-raise-soft", await RaiseQuestionAsync(later: false, soft: true)));
        all.Add(("j-notice", Notice));

        foreach (var (name, question) in all)
        {
            foreach (var (theme, themeName) in Themes)
            {
                foreach (var open in question.HasDetails ? new[] { false, true } : new[] { false })
                {
                    await WpfHost.Ui.RunAsync(async () =>
                    {
                        WpfHost.UseTheme(theme);
                        try
                        {
                            await QuestionLayout.AssertFits(
                                question, open, Folder, $"{name}-{themeName}-details-{(open ? "open" : "closed")}");
                        }
                        finally
                        {
                            WpfHost.UseTheme(WpfHost.Usual);
                        }
                    });
                }
            }
        }
    }
}
