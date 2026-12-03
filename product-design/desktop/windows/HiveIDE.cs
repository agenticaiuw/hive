using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;

namespace HiveIDE;

public static class Program
{
    [STAThread]
    public static void Main(string[] args)
    {
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        app.Run(new MainWindow());
    }
}

sealed record ProviderInfo(string Id, string Label, bool SignedIn, string Detail);
sealed record ChatEntry(string Who, string Text, int Task = 0);
sealed record ProjectItem(string Slug, string Title, string Path);
sealed record TaskItem(int Id, string Title, string Status, string Project);
sealed record RuleItem(int Id, string Text, string Scope);

sealed class LocalThread
{
    public int Id { get; init; }
    public string Provider { get; init; } = "";
    public string Cwd { get; init; } = "";
    public string Title { get; set; } = "";
    public string? SessionId { get; set; }
    public bool Running { get; set; }
    public List<ChatEntry> Log { get; } = [];
}

public sealed class MainWindow : Window
{
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int val, int size);

    private static readonly SolidColorBrush BgBrush = BrushHex("#111115");
    private static readonly SolidColorBrush PanelBrush = BrushHex("#151519");
    private static readonly SolidColorBrush CardBrush = BrushHex("#1C1C22");
    private static readonly SolidColorBrush OwnerCardBrush = BrushHex("#241F1B");
    private static readonly SolidColorBrush BorderBrushCol = BrushHex("#2A2A32");
    private static readonly SolidColorBrush FgBrush = BrushHex("#E8E8EE");
    private static readonly SolidColorBrush MutedBrush = BrushHex("#8E8E9B");
    private static readonly SolidColorBrush OrangeBrush = BrushHex("#F97316");
    private static readonly SolidColorBrush GreenBrush = BrushHex("#22C55E");
    private static readonly SolidColorBrush RedBrush = BrushHex("#EF4444");
    private static readonly SolidColorBrush BlueBrush = BrushHex("#60A5FA");
    private static readonly SolidColorBrush SelectBrush = BrushHex("#2E1F14");
    private static readonly FontFamily MonoFont = new("Cascadia Code, Consolas, Courier New");

    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(180) };

    private readonly ComboBox _projectBox = new() { Width = 155 };
    private readonly Button _branchBtn = MakeBtn("⎇ —");
    private readonly ComboBox _modeBox = new() { Width = 78 };
    private readonly ComboBox _effortBox = new() { Width = 86 };
    private readonly TextBlock _nodesLabel = new() { Foreground = MutedBrush, FontSize = 11.5, VerticalAlignment = VerticalAlignment.Center };

    private readonly StackPanel _sideTabRow = new() { Orientation = Orientation.Horizontal, Margin = new Thickness(8, 8, 8, 4) };
    private readonly Grid _sideAddRow = new() { Margin = new Thickness(8, 2, 8, 4), Visibility = Visibility.Collapsed };
    private readonly TextBox _sideInput = MakeInput();
    private readonly StackPanel _sidebarList = new() { Margin = new Thickness(6, 0, 6, 12) };

    private readonly TextBlock _chatHeader = new() { Foreground = FgBrush, FontSize = 13.5, FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center };
    private readonly Button _dropBtn = MakeBtn("Drop", small: true);
    private readonly ScrollViewer _chatScroll = new() { VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
    private readonly StackPanel _chatStack = new() { Margin = new Thickness(14) };
    private readonly TextBox _composer = MakeInput(multiline: true);
    private readonly ComboBox _targetBox = new() { Width = 112 };
    private readonly ComboBox _providerBox = new() { Width = 118 };
    private readonly TextBlock _statusLabel = new() { Foreground = MutedBrush, FontSize = 11.5, VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis };

    private readonly Border _termPanel = new() { Background = BrushHex("#0B0B0E"), BorderBrush = BorderBrushCol, BorderThickness = new Thickness(0, 1, 0, 0), Visibility = Visibility.Collapsed };
    private readonly TextBlock _termHeader = new() { Foreground = OrangeBrush, FontSize = 11, FontWeight = FontWeights.Bold };
    private readonly TextBox _termOut = new() { IsReadOnly = true, Background = Brushes.Transparent, Foreground = BrushHex("#86EFAC"), BorderThickness = new Thickness(0), FontFamily = MonoFont, FontSize = 11.5, Height = 115, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, TextWrapping = TextWrapping.Wrap, Text = "$ Ready" };
    private readonly TextBox _termInput = MakeInput();

    private readonly Border _rightPane = new() { Width = 360, Background = PanelBrush, BorderBrush = BorderBrushCol, BorderThickness = new Thickness(1, 0, 0, 0) };
    private readonly TextBox _commitInput = MakeInput();
    private readonly ListBox _changesList = MakeListBox(155);
    private readonly RichTextBox _diffView = new() { IsReadOnly = true, Background = BrushHex("#0D0D11"), Foreground = FgBrush, BorderThickness = new Thickness(0), FontFamily = MonoFont, FontSize = 11, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto };
    private readonly ListBox _filesList = MakeListBox(200);
    private readonly TextBox _filePreview = new() { IsReadOnly = true, Background = BrushHex("#0D0D11"), Foreground = FgBrush, BorderThickness = new Thickness(0), FontFamily = MonoFont, FontSize = 11, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto };
    private readonly Grid _changesTabGrid = new();
    private readonly Grid _filesTabGrid = new() { Visibility = Visibility.Collapsed };

    private readonly List<ProjectItem> _projects = [];
    private readonly List<TaskItem> _tasks = [];
    private readonly List<RuleItem> _rules = [];
    private readonly List<string> _memoryLines = [];
    private readonly List<string> _onlineNodes = [];
    private readonly List<LocalThread> _localThreads = [];
    private List<ProviderInfo> _providers =
    [
        new("codex", "Codex", false, "Checking…"),
        new("claude", "Claude Code", false, "Checking…"),
        new("antigravity", "Antigravity", false, "Checking…"),
    ];
    private List<ChatEntry> _log = [];
    private List<(string Code, string Path)> _gitChanges = [];
    private List<string> _files = [];

    private string _selectedProject = "";
    private int? _selectedChat;
    private string _runTarget = "all";
    private string _provider = "codex";
    private string _mode = "build";
    private string _effort = "default";
    private int _sidebarTab;
    private string? _selectedChange;
    private string? _selectedFile;
    private string _gitBranch = "";
    private string _statusNote = "";
    private int _nextLocalId = -1;
    private bool _pollingState;
    private bool _pollingChat;
    private bool _quitting;
    private string _lastStateSig = "";
    private string _lastChatSig = "";

    private Process? _daemon;
    private System.Windows.Forms.NotifyIcon? _tray;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(3) };

    public MainWindow()
    {
        Title = "Hive";
        Width = 1380;
        Height = 840;
        MinWidth = 960;
        MinHeight = 620;
        Background = BgBrush;
        Foreground = FgBrush;

        SourceInitialized += (_, _) =>
        {
            var hwnd = new WindowInteropHelper(this).Handle;
            int dark = 1;
            _ = DwmSetWindowAttribute(hwnd, 20, ref dark, sizeof(int));
        };

        Closing += (_, e) =>
        {
            if (!_quitting)
            {
                e.Cancel = true;
                Hide();
            }
        };

        BuildUi();
        SetupShortcuts();
        SetupTray();
        StartDaemon();

        _timer.Tick += async (_, _) =>
        {
            await RefreshStateAsync();
            await RefreshChatAsync();
        };
        _timer.Start();
        Loaded += async (_, _) => await RefreshAllAsync();
    }

    private string ActiveCwd
    {
        get
        {
            var p = _projects.FirstOrDefault(x => x.Slug == _selectedProject && !string.IsNullOrWhiteSpace(x.Path));
            if (p != null && Directory.Exists(p.Path)) return p.Path;
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            var hiveDir = Path.Combine(home, "hive");
            return Directory.Exists(hiveDir) ? hiveDir : home;
        }
    }

    private void BuildUi()
    {
        var root = new DockPanel();

        // Top bar
        var topBar = new Border { Background = PanelBrush, BorderBrush = BorderBrushCol, BorderThickness = new Thickness(0, 0, 0, 1), Padding = new Thickness(12, 8, 12, 8) };
        var topDock = new DockPanel();
        var leftTop = new StackPanel { Orientation = Orientation.Horizontal };
        leftTop.Children.Add(new TextBlock { Text = "Hive", Foreground = OrangeBrush, FontSize = 15, FontWeight = FontWeights.Bold, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 10, 0) });

        StyleCombo(_projectBox);
        _projectBox.Items.Add("All Projects");
        _projectBox.SelectedIndex = 0;
        _projectBox.SelectionChanged += async (_, _) =>
        {
            var idx = _projectBox.SelectedIndex;
            _selectedProject = idx > 0 && idx - 1 < _projects.Count ? _projects[idx - 1].Slug : "";
            RenderSidebar();
            await RefreshWorkspaceAsync();
        };
        leftTop.Children.Add(_projectBox);

        var addFolderBtn = MakeBtn("+ Folder");
        addFolderBtn.Margin = new Thickness(6, 0, 0, 0);
        addFolderBtn.Click += async (_, _) => await AddProjectFolderAsync();
        leftTop.Children.Add(addFolderBtn);

        _branchBtn.Margin = new Thickness(6, 0, 0, 0);
        _branchBtn.Click += (_, _) => OpenBranchDialog();
        leftTop.Children.Add(_branchBtn);

        StyleCombo(_modeBox);
        _modeBox.Margin = new Thickness(6, 0, 0, 0);
        _modeBox.Items.Add("Build");
        _modeBox.Items.Add("Plan");
        _modeBox.SelectedIndex = 0;
        _modeBox.SelectionChanged += (_, _) => _mode = _modeBox.SelectedIndex == 1 ? "plan" : "build";
        leftTop.Children.Add(_modeBox);

        StyleCombo(_effortBox);
        _effortBox.Margin = new Thickness(6, 0, 0, 0);
        _effortBox.Items.Add("Default");
        _effortBox.Items.Add("Fast");
        _effortBox.Items.Add("Deep");
        _effortBox.SelectedIndex = 0;
        _effortBox.SelectionChanged += (_, _) => _effort = _effortBox.SelectedIndex == 1 ? "fast" : _effortBox.SelectedIndex == 2 ? "deep" : "default";
        leftTop.Children.Add(_effortBox);

        var newThreadBtn = MakeBtn("+ Thread");
        newThreadBtn.Margin = new Thickness(6, 0, 0, 0);
        newThreadBtn.Click += (_, _) => { _runTarget = "local"; _targetBox.SelectedIndex = 1; _selectedChat = null; _log = []; UpdateChatHeader(); RenderSidebar(); RenderChat(); };
        leftTop.Children.Add(newThreadBtn);

        var rightTop = new StackPanel { Orientation = Orientation.Horizontal };
        _nodesLabel.Text = "● Server";
        _nodesLabel.Margin = new Thickness(0, 0, 10, 0);
        rightTop.Children.Add(_nodesLabel);

        var changesToggle = MakeBtn("Changes");
        changesToggle.Click += async (_, _) =>
        {
            _rightPane.Visibility = _rightPane.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible;
            if (_rightPane.Visibility == Visibility.Visible) await RefreshWorkspaceAsync();
        };
        rightTop.Children.Add(changesToggle);

        var termToggle = MakeBtn("Terminal");
        termToggle.Margin = new Thickness(6, 0, 0, 0);
        termToggle.Click += (_, _) =>
        {
            _termPanel.Visibility = _termPanel.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible;
            _termHeader.Text = $"TERMINAL · {ActiveCwd}";
        };
        rightTop.Children.Add(termToggle);

        var refreshBtn = MakeBtn("↻");
        refreshBtn.Margin = new Thickness(6, 0, 0, 0);
        refreshBtn.Click += async (_, _) => await RefreshAllAsync();
        rightTop.Children.Add(refreshBtn);

        DockPanel.SetDock(rightTop, Dock.Right);
        topDock.Children.Add(rightTop);
        topDock.Children.Add(leftTop);
        topBar.Child = topDock;
        DockPanel.SetDock(topBar, Dock.Top);
        root.Children.Add(topBar);

        // Left sidebar
        var sidebar = new Border { Width = 264, Background = PanelBrush, BorderBrush = BorderBrushCol, BorderThickness = new Thickness(0, 0, 1, 0) };
        var sideDock = new DockPanel();
        string[] tabNames = ["Threads", "Accounts", "Rules", "Memory"];
        for (int i = 0; i < tabNames.Length; i++)
        {
            int idx = i;
            var b = MakeBtn(tabNames[i], small: true);
            b.Margin = new Thickness(i == 0 ? 0 : 4, 0, 0, 0);
            b.Click += async (_, _) => { _sidebarTab = idx; UpdateSidebarChrome(); await RefreshStateAsync(); RenderSidebar(); };
            _sideTabRow.Children.Add(b);
        }
        DockPanel.SetDock(_sideTabRow, Dock.Top);
        sideDock.Children.Add(_sideTabRow);

        _sideAddRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        _sideAddRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        _sideInput.KeyDown += async (_, e) => { if (e.Key == Key.Enter) await AddRuleOrMemoryAsync(); };
        var sidePlus = MakeBtn("+", small: true);
        sidePlus.Margin = new Thickness(4, 0, 0, 0);
        sidePlus.Click += async (_, _) => await AddRuleOrMemoryAsync();
        Grid.SetColumn(_sideInput, 0);
        Grid.SetColumn(sidePlus, 1);
        _sideAddRow.Children.Add(_sideInput);
        _sideAddRow.Children.Add(sidePlus);
        DockPanel.SetDock(_sideAddRow, Dock.Top);
        sideDock.Children.Add(_sideAddRow);

        var sideScroll = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Content = _sidebarList };
        sideDock.Children.Add(sideScroll);
        sidebar.Child = sideDock;
        DockPanel.SetDock(sidebar, Dock.Left);
        root.Children.Add(sidebar);

        // Right pane (Changes / Files)
        BuildRightPane();
        DockPanel.SetDock(_rightPane, Dock.Right);
        root.Children.Add(_rightPane);

        // Center pane
        var center = new DockPanel { Background = BgBrush };
        var chatTop = new Border { Background = PanelBrush, BorderBrush = BorderBrushCol, BorderThickness = new Thickness(0, 0, 0, 1), Padding = new Thickness(14, 9, 14, 9) };
        var chatTopDock = new DockPanel();
        _dropBtn.Visibility = Visibility.Collapsed;
        _dropBtn.Click += async (_, _) => await DropSelectedTaskAsync();
        DockPanel.SetDock(_dropBtn, Dock.Right);
        chatTopDock.Children.Add(_dropBtn);
        chatTopDock.Children.Add(_chatHeader);
        chatTop.Child = chatTopDock;
        DockPanel.SetDock(chatTop, Dock.Top);
        center.Children.Add(chatTop);

        // Collapsible terminal
        var termStack = new StackPanel { Margin = new Thickness(8) };
        var termTop = new DockPanel { Margin = new Thickness(0, 0, 0, 4) };
        var clearBtn = MakeBtn("Clear", small: true);
        clearBtn.Click += (_, _) => _termOut.Text = "$ Ready";
        DockPanel.SetDock(clearBtn, Dock.Right);
        termTop.Children.Add(clearBtn);
        termTop.Children.Add(_termHeader);
        termStack.Children.Add(termTop);
        termStack.Children.Add(_termOut);
        _termInput.FontFamily = MonoFont;
        _termInput.Margin = new Thickness(0, 4, 0, 0);
        _termInput.KeyDown += async (_, e) => { if (e.Key == Key.Enter) await RunTerminalCommandAsync(); };
        termStack.Children.Add(_termInput);
        _termPanel.Child = termStack;
        DockPanel.SetDock(_termPanel, Dock.Bottom);
        center.Children.Add(_termPanel);

        // Composer
        var compBorder = new Border { Background = PanelBrush, BorderBrush = BorderBrushCol, BorderThickness = new Thickness(0, 1, 0, 0), Padding = new Thickness(10) };
        var compStack = new StackPanel();
        _composer.Height = 64;
        _composer.PreviewKeyDown += async (_, e) =>
        {
            if (e.Key == Key.Enter && (Keyboard.Modifiers & ModifierKeys.Shift) == 0)
            {
                e.Handled = true;
                await SendAsync();
            }
        };
        compStack.Children.Add(_attachmentList);
        compStack.Children.Add(_composer);
        AllowDrop = true;
        PreviewDragOver += (_, e) => { if (e.Data.GetDataPresent(DataFormats.FileDrop)) { e.Effects = DragDropEffects.Copy; e.Handled = true; } };
        PreviewDrop += (_, e) => { if (e.Data.GetData(DataFormats.FileDrop) is string[] paths) { AttachFiles(paths); e.Handled = true; } };

        var compRow = new DockPanel { Margin = new Thickness(0, 6, 0, 0) };
        StyleCombo(_targetBox);
        _targetBox.Items.Add("All Devices");
        _targetBox.Items.Add("This Folder");
        _targetBox.SelectedIndex = 0;
        _targetBox.SelectionChanged += async (_, _) =>
        {
            _runTarget = _targetBox.SelectedIndex == 1 ? "local" : "all";
            if (_runTarget == "all") { if (_selectedChat is < 0) _selectedChat = null; _lastChatSig = ""; UpdateChatHeader(); RenderSidebar(); await RefreshChatAsync(); }
            else { if (_selectedChat is null or >= 0) { _selectedChat = null; _log = []; RenderChat(); } UpdateChatHeader(); RenderSidebar(); }
        };
        StyleCombo(_providerBox);
        _providerBox.Margin = new Thickness(6, 0, 0, 0);
        _providerBox.Items.Add("Codex");
        _providerBox.Items.Add("Claude Code");
        _providerBox.Items.Add("Antigravity");
        _providerBox.SelectedIndex = 0;
        _providerBox.SelectionChanged += (_, _) =>
        {
            _provider = _providerBox.SelectedIndex switch { 1 => "claude", 2 => "antigravity", _ => "codex" };
            UpdateChatHeader();
        };
        var leftComp = new StackPanel { Orientation = Orientation.Horizontal };
        leftComp.Children.Add(_targetBox);
        leftComp.Children.Add(_providerBox);

        var atFileBtn = MakeBtn("@ File", small: true);
        atFileBtn.Margin = new Thickness(6, 0, 8, 0);
        atFileBtn.Click += (_, _) =>
        {
            var f = _selectedFile ?? _selectedChange;
            if (!string.IsNullOrEmpty(f)) _composer.Text += (string.IsNullOrEmpty(_composer.Text) ? "" : " ") + $"@{f} ";
        };
        leftComp.Children.Add(atFileBtn);
        var attachBtn = MakeBtn("Attach", small: true);
        attachBtn.Click += (_, _) => { var picker = new OpenFileDialog { Multiselect = true }; if (picker.ShowDialog() == true) AttachFiles(picker.FileNames); };
        leftComp.Children.Add(attachBtn);

        var sendBtn = MakeBtn("Send ↵", accent: true);
        sendBtn.Click += async (_, _) => await SendAsync();
        DockPanel.SetDock(sendBtn, Dock.Right);
        DockPanel.SetDock(leftComp, Dock.Left);
        compRow.Children.Add(sendBtn);
        compRow.Children.Add(leftComp);
        compRow.Children.Add(_statusLabel);
        compStack.Children.Add(compRow);
        compBorder.Child = compStack;
        DockPanel.SetDock(compBorder, Dock.Bottom);
        center.Children.Add(compBorder);

        _chatScroll.Content = _chatStack;
        center.Children.Add(_chatScroll);
        root.Children.Add(center);

        Content = root;
        UpdateSidebarChrome();
        UpdateChatHeader();
        RenderChat();
        RenderSidebar();
    }

    private void BuildRightPane()
    {
        var dock = new DockPanel();
        var tabs = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(8, 8, 8, 6) };
        var bChanges = MakeBtn("Changes", small: true);
        var bFiles = MakeBtn("Files", small: true);
        bFiles.Margin = new Thickness(6, 0, 0, 0);
        bChanges.Click += (_, _) => { _changesTabGrid.Visibility = Visibility.Visible; _filesTabGrid.Visibility = Visibility.Collapsed; };
        bFiles.Click += (_, _) => { _changesTabGrid.Visibility = Visibility.Collapsed; _filesTabGrid.Visibility = Visibility.Visible; };
        tabs.Children.Add(bChanges);
        tabs.Children.Add(bFiles);
        DockPanel.SetDock(tabs, Dock.Top);
        dock.Children.Add(tabs);

        // Changes tab
        _changesTabGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        _changesTabGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(160) });
        _changesTabGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });

        var gitControls = new StackPanel { Margin = new Thickness(8, 0, 8, 6) };
        var commitRow = new Grid();
        commitRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        commitRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        _commitInput.KeyDown += async (_, e) => { if (e.Key == Key.Enter) await DoCommitAsync(); };
        var commitBtn = MakeBtn("Commit", small: true);
        commitBtn.Margin = new Thickness(4, 0, 0, 0);
        commitBtn.Click += async (_, _) => await DoCommitAsync();
        Grid.SetColumn(_commitInput, 0);
        Grid.SetColumn(commitBtn, 1);
        commitRow.Children.Add(_commitInput);
        commitRow.Children.Add(commitBtn);
        gitControls.Children.Add(commitRow);

        var gitBtns = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 6, 0, 0) };
        void AddGitBtn(string label, Func<Task> fn)
        {
            var btn = MakeBtn(label, small: true);
            btn.Margin = new Thickness(gitBtns.Children.Count == 0 ? 0 : 6, 0, 0, 0);
            btn.Click += async (_, _) => await fn();
            gitBtns.Children.Add(btn);
        }
        AddGitBtn("Push", () => RunGitAsync("push"));
        AddGitBtn("Pull", () => RunGitAsync("pull"));
        AddGitBtn("Draft PR", () => RunGitAsync("pr"));
        AddGitBtn("Revert", () => RunGitAsync("revert", _selectedChange ?? ""));
        gitControls.Children.Add(gitBtns);
        Grid.SetRow(gitControls, 0);
        _changesTabGrid.Children.Add(gitControls);

        _changesList.SelectionChanged += async (_, _) =>
        {
            var idx = _changesList.SelectedIndex;
            if (idx >= 0 && idx < _gitChanges.Count)
            {
                _selectedChange = _gitChanges[idx].Path;
                await RefreshWorkspaceAsync();
            }
        };
        Grid.SetRow(_changesList, 1);
        _changesTabGrid.Children.Add(_changesList);

        Grid.SetRow(_diffView, 2);
        _changesTabGrid.Children.Add(_diffView);

        // Files tab
        _filesTabGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(200) });
        _filesTabGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        _filesList.SelectionChanged += async (_, _) =>
        {
            var idx = _filesList.SelectedIndex;
            if (idx >= 0 && idx < _files.Count) await OpenFileAsync(_files[idx]);
        };
        Grid.SetRow(_filesList, 0);
        _filesTabGrid.Children.Add(_filesList);
        _filePreview.Text = "Click a file above to inspect it.";
        Grid.SetRow(_filePreview, 1);
        _filesTabGrid.Children.Add(_filePreview);

        var host = new Grid();
        host.Children.Add(_changesTabGrid);
        host.Children.Add(_filesTabGrid);
        dock.Children.Add(host);
        _rightPane.Child = dock;
    }

    private void SetupShortcuts()
    {
        KeyDown += async (_, e) =>
        {
            if ((Keyboard.Modifiers & ModifierKeys.Control) == 0) return;
            if (e.Key == Key.N) { _runTarget = "local"; _targetBox.SelectedIndex = 1; _selectedChat = null; _log = []; UpdateChatHeader(); RenderSidebar(); RenderChat(); }
            else if (e.Key == Key.D) { _rightPane.Visibility = _rightPane.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible; }
            else if (e.Key == Key.J) { _termPanel.Visibility = _termPanel.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible; _termHeader.Text = $"TERMINAL · {ActiveCwd}"; }
            else if (e.Key == Key.R) { await RefreshAllAsync(); }
        };
    }

    private void SetupTray()
    {
        var menu = new System.Windows.Forms.ContextMenuStrip();
        menu.Items.Add("Open Hive", null, (_, _) => Dispatcher.Invoke(() => { Show(); WindowState = WindowState.Normal; Activate(); }));
        menu.Items.Add("Quit Hive", null, (_, _) => Dispatcher.Invoke(QuitApp));
        _tray = new System.Windows.Forms.NotifyIcon
        {
            Text = "Hive",
            Icon = System.Drawing.SystemIcons.Application,
            ContextMenuStrip = menu,
            Visible = true
        };
        _tray.DoubleClick += (_, _) => Dispatcher.Invoke(() => { Show(); WindowState = WindowState.Normal; Activate(); });
    }

    private void StartDaemon()
    {
        var dir = AppContext.BaseDirectory;
        var exe = new[] { Path.Combine(dir, "hive.exe"), Path.Combine(dir, "hive-windows.exe") }.FirstOrDefault(File.Exists);
        if (exe == null) return;
        try
        {
            _daemon = Process.Start(new ProcessStartInfo(exe, "daemon") { UseShellExecute = false, CreateNoWindow = true });
        }
        catch { }
    }

    private void QuitApp()
    {
        _quitting = true;
        _timer.Stop();
        try { if (_daemon is { HasExited: false }) _daemon.Kill(true); } catch { }
        if (_tray != null) { _tray.Visible = false; _tray.Dispose(); }
        Application.Current.Shutdown();
    }

    private static (string BaseUrl, string Token)? LoadNodeConf()
    {
        try
        {
            var path = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".config", "hive", "node.json");
            if (!File.Exists(path)) return null;
            using var doc = JsonDocument.Parse(File.ReadAllText(path));
            var srv = doc.RootElement.GetProperty("server").GetString() ?? "";
            var tok = doc.RootElement.GetProperty("token").GetString() ?? "";
            if (string.IsNullOrEmpty(srv) || string.IsNullOrEmpty(tok)) return null;
            var baseUrl = srv.StartsWith("http://127.0.0.1:8790", StringComparison.OrdinalIgnoreCase) ? "http://127.0.0.1:8790" : "http://127.0.0.1:8791";
            return (baseUrl, tok);
        }
        catch { return null; }
    }

    private static async Task<JsonNode?> ApiAsync(string method, string path, object? body = null, int timeoutSec = 15)
    {
        var conf = LoadNodeConf();
        if (conf == null) return null;
        try
        {
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(timeoutSec));
            using var req = new HttpRequestMessage(new HttpMethod(method), conf.Value.BaseUrl + path);
            req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", conf.Value.Token);
            if (body != null) req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
            using var resp = await Http.SendAsync(req, cts.Token);
            if (!resp.IsSuccessStatusCode) return null;
            var text = await resp.Content.ReadAsStringAsync(cts.Token);
            return JsonNode.Parse(text);
        }
        catch { return null; }
    }

    private async Task RefreshAllAsync()
    {
        await Task.WhenAll(RefreshProvidersAsync(), RefreshStateAsync(), RefreshChatAsync(), RefreshWorkspaceAsync());
    }

    private async Task RefreshProvidersAsync()
    {
        var list = await Task.Run(() =>
        {
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            var cBin = FindCli("codex");
            var cIn = cBin != null && File.Exists(Path.Combine(home, ".codex", "auth.json"));
            var codex = new ProviderInfo("codex", "Codex", cIn, cIn ? "Signed in" : cBin != null ? "Click Sign in" : "Not installed");

            var clBin = FindCli("claude");
            bool clIn = false;
            string clDet = clBin != null ? "Click Sign in" : "Not installed";
            if (clBin != null)
            {
                var (ok, output) = RunSync(clBin, ["auth", "status", "--json"], home);
                try
                {
                    if (ok && JsonNode.Parse(output) is JsonObject jo && jo["loggedIn"]?.GetValue<bool>() == true)
                    {
                        clIn = true;
                        clDet = $"Signed in ({jo["subscriptionType"]?.GetValue<string>() ?? "active"})";
                    }
                }
                catch { }
            }

            var aBin = FindCli("agy");
            bool aIn = false;
            string aDet = aBin != null ? "Click Sign in" : "Not installed";
            if (aBin != null)
            {
                var (_, ver) = RunSync(aBin, ["--version"], home);
                var agyDir = Path.Combine(home, ".gemini", "antigravity");
                if (File.Exists(Path.Combine(agyDir, "antigravity_state.pbtxt")) || Directory.Exists(Path.Combine(agyDir, "conversations")))
                {
                    aIn = true;
                    var v = ver.Trim();
                    aDet = string.IsNullOrEmpty(v) ? "Signed in" : $"Signed in ({v})";
                }
            }
            return new List<ProviderInfo> { codex, new("claude", "Claude Code", clIn, clDet), new("antigravity", "Antigravity", aIn, aDet) };
        });

        _providers = list;
        UpdateStatusBar();
        if (_sidebarTab == 1) RenderSidebar();
    }

    private async Task RefreshStateAsync()
    {
        if (_pollingState) return;
        _pollingState = true;
        try
        {
            var v = await ApiAsync("GET", "/api/state?view=dashboard");
            if (v is JsonObject obj)
            {
                _projects.Clear();
                if (obj["projects"] is JsonArray ps)
                {
                    foreach (var n in ps)
                    {
                        var slug = n?["slug"]?.GetValue<string>() ?? "";
                        var title = n?["title"]?.GetValue<string>();
                        _projects.Add(new ProjectItem(slug, string.IsNullOrWhiteSpace(title) ? slug : title, n?["path"]?.GetValue<string>() ?? ""));
                    }
                }
                _tasks.Clear();
                if (obj["tasks"] is JsonArray ts)
                {
                    foreach (var n in ts.Take(60))
                    {
                        _tasks.Add(new TaskItem(n?["id"]?.GetValue<int>() ?? 0, n?["title"]?.GetValue<string>() ?? "", n?["status"]?.GetValue<string>() ?? "", n?["project"]?.GetValue<string>() ?? ""));
                    }
                }
                _onlineNodes.Clear();
                if (obj["nodes"] is JsonArray ns)
                {
                    var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                    foreach (var n in ns)
                    {
                        var seen = n?["seen"]?.GetValue<long>() ?? 0;
                        var name = n?["name"]?.GetValue<string>();
                        if (!string.IsNullOrEmpty(name) && now - seen < 90_000) _onlineNodes.Add(name);
                    }
                }
            }

            if (_sidebarTab == 2 && await ApiAsync("GET", "/api/rules") is JsonArray rs)
            {
                _rules.Clear();
                foreach (var n in rs)
                {
                    if ((n?["active"]?.GetValue<int>() ?? 1) != 0)
                        _rules.Add(new RuleItem(n?["id"]?.GetValue<int>() ?? 0, n?["text"]?.GetValue<string>() ?? "", n?["scope"]?.GetValue<string>() ?? ""));
                }
            }

            if (_sidebarTab == 3 && await ApiAsync("GET", "/api/memory") is JsonObject m)
            {
                _memoryLines.Clear();
                foreach (var sec in new[] { "profile", "contacts", "playbooks" })
                {
                    if (m[sec] is not JsonArray arr || arr.Count == 0) continue;
                    _memoryLines.Add($"— {sec.ToUpperInvariant()} —");
                    foreach (var row in arr.Take(20))
                    {
                        var k = row?["key"]?.GetValue<string>() ?? row?["name"]?.GetValue<string>() ?? row?["host"]?.GetValue<string>() ?? "";
                        var val = row?["value"]?.GetValue<string>() ?? row?["email"]?.GetValue<string>() ?? row?["steps"]?.GetValue<string>() ?? "";
                        _memoryLines.Add($"{k}: {val}");
                    }
                }
            }

            var sig = $"{_sidebarTab}|{_projects.Count}|{_tasks.Count}|{_rules.Count}|{_memoryLines.Count}|{string.Join(",", _onlineNodes)}|{_tasks.FirstOrDefault()?.Status}";
            _nodesLabel.Text = _onlineNodes.Count == 0 ? "● Server" : "● " + string.Join("  ● ", _onlineNodes.Take(3));
            SyncProjectPicker();
            if (sig != _lastStateSig)
            {
                _lastStateSig = sig;
                RenderSidebar();
                UpdateChatHeader();
            }
        }
        finally { _pollingState = false; }
    }

    private void SyncProjectPicker()
    {
        var want = new List<string> { "All Projects" };
        want.AddRange(_projects.Select(p => p.Title));
        if (_projectBox.Items.Count == want.Count && want.SequenceEqual(_projectBox.Items.Cast<string>())) return;
        _projectBox.Items.Clear();
        foreach (var item in want) _projectBox.Items.Add(item);
        var idx = _projects.FindIndex(p => p.Slug == _selectedProject);
        _projectBox.SelectedIndex = idx >= 0 ? idx + 1 : 0;
    }

    private async Task RefreshChatAsync()
    {
        if (_selectedChat is < 0)
        {
            var lt = _localThreads.FirstOrDefault(x => x.Id == _selectedChat);
            if (lt != null) { _log = [.. lt.Log]; RenderChat(); }
            return;
        }
        if (_selectedChat == null && _runTarget != "all") return;
        if (_pollingChat) return;
        _pollingChat = true;
        var target = _selectedChat;
        try
        {
            JsonArray? rows = target is > 0
                ? (await ApiAsync("GET", $"/api/tasks/{target}?session=1&after=0"))?["log"] as JsonArray
                : await ApiAsync("GET", "/api/orchestrator?page=recent") as JsonArray;

            if (_selectedChat == target && (target != null || _runTarget == "all") && rows != null)
            {
                var next = new List<ChatEntry>();
                foreach (var r in rows)
                {
                    var w = r?["who"]?.GetValue<string>() ?? "";
                    var txt = (r?["text"]?.GetValue<string>() ?? "").Trim();
                    if (w != "orchestrator input" && !string.IsNullOrEmpty(txt)) next.Add(new ChatEntry(w, txt, r?["task_id"]?.GetValue<int>() ?? 0));
                }
                var sig = $"{target}|{next.Count}|{(next.Count > 0 ? next[^1].Text.Length : 0)}";
                if (sig != _lastChatSig)
                {
                    _lastChatSig = sig;
                    _log = next;
                    RenderChat();
                }
            }
        }
        finally { _pollingChat = false; }
    }

    private async Task RefreshWorkspaceAsync()
    {
        var cwd = ActiveCwd;
        var sel = _selectedChange;
        var res = await Task.Run(() =>
        {
            var (_, stOut) = RunGitCmd("status --porcelain=v1 -b", cwd);
            var br = "";
            var ch = new List<(string, string)>();
            foreach (var raw in stOut.Split('\n', StringSplitOptions.RemoveEmptyEntries))
            {
                var l = raw.TrimEnd('\r');
                if (l.StartsWith("## ")) br = l[3..].Split("...")[0];
                else if (l.Length >= 4) ch.Add((l[..2].Trim(), l[3..].Trim()));
            }
            string diff;
            if (!string.IsNullOrEmpty(sel))
            {
                var (_, d) = RunGitCmd($"diff --no-color HEAD -- \"{sel.Replace("\"", "\\\"")}\"", cwd);
                if (!string.IsNullOrWhiteSpace(d)) diff = d;
                else
                {
                    var full = Path.Combine(cwd, sel);
                    diff = File.Exists(full) ? string.Join("\n", File.ReadLines(full).Take(250).Select(x => "+ " + x)) : "";
                }
            }
            else
            {
                var (_, d) = RunGitCmd("diff --no-color", cwd);
                diff = d.Length > 100_000 ? d[..100_000] : d;
            }
            var (okLs, lsOut) = RunGitCmd("ls-files --cached --others --exclude-standard", cwd);
            var fls = okLs
                ? lsOut.Split('\n', StringSplitOptions.RemoveEmptyEntries).Select(x => x.TrimEnd('\r')).Take(300).ToList()
                : Directory.EnumerateFiles(cwd).Select(Path.GetFileName).Where(x => x != null).Cast<string>().Take(200).ToList();
            return (br, ch, diff, fls);
        });

        _gitBranch = res.br;
        _gitChanges = res.ch;
        _files = res.fls;
        _branchBtn.Content = string.IsNullOrEmpty(_gitBranch) ? "⎇ —" : $"⎇ {_gitBranch} ({_gitChanges.Count})";

        _changesList.Items.Clear();
        foreach (var (code, path) in _gitChanges) _changesList.Items.Add($"{code}  {path}");
        RenderDiff(string.IsNullOrWhiteSpace(res.diff) ? "Working tree clean." : res.diff);

        _filesList.Items.Clear();
        foreach (var f in _files) _filesList.Items.Add($"📄 {f}");
    }

    private void RenderDiff(string text)
    {
        var doc = new FlowDocument { PageWidth = 2000 };
        var para = new Paragraph { Margin = new Thickness(6), LineHeight = 15 };
        foreach (var raw in text.Split('\n'))
        {
            var l = raw.TrimEnd('\r');
            var run = new Run(l + "\n")
            {
                Foreground = l.StartsWith('+') ? GreenBrush : l.StartsWith('-') ? RedBrush : l.StartsWith("@@") ? BlueBrush : FgBrush
            };
            para.Inlines.Add(run);
        }
        doc.Blocks.Add(para);
        _diffView.Document = doc;
    }

    private async Task OpenFileAsync(string rel)
    {
        _selectedFile = rel;
        var full = Path.Combine(ActiveCwd, rel);
        var text = await Task.Run(() =>
        {
            try
            {
                var raw = File.ReadAllText(full);
                return raw.Length > 60_000 ? raw[..60_000] : raw;
            }
            catch { return "(unreadable)"; }
        });
        if (_selectedFile == rel) _filePreview.Text = text;
    }

    private async Task AddProjectFolderAsync()
    {
        var dlg = new OpenFolderDialog { Title = "Add Project Folder" };
        if (dlg.ShowDialog() != true) return;
        var path = dlg.FolderName;
        var name = Path.GetFileName(path.TrimEnd('\\', '/'));
        var slug = name.ToLowerInvariant().Replace(' ', '-');
        _selectedProject = slug;
        _projects.Insert(0, new ProjectItem(slug, name, path));
        SyncProjectPicker();
        await RefreshWorkspaceAsync();
        await ApiAsync("POST", "/api/projects", new { slug, title = name, path, default_nodes = new[] { "windows", "vm" } });
        await RefreshStateAsync();
    }

    private void OpenBranchDialog()
    {
        var win = new Window { Title = "Switch or create git branch", Width = 340, Height = 165, Background = PanelBrush, Foreground = FgBrush, WindowStartupLocation = WindowStartupLocation.CenterOwner, Owner = this, ResizeMode = ResizeMode.NoResize };
        var stack = new StackPanel { Margin = new Thickness(16) };
        stack.Children.Add(new TextBlock { Text = "Prefix with '+' to create a new branch.", Foreground = MutedBrush, FontSize = 11.5, Margin = new Thickness(0, 0, 0, 8) });
        var box = MakeInput();
        box.Text = _gitBranch;
        stack.Children.Add(box);
        var row = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Margin = new Thickness(0, 12, 0, 0) };
        var cancel = MakeBtn("Cancel");
        cancel.Click += (_, _) => win.Close();
        var ok = MakeBtn("Checkout", accent: true);
        ok.Margin = new Thickness(8, 0, 0, 0);
        ok.Click += async (_, _) =>
        {
            var raw = box.Text.Trim();
            win.Close();
            if (raw.StartsWith('+')) await RunGitAsync("checkout", raw[1..], create: true);
            else if (!string.IsNullOrEmpty(raw)) await RunGitAsync("checkout", raw);
        };
        row.Children.Add(cancel);
        row.Children.Add(ok);
        stack.Children.Add(row);
        win.Content = stack;
        win.ShowDialog();
    }

    private async Task DoCommitAsync()
    {
        var msg = _commitInput.Text.Trim();
        _commitInput.Text = "";
        await RunGitAsync("commit", msg);
    }

    private async Task RunGitAsync(string op, string arg = "", bool create = false)
    {
        var cwd = ActiveCwd;
        string? psCmd = op switch
        {
            "commit" => string.IsNullOrWhiteSpace(arg) ? null : $"git add -A; git commit -m \"{arg.Replace("\"", "\\\"")}\"",
            "push" => "git push",
            "pull" => "git pull --rebase",
            "pr" => "gh pr create --draft --fill",
            "revert" => string.IsNullOrWhiteSpace(arg) ? null : $"git checkout -- \"{arg}\" 2>$null; if ($LASTEXITCODE -ne 0) {{ Remove-Item -Force \"{arg}\" }}",
            "checkout" => string.IsNullOrWhiteSpace(arg) ? null : $"git checkout {(create ? "-b " : "")}\"{arg}\"",
            _ => null
        };
        if (psCmd == null) { SetStatus("Missing git argument."); return; }
        SetStatus($"git {op}…");
        var (ok, output) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", psCmd], cwd));
        var brief = output.Trim().Replace('\n', ' ');
        if (brief.Length > 80) brief = brief[..80];
        SetStatus($"git {op} {(ok ? "ok" : "failed")}: {brief}");
        await RefreshWorkspaceAsync();
    }

    private async Task RunTerminalCommandAsync()
    {
        var cmd = _termInput.Text.Trim();
        if (string.IsNullOrEmpty(cmd)) return;
        _termInput.Text = "";
        _termOut.AppendText($"\n$ {cmd}\n");
        var cwd = ActiveCwd;
        var (_, output) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", cmd], cwd));
        _termOut.AppendText(output + (output.EndsWith('\n') ? "" : "\n"));
        _termOut.ScrollToEnd();
        await RefreshWorkspaceAsync();
    }

    private void LoginProvider(string id)
    {
        var cmd = id == "codex" ? "codex login" : id == "claude" ? "claude auth login" : "agy";
        SetStatus($"Opening PowerShell for {id}…");
        try { Process.Start(new ProcessStartInfo("powershell.exe", $"-NoExit -Command \"{cmd}\"") { UseShellExecute = true }); } catch { }
        _ = Task.Run(async () =>
        {
            for (int i = 0; i < 10; i++)
            {
                await Task.Delay(3000);
                await Dispatcher.InvokeAsync(RefreshProvidersAsync);
            }
        });
    }

    private async Task ConnectAllHarnessesAsync()
    {
        var dir = AppContext.BaseDirectory;
        var bin = new[] { Path.Combine(dir, "hive.exe"), Path.Combine(dir, "hive-windows.exe"), FindCli("hive") }.FirstOrDefault(x => x != null && File.Exists(x));
        if (bin == null) { SetStatus("hive.exe not found."); return; }
        SetStatus("Wiring MCP + hooks…");
        var (_, output) = await Task.Run(() => RunSync(bin, ["connect", "all"], Environment.GetFolderPath(Environment.SpecialFolder.UserProfile)));
        var brief = output.Replace("\r", "").Replace("\n", " · ").Trim();
        SetStatus(brief.Length > 110 ? brief[..110] : brief);
        await RefreshProvidersAsync();
    }

    private readonly List<string> _attachments = [];
    private readonly WrapPanel _attachmentList = new();
    private bool _sending;
    private void AttachFiles(IEnumerable<string> paths)
    {
        foreach (var path in paths)
        {
            if (!File.Exists(path)) continue;
            if (new FileInfo(path).Length > 25 * 1024 * 1024) { SetStatus("Attachments must be 25 MB or smaller"); continue; }
            _attachments.Add(path);
        }
        RenderAttachments();
    }
    private void RenderAttachments()
    {
        _attachmentList.Children.Clear();
        foreach (var path in _attachments.ToArray())
        {
            var button = MakeBtn(Path.GetFileName(path) + " ×", small: true);
            button.ToolTip = "Remove attachment";
            button.Click += (_, _) => { _attachments.Remove(path); RenderAttachments(); };
            _attachmentList.Children.Add(button);
        }
    }

    private async Task SendAsync()
    {
        var draft = _composer.Text;
        var batch = _attachments.ToArray();
        if (_sending || (string.IsNullOrWhiteSpace(draft) && batch.Length == 0)) return;
        var tid = _selectedChat;
        var local = _runTarget == "local" || tid is < 0;
        _sending = true;
        try
        {
            var parts = new List<string> { draft.Trim() };
            foreach (var path in batch)
            {
                if (new FileInfo(path).Length > 25 * 1024 * 1024) throw new IOException("Attachments must be 25 MB or smaller");
                var data = Convert.ToBase64String(await File.ReadAllBytesAsync(path));
                var uploaded = await ApiAsync("POST", $"/api/files?node=windows&name={Uri.EscapeDataString(Path.GetFileName(path))}", new { data }, 120);
                var remote = uploaded?["path"]?.GetValue<string>() ?? throw new IOException($"Couldn't attach {Path.GetFileName(path)}");
                parts.Add($"Attachment: {(local ? path : remote)}");
            }
            var text = string.Join("\n\n", parts.Where(p => !string.IsNullOrEmpty(p)));
            if (local) await SendLocalAsync(text);
            else
            {
                var bodyText = _mode == "plan" ? $"[PLAN MODE: outline a plan and wait before editing]\n{text}" : text;
                var ok = tid is > 0
                    ? await ApiAsync("POST", $"/api/tasks/{tid}/message", new { text = bodyText }, 30)
                    : await ApiAsync("POST", "/api/requests", new { text = bodyText, node = "windows", context = new { project = _selectedProject, folder = ActiveCwd, mode = _mode, effort = _effort, provider = _provider } }, 30);
                if (ok == null) throw new IOException("Can't reach Hive; your draft is saved");
            }
            if (_composer.Text == draft) _composer.Text = "";
            foreach (var path in batch) _attachments.Remove(path);
            RenderAttachments(); SetStatus("Sent");
            await RefreshStateAsync(); await RefreshChatAsync();
        }
        catch (Exception e) { SetStatus(e.Message); }
        finally { _sending = false; }
    }

    private async Task SendLocalAsync(string text)
    {
        LocalThread lt;
        if (_selectedChat is < 0 && _localThreads.FirstOrDefault(x => x.Id == _selectedChat) is { } existing)
        {
            lt = existing;
            lt.Running = true;
            lt.Log.Add(new ChatEntry("owner", text));
        }
        else
        {
            var id = _nextLocalId--;
            lt = new LocalThread { Id = id, Provider = _provider, Cwd = ActiveCwd, Title = text.Length > 36 ? text[..36] : text, Running = true };
            lt.Log.Add(new ChatEntry("owner", text));
            _localThreads.Insert(0, lt);
            _selectedChat = id;
        }
        _log = [.. lt.Log];
        RenderSidebar();
        UpdateChatHeader();
        RenderChat();
        SetStatus($"Running {lt.Provider}…");

        var prov = lt.Provider;
        var cwd = lt.Cwd;
        var sid = lt.SessionId;
        var mode = _mode;
        var effort = _effort;

        await Task.Run(async () =>
        {
            var binName = prov == "antigravity" ? "agy" : prov;
            var bin = FindCli(binName);
            if (bin == null)
            {
                await Dispatcher.InvokeAsync(() => AppendLocal(lt, "needs you", $"{binName} not found.", done: true));
                return;
            }
            var args = BuildLocalArgs(prov, text, cwd, mode, effort, sid);
            var psi = MakeCliStartInfo(bin, args, cwd);
            using var proc = new Process { StartInfo = psi };
            try { proc.Start(); }
            catch (Exception ex)
            {
                await Dispatcher.InvokeAsync(() => AppendLocal(lt, "needs you", ex.Message, done: true));
                return;
            }
            proc.StandardInput.Close();
            var errTask = proc.StandardError.ReadToEndAsync();
            bool saw = false;
            string? line;
            while ((line = await proc.StandardOutput.ReadLineAsync()) != null)
            {
                JsonNode? node;
                try { node = JsonNode.Parse(line); } catch { continue; }
                if (node is not JsonObject v) continue;
                var had = await Dispatcher.InvokeAsync(() => HandleLocalEvent(lt, prov, v, saw));
                saw = saw || had;
            }
            await proc.WaitForExitAsync();
            var errText = (await errTask).Trim();
            await Dispatcher.InvokeAsync(() =>
            {
                if (proc.ExitCode != 0 && !saw)
                    AppendLocal(lt, "needs you", string.IsNullOrEmpty(errText) ? $"{prov} failed. Check Accounts." : errText, done: true);
                else
                {
                    lt.Running = false;
                    SetStatus($"{prov} ready");
                    RenderSidebar();
                    _ = RefreshWorkspaceAsync();
                }
            });
        });
    }

    private static List<string> BuildLocalArgs(string prov, string text, string cwd, string mode, string effort, string? sid)
    {
        if (prov == "codex")
        {
            if (sid != null) return ["exec", "resume", sid, "--json", text];
            var a = new List<string> { "exec", "--json", "--skip-git-repo-check", "--cd", cwd };
            if (mode == "plan") a.AddRange(["-s", "read-only", text]);
            else a.AddRange(["--dangerously-bypass-approvals-and-sandbox", text]);
            return a;
        }
        if (prov == "claude")
        {
            var a = new List<string> { "-p", text, "--output-format", "stream-json", "--verbose", "--permission-mode", mode == "plan" ? "plan" : "bypassPermissions" };
            if (mode != "plan") a.Add("--dangerously-skip-permissions");
            if (sid != null) a.AddRange(["--resume", sid]);
            return a;
        }
        var ag = new List<string> { "--output-format", "stream-json", "--mode", mode == "plan" ? "plan" : "auto" };
        if (mode != "plan") ag.Add("--dangerously-skip-permissions");
        if (effort == "fast") ag.AddRange(["--effort", "low"]);
        else if (effort == "deep") ag.AddRange(["--effort", "high"]);
        if (sid != null) ag.AddRange(["--conversation", sid]);
        ag.AddRange(["--print", text]);
        return ag;
    }

    private bool HandleLocalEvent(LocalThread lt, string prov, JsonObject v, bool saw)
    {
        if (prov == "codex")
        {
            if (v["type"]?.GetValue<string>() == "thread.started" && v["thread_id"]?.GetValue<string>() is { } s) lt.SessionId = s;
            if (v["type"]?.GetValue<string>() == "item.completed" && v["item"] is JsonObject it)
            {
                var k = it["type"]?.GetValue<string>() ?? "";
                if (k == "agent_message" && it["text"]?.GetValue<string>() is { Length: > 0 } t) { AppendLocal(lt, "agent", t); return true; }
                if (k is "command_execution" or "file_change") AppendLocal(lt, "tool", $"{k}: {it["command"]?.GetValue<string>() ?? ""}");
            }
        }
        else if (prov == "claude")
        {
            if (v["type"]?.GetValue<string>() == "system" && v["session_id"]?.GetValue<string>() is { } s) lt.SessionId = s;
            if (v["type"]?.GetValue<string>() == "assistant" && v["message"]?["content"] is JsonArray bs)
            {
                foreach (var b in bs)
                {
                    if (b?["type"]?.GetValue<string>() == "text" && b["text"]?.GetValue<string>() is { } t && !string.IsNullOrWhiteSpace(t)) { AppendLocal(lt, "agent", t); saw = true; }
                    else if (b?["type"]?.GetValue<string>() == "tool_use" && b["name"]?.GetValue<string>() is { } n) AppendLocal(lt, "tool", $"▸ {n}");
                }
            }
        }
        else
        {
            if ((v["conversation_id"]?.GetValue<string>() ?? v["result"]?["conversation_id"]?.GetValue<string>()) is { } c) lt.SessionId = c;
            if (v["event"]?.GetValue<string>() == "step_update" && v["step_update"]?["text_delta"]?.GetValue<string>() is { Length: > 0 } d)
            {
                if (lt.Log.Count > 0 && lt.Log[^1].Who == "agent") lt.Log[^1] = new ChatEntry("agent", lt.Log[^1].Text + d);
                else lt.Log.Add(new ChatEntry("agent", d));
                if (_selectedChat == lt.Id) { _log = [.. lt.Log]; RenderChat(); }
                return true;
            }
            if (v["event"]?.GetValue<string>() == "result" && !saw && v["result"]?["response"]?.GetValue<string>() is { Length: > 0 } r) { AppendLocal(lt, "agent", r); return true; }
        }
        return saw;
    }

    private void AppendLocal(LocalThread lt, string who, string text, bool done = false)
    {
        lt.Log.Add(new ChatEntry(who, text));
        if (done) { lt.Running = false; SetStatus("Done"); RenderSidebar(); _ = RefreshWorkspaceAsync(); }
        if (_selectedChat == lt.Id) { _log = [.. lt.Log]; RenderChat(); }
    }

    private async Task AddRuleOrMemoryAsync()
    {
        var t = _sideInput.Text.Trim();
        if (string.IsNullOrEmpty(t)) return;
        _sideInput.Text = "";
        if (_sidebarTab == 2)
            await ApiAsync("POST", "/api/rules", new { text = t, quote = t, scope = string.IsNullOrEmpty(_selectedProject) ? "" : $"project:{_selectedProject}" });
        else if (_sidebarTab == 3)
        {
            var parts = t.Split(':', 2);
            await ApiAsync("POST", "/api/memory", new { action = "save_profile", key = parts.Length == 2 ? parts[0].Trim() : "note", value = parts.Length == 2 ? parts[1].Trim() : t });
        }
        await RefreshStateAsync();
    }

    private async Task DropSelectedTaskAsync()
    {
        if (_selectedChat is > 0)
        {
            await ApiAsync("POST", $"/api/tasks/{_selectedChat}/drop");
            await RefreshStateAsync();
        }
    }

    private void UpdateSidebarChrome()
    {
        for (int i = 0; i < _sideTabRow.Children.Count; i++)
        {
            if (_sideTabRow.Children[i] is Button b)
                b.Background = i == _sidebarTab ? SelectBrush : CardBrush;
        }
        _sideAddRow.Visibility = _sidebarTab is 2 or 3 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void RenderSidebar()
    {
        _sidebarList.Children.Clear();
        if (_sidebarTab == 0)
        {
            AddSideRow("★ Orchestrator", _selectedChat == null && _runTarget == "all", async () => { _runTarget = "all"; _targetBox.SelectedIndex = 0; _selectedChat = null; _lastChatSig = ""; UpdateChatHeader(); RenderSidebar(); await RefreshChatAsync(); });
            if (_localThreads.Count > 0)
            {
                AddSideHeader("LOCAL THREADS");
                foreach (var lt in _localThreads)
                {
                    var thread = lt;
                    AddSideRow($"{(thread.Running ? "🟡" : "🟢")} [{thread.Provider}] {thread.Title}", _selectedChat == thread.Id, () =>
                    {
                        _runTarget = "local";
                        _targetBox.SelectedIndex = 1;
                        _provider = thread.Provider;
                        _providerBox.SelectedIndex = thread.Provider == "claude" ? 1 : thread.Provider == "antigravity" ? 2 : 0;
                        _selectedChat = thread.Id;
                        _log = [.. thread.Log];
                        UpdateChatHeader();
                        RenderSidebar();
                        RenderChat();
                        return Task.CompletedTask;
                    });
                }
            }
            AddSideHeader("HIVE TASKS");
            foreach (var t in _tasks.Where(x => string.IsNullOrEmpty(_selectedProject) || x.Project == _selectedProject))
            {
                var task = t;
                var dot = task.Status == "needs" ? "🔴" : task.Status is "working" or "open" ? "🟡" : "○";
                var prefix = string.IsNullOrEmpty(task.Project) ? "" : $"[{task.Project}] ";
                AddSideRow($"{dot} {prefix}{task.Title}", _selectedChat == task.Id, async () =>
                {
                    _runTarget = "all";
                    _targetBox.SelectedIndex = 0;
                    _selectedChat = task.Id;
                    _lastChatSig = "";
                    UpdateChatHeader();
                    RenderSidebar();
                    await RefreshChatAsync();
                });
            }
        }
        else if (_sidebarTab == 1)
        {
            AddSideHeader("HIVE SERVER");
            AddAccountCard("Hive Server", _onlineNodes.Count > 0, _onlineNodes.Count == 0 ? "Connecting…" : $"Connected · {_onlineNodes.Count} device(s) online", _runTarget == "all", "Open Orchestrator", async () =>
            {
                _runTarget = "all"; _targetBox.SelectedIndex = 0; _selectedChat = null; _sidebarTab = 0; UpdateSidebarChrome(); RenderSidebar(); await RefreshChatAsync();
            }, null);
            AddSideHeader("AI SUBSCRIPTIONS");
            foreach (var p in _providers)
            {
                var prov = p;
                AddAccountCard(prov.Label, prov.SignedIn, prov.Detail, _provider == prov.Id, "Use Locally", () =>
                {
                    _runTarget = "local";
                    _targetBox.SelectedIndex = 1;
                    _provider = prov.Id;
                    _providerBox.SelectedIndex = prov.Id == "claude" ? 1 : prov.Id == "antigravity" ? 2 : 0;
                    _selectedChat = null; _log = []; _sidebarTab = 0; UpdateSidebarChrome(); RenderSidebar(); UpdateChatHeader(); RenderChat();
                    return Task.CompletedTask;
                }, () => LoginProvider(prov.Id));
            }
            var wireBtn = MakeBtn("⚡ Wire MCP + Hooks (All)");
            wireBtn.Margin = new Thickness(4, 10, 4, 0);
            wireBtn.Click += async (_, _) => await ConnectAllHarnessesAsync();
            _sidebarList.Children.Add(wireBtn);
        }
        else if (_sidebarTab == 2)
        {
            foreach (var r in _rules)
            {
                var rule = r;
                var row = new DockPanel { Margin = new Thickness(4, 3, 4, 3) };
                var del = MakeBtn("×", small: true);
                del.Click += async (_, _) => { await ApiAsync("DELETE", $"/api/rules/{rule.Id}"); await RefreshStateAsync(); };
                DockPanel.SetDock(del, Dock.Right);
                row.Children.Add(del);
                row.Children.Add(new TextBlock { Text = $"R{rule.Id} {(string.IsNullOrEmpty(rule.Scope) ? "" : $"[{rule.Scope}] ")}{rule.Text}", Foreground = FgBrush, FontSize = 11.5, TextWrapping = TextWrapping.Wrap });
                _sidebarList.Children.Add(row);
            }
        }
        else
        {
            foreach (var line in _memoryLines)
                _sidebarList.Children.Add(new TextBlock { Text = line, Foreground = line.StartsWith('—') ? OrangeBrush : FgBrush, FontSize = 11.5, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(4, 2, 4, 2) });
        }
    }

    private void AddSideHeader(string text) =>
        _sidebarList.Children.Add(new TextBlock { Text = text, Foreground = MutedBrush, FontSize = 10, FontWeight = FontWeights.SemiBold, Margin = new Thickness(6, 10, 6, 4) });

    private void AddSideRow(string title, bool selected, Func<Task> onClick)
    {
        var b = new Button
        {
            Content = new TextBlock { Text = title, TextTrimming = TextTrimming.CharacterEllipsis, Foreground = FgBrush, FontSize = 12.5 },
            HorizontalContentAlignment = HorizontalAlignment.Left,
            Background = selected ? SelectBrush : Brushes.Transparent,
            BorderThickness = new Thickness(0),
            Padding = new Thickness(8, 6, 8, 6),
            Margin = new Thickness(0, 1, 0, 1),
            Cursor = Cursors.Hand
        };
        b.Click += async (_, _) => await onClick();
        _sidebarList.Children.Add(b);
    }

    private void AddAccountCard(string name, bool signedIn, string detail, bool active, string useLabel, Func<Task> onUse, Action? onLogin)
    {
        var card = new Border { Background = CardBrush, CornerRadius = new CornerRadius(6), Padding = new Thickness(10), Margin = new Thickness(4, 4, 4, 4) };
        var stack = new StackPanel();
        var top = new DockPanel();
        if (active)
        {
            var act = new TextBlock { Text = "Active", Foreground = OrangeBrush, FontSize = 10.5 };
            DockPanel.SetDock(act, Dock.Right);
            top.Children.Add(act);
        }
        var titleRow = new StackPanel { Orientation = Orientation.Horizontal };
        titleRow.Children.Add(new TextBlock { Text = "● ", Foreground = signedIn ? GreenBrush : RedBrush, FontSize = 11, VerticalAlignment = VerticalAlignment.Center });
        titleRow.Children.Add(new TextBlock { Text = name, Foreground = FgBrush, FontSize = 13, FontWeight = FontWeights.SemiBold });
        top.Children.Add(titleRow);
        stack.Children.Add(top);
        stack.Children.Add(new TextBlock { Text = detail, Foreground = MutedBrush, FontSize = 11.5, Margin = new Thickness(0, 3, 0, 6) });
        var btns = new StackPanel { Orientation = Orientation.Horizontal };
        var useBtn = MakeBtn(useLabel, small: true);
        useBtn.Click += async (_, _) => await onUse();
        btns.Children.Add(useBtn);
        if (onLogin != null)
        {
            var loginBtn = MakeBtn(signedIn ? "Re-sign in" : "Sign in", small: true);
            loginBtn.Margin = new Thickness(6, 0, 0, 0);
            loginBtn.Click += (_, _) => onLogin();
            btns.Children.Add(loginBtn);
        }
        stack.Children.Add(btns);
        card.Child = stack;
        _sidebarList.Children.Add(card);
    }

    private void UpdateChatHeader()
    {
        _dropBtn.Visibility = _selectedChat is > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (_selectedChat is < 0)
        {
            var lt = _localThreads.FirstOrDefault(x => x.Id == _selectedChat);
            _chatHeader.Text = lt != null ? $"{lt.Provider.ToUpperInvariant()} · {lt.Title}" : "Local thread";
        }
        else if (_selectedChat is > 0)
        {
            var t = _tasks.FirstOrDefault(x => x.Id == _selectedChat);
            _chatHeader.Text = t != null ? $"#{t.Id} · {t.Title} [{t.Status}]" : $"Task #{_selectedChat}";
        }
        else
        {
            _chatHeader.Text = _runTarget == "all" ? "Orchestrator · All Devices" : $"{_provider.ToUpperInvariant()} · This Folder";
        }
    }

    private void RenderChat()
    {
        _chatStack.Children.Clear();
        if (_log.Count == 0)
        {
            _chatStack.Children.Add(new TextBlock
            {
                Text = "Pick a project folder above, choose All Devices or This Folder with Codex / Claude Code / Antigravity below, and start building.",
                Foreground = MutedBrush,
                FontSize = 13,
                Margin = new Thickness(0, 18, 0, 0),
                TextWrapping = TextWrapping.Wrap
            });
            return;
        }
        foreach (var entry in _log)
        {
            if (_selectedChat == null && entry.Task > 0 && entry.Text.StartsWith("New task #"))
            {
                var open = MakeBtn($"Open worker #{entry.Task} · {entry.Text}", small: true);
                open.Click += async (_, _) => { _selectedChat = entry.Task; _lastChatSig = ""; UpdateChatHeader(); RenderSidebar(); await RefreshChatAsync(); };
                _chatStack.Children.Add(open); continue;
            }
            if (entry.Who is "session input" or "model input")
            {
                _chatStack.Children.Add(new Expander { Header = entry.Who == "session input" ? "Worker instructions · Orchestrator" : "Worker turn input", Content = new TextBox { Text = entry.Text, IsReadOnly = true, TextWrapping = TextWrapping.Wrap } });
                continue;
            }
            var isOwner = entry.Who.StartsWith("owner", StringComparison.OrdinalIgnoreCase);
            var card = new Border
            {
                Background = isOwner ? OwnerCardBrush : CardBrush,
                CornerRadius = new CornerRadius(6),
                Padding = new Thickness(10),
                Margin = new Thickness(0, 0, 0, 8)
            };
            var stack = new StackPanel();
            stack.Children.Add(new TextBlock
            {
                Text = entry.Who is "hive" or "orchestrator" ? "Orchestrator" : entry.Who.ToUpperInvariant(),
                FontSize = 10.5,
                FontWeight = FontWeights.Bold,
                Foreground = isOwner ? OrangeBrush : entry.Who == "needs you" ? RedBrush : entry.Who == "tool" ? MutedBrush : BlueBrush,
                Margin = new Thickness(0, 0, 0, 4)
            });
            stack.Children.Add(new TextBox
            {
                Text = entry.Text,
                IsReadOnly = true,
                BorderThickness = new Thickness(0),
                Background = Brushes.Transparent,
                Foreground = FgBrush,
                FontFamily = entry.Who == "tool" ? MonoFont : FontFamily,
                FontSize = entry.Who == "tool" ? 11.5 : 13,
                TextWrapping = TextWrapping.Wrap
            });
            card.Child = stack;
            _chatStack.Children.Add(card);
        }
        _chatScroll.ScrollToEnd();
    }

    private void SetStatus(string note) { _statusNote = note; UpdateStatusBar(); }
    private void UpdateStatusBar()
    {
        _statusLabel.Text = string.IsNullOrEmpty(_statusNote)
            ? string.Join(" · ", _providers.Select(p => $"{p.Label} {(p.SignedIn ? "✓" : "○")}"))
            : _statusNote;
    }

    private static string? FindCli(string name)
    {
        var pathEnv = Environment.GetEnvironmentVariable("PATH") ?? "";
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        var appData = Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
        var dirs = pathEnv.Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries)
            .Concat([Path.Combine(appData, "npm"), Path.Combine(home, ".local", "bin"), Path.Combine(home, ".claude", "local")]);
        string[] exts = [".exe", ".cmd", ".bat", ""];
        foreach (var d in dirs)
        {
            foreach (var ext in exts)
            {
                var candidate = Path.Combine(d, name + ext);
                if (File.Exists(candidate)) return candidate;
            }
        }
        return null;
    }

    private static ProcessStartInfo MakeCliStartInfo(string exe, List<string> args, string cwd)
    {
        var isScript = exe.EndsWith(".cmd", StringComparison.OrdinalIgnoreCase) || exe.EndsWith(".bat", StringComparison.OrdinalIgnoreCase);
        var psi = new ProcessStartInfo
        {
            FileName = isScript ? "cmd.exe" : exe,
            WorkingDirectory = cwd,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true
        };
        if (isScript)
        {
            psi.ArgumentList.Add("/c");
            psi.ArgumentList.Add(exe);
        }
        foreach (var a in args) psi.ArgumentList.Add(a);
        return psi;
    }

    private static (bool Ok, string Output) RunGitCmd(string args, string cwd) =>
        RunSync("git", args.Split(' ', StringSplitOptions.RemoveEmptyEntries).ToList(), cwd, rawArgs: args);

    private static (bool Ok, string Output) RunSync(string exe, List<string> args, string cwd, string? rawArgs = null)
    {
        try
        {
            var psi = rawArgs != null
                ? new ProcessStartInfo(exe, rawArgs) { WorkingDirectory = cwd, UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true }
                : MakeCliStartInfo(exe, args, cwd);
            using var p = Process.Start(psi);
            if (p == null) return (false, "Failed to start process.");
            p.StandardInput.Close();
            var stdoutTask = p.StandardOutput.ReadToEndAsync();
            var stderrTask = p.StandardError.ReadToEndAsync();
            p.WaitForExit();
            var combined = stdoutTask.Result + stderrTask.Result;
            return (p.ExitCode == 0, combined);
        }
        catch (Exception ex) { return (false, ex.Message); }
    }

    private static SolidColorBrush BrushHex(string hex) => (SolidColorBrush)new BrushConverter().ConvertFrom(hex)!;
    private static Button MakeBtn(string text, bool small = false, bool accent = false) => new()
    {
        Content = text,
        Background = accent ? OrangeBrush : CardBrush,
        Foreground = accent ? Brushes.Black : FgBrush,
        BorderBrush = accent ? OrangeBrush : BorderBrushCol,
        BorderThickness = new Thickness(1),
        Padding = small ? new Thickness(8, 3, 8, 3) : new Thickness(10, 4, 10, 4),
        FontSize = small ? 11.5 : 12.5,
        FontWeight = accent ? FontWeights.SemiBold : FontWeights.Normal,
        Cursor = Cursors.Hand
    };
    private static TextBox MakeInput(bool multiline = false) => new()
    {
        Background = CardBrush,
        Foreground = FgBrush,
        CaretBrush = OrangeBrush,
        BorderBrush = BorderBrushCol,
        BorderThickness = new Thickness(1),
        Padding = new Thickness(6, 4, 6, 4),
        FontSize = 12.5,
        AcceptsReturn = multiline,
        TextWrapping = multiline ? TextWrapping.Wrap : TextWrapping.NoWrap,
        VerticalScrollBarVisibility = multiline ? ScrollBarVisibility.Auto : ScrollBarVisibility.Hidden
    };
    private static void StyleCombo(ComboBox cb)
    {
        cb.Background = CardBrush;
        cb.Foreground = Brushes.Black;
        cb.BorderBrush = BorderBrushCol;
        cb.FontSize = 12;
        cb.VerticalContentAlignment = VerticalAlignment.Center;
    }
    private static ListBox MakeListBox(double height) => new()
    {
        Height = height,
        Background = Brushes.Transparent,
        Foreground = FgBrush,
        BorderThickness = new Thickness(0),
        FontFamily = MonoFont,
        FontSize = 11.5
    };
}
