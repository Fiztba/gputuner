namespace GpuTuner.App.ViewModels;

/// <summary>
/// Lets the user pick the firmware image file the Limits page hands to the service (its Details,
/// Firmware image, or the bar when the driver does not hand the image over). The window's is WPF's own open-file dialog (<see cref="FirmwareFileChooser"/>);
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
