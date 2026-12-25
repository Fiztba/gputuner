using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Threading;
using GpuTuner.App.Themes;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The card "Tray icon and shortcuts" on the Profiles page (docs/ARCHITECTURE.md, "The tray icon
/// and profile shortcuts"): what it writes for the program in the background, which keys a box
/// takes, what it says when they are taken, and the card as the window builds it. The program is
/// a stand-in and the files are in a temporary folder: nothing is started, no registry is written.
/// </summary>
[Collection(ThemedCollection.Name)]
public sealed class TrayPartTests : IDisposable
{
    private const ModifierKeys CtrlShift = ModifierKeys.Control | ModifierKeys.Shift;

    private sealed class FakeProgram : IOverlayProgram
    {
        public bool IsThere { get; set; } = true;
        public bool IsRunning { get; set; }
        public bool TakesTheEntry { get; set; } = true;
        public int Started { get; private set; }
        public List<bool> WithWindows { get; } = [];
        public List<bool> Paused { get; } = [];

        public bool Start()
        {
            Started++;
            return IsRunning = true;
        }

        public bool StartWithWindows(bool on)
        {
            WithWindows.Add(on);
            return TakesTheEntry;
        }

        public void PauseShortcuts(bool paused) => Paused.Add(paused);
    }

    private readonly string _root =
        Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), "gputuner-tray-" + Guid.NewGuid().ToString("N"))).FullName;

    private readonly FakeProgram _program = new();
    private DateTime _now = new(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc);
    private bool _mayTune = true;

    public void Dispose() => ProgramPlaceTests.RemoveTree(_root);

    private string Folder => Path.Combine(_root, "GPUTuner2");

    private static Profile Of(string id, string name, ProfileState state = ProfileState.Kept) =>
        new(id, name, new PciIds(0x10de, 0x2757, null, null, null), new TuningValues(), Automatic.None, false, state, null, null, null, null, null);

    private static readonly Profile[] Three =
        [Of("p-1", "Quiet"), Of("p-2", "Everyday"), Of("p-3", "Full power"), Of("p-4", "New", ProfileState.OnTrial)];

    private TrayViewModel Card(bool outOfReach = false, Profile[]? profiles = null)
    {
        var card = new TrayViewModel(_program, Folder, () => !outOfReach, () => _mayTune, () => _now);
        card.Begin();
        card.ShowProfiles(profiles ?? Three, profiles ?? Three);
        return card;
    }

    private void Overlay(string settings)
    {
        Directory.CreateDirectory(Folder);
        File.WriteAllText(Path.Combine(Folder, OverlaySettings.FileName), settings);
    }

    private string Written() =>
        JsonNode.Parse(File.ReadAllText(Path.Combine(Folder, TraySettings.FileName)))!.ToJsonString(OverlaySettings.Options).ReplaceLineEndings("").Replace(" ", "", StringComparison.Ordinal);

    private void Says(string state)
    {
        Directory.CreateDirectory(Folder);
        File.WriteAllText(Path.Combine(Folder, TrayState.FileName), state);
    }

    private static void Give(TrayViewModel card, int row, ModifierKeys with, Key key)
    {
        card.Wait(card.Rows[row]);
        card.Press(card.Rows[row], with, key);
    }

    [Fact]
    public void EveryChoiceIsWrittenAtOnceInTheProgramsWords()
    {
        var card = Card();
        Assert.False(card.IsOn || card.ShowsRows);
        Assert.False(File.Exists(Path.Combine(Folder, TraySettings.FileName)), "nothing is written before a choice");
        card.Switch();
        Assert.True(card.IsOn && card.ShowsRows);
        Assert.Equal((1, "True"), (_program.Started, string.Join(",", _program.WithWindows)));
        // Only what is kept can have a shortcut, and what puts everything back.
        Assert.Equal(["Quiet", "Everyday", "Full power", TrayViewModel.NotTunedName], card.Rows.Select(r => r.Name));

        Give(card, 0, CtrlShift, Key.D1);
        Give(card, 3, CtrlShift, Key.D0);
        // The same words as crates/gt-overlay/src/settings.rs tests.
        Assert.Equal(
            """{"enabled":true,"shortcuts":[{"profile":"p-1","keys":"Ctrl+Shift+1"}],"not_tuned":"Ctrl+Shift+0"}""", Written());
        Assert.Equal(["Ctrl+Shift+1", "None", "None", "Ctrl+Shift+0"], card.Rows.Select(r => r.Text));
        card.Clear(card.Rows[3]);
        Assert.Equal("""{"enabled":true,"shortcuts":[{"profile":"p-1","keys":"Ctrl+Shift+1"}],"not_tuned":null}""", Written());

        // The next window reads them.
        Assert.Equal("Ctrl+Shift+1", Card().Rows[0].Keys);
        card.Switch();
        Assert.Contains("\"enabled\":false", Written(), StringComparison.Ordinal);
        Assert.Equal([true, false], _program.WithWindows);
    }

    [Fact]
    public void ABoxTakesTheKeysAndTheProgramLetsGoOfItsOwnMeanwhile()
    {
        var card = Card();
        card.Switch();
        var row = card.Rows[1];
        card.Press(row, CtrlShift, Key.D2);
        Assert.Equal("None", row.Text);
        card.Wait(row);
        Assert.Equal((TrayViewModel.WaitingText, true), (row.Text, row.IsEmpty));
        card.Press(row, CtrlShift, Key.LeftShift);
        Assert.True(row.IsWaiting, "Ctrl and Shift alone are not a shortcut yet");
        card.Press(row, ModifierKeys.Control, Key.D2);
        Assert.Equal((true, TrayViewModel.NotAcceptedText), (row.IsWaiting, row.Note));
        card.Press(row, CtrlShift, Key.F12);
        Assert.Equal(TrayViewModel.DebuggerText, row.Note);
        card.Press(row, CtrlShift, Key.D2);
        Assert.Equal(("Ctrl+Shift+2", false, ""), (row.Text, row.IsWaiting, row.Note));
        Assert.Equal([true, false], _program.Paused);

        // Left without keys, everything stays; Delete takes it away.
        card.Wait(row);
        card.Leave();
        Assert.Equal("Ctrl+Shift+2", row.Text);
        Give(card, 1, ModifierKeys.None, Key.Delete);
        Assert.Equal("None", row.Text);
        // One box at a time.
        card.Wait(card.Rows[0]);
        card.Wait(card.Rows[1]);
        Assert.Equal([false, true, false, false], card.Rows.Select(r => r.IsWaiting));
        Assert.Equal([true, false], _program.Paused[^3..^1]);
    }

    [Fact]
    public void KeysThatAreInUseAreRefusedWithTheNameOfWhoHasThem()
    {
        var card = Card();
        card.Switch();
        Give(card, 0, CtrlShift, Key.D1);
        Give(card, 3, CtrlShift, Key.D0);
        Give(card, 1, CtrlShift, Key.D1);
        Assert.Equal("Quiet uses it.", card.Rows[1].Note);
        card.Press(card.Rows[1], CtrlShift, Key.D0);
        Assert.Equal("Not tuned uses it.", card.Rows[1].Note);
        card.Press(card.Rows[1], CtrlShift, Key.F10);
        Assert.Equal(TrayViewModel.OverlayUsesText, card.Rows[1].Note);
        card.Leave();
        Assert.False(card.Rows[1].HasNote);
        // Its own again is no quarrel.
        Give(card, 0, CtrlShift, Key.D1);
        Assert.Equal(("Ctrl+Shift+1", false), (card.Rows[0].Text, card.Rows[0].IsWaiting));

        // Another program's: said beside the box that has them.
        Says("""{"taken":["Ctrl+Shift+1"],"told":null}""");
        card.Look();
        Assert.Equal([TrayViewModel.TakenText, "", "", ""], card.Rows.Select(r => r.Note));

        // The profile that had them is deleted: they are free, and it leaves the file.
        card.ShowProfiles(Three[1..], Three[1..]);
        Give(card, 0, CtrlShift, Key.D1);
        Assert.Equal(
            """{"enabled":true,"shortcuts":[{"profile":"p-2","keys":"Ctrl+Shift+1"}],"not_tuned":"Ctrl+Shift+0"}""", Written());
    }

    [Theory]
    [InlineData(CtrlShift, Key.D1, "Ctrl+Shift+1")]
    [InlineData(CtrlShift, Key.Z, "Ctrl+Shift+Z")]
    [InlineData(ModifierKeys.Alt | ModifierKeys.Shift, Key.Q, "Alt+Shift+Q")]
    [InlineData(ModifierKeys.Alt | ModifierKeys.Control, Key.F5, "Ctrl+Alt+F5")]
    [InlineData(ModifierKeys.Alt | CtrlShift, Key.F1, "Ctrl+Alt+Shift+F1")]
    [InlineData(ModifierKeys.None, Key.F13, "F13")]
    [InlineData(ModifierKeys.None, Key.F24, "F24")]
    [InlineData(ModifierKeys.None, Key.F5, null)]
    [InlineData(ModifierKeys.None, Key.A, null)]
    [InlineData(ModifierKeys.Control, Key.D1, null)]
    [InlineData(ModifierKeys.Alt, Key.F4, null)]
    [InlineData(ModifierKeys.Shift, Key.F13, null)]
    [InlineData(ModifierKeys.Alt | ModifierKeys.Control, Key.Q, null)]
    [InlineData(ModifierKeys.Alt | CtrlShift, Key.Q, null)]
    [InlineData(ModifierKeys.Windows | CtrlShift, Key.D1, null)]
    [InlineData(CtrlShift, Key.F12, null)]
    [InlineData(CtrlShift, Key.Space, null)]
    [InlineData(CtrlShift, Key.NumPad1, null)]
    public void OnlyWhatNoOtherProgramIsLikelyToNeedIsAccepted(ModifierKeys with, Key key, string? text) =>
        Assert.Equal(text, ShortcutKeys.Of(with, key));

    [Fact]
    public void WhatKeepsItFromWorkingIsSaid()
    {
        var card = Card();
        _program.TakesTheEntry = false;
        card.Switch();
        Assert.Equal(TrayViewModel.NotWithWindowsText, card.Problem);
        // It was ended by hand.
        _program.IsRunning = false;
        card.Look();
        Assert.Equal(TrayViewModel.NotWithWindowsText, card.Problem);
        _now += TimeSpan.FromSeconds(5);
        card.Look();
        Assert.Equal(TrayViewModel.NotRunningText, card.Problem);
        card.Switch();
        Assert.False(card.HasProblem);
        var elsewhere = Directory.CreateDirectory(Path.Combine(_root, "elsewhere")).FullName;
        ProgramPlaceTests.RemoveTree(Folder);
        ProgramPlaceTests.MakeJunction(Folder, elsewhere);
        card.Switch();
        Assert.Equal((false, TrayViewModel.NotSavedText), (card.IsOn, card.Problem));
        Assert.Empty(Directory.GetFileSystemEntries(elsewhere));
    }

    [Fact]
    public void TheOverlayAndTheIconShareOneProgramAndOneEntry()
    {
        var card = Card();
        var overlay = new OverlayViewModel(_program, Folder, () => true, () => _now);
        overlay.Begin();
        card.Switch();
        overlay.Switch();
        overlay.Switch();
        card.Switch();
        // Switching one off leaves the entry while the other is on.
        Assert.Equal([true, true, true, false], _program.WithWindows);

        // Both on and none runs: one start.
        card.Switch();
        overlay.Switch();
        _program.IsRunning = false;
        var before = _program.Started;
        new OverlayViewModel(_program, Folder, () => true, () => _now).Begin();
        Card();
        Assert.Equal(before + 1, _program.Started);

        // The icon's menu switched the overlay off, and a profile has its shortcut.
        Overlay("""{"enabled":false}""");
        overlay.Look();
        Assert.False(overlay.IsOn);
        Overlay("""{"enabled":true,"shortcut":"ctrl_shift_f9"}""");
        File.WriteAllText(Path.Combine(Folder, OverlayState.FileName), """{"shortcut_taken":true}""");
        overlay.Look();
        Assert.Equal((true, OverlayViewModel.ShortcutTakenText), (overlay.IsShortcutTaken, overlay.ShortcutTakenBy));
        File.WriteAllText(
            Path.Combine(Folder, TraySettings.FileName), """{"enabled":true,"shortcuts":[{"profile":"p-1","keys":"Ctrl+Shift+F9"}]}""");
        overlay.Look();
        Assert.Equal(OverlayViewModel.ShortcutOfProfileText, overlay.ShortcutTakenBy);
    }

    [Fact]
    public void WhereTheUsersRightsAreOutOfReachNothingIsReadOrWritten()
    {
        Card().Switch();
        var before = Written();
        var card = Card(outOfReach: true);
        Assert.False(card.IsOn || card.CanChange);
        card.Switch();
        card.Wait(card.Rows[0]);
        card.Clear(card.Rows[0]);
        card.Look();
        Assert.Equal((before, 1), (Written(), _program.Started));
        Assert.Empty(_program.Paused);
    }

    [Fact]
    public void AnAccountThatMayNotTuneHasTheIconWithoutShortcuts()
    {
        _mayTune = false;
        var card = Card();
        card.Switch();
        Assert.True(card.IsOn);
        Assert.Empty(card.Rows);
        Assert.False(card.ShowsRows);
    }

    [Theory]
    [InlineData("""{"shortcuts":null}""")]
    [InlineData("""{"shortcuts":[null,{"profile":"p-1"},{"keys":"F13"}]}""")]
    [InlineData("""{"shortcuts":7}""")]
    [InlineData("nothing")]
    public void AFileThatIsNotAsItShouldBeHasNoShortcuts(string text)
    {
        Directory.CreateDirectory(Folder);
        File.WriteAllText(Path.Combine(Folder, TraySettings.FileName), text);
        Assert.Empty(TraySettings.Load(Folder).Shortcuts);
    }

    public static TheoryData<string> States() => ["off", "on", "waiting", "taken", "problem", "administrator", "out of reach"];

    [Theory]
    [MemberData(nameof(States))]
    public async Task EachStateOfTheCardKeepsTheRules(string state)
    {
        await using var session = await TuningSession.StartAsync(s =>
        {
            s.Tuning.ServeLimits();
            s.Tuning.AddProfile("Quiet", new JsonObject { ["gpu_temp_limit_mc"] = 80000, ["power_limit_mw"] = 90000 }, state: "kept");
            s.Tuning.AddProfile("Everyday", new JsonObject { ["power_limit_mw"] = 120000 }, state: "kept");
            s.Tuning.AddProfile("Full power", new JsonObject { ["power_limit_mw"] = 145000 }, state: "kept");
            s.Tuning.AddProfile("Tried", new JsonObject { ["power_limit_mw"] = 130000 });
            (s.Overlay, s.UserFolder) = (_program, Folder);
            s.Elevated = state is "administrator" or "out of reach";
            s.UserRights = state is not "out of reach";
        }, ui: WpfHost.Ui);
        await session.Settled();
        var shots = Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder ? Path.Combine(folder, "p95") : null;
        await WpfHost.Ui.RunAsync(async () =>
        {
            session.Window.SelectedPage = MainViewModel.ProfilesPageIndex;
            var card = session.Window.TrayCard;
            if (state is not ("off" or "out of reach"))
            {
                card.Switch();
                Give(card, 0, CtrlShift, Key.D1);
                Give(card, 2, CtrlShift, Key.D3);
            }

            if (state is "taken") Says("""{"taken":["Ctrl+Shift+3"]}""");
            if (state is "problem") _program.TakesTheEntry = false;
            if (state is "problem") { card.Switch(); card.Switch(); }
            card.Look();
            if (state is "waiting")
            {
                card.Wait(card.Rows[1]);
                card.Press(card.Rows[1], CtrlShift, Key.D1);
            }

            foreach (var mode in new[] { ThemeMode.Light, ThemeMode.Dark })
            {
                foreach (var size in new[] { LaidOutPages.Smallest, new Size(LaidOutPages.Usual.Width, 850) })
                {
                    WpfHost.UseTheme(new(mode, Theme.FallbackAccent, HighContrast: false));
                    var name = $"tray-{state}-{mode.ToString().ToLowerInvariant()}-{(size.Width < 900 ? "720" : "1100")}";
                    try
                    {
                        var pages = new LaidOutPages(session.Window, size);
                        for (var i = 0; i < 3; i++)
                        {
                            pages.Layout();
                            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
                        }

                        var problems = DesignRules.Broken(pages.PageRoot);
                        problems.AddRange(pages.Problems());
                        problems.AddRange(DesignRules.Faint(pages.Frame).Select(f => "too faint: " + f));
                        if (shots is not null) pages.SavePage(shots, name, size.Width);
                        Assert.True(problems.Count == 0, $"{name}: {string.Join("; ", problems)}");
                        Look((TrayPart)pages.View.ProfilesPage.FindName("TrayCard"), state);
                    }
                    finally
                    {
                        WpfHost.UseTheme(WpfHost.Usual);
                    }
                }
            }
        });
    }

    private static void Look(TrayPart card, string state)
    {
        bool Seen(string name) => ((UIElement)card.FindName(name)).Visibility == Visibility.Visible;
        Assert.Equal(Visibility.Visible, card.Visibility);
        Assert.Equal(state is "out of reach", Seen("ElevatedLine"));
        Assert.Equal(state is not "out of reach", Seen("OnSwitch"));
        Assert.Equal(state is "problem", Seen("ProblemLine"));
        Assert.Equal(state is not ("off" or "out of reach"), Seen("ShortcutList"));
        Assert.Equal(state is not ("off" or "out of reach"), ((ToggleButton)card.FindName("OnSwitch")).IsChecked);
        Assert.Equal(4, ((ItemsControl)card.FindName("ShortcutList")).Items.Count);
    }
}
