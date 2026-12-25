using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// One window for each Windows session (docs/ARCHITECTURE.md, "The tray icon and profile
/// shortcuts"), under a name of the test's own: who gives way to whom. No window is shown.
/// </summary>
public sealed class SingleWindowTests : IDisposable
{
    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(10);

    private readonly string _name = @"Local\GPUTuner2.Tests." + Guid.NewGuid().ToString("N");
    private readonly List<SingleWindow> _windows = [];

    public void Dispose() => _windows.ForEach(window => window.Dispose());

    private (SingleWindow Window, SemaphoreSlim Brought) New(bool elevated = false)
    {
        var brought = new SemaphoreSlim(0);
        var window = new SingleWindow(elevated, () => brought.Release(), _name);
        _windows.Add(window);
        return (window, brought);
    }

    [Fact]
    public void ASecondStartBringsTheOpenWindowToTheFrontAndEnds()
    {
        var (first, brought) = New();
        Assert.True(first.Begin());
        for (var i = 0; i < 2; i++)
        {
            Assert.False(New().Window.Begin());
            Assert.True(brought.Wait(Patience));
        }

        // A window that starts itself again makes room first.
        first.Release();
        Assert.True(New().Window.Begin());
    }

    [Fact]
    public void AStartAsAdministratorGivesWayOnlyToAWindowWithThoseRights()
    {
        var (ordinary, broughtOrdinary) = New();
        Assert.True(ordinary.Begin());
        var (administrators, broughtAdministrators) = New(elevated: true);
        Assert.True(administrators.Begin());
        Assert.False(New(elevated: true).Window.Begin());
        Assert.True(broughtAdministrators.Wait(Patience));
        // The one with more rights is the one to show.
        Assert.False(New().Window.Begin());
        Assert.True(broughtAdministrators.Wait(Patience));
        Assert.Equal(0, broughtOrdinary.CurrentCount);
    }

    [Fact]
    public void TheNamesAreTheOnesTheIconUses()
    {
        var folder = AppContext.BaseDirectory;
        while (!System.IO.File.Exists(System.IO.Path.Combine(folder, "Cargo.toml"))) folder = System.IO.Path.GetDirectoryName(folder)!;
        string Source(string name) => System.IO.File.ReadAllText(System.IO.Path.Combine(folder, "crates", "gt-overlay", "src", name));
        string Rust(string name) => $"w!(\"{name.Replace(@"\", @"\\")}\")";
        Assert.Contains(Rust(SingleWindow.EventName), Source("open.rs"), StringComparison.Ordinal);
        Assert.Contains(Rust(SingleWindow.EventName + SingleWindow.Administrator), Source("open.rs"), StringComparison.Ordinal);
        Assert.Contains(Rust(OverlayProgram.WindowClass), Source("window.rs"), StringComparison.Ordinal);
        Assert.Contains(Rust(OverlayProgram.PauseMessage), Source("window.rs"), StringComparison.Ordinal);
    }
}
