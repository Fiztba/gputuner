using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using Microsoft.Win32.SafeHandles;

namespace GpuTuner.App;

/// <summary>
/// One file or folder as read for the trust check: its path, its attributes, how many names
/// it has (hard links; folders report 1), and its owner and DACL. Made by
/// <see cref="ProgramPlace.Read"/>, or by a test.
/// </summary>
public sealed record PlaceEntry(string Path, FileAttributes Attributes, uint Links, RawSecurityDescriptor Security);

/// <summary>
/// What the trust check found. <see cref="Trusted"/> is true only when the program, its folder
/// and the folder that holds that folder all passed. <see cref="Program"/> is the path the
/// program was found at (after every junction above it was followed: the path that is safe to
/// start); <see cref="Path"/> and <see cref="Reason"/> say which entry failed and why.
/// </summary>
public sealed record PlaceVerdict(bool Trusted, string Program, string Path, string Reason)
{
    public static PlaceVerdict Pass(string program) => new(true, program, program, string.Empty);

    public static PlaceVerdict Fail(string program, string path, string reason) => new(false, program, path, reason);
}

/// <summary>
/// The trust check of the place this window runs from: the rule the service and the command
/// line use for the program folder (<c>crates/gt-platform/src/secure_dir/check.rs</c>,
/// <c>judge_owner</c>, <c>judge_dacl</c>, <c>judge_parent</c>; contract: "Data locations",
/// "The trust check"), written again here for the window. Anything that can be changed by a
/// program running without administrator rights could be started as administrator in this
/// window's place, so the window is started elevated only from a place that passes.
/// <list type="bullet">
/// <item>The program: a real file (no junction or link, one name only), owned by SYSTEM or
/// Administrators, whose DACL lets no other account change it (<see cref="JudgeKind"/>,
/// <see cref="JudgeOwner"/>, <see cref="JudgeDacl"/>).</item>
/// <item>Its folder: a real directory, owned by SYSTEM or Administrators, whose DACL lets no
/// other account change it or what is in it. TrustedInstaller does not count here.
/// Inherit-only entries are judged like the others: they decide who may change what is
/// created inside.</item>
/// <item>The folder that holds that folder: a real directory, owned by SYSTEM, Administrators
/// or TrustedInstaller, in which no other account may delete or rename entries
/// (<see cref="JudgeParent"/>); otherwise the program's folder could be renamed away and
/// another put in its place. Inherit-only entries say nothing about this folder and are
/// left out.</item>
/// </list>
/// The judgement is pure (<see cref="Judge"/>); <see cref="Read"/> is the one function that
/// reads, and it reads only.
/// </summary>
/// <remarks>
/// References (Microsoft Learn):
/// <list type="bullet">
/// <item>CreateFileW: FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
/// SECURITY_SQOS_PRESENT, SECURITY_IDENTIFICATION.
/// https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew</item>
/// <item>GetSecurityInfo, freed with LocalFree.
/// https://learn.microsoft.com/en-us/windows/win32/api/aclapi/nf-aclapi-getsecurityinfo</item>
/// <item>GetSecurityDescriptorLength.
/// https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-getsecuritydescriptorlength</item>
/// <item>GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION (attributes, number of links).
/// https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfileinformationbyhandle</item>
/// <item>GetFileType (FILE_TYPE_DISK).
/// https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfiletype</item>
/// <item>GetFinalPathNameByHandleW.
/// https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfinalpathnamebyhandlew</item>
/// <item>File access rights constants.
/// https://learn.microsoft.com/en-us/windows/win32/fileio/file-access-rights-constants</item>
/// <item>Well-known SIDs (SYSTEM, Administrators, TrustedInstaller).
/// https://learn.microsoft.com/en-us/windows/win32/secauthz/well-known-sids</item>
/// <item>RawSecurityDescriptor, RawAcl, KnownAce, AceFlags.InheritOnly.
/// https://learn.microsoft.com/en-us/dotnet/api/system.security.accesscontrol.rawsecuritydescriptor</item>
/// </list>
/// </remarks>
public static class ProgramPlace
{
    /// <summary>LocalSystem.</summary>
    public const string SystemSid = "S-1-5-18";

    /// <summary>The local Administrators group.</summary>
    public const string AdministratorsSid = "S-1-5-32-544";

    /// <summary>The TrustedInstaller service account, which owns the Program Files folder.</summary>
    public const string TrustedInstallerSid = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

    /// <summary>
    /// Every right that lets its holder change a file or folder, its contents or its
    /// security: FILE_WRITE_DATA/FILE_ADD_FILE, FILE_APPEND_DATA/FILE_ADD_SUBDIRECTORY,
    /// FILE_WRITE_EA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, DELETE, WRITE_DAC,
    /// WRITE_OWNER, GENERIC_ALL and GENERIC_WRITE. The same set as <c>WRITE_RIGHTS</c> in
    /// gt-platform.
    /// </summary>
    public const uint WriteRights = 0x0002 | 0x0004 | 0x0010 | 0x0040 | 0x0100
                                    | 0x0001_0000 | 0x0004_0000 | 0x0008_0000
                                    | 0x1000_0000 | 0x4000_0000;

    /// <summary>
    /// The rights that let their holder delete or rename the entries of a folder, or take the
    /// folder over: FILE_DELETE_CHILD, DELETE, WRITE_DAC, WRITE_OWNER and GENERIC_ALL. The
    /// same set as <c>PARENT_FORBIDDEN_RIGHTS</c> in gt-platform.
    /// </summary>
    public const uint ParentForbiddenRights = 0x0040 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000 | 0x1000_0000;

    private static readonly string[] Trusted = [SystemSid, AdministratorsSid];

    private static readonly string[] TrustedParent = [SystemSid, AdministratorsSid, TrustedInstallerSid];

    /// <summary>
    /// Reads the program at <paramref name="programPath"/>, its folder and the folder above,
    /// and judges them. Never throws: what cannot be read fails.
    /// </summary>
    public static PlaceVerdict Check(string programPath)
    {
        string program = programPath;
        try
        {
            var file = Read(programPath, directory: false);
            // Judged and started by the path the file really has: a junction further up that
            // a user could point elsewhere afterwards is then no longer in the way.
            program = file.Path;
            var folderPath = System.IO.Path.GetDirectoryName(program);
            if (string.IsNullOrEmpty(folderPath)) return PlaceVerdict.Fail(program, program, "has no folder");
            var folder = Read(folderPath, directory: true);
            var parentPath = System.IO.Path.GetDirectoryName(folderPath);
            var parent = string.IsNullOrEmpty(parentPath) ? null : Read(parentPath, directory: true);
            return Judge(file, folder, parent);
        }
        // Deliberately broad: whatever kept the place from being read, it is not trusted.
        catch (Exception ex)
        {
            return PlaceVerdict.Fail(program, ex is PlaceReadException read ? read.Path : program,
                "could not be read for the check (" + ex.Message + ")");
        }
    }

    /// <summary>
    /// The whole judgement, pure: the program, its folder, and the folder that holds the
    /// folder (null when the folder is the root of a volume, which has none). The first entry
    /// that fails decides the verdict.
    /// </summary>
    public static PlaceVerdict Judge(PlaceEntry program, PlaceEntry folder, PlaceEntry? parent)
    {
        var failure =
            Named(program, JudgeKind(program.Attributes, directory: false))
            ?? Named(program, program.Links == 1 ? null : $"has {program.Links} names (hard links) where exactly one is allowed")
            ?? Named(program, JudgeOwner(program.Security))
            ?? Named(program, JudgeDacl(program.Security))
            ?? Named(folder, JudgeKind(folder.Attributes, directory: true))
            ?? Named(folder, JudgeOwner(folder.Security))
            ?? Named(folder, JudgeDacl(folder.Security))
            ?? (parent is null ? null
                : Named(parent, JudgeKind(parent.Attributes, directory: true))
                  ?? Named(parent, JudgeParent(parent.Security)));
        return failure is (string path, string reason)
            ? PlaceVerdict.Fail(program.Path, path, reason)
            : PlaceVerdict.Pass(program.Path);
    }

    /// <summary>A real file or directory: not a junction, link or other reparse point, and of the kind expected. Null when it is.</summary>
    public static string? JudgeKind(FileAttributes attributes, bool directory)
    {
        var expected = directory ? "directory" : "file";
        if (attributes.HasFlag(FileAttributes.ReparsePoint)) return $"is a junction or link, not a real {expected}";
        return attributes.HasFlag(FileAttributes.Directory) == directory ? null : $"is not a plain {expected}";
    }

    /// <summary>Owned by SYSTEM or Administrators (as <c>judge_owner</c> with the machine's trust). Null when it is.</summary>
    public static string? JudgeOwner(RawSecurityDescriptor security) =>
        security.Owner is { } owner && Trusted.Contains(owner.Value)
            ? null
            : $"is owned by {security.Owner?.Value ?? "nobody"}, not by SYSTEM or Administrators";

    /// <summary>
    /// As <c>judge_dacl</c>: refuses a missing DACL, an entry of a kind other than plain allow
    /// or deny, and an allow entry that gives any of <see cref="WriteRights"/> to an account
    /// other than SYSTEM and Administrators. Inherit-only entries are judged too. Null when
    /// it passes.
    /// </summary>
    public static string? JudgeDacl(RawSecurityDescriptor security) =>
        JudgeEntries(security, WriteRights, Trusted, skipInheritOnly: false, "can be changed by");

    /// <summary>
    /// As <c>judge_parent</c>: owned by SYSTEM, Administrators or TrustedInstaller, and no
    /// other account holds any of <see cref="ParentForbiddenRights"/> through an entry that
    /// applies to the folder itself. Null when it passes.
    /// </summary>
    public static string? JudgeParent(RawSecurityDescriptor security)
    {
        if (security.Owner is not { } owner || !TrustedParent.Contains(owner.Value))
        {
            return $"is owned by {security.Owner?.Value ?? "nobody"}, not by SYSTEM, Administrators or TrustedInstaller";
        }

        return JudgeEntries(security, ParentForbiddenRights, TrustedParent, skipInheritOnly: true,
            "lets what is in it be deleted or renamed by");
    }

    private static string? JudgeEntries(
        RawSecurityDescriptor security, uint forbidden, string[] trusted, bool skipInheritOnly, string says)
    {
        if (security.DiscretionaryAcl is not { } dacl
            || !security.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclPresent))
        {
            return "has no access control list";
        }

        foreach (var ace in dacl)
        {
            if (skipInheritOnly && ace.AceFlags.HasFlag(AceFlags.InheritOnly)) continue;
            switch (ace.AceType)
            {
                case AceType.AccessDenied:
                    break;
                case AceType.AccessAllowed when ace is KnownAce known:
                    var mask = unchecked((uint)known.AccessMask);
                    if ((mask & forbidden) != 0 && !trusted.Contains(known.SecurityIdentifier.Value))
                    {
                        return $"{says} {known.SecurityIdentifier.Value} (rights 0x{mask:x8})";
                    }

                    break;
                default:
                    return $"has an access control entry of unrecognised type {(int)ace.AceType}";
            }
        }

        return null;
    }

    private static (string Path, string Reason)? Named(PlaceEntry entry, string? reason) =>
        reason is null ? null : (entry.Path, reason);

    // ---- Reading -------------------------------------------------------------------------

    private const uint ReadControl = 0x0002_0000;
    private const uint FileReadAttributes = 0x0000_0080;
    private const uint ShareAll = 0x1 | 0x2 | 0x4;
    private const uint OpenExisting = 3;
    private const uint FlagBackupSemantics = 0x0200_0000;
    private const uint FlagOpenReparsePoint = 0x0020_0000;
    private const uint SecuritySqosPresent = 0x0010_0000;
    private const uint SecurityIdentification = 0x0001_0000;
    private const uint FileTypeDisk = 1;
    private const int SeFileObject = 1;
    private const uint OwnerSecurityInformation = 0x1;
    private const uint DaclSecurityInformation = 0x4;

    /// <summary>
    /// Reads the file or folder at <paramref name="path"/> itself (a junction or link is
    /// opened, not followed), at the identification security level, with only the rights to
    /// read its attributes and security: its real path, attributes, names and owner and DACL.
    /// Changes nothing. Throws <see cref="PlaceReadException"/> when it cannot.
    /// </summary>
    public static PlaceEntry Read(string path, bool directory)
    {
        using var handle = CreateFileW(
            path, ReadControl | FileReadAttributes, ShareAll, IntPtr.Zero, OpenExisting,
            FlagBackupSemantics | FlagOpenReparsePoint | SecuritySqosPresent | SecurityIdentification,
            IntPtr.Zero);
        if (handle.IsInvalid) throw Failed(path, "CreateFileW");
        if (!directory && GetFileType(handle) != FileTypeDisk)
        {
            throw new PlaceReadException(path, "is not a file on a disk");
        }

        if (!GetFileInformationByHandle(handle, out var info)) throw Failed(path, "GetFileInformationByHandle");
        var status = GetSecurityInfo(handle, SeFileObject, OwnerSecurityInformation | DaclSecurityInformation,
            out _, out _, out _, out _, out var descriptor);
        if (status != 0) throw new PlaceReadException(path, new Win32Exception((int)status).Message);
        byte[] bytes;
        try
        {
            bytes = new byte[GetSecurityDescriptorLength(descriptor)];
            Marshal.Copy(descriptor, bytes, 0, bytes.Length);
        }
        finally
        {
            LocalFree(descriptor);
        }

        return new PlaceEntry(FinalPath(handle, path), (FileAttributes)info.FileAttributes, info.NumberOfLinks,
            new RawSecurityDescriptor(bytes, 0));
    }

    /// <summary>The path Windows has for the open handle, in the usual drive-letter or UNC form.</summary>
    private static string FinalPath(SafeFileHandle handle, string path)
    {
        var buffer = new char[1024];
        while (true)
        {
            var length = GetFinalPathNameByHandleW(handle, buffer, (uint)buffer.Length, 0);
            if (length == 0) throw Failed(path, "GetFinalPathNameByHandleW");
            if (length < buffer.Length)
            {
                var final = new string(buffer, 0, (int)length);
                if (final.StartsWith(@"\\?\UNC\", StringComparison.Ordinal)) return @"\\" + final[8..];
                return final.StartsWith(@"\\?\", StringComparison.Ordinal) ? final[4..] : final;
            }

            if (length > 32_768) throw new PlaceReadException(path, "has a path that is too long");
            buffer = new char[length];
        }
    }

    private static PlaceReadException Failed(string path, string call) =>
        new(path, call + ": " + new Win32Exception(Marshal.GetLastWin32Error()).Message);

    [StructLayout(LayoutKind.Sequential)]
    private struct ByHandleFileInformation
    {
        public uint FileAttributes;
        public uint CreationLow, CreationHigh, AccessLow, AccessHigh, WriteLow, WriteHigh;
        public uint VolumeSerialNumber;
        public uint SizeHigh, SizeLow;
        public uint NumberOfLinks;
        public uint IndexHigh, IndexLow;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern SafeFileHandle CreateFileW(
        string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint GetFileType(SafeFileHandle handle);

    [DllImport("kernel32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetFileInformationByHandle(SafeFileHandle handle, out ByHandleFileInformation info);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern uint GetFinalPathNameByHandleW(SafeFileHandle handle, [Out] char[] buffer, uint length, uint flags);

    [DllImport("advapi32.dll", ExactSpelling = true)]
    private static extern uint GetSecurityInfo(
        SafeFileHandle handle, int objectType, uint information,
        out IntPtr owner, out IntPtr group, out IntPtr dacl, out IntPtr sacl, out IntPtr descriptor);

    [DllImport("advapi32.dll", ExactSpelling = true)]
    private static extern uint GetSecurityDescriptorLength(IntPtr descriptor);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern IntPtr LocalFree(IntPtr memory);
}

/// <summary>A file or folder of the trust check that could not be read.</summary>
public sealed class PlaceReadException(string path, string message) : IOException(message)
{
    public string Path { get; } = path;
}
