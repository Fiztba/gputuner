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
/// The window's frame: the sidebar with the GPU, the pages and the foot, and the page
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
        // The Clocks and Fans entries are listed only while the GPU has the page, that of
        // the tests only while the service knows them, that of the overlay only where it is
        // installed.
        PageList.Items.Remove(ClocksEntry);
        PageList.Items.Remove(FansEntry);
        PageList.Items.Remove(TestsEntry);
        PageList.Items.Remove(OverlayEntry);
        PageList.SelectedItem = EntryOf(Pages.SelectedIndex);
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

    internal FansView FansViewPage => FansPage;

    internal ClocksView ClocksViewPage => ClocksPage;

    internal TestsView TestsViewPage => TestsPage;

    internal OverlayView OverlayViewPage => OverlayPage;

    internal HistoryView HistoryViewPage => HistoryPage;

    /// <summary>The page each entry of the sidebar leads to, by the page's index.</summary>
    private int PageOf(ListBoxItem entry) =>
        ReferenceEquals(entry, OverviewEntry) ? MainViewModel.OverviewPageIndex
        : ReferenceEquals(entry, HistoryEntry) ? MainViewModel.HistoryPageIndex
        : ReferenceEquals(entry, LimitsEntry) ? MainViewModel.LimitsPageIndex
        : ReferenceEquals(entry, ClocksEntry) ? MainViewModel.ClocksPageIndex
        : ReferenceEquals(entry, FansEntry) ? MainViewModel.FansPageIndex
        : ReferenceEquals(entry, ProfilesEntry) ? MainViewModel.ProfilesPageIndex
        : ReferenceEquals(entry, TestsEntry) ? MainViewModel.TestsPageIndex
        : ReferenceEquals(entry, OverlayEntry) ? MainViewModel.OverlayPageIndex
        : MainViewModel.BudgetPageIndex;

    private ListBoxItem EntryOf(int page) => page switch
    {
        MainViewModel.OverviewPageIndex => OverviewEntry,
        MainViewModel.HistoryPageIndex => HistoryEntry,
        MainViewModel.LimitsPageIndex => LimitsEntry,
        MainViewModel.ClocksPageIndex => ClocksEntry,
        MainViewModel.FansPageIndex => FansEntry,
        MainViewModel.ProfilesPageIndex => ProfilesEntry,
        MainViewModel.TestsPageIndex => TestsEntry,
        MainViewModel.OverlayPageIndex => OverlayEntry,
        _ => BudgetEntry,
    };

    /// <summary>Lists the Fans entry after Limits (and Clocks, while it is listed), or takes it away; the page shown follows.</summary>
    private void ShowFansEntry(bool shown) =>
        ShowEntry(FansEntry, MainViewModel.FansPageIndex, shown, PageList.Items.Contains(ClocksEntry) ? ClocksEntry : LimitsEntry);

    /// <summary>Lists the Clocks entry after Limits, or takes it away; the page shown follows.</summary>
    private void ShowClocksEntry(bool shown) => ShowEntry(ClocksEntry, MainViewModel.ClocksPageIndex, shown, LimitsEntry);

    /// <summary>Lists the Tests entry after Profiles, or takes it away; the page shown follows.</summary>
    private void ShowTestsEntry(bool shown) =>
        ShowEntry(TestsEntry, MainViewModel.TestsPageIndex, shown, ProfilesEntry);

    private void ShowEntry(ListBoxItem entry, int page, bool shown, ListBoxItem after)
    {
        var listed = PageList.Items.Contains(entry);
        if (shown && !listed) PageList.Items.Insert(PageList.Items.IndexOf(after) + 1, entry);
        if (!shown && listed)
        {
            if (Pages.SelectedIndex == page) Pages.SelectedIndex = MainViewModel.LimitsPageIndex;
            PageList.Items.Remove(entry);
        }

        PageList.SelectedItem = EntryOf(Pages.SelectedIndex);
    }

    private void OnEntryChosen(object sender, SelectionChangedEventArgs e)
    {
        if (!ReferenceEquals(e.OriginalSource, PageList) || PageList.SelectedItem is not ListBoxItem entry) return;
        var page = PageOf(entry);
        if (Pages.SelectedIndex != page) Pages.SelectedIndex = page;
    }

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
        ShowClocksEntry(window.HasClocksPage);
        ShowFansEntry(window.HasFansPage);
        ShowTestsEntry(window.HasTestsPage);
        // Known from the start and for good: the overlay is installed with the window.
        ShowEntry(OverlayEntry, MainViewModel.OverlayPageIndex, window.OverlayCard.IsListed, BudgetEntry);
        // The frame shows the page the window is on (the first, when it opens).
        if (Shows(window.SelectedPage)) Pages.SelectedIndex = window.SelectedPage;
        else window.SelectedPage = Pages.SelectedIndex;
    }

    /// <summary>True when <paramref name="page"/> is one the frame shows now: Clocks and Fans only while they are listed.</summary>
    private bool Shows(int page) =>
        page >= 0 && page < Pages.Items.Count
        && (page != MainViewModel.FansPageIndex || PageList.Items.Contains(FansEntry))
        && (page != MainViewModel.ClocksPageIndex || PageList.Items.Contains(ClocksEntry))
        && (page != MainViewModel.TestsPageIndex || PageList.Items.Contains(TestsEntry))
        && (page != MainViewModel.OverlayPageIndex || PageList.Items.Contains(OverlayEntry));

    private void OnWindowChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (_window is not { } window) return;
        if (e.PropertyName == nameof(MainViewModel.HasFansPage))
        {
            ShowFansEntry(window.HasFansPage);
            return;
        }

        if (e.PropertyName == nameof(MainViewModel.HasClocksPage))
        {
            ShowClocksEntry(window.HasClocksPage);
            return;
        }

        if (e.PropertyName == nameof(MainViewModel.HasTestsPage))
        {
            ShowTestsEntry(window.HasTestsPage);
            return;
        }

        if (e.PropertyName != nameof(MainViewModel.SelectedPage)) return;
        if (window.SelectedPage != Pages.SelectedIndex && Shows(window.SelectedPage))
        {
            Pages.SelectedIndex = window.SelectedPage;
        }
    }

    private void OnPageChosen(object sender, SelectionChangedEventArgs e)
    {
        // Only the pages' own choice: a list on a page raises the same event as it bubbles.
        if (!ReferenceEquals(e.OriginalSource, Pages)) return;
        PageList.SelectedItem = EntryOf(Pages.SelectedIndex);
        if (_window is null) return;
        _window.SelectedPage = Pages.SelectedIndex;
    }

    /// <summary>Ctrl+Tab and Ctrl+Shift+Tab move to the next or the previous page in the sidebar's order, as a tab strip did.</summary>
    private void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Tab || (Keyboard.Modifiers & ModifierKeys.Control) == 0 || !Pages.IsVisible) return;
        var back = (Keyboard.Modifiers & ModifierKeys.Shift) != 0;
        var count = PageList.Items.Count;
        var at = PageList.Items.IndexOf(EntryOf(Pages.SelectedIndex));
        var next = (ListBoxItem)PageList.Items[(at + (back ? count - 1 : 1)) % count];
        Pages.SelectedIndex = PageOf(next);
        e.Handled = true;
    }

    private Window? Owner => Window.GetWindow(this);

    private void OnRunAsAdministrator(object sender, RoutedEventArgs e) => _window?.RunAsAdministrator();

    private void OnSafetyInformation(object sender, RoutedEventArgs e) =>
        ((App)Application.Current).ShowSafetyWarning(owner: Owner);

    private void OnDismissProblem(object sender, RoutedEventArgs e) => _window?.DismissProblem();

    private void OnRestartWindow(object sender, RoutedEventArgs e) => _window?.RestartWindow();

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
