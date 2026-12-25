using System.IO;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The user's ordinary rights (docs/ARCHITECTURE.md, "A window that runs as administrator loses
/// nothing"), as they are borrowed from the desktop. A test has no administrator's rights to put
/// aside, so what is seen here is that the borrowed ones are the user's own and that they do the
/// work. Without a desktop, as on a build server, there is nothing to borrow.
/// </summary>
public sealed class UserRightsTests : IDisposable
{
    private readonly string _folder = Directory.CreateTempSubdirectory("gputuner-rights-").FullName;

    public void Dispose() => Directory.Delete(_folder, recursive: true);

    [Fact]
    public void AnOrdinaryWindowUsesItsOwn()
    {
        if (Elevation.IsElevated) return;
        Assert.True(UserRights.AreThere);
        Assert.Equal(TokenImpersonationLevel.None, UserRights.With(() => WindowsIdentity.GetCurrent().ImpersonationLevel));
    }

    [Fact]
    public void WhatTheDesktopLendsIsTheUsersAndReadsAndWritesTheFiles()
    {
        using var token = UserRights.TakeFromTheDesktop();
        if (token is null) return;
        Assert.False(UserRights.IsRaised(token));
        using var own = WindowsIdentity.GetCurrent();
        var file = Path.Combine(_folder, "deeper", "tray.json");
        var (user, level) = WindowsIdentity.RunImpersonated(token, () =>
        {
            using var acting = WindowsIdentity.GetCurrent();
            Assert.True(new TraySettings { Enabled = true }.Save(Path.GetDirectoryName(file)!));
            Assert.True(TraySettings.Load(Path.GetDirectoryName(file)!).Enabled);
            return (acting.User, acting.ImpersonationLevel);
        });
        Assert.Equal((own.User, TokenImpersonationLevel.Impersonation), (user, level));
        Assert.True(File.Exists(file));
        // Only for the length of the call.
        using var after = WindowsIdentity.GetCurrent();
        Assert.Equal(TokenImpersonationLevel.None, after.ImpersonationLevel);
    }

    /// <summary>It has the rights of the process it is a child of, so whose child it is decides.</summary>
    [Fact]
    public void AProgramStartedFromTheDesktopIsTheDesktopsChild()
    {
        const uint noWindow = 0x08000000;
        using var token = UserRights.TakeFromTheDesktop();
        if (token is null) return;
        Assert.Null(UserRights.StartFromTheDesktop(Path.Combine(_folder, "none.exe"), noWindow));
        // A console without a window, which waits for a line that never comes.
        using var started = UserRights.StartFromTheDesktop(Path.Combine(Environment.SystemDirectory, "cmd.exe"), noWindow);
        Assert.NotNull(started);
        try
        {
            var facts = new IntPtr[6];
            Assert.Equal(0, NtQueryInformationProcess(started, 0, facts, facts.Length * IntPtr.Size, out _));
            GetWindowThreadProcessId(GetShellWindow(), out var desktop);
            // PROCESS_BASIC_INFORMATION: the last field is the parent's id.
            Assert.Equal((nint)desktop, facts[5]);
        }
        finally
        {
            // By the handle it came with, never by its number, which another process may have by then.
            TerminateProcess(started, 0);
        }
    }

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetShellWindow();

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool TerminateProcess(SafeProcessHandle process, uint code);

    [DllImport("ntdll.dll", ExactSpelling = true)]
    private static extern int NtQueryInformationProcess(SafeProcessHandle process, int what, [Out] IntPtr[] facts, int size, out int needed);
}
