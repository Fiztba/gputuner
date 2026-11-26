namespace GpuTuner.App.ViewModels;

/// <summary>
/// Lets the user pick the firmware image file the "Beyond factory limits" page hands to the
/// service. The window's is WPF's own open-file dialog (<see cref="FirmwareFileChooser"/>);
/// tests give their own, and never open a real dialog.
/// </summary>
public interface IImageFileChooser
{
    /// <summary>
    /// Asks the user for one file, with <paramref name="title"/> over the question, and returns
    /// its full path, or null when they chose none.
    /// </summary>
    string? ChooseFile(string title);
}
