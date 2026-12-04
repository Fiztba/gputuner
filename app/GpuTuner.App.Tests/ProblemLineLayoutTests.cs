using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using GpuTuner.App.ViewModels;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The bar that says something went wrong, in the real main window's layout: above the page, one
/// short line on the main level, the full line in its Details, wrapped and not clipped at the
/// window's smallest size, with its button to close it. The window is built and laid out, never
/// shown, and connects to nothing.
/// Set the environment variable GPUTUNER_TEST_SHOTS to a folder to have a picture saved there.
/// </summary>
public sealed class ProblemLineLayoutTests
{
    private static async Task Idle() => await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);

    [Theory]
    [InlineData(704, 441)]
    [InlineData(1084, 681)]
    public async Task TheBarStandsAboveThePageItsDetailsWrapAndItClosesWithItsButton(double width, double height)
    {
        await WpfHost.Ui.RunAsync(async () =>
        {
            var window = new MainWindow();
            try
            {
                var model = (MainViewModel)window.DataContext;
                var root = (FrameworkElement)window.Content;
                var area = (StackPanel)window.Shell.FindName("ProblemArea");
                var bar = (Controls.InfoBar)window.Shell.FindName("ProblemBar");
                var details = (Expander)window.Shell.FindName("ProblemDetails");
                var text = (TextBlock)window.Shell.FindName("ProblemText");

                void Layout()
                {
                    root.Measure(new Size(width, height));
                    root.Arrange(new Rect(0, 0, width, height));
                    root.UpdateLayout();
                }

                Layout();
                Assert.Equal(Visibility.Collapsed, area.Visibility);

                model.ShowEvent(() => throw new InvalidOperationException("the card could not take it"));
                await Idle();
                Layout();

                Assert.Equal(Visibility.Visible, area.Visibility);
                Assert.Equal(Controls.StateKind.Problem, bar.Kind);
                Assert.Equal(MainViewModel.ProblemTitleText, bar.Title);
                Assert.Equal(MainViewModel.EventProblemShort, bar.Message);
                Assert.True(MainViewModel.EventProblemShort.Length <= 110);
                Assert.False(details.IsExpanded);
                details.IsExpanded = true;
                await Idle();
                Layout();
                Assert.Equal(model.ProblemLine, text.Text);
                var box = text.TransformToAncestor(root).TransformBounds(new Rect(text.RenderSize));
                Assert.True(box.Left >= 0 && box.Right <= width, $"the line runs past the window: {box}");
                Assert.True(box.Top >= 0 && box.Bottom <= height, $"the line runs past the window: {box}");
                // Wrapped, not cut: the whole text has the room it asks for.
                Assert.True(text.ActualHeight >= text.DesiredSize.Height - 0.5);
                if (width <= 720) Assert.True(text.ActualHeight > text.FontSize * 2, "the line should wrap at the smallest size");
                if (Environment.GetEnvironmentVariable("GPUTUNER_TEST_SHOTS") is { Length: > 0 } folder)
                {
                    Save(root, width, height, folder, $"problem-line-{width}");
                }

                var close = (Button)window.Shell.FindName("DismissProblemButton");
                Assert.Equal("Close", close.Content);
                close.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
                await Idle();
                Layout();
                Assert.False(model.HasProblemLine);
                Assert.Equal(Visibility.Collapsed, area.Visibility);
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
