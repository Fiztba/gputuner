using System.Diagnostics;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The profile section as the window really builds it: the dashboard's own XAML with real
/// controls and rows, bound to a view model that is connected to the fake service, laid out in
/// memory. It checks what the view-model tests cannot: that each state shows exactly its
/// texts, that nothing is clipped at the window's smallest and usual widths, however long a
/// name is, and that the buttons, the box and the name box do what they are bound to do. No
/// window is opened.
/// </summary>
/// <remarks>
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture of each
/// state saved there for a look by eye.
/// </remarks>
public sealed class ProfileLayoutTests
{
    /// <summary>The dashboard's width in a window at its smallest size (720) and its usual one (1100).</summary>
    private static readonly double[] Widths = [704, 1084];

    private const string ReduceOnlyNote =
        "The limit can only be lowered from the machine's own value, never raised.";

    private const string SaveLabel = "Save these limits as a profile named";

    private const string BoxLabel = "Apply when Windows starts";

    private const string AtStartNote =
        "Only kept profiles whose values cannot make the GPU unstable are applied when Windows " +
        "starts, and a start that did not survive two minutes turns it off.";

    private const string OlderService =
        "The installed service is older than this window. Run gputuner service install again " +
        "from an administrator terminal.";

    /// <summary>The longest name the service allows, with and without a place to break it.</summary>
    private const string LongName = "Summer afternoons on battery with the lid half closed, very long";

    private static readonly string WideName = new('W', 64);

    /// <summary>Lets bindings and layout that the dispatcher has queued run to their end.</summary>
    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    private static Task<LaidOutDashboard> ShowAsync(TuningSession session, double width) =>
        session.Ui.RunAsync(async () =>
        {
            var board = new LaidOutDashboard(session.Window, width);
            await Idle();
            board.Layout();
            return board;
        });

    /// <summary>Presses a button or clicks a box as a user would: its Click handlers run.</summary>
    private static void Click(ButtonBase control)
    {
        if (control is ToggleButton box) box.SetCurrentValue(ToggleButton.IsCheckedProperty, box.IsChecked != true);
        control.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
    }

    [Theory]
    [InlineData("listed")]
    [InlineData("long-names")]
    [InlineData("refused-name")]
    [InlineData("service-without-profiles")]
    [InlineData("unreadable")]
    [InlineData("unknown")]
    public async Task EachStateShowsItsTextsAndNothingIsClipped(string state)
    {
        await using var session = await TuningSession.StartAsync(
            s =>
            {
                switch (state)
                {
                    case "listed":
                        s.Tuning.AddProfile("Quiet", 80000, "kept", applyAtStart: true);
                        s.Tuning.AddProfile("Cooler", 76000, "failed", detail: FakeTuning.DroppedOnTrial);
                        s.Tuning.AddProfile("Evening", 82000);
                        s.Tuning.ApplyProfileElsewhere("Quiet", atStartUp: true);
                        break;
                    case "long-names":
                        s.Tuning.AddProfile(LongName, 80000, "suspect",
                            detail: "the last start-up with this profile did not end in an orderly way, " +
                                    "so it was not applied at this one; apply it and keep it again by hand");
                        s.Tuning.AddProfile(WideName, 76000);
                        s.Tuning.ApplyProfileElsewhere(WideName);
                        break;
                    case "service-without-profiles":
                        s.Tuning.Respond = request => Task.FromResult(
                            request["method"]!.GetValue<string>() == Methods.ListProfiles
                                ? FakeService.Error("unknown_method")
                                : null);
                        break;
                    case "unreadable":
                        s.Tuning.Respond = request =>
                        {
                            if (request["method"]!.GetValue<string>() != Methods.ListProfiles)
                            {
                                return Task.FromResult<JsonNode?>(null);
                            }

                            var refusal = FakeService.Error("internal");
                            refusal["error"]!["message"] = "the stored profiles could not be opened";
                            return Task.FromResult<JsonNode?>(refusal);
                        };
                        break;
                    case "unknown":
                        s.Tuning.AddProfile("Quiet", 80000, "kept");
                        s.Tuning.State(tuning =>
                        {
                            tuning["status"] = "unknown";
                            tuning["last_incident"] = new JsonObject
                            {
                                ["at_unix_s"] = 1762790000,
                                ["kind"] = "journal_unreadable",
                                ["detail"] = "the tuning journal cannot be read: it is not valid JSON",
                            };
                        });
                        break;
                }
            },
            ui: WpfHost.Ui);

        if (state == "refused-name")
        {
            await session.SaveProfileAsync(LongName + " and then some");
        }

        var since = Format.LocalTime(1762790401);
        const string putBack = " Put back returns the limit to 87 °C, the value from before this app's first change.";
        List<string> expected = state switch
        {
            "listed" =>
            [
                "Tuning", "GPU temperature limit", "75 °C", "87 °C", "80 °C", "Now: 80 °C", ReduceOnlyNote,
                $"Applied by this app at start-up, from the profile Quiet: GPU temperature limit 80 °C, since {since}." + putBack,
                "Profiles",
                "Quiet", "Applied now", "GPU temperature limit 80 °C", "Kept.", BoxLabel,
                "Cooler", "GPU temperature limit 76 °C",
                "Failed: the values were dropped while this profile was on trial: the driver was reset " +
                "or another program changed them.",
                BoxLabel,
                "Evening", "GPU temperature limit 82 °C", "Not tried yet.", BoxLabel,
                SaveLabel, AtStartNote,
            ],
            "long-names" =>
            [
                "Tuning", "GPU temperature limit", "75 °C", "87 °C", "76 °C", "Now: 76 °C", ReduceOnlyNote,
                $"Applied by this app from the profile {WideName}: GPU temperature limit 76 °C, since {since}." + putBack,
                "Profiles",
                LongName, "GPU temperature limit 80 °C",
                "Suspect: the last start-up with this profile did not end in an orderly way, so it was " +
                "not applied at this one; apply it and keep it again by hand.",
                BoxLabel,
                WideName, "Applied now", "GPU temperature limit 76 °C", "On trial: applied, and not yet kept.",
                BoxLabel,
                SaveLabel, AtStartNote,
            ],
            "refused-name" =>
            [
                "Tuning",
                "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
                "read back and can be put back.",
                "GPU temperature limit", "75 °C", "87 °C", "87 °C", "Now: 87 °C", ReduceOnlyNote,
                "Nothing is applied by this app.",
                "Profiles", "No profile is stored for this GPU model yet.", SaveLabel,
                "Not saved. The name is 78 characters long; a profile's name may have at most 64.",
            ],
            "service-without-profiles" =>
            [
                "Tuning",
                "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
                "read back and can be put back.",
                "GPU temperature limit", "75 °C", "87 °C", "87 °C", "Now: 87 °C", ReduceOnlyNote,
                "Nothing is applied by this app.",
                // The temperature limit works; the profiles say why they do not.
                "Profiles", OlderService,
            ],
            "unreadable" =>
            [
                "Tuning",
                "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
                "read back and can be put back.",
                "GPU temperature limit", "75 °C", "87 °C", "87 °C", "Now: 87 °C", ReduceOnlyNote,
                "Nothing is applied by this app.",
                "Profiles",
                "Profiles could not be read from the service. The stored profiles could not be opened.",
            ],
            _ =>
            [
                "Tuning",
                "Not yet confirmed on this GPU model and driver: the first change is a test that is " +
                "read back and can be put back.",
                "GPU temperature limit", "75 °C", "87 °C", "87 °C", "Now: 87 °C", ReduceOnlyNote,
                "It is not known what this app has applied on this GPU: the tuning journal cannot be " +
                "read: it is not valid JSON. Nothing more is applied here until that is settled.",
                "Profiles", "Quiet", "GPU temperature limit 80 °C", "Kept.", BoxLabel,
                SaveLabel, AtStartNote,
            ],
        };

        var board = await ShowAsync(session, Widths[0]);
        foreach (var width in Widths)
        {
            var (texts, problems) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    board.Save(folder, $"profiles-{state}-{width:0}");
                }

                return (board.ShownTexts(), board.Problems());
            });

            Assert.Equal(expected, texts);
            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }

        // The controls follow the state.
        await session.Ui.Run(() =>
        {
            switch (state)
            {
                case "listed":
                    Assert.True(board.RowButton("Quiet", "Apply").IsEnabled);
                    Assert.False(board.RowButton("Quiet", "Keep").IsEnabled);    // kept already
                    Assert.False(board.RowButton("Quiet", "Delete").IsEnabled);  // applied
                    Assert.True(board.RowBox("Quiet").IsChecked);
                    Assert.True(board.RowButton("Cooler", "Apply").IsEnabled);
                    Assert.False(board.RowButton("Cooler", "Keep").IsEnabled);   // not applied
                    Assert.True(board.RowButton("Cooler", "Delete").IsEnabled);
                    Assert.False(board.RowBox("Cooler").IsChecked);
                    Assert.True(board.RowBox("Cooler").IsEnabled);
                    Assert.True(board.Button("Save as profile").IsEnabled);
                    Assert.True(board.NameBox.IsEnabled);
                    break;
                case "long-names":
                    Assert.True(board.RowButton(WideName, "Keep").IsEnabled);    // applied and on trial
                    Assert.False(board.RowButton(WideName, "Delete").IsEnabled);
                    Assert.False(board.RowButton(LongName, "Keep").IsEnabled);
                    break;
                case "refused-name":
                    // What was typed is still in the box, to be put right.
                    Assert.Equal(LongName + " and then some", board.NameBox.Text);
                    Assert.True(board.Button("Save as profile").IsEnabled);
                    break;
                case "unknown":
                    Assert.False(board.Button("Apply").IsEnabled);
                    Assert.True(board.Button("Put back").IsEnabled);
                    Assert.False(board.RowButton("Quiet", "Apply").IsEnabled);
                    Assert.True(board.RowButton("Quiet", "Delete").IsEnabled);
                    Assert.True(board.Button("Save as profile").IsEnabled);
                    break;
                default:
                    // Nothing of the section to press; the temperature limit is as usual.
                    Assert.False(board.NameBox.IsEnabled);
                    Assert.True(board.Button("Apply").IsEnabled);
                    Assert.True(board.Slider.IsEnabled);
                    break;
            }
        });
    }

    [Fact]
    public async Task WithNothingToStoreTheLineUnderTheBoxSaysWhySaveIsOffAndFits()
    {
        // The temperature limit cannot be set; the power limit could be, but nothing is applied
        // and no slider was moved.
        await using var session = await TuningSession.StartAsync(
            s =>
            {
                s.Tuning.ServeLimits();
                s.Tuning.Control(control =>
                {
                    control["state"] = "read_only";
                    control["note"] = "this driver offers no way to set it";
                });
            },
            ui: WpfHost.Ui);

        var board = await ShowAsync(session, Widths[0]);
        foreach (var width in Widths)
        {
            var (texts, problems) = await session.Ui.RunAsync(async () =>
            {
                board.Layout(width);
                await Idle();
                board.Layout();
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    board.Save(folder, $"profiles-nothing-to-save-{width:0}");
                }

                return (board.ShownTexts(), board.Problems());
            });

            Assert.Equal(
                [SaveLabel, ViewModels.TuningViewModel.NothingToSave],
                texts.SkipWhile(text => text != SaveLabel).Take(2));
            Assert.True(problems.Count == 0, $"At {width:0} px wide: {string.Join("; ", problems)}.");
        }

        await session.Ui.Run(() =>
        {
            Assert.True(board.NameBox.IsEnabled);
            Assert.False(board.Button("Save as profile").IsEnabled);
        });
    }

    /// <summary>Collects what WPF reports about bindings that do not work.</summary>
    private sealed class BindingReports : TraceListener
    {
        public List<string> Messages { get; } = [];

        public override void Write(string? message) => Messages.Add(message ?? string.Empty);

        public override void WriteLine(string? message) => Messages.Add(message ?? string.Empty);
    }

    [Fact]
    public async Task EveryBindingOfTheCardFindsItsProperty()
    {
        await using var session = await TuningSession.StartAsync(
            s =>
            {
                s.Tuning.AddProfile("Quiet", 80000, "kept", applyAtStart: true);
                s.Tuning.AddProfile("Cooler", 76000, "failed", detail: FakeTuning.DroppedOnTrial);
                s.Tuning.ApplyProfileElsewhere("Quiet");
            },
            ui: WpfHost.Ui);
        var reports = new BindingReports();

        await session.Ui.RunAsync(async () =>
        {
            PresentationTraceSources.Refresh();
            var before = PresentationTraceSources.DataBindingSource.Switch.Level;
            PresentationTraceSources.DataBindingSource.Switch.Level = SourceLevels.Error;
            PresentationTraceSources.DataBindingSource.Listeners.Add(reports);
            try
            {
                var board = new LaidOutDashboard(session.Window, Widths[1]);
                await Idle();
                board.Layout();
                // A binding that names a property a row does not have, to prove that such a
                // mistake would be seen here.
                var probe = new System.Windows.Controls.TextBlock { DataContext = session.Card.Profiles[0] };
                probe.SetBinding(System.Windows.Controls.TextBlock.TextProperty, "NoSuchPropertyOfARow");
                await Idle();
            }
            finally
            {
                PresentationTraceSources.DataBindingSource.Listeners.Remove(reports);
                PresentationTraceSources.DataBindingSource.Switch.Level = before;
            }
        });

        var pathErrors = reports.Messages.Where(m => m.Contains("path error", StringComparison.Ordinal)).ToList();
        Assert.Contains(pathErrors, m => m.Contains("NoSuchPropertyOfARow", StringComparison.Ordinal));
        Assert.DoesNotContain(pathErrors, m => !m.Contains("NoSuchPropertyOfARow", StringComparison.Ordinal));
    }

    [Fact]
    public async Task TheWindowGivesTheCardItsQuestionForDeleting()
    {
        // Without it the card has nobody to ask, and Delete would do nothing at all. The
        // window is built and never shown; it connects to nothing.
        var asks = await WpfHost.Ui.Run(() =>
        {
            var window = new MainWindow();
            try
            {
                return ((ViewModels.MainViewModel)window.DataContext).TuningCard.ConfirmDelete is not null;
            }
            finally
            {
                window.Close();
            }
        });

        Assert.True(asks);
    }

    [Fact]
    public async Task TheButtonsOfARowAskTheServiceForTheirOwnProfile()
    {
        await using var session = await TuningSession.StartAsync(
            s =>
            {
                s.Tuning.AddProfile("Quiet", 80000);
                s.Tuning.AddProfile("Cooler", 76000);
            },
            ui: WpfHost.Ui);
        var board = await ShowAsync(session, Widths[1]);
        var quiet = session.Tuning.Stored("Quiet")!["id"]!.GetValue<string>();
        var cooler = session.Tuning.Stored("Cooler")!["id"]!.GetValue<string>();

        // Apply on the second row applies the second profile.
        await session.Ui.Run(() => Click(board.RowButton("Cooler", "Apply")));
        await session.Ui.Until(
            () => session.Card.ProfileMessage.StartsWith("Applied the profile Cooler", StringComparison.Ordinal),
            "the card shows that the profile was applied");
        Assert.Equal(cooler, Assert.Single(session.Tuning.Requests(Methods.Apply))["params"]!["profile"]!.GetValue<string>());
        await session.Ui.RunAsync(async () =>
        {
            await Idle();
            board.Layout();
            Assert.Equal(76, board.Slider.Value);
            Assert.True(board.RowButton("Cooler", "Keep").IsEnabled);
            Assert.False(board.RowButton("Cooler", "Delete").IsEnabled);
            Assert.False(board.RowButton("Quiet", "Keep").IsEnabled);
            Assert.Contains("Applied now", board.ShownTexts());
        });

        // Keep on that row keeps it.
        await session.Ui.Run(() => Click(board.RowButton("Cooler", "Keep")));
        await session.Ui.Until(
            () => session.Card.ProfileMessage.StartsWith("Kept the profile Cooler", StringComparison.Ordinal),
            "the card shows that the profile was kept");
        Assert.Equal(1, session.Tuning.Count(Methods.Keep));

        // Delete on the first row asks about the first profile, and deletes it on a yes.
        await session.Ui.Run(() => Click(board.RowButton("Quiet", "Delete")));
        await session.Ui.Until(() => session.Card.Profiles.Count == 1, "the row is gone");
        Assert.Equal(["Delete the profile Quiet?"], session.Questions);
        Assert.Equal(quiet, Assert.Single(session.Tuning.Requests(Methods.DeleteProfile))["params"]!["id"]!.GetValue<string>());
        await session.Ui.RunAsync(async () =>
        {
            await Idle();
            board.Layout();
            Assert.DoesNotContain("Quiet", board.ShownTexts());
            Assert.Contains("Deleted the profile Quiet.", board.ShownTexts());
            Assert.Empty(board.Problems());
        });
    }

    [Fact]
    public async Task TheBoxShowsWhatTheServiceHasStoredBeforeDuringAndAfterAClick()
    {
        await using var session = await TuningSession.StartAsync(
            s => s.Tuning.AddProfile("Quiet", 80000, "kept"), ui: WpfHost.Ui);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var refuse = false;
        session.Tuning.Respond = async request =>
        {
            if (request["method"]!.GetValue<string>() != Methods.PutProfile) return null;
            await release.Task;
            return refuse ? FakeService.Error("access_denied") : null;
        };
        var board = await ShowAsync(session, Widths[1]);
        await session.Ui.Run(() =>
        {
            Assert.False(board.RowBox("Quiet").IsChecked);
            Assert.True(board.RowBox("Quiet").IsEnabled);
        });

        // A click ticks the box by itself. The card asks the service for that, and until the
        // answer is in the box shows what is stored: not ticked, and not to be clicked again.
        await session.Ui.Run(() => Click(board.RowBox("Quiet")));
        await session.Ui.Until(() => session.Tuning.Count(Methods.PutProfile) == 1, "the request was sent");
        await session.Ui.Run(() =>
        {
            Assert.False(board.RowBox("Quiet").IsChecked);
            Assert.False(board.RowBox("Quiet").IsEnabled);
        });
        Assert.True(session.Tuning.Requests(Methods.PutProfile)[0]["params"]!["profile"]!["apply_at_start"]!.GetValue<bool>());

        release.SetResult();
        await session.Ui.Until(() => board.RowBox("Quiet").IsChecked == true, "the box shows the stored mark");
        await session.Ui.Run(() => Assert.True(board.RowBox("Quiet").IsEnabled));

        // A click that the service refuses: the box goes back to what is stored, ticked.
        refuse = true;
        await session.Ui.Run(() => Click(board.RowBox("Quiet")));
        await session.Ui.Until(
            () => session.Card.ProfileMessage.StartsWith("Not permitted", StringComparison.Ordinal),
            "the refusal is shown");
        Assert.False(session.Tuning.Requests(Methods.PutProfile)[1]["params"]!["profile"]!["apply_at_start"]!.GetValue<bool>());
        await session.Ui.RunAsync(async () =>
        {
            await Idle();
            Assert.True(board.RowBox("Quiet").IsChecked);
            Assert.True(board.RowBox("Quiet").IsEnabled);
        });
    }

    [Fact]
    public async Task TheNameBoxAndItsButtonSaveTheSlidersValue()
    {
        await using var session = await TuningSession.StartAsync(ui: WpfHost.Ui);
        var board = await ShowAsync(session, Widths[0]);

        await session.Ui.RunAsync(async () =>
        {
            // The user moves the slider and types a name; the card has both as they change.
            board.Slider.Value = 81;
            board.NameBox.Text = "Evening";
            await Idle();
            Assert.Equal("Evening", session.Card.ProfileName);
            Click(board.Button("Save as profile"));
        });
        await session.Ui.Until(() => session.Card.Profiles.Count == 1, "the new profile is listed");

        var sent = Assert.Single(session.Tuning.Requests(Methods.PutProfile));
        Assert.Equal(
            "{\"profile\":{\"id\":null,\"name\":\"Evening\",\"gpu\":\"pci-10de-2860-0100\"," +
            "\"values\":{\"gpu_temp_limit_mc\":81000},\"apply_at_start\":false}}",
            sent["params"]!.ToJsonString());
        await session.Ui.RunAsync(async () =>
        {
            await Idle();
            board.Layout();
            // The box is free for the next name, and the row is there with its controls.
            Assert.Equal("", board.NameBox.Text);
            Assert.Equal(81, board.Slider.Value);
            Assert.True(board.RowButton("Evening", "Apply").IsEnabled);
            Assert.False(board.RowBox("Evening").IsChecked);
            Assert.Equal(
                [
                    "Profiles", "Evening", "GPU temperature limit 81 °C", "Not tried yet.", BoxLabel, SaveLabel,
                    "Saved the profile Evening: GPU temperature limit 81 °C.", AtStartNote,
                ],
                board.ShownTexts().SkipWhile(text => text != "Profiles"));
            Assert.Empty(board.Problems());
        });
        Assert.Equal(0, session.Tuning.Count(Methods.Apply));
    }
}
