using System.Windows;
using GpuTuner.App.ViewModels;
using Microsoft.Win32;

namespace GpuTuner.App;

/// <summary>
/// The window's <see cref="IImageFileChooser"/>: WPF's own open-file dialog over the main
/// window. It only answers a path; the page reads the file and sends it.
/// </summary>
public sealed class FirmwareFileChooser(Window owner) : IImageFileChooser
{
    /// <summary>The dialog's filters: firmware image files first, then every file.</summary>
    internal const string Filter = "Firmware image files (*.rom;*.bin)|*.rom;*.bin|All files|*.*";

    public string? ChooseFile(string title)
    {
        var dialog = new OpenFileDialog
        {
            Title = title,
            Filter = Filter,
            FilterIndex = 1,
            CheckFileExists = true,
            CheckPathExists = true,
            Multiselect = false,
        };
        return dialog.ShowDialog(owner) == true ? dialog.FileName : null;
    }
}
