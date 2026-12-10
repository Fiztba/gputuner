using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// A window whose program was replaced while it was open (docs/ARCHITECTURE.md, "A window that
/// was replaced says so and offers to start again"): what counts as replaced, when the window
/// looks, the bar and its button in the real main window's layout, and what "Restart" does. No
/// test reads the test process's own file or starts a process: each puts its own functions in.
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have pictures saved there.
/// </summary>
public sealed class ReplacedWindowTests
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private static readonly ProgramFile Before = new(new DateTime(2026, 12, 9, 22, 13, 46, DateTimeKind.Utc), 132_800_894);
    private static readonly ProgramFile After = new(new DateTime(2026, 12, 10, 9, 1, 0, DateTimeKind.Utc), 132_868_478);

    private static MainViewModel Model(Func<ProgramFile?> read)
    {
        var model = new MainViewModel(action => action(), "GPUTuner2.Tests.Nobody." + Guid.NewGuid().ToString("N"))
        {
            ReadProgram = read,
            StartAgain = () => throw new InvalidOperationException("no test starts a process"),
        };
        model.TuningCard.ShutDown = () => throw new InvalidOperationException("no test ends the application");
        return model;
    }

    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    [Fact]
    public async Task TheSameFileIsNoUpdateAndAnotherTimeOrLengthIsOne()
    {
        ProgramFile? now = Before;
        await using var same = Model(() => now);
        same.NoteProgram();
        same.CheckReplaced();
        Assert.False(same.IsReplaced);

        // Written again, the same length.
        now = Before with { WrittenUtc = After.WrittenUtc };
        same.CheckReplaced();
        Assert.True(same.IsReplaced);
        Assert.Equal(
            ("GPUTuner was updated", "This window is from before the update.", "Restart"),
            (same.ReplacedTitle, same.ReplacedMessage, same.RestartText));

        // Another length at the same time.
        ProgramFile? other = Before;
        await using var length = Model(() => other);
        length.NoteProgram();
        other = Before with { Length = After.Length };
        length.CheckReplaced();
        Assert.True(length.IsReplaced);
    }

    [Fact]
    public async Task AFileThatIsGoneOrCannotBeReadSaysNothingAndOnceFoundItStays()
    {
        ProgramFile? now = Before;
        var broken = false;
        await using var model = Model(() => broken ? throw new IOException("in use") : now);
        model.NoteProgram();

        // Removed: not an update.
        now = null;
        model.CheckReplaced();
        Assert.False(model.IsReplaced);
        // Not readable: nothing, and nothing thrown.
        broken = true;
        model.CheckReplaced();
        Assert.False(model.IsReplaced);

        broken = false;
        now = After;
        model.CheckReplaced();
        Assert.True(model.IsReplaced);
        // The first file back in its place does not take the bar away: this window ran through an update.
        now = Before;
        model.CheckReplaced();
        Assert.True(model.IsReplaced);
    }

    [Fact]
    public async Task AWindowThatNeverNotedItsFileOrCouldNotReadItThenFindsNothing()
    {
        ProgramFile? now = After;
        await using var never = Model(() => now);
        never.CheckReplaced();
        Assert.False(never.IsReplaced);

        ProgramFile? unread = null;
        await using var blind = Model(() => unread);
        blind.NoteProgram();
        unread = After;
        blind.CheckReplaced();
        Assert.False(blind.IsReplaced);
        // The file is noted once: a later note does not move what the window started from.
        blind.NoteProgram();
        unread = Before;
        blind.CheckReplaced();
        Assert.False(blind.IsReplaced);
    }

    [Fact]
    public async Task SomethingGoingWrongHasTheWindowLook()
    {
        ProgramFile? now = Before;
        await using var model = Model(() => now);
        model.NoteProgram();
        now = After;
        Assert.False(model.IsReplaced);

        model.ReportProblem(new InvalidOperationException("Sequence contains no elements"));

        Assert.True(model.IsReplaced);
        Assert.True(model.HasProblemLine);
        Assert.Equal("The window hit an error", model.ProblemTitle);
        Assert.Equal("What it shows may be out of date. Close and reopen GPUTuner to be sure.", model.ProblemShort);
        Assert.StartsWith(
            "The window hit an error and did not finish what it was doing. This is a fault in the window, not in " +
            "the GPU or the service. What it shows may be incomplete until it reads again. (Details: Sequence contains no elements.)",
            model.ProblemLine);

        model.ShowEvent(() => throw new InvalidOperationException("the card could not take it"));
        Assert.Equal("It could not show an update from the service. The next update puts it right.", model.ProblemShort);
    }

    [Fact]
    public async Task ASessionThatBeginsHasTheWindowLook()
    {
        await using var service = new FakeService();
        ProgramFile? now = Before;
        await using var window = new MainViewModel(action => action(), service.PipeName)
        {
            ReadProgram = () => now,
            StartAgain = () => throw new InvalidOperationException("no test starts a process"),
        };
        window.NoteProgram();
        // The update: the service is stopped, the files are replaced, the service starts.
        now = After;
        window.Start();
        Assert.False(window.IsReplaced);

        var pipe = await service.AcceptAsync();
        var serving = FakeService.ServeAsync(pipe);
        var clock = Stopwatch.StartNew();
        while (!window.IsConnected)
        {
            Assert.True(clock.Elapsed < Patience, "Timed out waiting until the window is connected.");
            await Task.Delay(20);
        }

        Assert.True(window.IsReplaced);
        await window.DisposeAsync();
        _ = serving;
    }

    [Fact]
    public async Task RestartStartsTheProgramAndThenEndsThisWindowAndSaysSoWhenItDidNotStart()
    {
        ProgramFile? now = Before;
        var starts = 0;
        var ends = 0;
        var outcome = false;
        await using var model = Model(() => now);
        model.StartAgain = () =>
        {
            starts++;
            return outcome;
        };
        model.TuningCard.ShutDown = () => ends++;
        model.NoteProgram();
        now = After;
        model.CheckReplaced();

        // It did not start: the window goes on and says what to do.
        model.RestartWindow();
        Assert.Equal((1, 0), (starts, ends));
        Assert.Equal("It could not be restarted. Close it and open GPUTuner again.", model.ReplacedMessage);
        Assert.True(model.IsReplaced);

        // Starting it threw: the same.
        model.StartAgain = () => throw new System.ComponentModel.Win32Exception(5);
        model.RestartWindow();
        Assert.Equal(0, ends);
        Assert.Equal(MainViewModel.NotRestartedText, model.ReplacedMessage);

        // It started: this window ends, once, after the start.
        model.StartAgain = () =>
        {
            starts++;
            Assert.Equal(0, ends);
            return true;
        };
        model.RestartWindow();
        Assert.Equal((2, 1), (starts, ends));
    }

    [Theory]
    [InlineData(704, 441)]
    [InlineData(1084, 681)]
    public async Task TheBarStandsAboveThePageAndAboveTheBarForAnErrorAndItsButtonRestarts(double width, double height)
    {
        await WpfHost.Ui.RunAsync(async () =>
        {
            var window = new MainWindow();
            try
            {
                var model = (MainViewModel)window.DataContext;
                ProgramFile? now = Before;
                var starts = 0;
                var ends = 0;
                model.ReadProgram = () => now;
                model.StartAgain = () =>
                {
                    starts++;
                    return true;
                };
                model.TuningCard.ShutDown = () => ends++;
                var root = (FrameworkElement)window.Content;
                var bar = (Controls.InfoBar)window.Shell.FindName("ReplacedBar");
                var problem = (StackPanel)window.Shell.FindName("ProblemArea");
                var button = (Button)window.Shell.FindName("RestartWindowButton");

                void Layout()
                {
                    root.Measure(new Size(width, height));
                    root.Arrange(new Rect(0, 0, width, height));
                    root.UpdateLayout();
                }

                Layout();
                Assert.Equal(Visibility.Collapsed, bar.Visibility);

                model.NoteProgram();
                now = After;
                model.ReportProblem(new InvalidOperationException("Sequence contains no elements"));
                await Idle();
                Layout();

                Assert.Equal(Visibility.Visible, bar.Visibility);
                Assert.Equal(Controls.StateKind.Attention, bar.Kind);
                Assert.Equal(MainViewModel.ReplacedTitleText, bar.Title);
                Assert.Equal(MainViewModel.ReplacedText, bar.Message);
                Assert.Equal("Restart", button.Content);
                var box = bar.TransformToAncestor(root).TransformBounds(new Rect(bar.RenderSize));
                var below = problem.TransformToAncestor(root).TransformBounds(new Rect(problem.RenderSize));
                Assert.True(box.Left >= 0 && box.Right <= width && box.Top >= 0, $"the bar runs past the window: {box}");
                Assert.True(box.Bottom <= below.Top, $"the bar for an error stands under it: {box} and {below}");
                var reach = button.TransformToAncestor(root).TransformBounds(new Rect(button.RenderSize));
                Assert.True(reach.Right <= width && reach.Width > 0, $"the button is not whole: {reach}");
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    Save(root, width, height, Path.Combine(folder, "p64"), $"replaced-window-{width}");
                }

                button.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
                Assert.Equal((1, 1), (starts, ends));
            }
            finally
            {
                window.Close();
            }
        });
    }

    private static void Save(FrameworkElement root, double width, double height, string folder, string name)
    {
        Directory.CreateDirectory(folder);
        var bitmap = new RenderTargetBitmap((int)width, (int)height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(root);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var file = File.Create(Path.Combine(folder, name + ".png"));
        encoder.Save(file);
    }
}
