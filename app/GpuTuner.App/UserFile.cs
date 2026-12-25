using System.IO;

namespace GpuTuner.App;

/// <summary>
/// A small file of the user's own in %LocalAppData%/GPUTuner2, read and written so that neither
/// a file someone else put there nor a crash does harm: at most <see cref="MaxBytes"/> are read,
/// and nothing is written through a junction or a link. Always with the user's ordinary rights
/// (<see cref="UserRights"/>), also in a window that runs as administrator: a file that another
/// program of the user put there leads no further than that program could go itself.
/// </summary>
internal static class UserFile
{
    /// <summary>The largest file that is read: 64 KiB. A larger one counts as unreadable.</summary>
    public const int MaxBytes = 64 * 1024;

    /// <summary>What became of a <see cref="Write"/>.</summary>
    public enum Outcome
    {
        Written,

        /// <summary>A junction or link stands where the folder, the file or the temporary file belongs.</summary>
        Link,

        Failed,
    }

    /// <summary>The file's bytes, or null when it is missing, unreadable or too large. Never throws.</summary>
    public static byte[]? Read(string file)
    {
        try
        {
            return UserRights.With(() => ReadBytes(file));
        }
        // Deliberately broad: whatever the file is or does, the caller goes on without it.
        catch (Exception)
        {
            return null;
        }
    }

    private static byte[]? ReadBytes(string file)
    {
        if (!File.Exists(file)) return null;
        using var stream = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (stream.Length > MaxBytes) return null;
        // Read to one byte past the cap whatever the length said, for a file that grows meanwhile.
        var buffer = new byte[MaxBytes + 1];
        var total = 0;
        int read;
        while (total < buffer.Length && (read = stream.Read(buffer, total, buffer.Length - total)) > 0)
        {
            total += read;
        }

        return total > MaxBytes ? null : buffer[..total];
    }

    /// <summary>
    /// Writes through a temporary file, so a crash cannot leave a half-written one, and makes
    /// the folder when it is missing. Never throws.
    /// </summary>
    public static Outcome Write(string file, Action<Stream> content)
    {
        try
        {
            return UserRights.With(() => WriteWhole(file, content));
        }
        // Deliberately broad: a failed save must not end the window; the caller decides what to say.
        catch (Exception)
        {
            return Outcome.Failed;
        }
    }

    private static Outcome WriteWhole(string file, Action<Stream> content)
    {
        var folder = Path.GetDirectoryName(file)!;
        if (IsLink(folder)) return Outcome.Link;
        Directory.CreateDirectory(folder);
        var temp = file + ".tmp";
        if (IsLink(folder) || IsLink(file) || IsLink(temp)) return Outcome.Link;
        File.Delete(temp);
        using (var stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
        {
            content(stream);
        }

        File.Move(temp, file, overwrite: true);
        return Outcome.Written;
    }

    /// <summary>
    /// True when something is at <paramref name="path"/> and it is a junction, a symbolic link
    /// or another reparse point. <see cref="File.GetAttributes"/> reports the entry itself, not
    /// what it points at. https://learn.microsoft.com/en-us/dotnet/api/system.io.fileattributes
    /// </summary>
    private static bool IsLink(string path)
    {
        try
        {
            return File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint);
        }
        catch (Exception ex) when (ex is FileNotFoundException or DirectoryNotFoundException)
        {
            return false;
        }
    }
}
