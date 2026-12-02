using System.Diagnostics;
using System.IO;
using System.Security.AccessControl;
using System.Security.Principal;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The trust check of the window's own place, as a pure judgement over made-up security
/// descriptors (SDDL), and the one function that reads them, on temporary folders only (and
/// one read of the Program Files folder's security, which changes nothing).
/// </summary>
public sealed class ProgramPlaceTests
{
    private const string Program = @"C:\Program Files\GPUTuner2\gputuner-window.exe";
    private const string Folder = @"C:\Program Files\GPUTuner2";
    private const string Parent = @"C:\Program Files";

    /// <summary>An account of an ordinary user, as File Explorer's "Continue" adds it.</summary>
    private const string OwnAccount = "S-1-5-21-1111111111-2222222222-3333333333-1001";

    /// <summary>The installed window: what install writes (SYSTEM and Administrators in full, Users read and run).</summary>
    private const string InstalledFile = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";

    /// <summary>The program folder as install creates it: inherited full control for the two, Users list and enter on the folder only.</summary>
    private const string InstalledFolder = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a9;;;BU)";

    /// <summary>The Program Files folder as Windows ships it.</summary>
    private const string ProgramFiles =
        "O:" + ProgramPlace.TrustedInstallerSid + "D:P(A;;FA;;;" + ProgramPlace.TrustedInstallerSid + ")" +
        "(A;CIIO;GA;;;" + ProgramPlace.TrustedInstallerSid + ")(A;;0x1301bf;;;SY)(A;OICIIO;GA;;;SY)" +
        "(A;;0x1301bf;;;BA)(A;OICIIO;GA;;;BA)(A;;0x1200a9;;;BU)(A;OICIIO;GXGR;;;BU)(A;OICIIO;GA;;;CO)" +
        "(A;;0x1200a9;;;AC)(A;OICIIO;GXGR;;;AC)";

    private static PlaceEntry File(string sddl, uint links = 1, FileAttributes attributes = FileAttributes.Archive) =>
        new(Program, attributes, links, new RawSecurityDescriptor(sddl));

    private static PlaceEntry Dir(string sddl, string path = Folder, FileAttributes attributes = FileAttributes.Directory) =>
        new(path, attributes, 1, new RawSecurityDescriptor(sddl));

    private static PlaceVerdict Judge(
        string file = InstalledFile, string folder = InstalledFolder, string parent = ProgramFiles) =>
        ProgramPlace.Judge(File(file), Dir(folder), Dir(parent, Parent));

    [Fact]
    public void TheInstalledPlacePasses()
    {
        var verdict = Judge();
        Assert.True(verdict.Trusted, verdict.Reason);
        Assert.Equal(Program, verdict.Program);
    }

    [Fact]
    public void ReadAndRunForUsersPasses()
    {
        Assert.Equal(0u, 0x1200a9 & ProgramPlace.WriteRights);
        Assert.True(Judge(folder: "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)").Trusted);
    }

    [Fact]
    public void TheRightsAreTheRustSets()
    {
        Assert.Equal(0x500D_0156u, ProgramPlace.WriteRights);
        Assert.Equal(0x100D_0040u, ProgramPlace.ParentForbiddenRights);
    }

    [Theory]
    [InlineData("SY", true)]
    [InlineData("BA", true)]
    [InlineData(ProgramPlace.TrustedInstallerSid, false)]
    [InlineData("BU", false)]
    [InlineData(OwnAccount, false)]
    public void OnlySystemOrAdministratorsMayOwnTheProgramAndItsFolder(string owner, bool passes)
    {
        var file = Judge(file: $"O:{owner}D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)");
        var folder = Judge(folder: $"O:{owner}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a9;;;BU)");
        Assert.Equal(passes, file.Trusted);
        Assert.Equal(passes, folder.Trusted);
        if (passes) return;
        Assert.Equal(Program, file.Path);
        Assert.Equal(Folder, folder.Path);
        Assert.Contains("not by SYSTEM or Administrators", folder.Reason);
    }

    [Fact]
    public void TheFolderAboveMayBeOwnedByTrustedInstallerButNotByAUser()
    {
        Assert.True(Judge(parent: ProgramFiles).Trusted);
        var verdict = Judge(parent: $"O:{OwnAccount}D:P(A;;FA;;;SY)(A;;FA;;;BA)");
        Assert.False(verdict.Trusted);
        Assert.Equal(Parent, verdict.Path);
    }

    [Fact]
    public void AnEntryForUsersWithWriteFails()
    {
        // Modify (read, write, run, delete) for Users on the folder.
        var verdict = Judge(folder: "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;BU)");
        Assert.False(verdict.Trusted);
        Assert.Equal(Folder, verdict.Path);
        Assert.Contains("S-1-5-32-545", verdict.Reason);
        // Write alone, on the file.
        Assert.False(Judge(file: "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FW;;;BU)").Trusted);
    }

    [Fact]
    public void FullControlForTheUsersOwnAccountFails()
    {
        // What File Explorer adds when the user presses "Continue" to open a folder.
        var folder = Judge(folder: $"O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{OwnAccount})");
        Assert.False(folder.Trusted);
        Assert.Contains(OwnAccount, folder.Reason);
        Assert.False(Judge(file: $"O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{OwnAccount})").Trusted);
    }

    [Fact]
    public void AJunctionOrLinkFails()
    {
        var junction = ProgramPlace.Judge(
            File(InstalledFile), Dir(InstalledFolder, attributes: FileAttributes.Directory | FileAttributes.ReparsePoint),
            Dir(ProgramFiles, Parent));
        Assert.False(junction.Trusted);
        Assert.Equal(Folder, junction.Path);
        Assert.Contains("junction or link", junction.Reason);

        var link = ProgramPlace.Judge(
            File(InstalledFile, attributes: FileAttributes.Archive | FileAttributes.ReparsePoint),
            Dir(InstalledFolder), Dir(ProgramFiles, Parent));
        Assert.False(link.Trusted);
        Assert.Equal(Program, link.Path);

        var parent = ProgramPlace.Judge(
            File(InstalledFile), Dir(InstalledFolder),
            Dir(ProgramFiles, Parent, FileAttributes.Directory | FileAttributes.ReparsePoint));
        Assert.False(parent.Trusted);
        Assert.Equal(Parent, parent.Path);
    }

    [Fact]
    public void AProgramThatIsADirectoryOrAFolderThatIsAFileFails()
    {
        Assert.False(ProgramPlace.Judge(
            File(InstalledFile, attributes: FileAttributes.Directory), Dir(InstalledFolder), null).Trusted);
        Assert.False(ProgramPlace.Judge(
            File(InstalledFile), Dir(InstalledFolder, attributes: FileAttributes.Archive), null).Trusted);
    }

    [Fact]
    public void AProgramWithASecondNameFails()
    {
        var verdict = ProgramPlace.Judge(File(InstalledFile, links: 2), Dir(InstalledFolder), Dir(ProgramFiles, Parent));
        Assert.False(verdict.Trusted);
        Assert.Contains("2 names", verdict.Reason);
    }

    [Fact]
    public void AnInheritOnlyEntryWithWriteFailsTheFolderButNotTheFolderAbove()
    {
        // As judge_dacl: on the program's folder it decides who may change what is created in
        // it later, so it is judged like any other entry.
        var folder = Judge(folder: "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a9;;;BU)(A;OICIIO;FA;;;BU)");
        Assert.False(folder.Trusted);
        Assert.Equal(Folder, folder.Path);
        // CREATOR OWNER's inherit-only full control, as on a folder made by hand in Program Files.
        Assert.False(Judge(folder: "O:BAD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICIIO;GA;;;CO)").Trusted);

        // As judge_parent: it says nothing about the folder above itself (Program Files has
        // CREATOR OWNER and Users so), and is left out there.
        Assert.True(Judge(parent: ProgramFiles + "(A;OICIIO;FA;;;BU)").Trusted);
        // An entry on the folder above that lets Users delete what is in it fails.
        var parent = Judge(parent: ProgramFiles + "(A;;0x40;;;BU)");
        Assert.False(parent.Trusted);
        Assert.Equal(Parent, parent.Path);
        // Write that cannot rename or delete (add a file) is not the folder above's concern.
        Assert.True(Judge(parent: ProgramFiles + "(A;;0x2;;;BU)").Trusted);
    }

    [Fact]
    public void ADenyEntryIsNoReasonToFail() =>
        Assert.True(Judge(folder: InstalledFolder + "(D;OICI;FA;;;BU)").Trusted);

    [Fact]
    public void NoAccessControlListFails()
    {
        var verdict = Judge(file: "O:BAD:NO_ACCESS_CONTROL");
        Assert.False(verdict.Trusted);
        Assert.Contains("no access control list", verdict.Reason);
    }

    [Fact]
    public void AnEntryOfAnotherKindFails()
    {
        // An allow entry with a condition (callback), which judge_dacl does not understand either.
        var verdict = Judge(file: InstalledFile + "(XA;;FR;;;WD;(Exists TS))");
        Assert.False(verdict.Trusted);
        Assert.Contains("unrecognised type", verdict.Reason);
    }

    [Fact]
    public void TheFirstFailureFromTheProgramUpIsNamed()
    {
        var verdict = Judge(
            file: $"O:{OwnAccount}D:P(A;;FA;;;SY)",
            folder: $"O:{OwnAccount}D:P(A;;FA;;;SY)");
        Assert.Equal(Program, verdict.Path);
    }

    // ---- Reading (temporary folders; reads only) ----

    [Fact]
    public void AFolderOfTheUsersOwnIsReadAndFails()
    {
        var root = TempFolder();
        try
        {
            var program = Path.Combine(root, "GPUTuner.exe");
            System.IO.File.WriteAllText(program, "not a program");
            var entry = ProgramPlace.Read(program, directory: false);
            Assert.Equal(Path.GetFullPath(program), entry.Path, ignoreCase: true);
            Assert.Equal(1u, entry.Links);
            Assert.False(entry.Attributes.HasFlag(FileAttributes.Directory));
            using var me = WindowsIdentity.GetCurrent();
            Assert.Equal(me.User!.Value, entry.Security.Owner!.Value);

            var verdict = ProgramPlace.Check(program);
            Assert.False(verdict.Trusted);
            Assert.Contains("is owned by", verdict.Reason);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void AMissingProgramFailsWithoutThrowing()
    {
        var verdict = ProgramPlace.Check(Path.Combine(Path.GetTempPath(), "gputuner-missing-" + Guid.NewGuid().ToString("N"), "x.exe"));
        Assert.False(verdict.Trusted);
        Assert.Contains("could not be read", verdict.Reason);
    }

    [Fact]
    public void AJunctionIsReadAsItselfAndAProgramBeyondItByItsRealPath()
    {
        var root = TempFolder();
        try
        {
            var real = Directory.CreateDirectory(Path.Combine(root, "real")).FullName;
            var program = Path.Combine(real, "GPUTuner.exe");
            System.IO.File.WriteAllText(program, "not a program");
            var junction = Path.Combine(root, "junction");
            MakeJunction(junction, real);

            var entry = ProgramPlace.Read(junction, directory: true);
            Assert.True(entry.Attributes.HasFlag(FileAttributes.ReparsePoint));
            Assert.Contains("junction or link", ProgramPlace.JudgeKind(entry.Attributes, directory: true));

            var verdict = ProgramPlace.Check(Path.Combine(junction, "GPUTuner.exe"));
            Assert.Equal(program, verdict.Program, ignoreCase: true);
        }
        finally
        {
            RemoveTree(root);
        }
    }

    /// <summary>Removes a temporary folder; its junctions first, as links (never what they point at).</summary>
    internal static void RemoveTree(string root)
    {
        foreach (var entry in Directory.GetDirectories(root, "*", SearchOption.TopDirectoryOnly))
        {
            if (new DirectoryInfo(entry).Attributes.HasFlag(FileAttributes.ReparsePoint)) Directory.Delete(entry);
            else RemoveTree(entry);
        }

        Directory.Delete(root, recursive: true);
    }

    [Fact]
    public void TheProgramFilesFolderIsReadAndPassesAsTheFolderAbove()
    {
        // Reads the folder's security only; changes nothing.
        var programFiles = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
        var entry = ProgramPlace.Read(programFiles, directory: true);
        Assert.Null(ProgramPlace.JudgeKind(entry.Attributes, directory: true));
        Assert.Null(ProgramPlace.JudgeParent(entry.Security));
    }

    private static string TempFolder() =>
        Directory.CreateDirectory(Path.Combine(Path.GetTempPath(), "gputuner-place-" + Guid.NewGuid().ToString("N"))).FullName;

    /// <summary>A directory junction, made as an ordinary user (mklink /J needs no privilege).</summary>
    internal static void MakeJunction(string junction, string target)
    {
        using var mklink = Process.Start(new ProcessStartInfo("cmd.exe")
        {
            ArgumentList = { "/c", "mklink", "/J", junction, target },
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        })!;
        mklink.StandardOutput.ReadToEnd();
        mklink.StandardError.ReadToEnd();
        mklink.WaitForExit();
        Assert.True(Directory.Exists(junction), "the junction was made");
    }
}
