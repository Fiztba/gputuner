using System.ComponentModel;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Input;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Microsoft.Win32;

namespace GpuTuner.App;

/// <summary>
/// The window's frame: the sidebar with the GPU, the five pages and the foot, and the page
/// beside it. Its DataContext is the window's MainViewModel. The page shown and the window's
/// <see cref="MainViewModel.SelectedPage"/> follow each other, so that Overview can lead to
/// another page. Below <see cref="CompactBelow"/> pixels wide the sidebar shows icons only.
/// </summary>
public partial class PagesView : UserControl
{
    /// <summary>The width below which the sidebar shows icons only: the window's smallest is 720.</summary>
    public const double CompactBelow = 900;

    /// <summary>The sidebar's width with its words, and with icons only.</summary>
    public const double SidebarWide = 240;

    public const double SidebarNarrow = 56;

    public static readonly DependencyProperty IsCompactProperty = DependencyProperty.Register(
        nameof(IsCompact), typeof(bool), typeof(PagesView), new PropertyMetadata(false, OnCompactChanged));

    /// <summary>True when every value of a multi-binding is true; for a visibility.</summary>
    public static readonly IMultiValueConverter AllTrue = new AllTrueConverter();

    /// <summary>The opposite of a bool.</summary>
    public static readonly IValueConverter Not = new NotConverter();

    private MainViewModel? _window;

    public PagesView()
    {
        InitializeComponent();
        DataContextChanged += (_, _) => Follow(DataContext as MainViewModel);
        Follow(DataContext as MainViewModel);
        SizeChanged += (_, e) => IsCompact = e.NewSize.Width < CompactBelow;
        PreviewKeyDown += OnPreviewKeyDown;
    }

    /// <summary>True while the sidebar shows icons only.</summary>
    public bool IsCompact { get => (bool)GetValue(IsCompactProperty); set => SetValue(IsCompactProperty, value); }

    /// <summary>The pages, as a tab control without its strip.</summary>
    internal TabControl Strip => Pages;

    /// <summary>The sidebar's list of the pages.</summary>
    internal ListBox PageEntries => PageList;

    internal OverviewView OverviewPage => Overview;

    internal LimitsView LimitsPage => Limits;

    internal ProfilesView ProfilesPage => Profiles;

    internal BudgetView BudgetViewPage => BudgetPage;

    private static void OnCompactChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var view = (PagesView)d;
        view.SidebarColumn.Width = new GridLength((bool)e.NewValue ? SidebarNarrow : SidebarWide);
    }

    private void Follow(MainViewModel? window)
    {
        if (ReferenceEquals(_window, window)) return;
        if (_window is not null) _window.PropertyChanged -= OnWindowChanged;
        _window = window;
        if (window is null) return;
        window.PropertyChanged += OnWindowChanged;
        // The frame shows the page the window is on (the first, when it opens).
        if (window.SelectedPage >= 0 && window.SelectedPage < Pages.Items.Count) Pages.SelectedIndex = window.SelectedPage;
        else window.SelectedPage = Pages.SelectedIndex;
    }

    private void OnWindowChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(MainViewModel.SelectedPage)) return;
        if (_window is { } window && window.SelectedPage != Pages.SelectedIndex
            && window.SelectedPage >= 0 && window.SelectedPage < Pages.Items.Count)
        {
            Pages.SelectedIndex = window.SelectedPage;
        }
    }

    private void OnPageChosen(object sender, SelectionChangedEventArgs e)
    {
        // Only the pages' own choice: a list on a page raises the same event as it bubbles.
        if (!ReferenceEquals(e.OriginalSource, Pages) || _window is null) return;
        _window.SelectedPage = Pages.SelectedIndex;
    }

    /// <summary>Ctrl+Tab and Ctrl+Shift+Tab move to the next or the previous page, as a tab strip did.</summary>
    private void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Tab || (Keyboard.Modifiers & ModifierKeys.Control) == 0 || !Pages.IsVisible) return;
        var back = (Keyboard.Modifiers & ModifierKeys.Shift) != 0;
        var count = Pages.Items.Count;
        Pages.SelectedIndex = (Pages.SelectedIndex + (back ? count - 1 : 1)) % count;
        e.Handled = true;
    }

    private Window? Owner => Window.GetWindow(this);

    private void OnRunAsAdministrator(object sender, RoutedEventArgs e) => _window?.RunAsAdministrator();

    private void OnSafetyInformation(object sender, RoutedEventArgs e) =>
        ((App)Application.Current).ShowSafetyWarning(owner: Owner);

    private void OnDismissProblem(object sender, RoutedEventArgs e) => _window?.DismissProblem();

    private void OnCopyCommand(object sender, RoutedEventArgs e)
    {
        if (_window is null) return;
        try
        {
            Clipboard.SetText(_window.InstallCommandText);
            CopyLabel.Text = "Copied";
        }
        // Another program holds the clipboard: the command can still be selected in its box.
        catch (COMException)
        {
            InstallCommandBox.Focus();
            InstallCommandBox.SelectAll();
        }
    }

    private async void OnExportReport(object sender, RoutedEventArgs e)
    {
        if (_window is null) return;
        try
        {
            var json = await _window.GetReportJsonAsync();
            var dialog = new SaveFileDialog
            {
                Title = "Export compatibility report",
                Filter = "JSON report (*.json)|*.json|All files (*.*)|*.*",
                DefaultExt = ".json",
                AddExtension = true,
                OverwritePrompt = true,
                FileName = $"gputuner-report-{DateTime.Now:yyyyMMdd-HHmmss}.json",
            };
            // The user picks the destination; the app itself never chooses a path outside its data folder.
            if (dialog.ShowDialog(Owner) != true) return;
            await File.WriteAllTextAsync(dialog.FileName, json);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException
                                       or ServiceErrorException or InvalidOperationException
                                       or OperationCanceledException or System.Text.Json.JsonException
                                       or TimeoutException)
        {
            // A notice with nothing to decide: the window's own dialog, with one button, "Close".
            QuestionWindow.Ask(Owner, ExportFailed(ex.Message));
        }
    }

    internal const string ExportFailedTitle = "The report could not be exported";

    /// <summary>The notice when the compatibility report could not be exported: why, in .NET's words.</summary>
    internal static Question ExportFailed(string why) => Question.Notice(ExportFailedTitle, why.Trim());

    private sealed class AllTrueConverter : IMultiValueConverter
    {
        public object Convert(object[] values, Type targetType, object parameter, CultureInfo culture) =>
            values.All(v => v is true) ? Visibility.Visible : Visibility.Collapsed;

        public object[] ConvertBack(object value, Type[] targetTypes, object parameter, CultureInfo culture) =>
            throw new NotSupportedException();
    }

    private sealed class NotConverter : IValueConverter
    {
        public object Convert(object value, Type targetType, object parameter, CultureInfo culture) => value is not true;

        public object ConvertBack(object value, Type targetType, object parameter, CultureInfo culture) => value is not true;
    }
}
