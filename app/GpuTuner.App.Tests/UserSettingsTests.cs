using System.IO;
using System.Text;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The per-user settings file is read with a cap and without letting anything escape; an
/// elevated window neither takes the acknowledgement from it nor writes it; a window that is
/// not elevated refuses a settings folder that is a junction. Temporary folders only.
/// </summary>
public sealed class UserSettingsTests : IDisposable
{
    private readonly string _root =
        Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), "gputuner-settings-" + Guid.NewGuid().ToString("N"))).FullName;

    public void Dispose() => ProgramPlaceTests.RemoveTree(_root);

    private string Folder => Path.Combine(_root, "GPUTuner2");

    private string FilePath => Path.Combine(Folder, "settings.json");

    private static string Acknowledged(string padding = "") =>
        "{\"acknowledged_warning_version\": " + UserSettings.CurrentWarningVersion +
        ", \"acknowledged_hardware_key\": \"hw\"}" + padding;

    private void WriteFile(string text)
    {
        Directory.CreateDirectory(Folder);
        File.WriteAllText(FilePath, text, new UTF8Encoding(false));
    }

    [Fact]
    public void AFileOfAtMost64KiBIsRead()
    {
        var text = Acknowledged();
        WriteFile(text + new string(' ', UserSettings.MaxBytes - text.Length));
        Assert.Equal(UserSettings.MaxBytes, new FileInfo(FilePath).Length);
        Assert.True(UserSettings.Load(FilePath).IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));
    }

    [Fact]
    public void ALargerFileCountsAsUnreadable()
    {
        var text = Acknowledged();
        WriteFile(text + new string(' ', UserSettings.MaxBytes + 1 - text.Length));
        var read = UserSettings.Load(FilePath);
        Assert.False(read.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));
        Assert.Equal(0, read.AcknowledgedWarningVersion);
    }

    [Fact]
    public void AHugeFileIsNotReadAndEndsNothing()
    {
        Directory.CreateDirectory(Folder);
        using (var stream = new FileStream(FilePath, FileMode.CreateNew))
        {
            stream.SetLength(64L * 1024 * 1024); // 64 MiB of zeros; it is never read
        }

        Assert.Equal(0, UserSettings.Load(FilePath).AcknowledgedWarningVersion);
    }

    [Theory]
    [InlineData("not json at all")]
    [InlineData("{\"acknowledged_warning_version\": \"two\"}")]
    [InlineData("{\"acknowledged_warning_version\": 99999999999999999999}")]
    [InlineData("[1, 2, 3]")]
    [InlineData("\u0000\u0001\u0002")]
    [InlineData("")]
    public void NothingInTheFileThrows(string text)
    {
        WriteFile(text);
        Assert.Equal(0, UserSettings.Load(FilePath).AcknowledgedWarningVersion);
    }

    [Fact]
    public void AFolderWhereTheFileShouldBeThrowsNothing()
    {
        Directory.CreateDirectory(FilePath);
        Assert.Equal(0, UserSettings.Load(FilePath).AcknowledgedWarningVersion);
        Assert.False(UserSettings.Load(FilePath).Save(FilePath));
    }

    [Fact]
    public void AnElevatedWindowDoesNotTakeTheAcknowledgementFromTheFile()
    {
        WriteFile(Acknowledged());
        Assert.True(UserSettings.ForWindow(elevated: false, FilePath)
            .IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));
        var elevated = UserSettings.ForWindow(elevated: true, FilePath);
        Assert.False(elevated.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));
        Assert.False(elevated.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, null));
    }

    [Fact]
    public void AnElevatedWindowWritesNothing()
    {
        var elevated = UserSettings.ForWindow(elevated: true, FilePath);
        elevated.AcknowledgeWarning(UserSettings.CurrentWarningVersion, "hw");
        Assert.False(elevated.Save(FilePath));
        Assert.False(Directory.Exists(Folder));
        // What was acknowledged stays for this run, in memory.
        Assert.True(elevated.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));

        WriteFile("{}");
        Assert.False(elevated.Save(FilePath));
        Assert.Equal("{}", File.ReadAllText(FilePath));
    }

    [Fact]
    public void AWindowThatIsNotElevatedWritesAsBefore()
    {
        var settings = UserSettings.ForWindow(elevated: false, FilePath);
        settings.AcknowledgeWarning(UserSettings.CurrentWarningVersion, "hw");
        Assert.True(settings.Save(FilePath));
        Assert.False(File.Exists(FilePath + ".tmp"));
        Assert.True(UserSettings.Load(FilePath).IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));
        settings.AcknowledgedWarningVersion = 0;
        Assert.True(settings.Save(FilePath));
        Assert.Equal(0, UserSettings.Load(FilePath).AcknowledgedWarningVersion);
    }

    [Fact]
    public void ASettingsFolderThatIsAJunctionIsRefusedAndTheSettingsStayInMemory()
    {
        var elsewhere = Directory.CreateDirectory(Path.Combine(_root, "elsewhere")).FullName;
        ProgramPlaceTests.MakeJunction(Folder, elsewhere);

        var settings = UserSettings.ForWindow(elevated: false, FilePath);
        settings.AcknowledgeWarning(UserSettings.CurrentWarningVersion, "hw");
        Assert.False(settings.Save(FilePath));
        Assert.Empty(Directory.GetFileSystemEntries(elsewhere));
        Assert.True(settings.IsWarningAcknowledged(UserSettings.CurrentWarningVersion, "hw"));
        Assert.True(settings.KeptInMemory);

        // For the rest of the run, even once the junction is gone.
        Directory.Delete(Folder);
        Assert.False(settings.Save(FilePath));
        Assert.False(File.Exists(FilePath));
    }

    [Fact]
    public void ATemporaryFileThatIsAJunctionIsRefused()
    {
        Directory.CreateDirectory(Folder);
        var elsewhere = Directory.CreateDirectory(Path.Combine(_root, "elsewhere")).FullName;
        ProgramPlaceTests.MakeJunction(FilePath + ".tmp", elsewhere);
        var settings = UserSettings.ForWindow(elevated: false, FilePath);
        Assert.False(settings.Save(FilePath));
        Assert.True(settings.KeptInMemory);
        Assert.Empty(Directory.GetFileSystemEntries(elsewhere));
    }
}
