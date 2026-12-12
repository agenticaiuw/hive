using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Data;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using Microsoft.Win32;

namespace HiveIDE;

public static class Program {
    [STAThread]
    public static void Main(string[] args) =>
        new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown }.Run(new MainWindow());
}

sealed record ProviderInfo(string Id, string Label, bool Installed, bool SignedIn, bool IsDefault, string Detail,
    string LoginUrl = "", string LoginCode = "", string LoginError = "", bool NeedsCode = false, bool Pending = false);
sealed record ChatEntry(string Who, string Text, int Task = 0, string Tag = "", string Detail = "");
sealed record ProjectItem(string Slug, string Title, string Path);
sealed record TaskItem(int Id, string Title, string Status, string Project, string Need, long Updated, string Mode = "",
    int AgentId = 0, string AgentRole = "", string AgentKind = "", string AgentName = "", int ToolCalls = 0, int ToolErrors = 0,
    string Quote = "", string Outcome = "", string Progress = "", bool HasView = false, string LastLog = "", string Why = "", long RequestId = 0) {
    public string NeedsSummary => Why.Length > 0 && Need.Length > 0 && !Need.Contains(Why[..Math.Min(24, Why.Length)], StringComparison.OrdinalIgnoreCase) ? $"{Why} — {Need}" : Why.Length > 0 ? Why : Need;
    public string SessionKey => External && AgentName.Length > 0 ? "x:" + AgentName : AgentId > 0 ? "a" + AgentId : "t" + Id;
    private static readonly string[][] Harnesses = [["antigravity", "Antigravity"], ["claude", "Claude Code"], ["codex", "Codex"], ["cursor", "Cursor"], ["gemini", "Gemini CLI"]];
    private string Harness => Harnesses.FirstOrDefault(h => AgentName.StartsWith(h[0], StringComparison.OrdinalIgnoreCase))?[1] ?? "";
    // An outside coding tool's session (claude:…, codex-mcp:…) is labelled by that tool, never "Orchestrator".
    public bool External => AgentRole == "external" || Mode == "external" || (AgentRole != "worker" && AgentName.Contains(':') && Harness.Length > 0);
    public string Source => External ? (Harness.Length > 0 ? Harness : "External") : Mode == "direct" ? "Direct" : "Orchestrator";
    public string Badge => External ? Source : "Hive";
    public string Receipt => ToolCalls > 0 ? $"{ToolCalls} tool{(ToolCalls == 1 ? "" : "s")} · {ToolErrors} error{(ToolErrors == 1 ? "" : "s")}" : "";
}
sealed record ApprovalItem(string Id, int Task, string Tool, string Summary, string TargetApp, string TargetUrl, string Title, string? Detail) {
    public bool Rescue => Tool == "human_rescue";
}
sealed record ObjectItem(int Id, string Kind, string Scope, string Status, string Title, string Summary, bool HasView);
sealed record NoteItem(int Id, string Scope, string Status, string Text, int TaskId, long RequestId, long Updated);
sealed record ObjectKindCount(string Kind, int Count);
sealed record RuleItem(int Id, string Text, string Scope, string Code, string CheckCmd = "", string WhenJson = "") {
    public bool IsExtension => !string.IsNullOrWhiteSpace(Code);
}
sealed record NodeItem(string Name, string Kind, long Seen);
sealed record Fact(string Section, string Key, string Value);
sealed record AppItem(string Slug, string Title, string Description);
sealed record HarnessItem(string Name, bool Installed, bool Mcp, bool Hooks);
sealed class LocalThread {
    public int Id { get; init; }
    public string Provider { get; init; } = "";
    public string Cwd { get; init; } = "";
    public string Title { get; set; } = "";
    public string? SessionId { get; set; }
    public bool Running { get; set; }
    public List<ChatEntry> Log { get; } = [];
}

public sealed class MainWindow : Window {
    [DllImport("dwmapi.dll")] private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int val, int size);

    // Hive's look, shared by every surface: warm ink, cream text, honey for the one main action, Inter throughout. Dark only.
    private static readonly SolidColorBrush Bg = Hex("#14110F"), Side = Hex("#181512"), Card = Hex("#1C1916"), HoverBg = Hex("#25211D"),
        Sel = Hex("#2F2A25"), Line = Hex("#2D2924"), Strong = Hex("#48413A"), Fg = Hex("#F6F1E6"), Muted = Hex("#B5ADA2"), Faint = Hex("#8A8277"),
        Honey = Hex("#F0B43A"), HoneyHi = Hex("#F6C358"), HoneyInk = Hex("#1D1404"), HoneyBg = Hex("#2B2212"), Link = Hex("#E8C58C"),
        Alert = Hex("#F08A6C"), AlertBg = Hex("#2A1814"), AlertLine = Hex("#553026"), Good = Hex("#8FC79A"), GoodBg = Hex("#17251B");
    private static readonly FontFamily Sans = LoadSans(), Mono = new("Cascadia Code, Consolas, Courier New");
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(660) };
    private static readonly HashSet<string> Pending = ["open", "queued", "idle"];
    private static readonly HashSet<string> HiddenWho = ["orchestrator input", "session configuration", "tool result", "monitor"];
    private static readonly Dictionary<double, ControlTemplate> Templates = [];
    private static readonly Regex Md = new(@"\*\*(.+?)\*\*|`([^`\n]+)`|\[([^\]\n]+)\]\((https?://[^\s)]+)\)|(https?://[^\s<>)\]]+)", RegexOptions.Compiled);
    private const string ExtensionUrl = "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip";

    // Icons are drawn, not typed, so they look the same on every PC.
    private const string IcoSearch = "M2.5,7 A4.5,4.5 0 1 1 11.5,7 A4.5,4.5 0 1 1 2.5,7 Z M10.4,10.4 L13.5,13.5",
        IcoRules = "M5.5,4 H13.5 M5.5,8 H13.5 M5.5,12 H13.5 M2.3,4 H2.7 M2.3,8 H2.7 M2.3,12 H2.7",
        IcoBook = "M8,3.6 C6.6,2.7 4.7,2.4 2.5,2.6 V12.2 C4.7,12 6.6,12.3 8,13.2 C9.4,12.3 11.3,12 13.5,12.2 V2.6 C11.3,2.4 9.4,2.7 8,3.6 Z M8,3.6 V13.2",
        IcoDevices = "M3,3 H9.2 A1.4,1.4 0 0 1 10.6,4.4 V8.6 A1.4,1.4 0 0 1 9.2,10 H3 A1.4,1.4 0 0 1 1.6,8.6 V4.4 A1.4,1.4 0 0 1 3,3 Z M1,12.6 H9.4 M12.4,6 H13.8 A1,1 0 0 1 14.8,7 V12 A1,1 0 0 1 13.8,13 H12.4 A1,1 0 0 1 11.4,12 V7 A1,1 0 0 1 12.4,6 Z",
        IcoPerson = "M1.5,8 A6.5,6.5 0 1 1 14.5,8 A6.5,6.5 0 1 1 1.5,8 Z M6.1,6.6 A1.9,1.9 0 1 1 9.9,6.6 A1.9,1.9 0 1 1 6.1,6.6 Z M4.4,12.4 C5.1,10.9 6.4,10.3 8,10.3 C9.6,10.3 10.9,10.9 11.6,12.4",
        IcoFolder = "M1.8,4.2 A1,1 0 0 1 2.8,3.2 H6 L7.4,4.8 H13.2 A1,1 0 0 1 14.2,5.8 V11.8 A1,1 0 0 1 13.2,12.8 H2.8 A1,1 0 0 1 1.8,11.8 Z",
        IcoPlus = "M8,3.5 V12.5 M3.5,8 H12.5", IcoUp = "M8,13 V3 M3.5,7.5 L8,3 L12.5,7.5", IcoClose = "M4,4 L12,12 M12,4 L4,12",
        IcoOptions = "M2,5 H9 M12,5 H14 M2,11 H4 M7,11 H14 M9,5 A1.5,1.5 0 1 1 12,5 A1.5,1.5 0 1 1 9,5 Z M4,11 A1.5,1.5 0 1 1 7,11 A1.5,1.5 0 1 1 4,11 Z",
        IcoPane = "M2.8,3 H13.2 A1.2,1.2 0 0 1 14.4,4.2 V11.8 A1.2,1.2 0 0 1 13.2,13 H2.8 A1.2,1.2 0 0 1 1.6,11.8 V4.2 A1.2,1.2 0 0 1 2.8,3 Z M10,3 V13",
        IcoTerminal = "M2.5,4 L6.5,8 L2.5,12 M8,12.5 H13.5", IcoRight = "M6,3.5 L10.5,8 L6,12.5", IcoDown = "M3.5,6 L8,10.5 L12.5,6", IcoCheck = "M3,8.5 L6.5,12 L13,4.5",
        IcoBoard = "M2.3,4.3 L3.6,5.6 L5.9,3.3 M2.3,10.3 L3.6,11.6 L5.9,9.3 M8.5,4.5 H13.7 M8.5,10.5 H13.7",
        IcoApps = "M2.5,2.5 H6.5 V6.5 H2.5 Z M9.5,2.5 H13.5 V6.5 H9.5 Z M2.5,9.5 H6.5 V13.5 H2.5 Z M9.5,9.5 H13.5 V13.5 H9.5 Z";

    private readonly TextBlock _note = Lbl("", Muted, 12.5), _termHdr = Lbl("", Faint, 11.5), _hint = Lbl("Ask or delegate anything…", Faint, 14.5), _optSummary = Lbl("", Muted, 12.5, m: new(6, 0, 0, 0)),
        _tabChanges = Lbl("Changes", Fg, 13, true), _tabFiles = Lbl("Files", Muted, 13, true);
    private readonly StackPanel _chatStack = new() { MaxWidth = 760, Margin = new(28, 18, 28, 12) },
        _pageStack = new() { MaxWidth = 720, Margin = new(28, 0, 28, 30) }, _needsStack = new(), _headTools = Row(0, 0, 0, 0), _changesStack = new(), _filesStack = new(),
        _composerHost = new() { MaxWidth = 760, Margin = new(28, 0, 28, 20) }, _banners = new() { MaxWidth = 760, Margin = new(28, 0, 28, 0) }, _ideaHead = new(), _ideaList = new(), _home = new();
    private readonly TextBox _ideaIn = Edit(15, true);
    private readonly Border _ideaBox = new() { Background = Card, CornerRadius = new(16), Padding = new(16, 14, 16, 14), Margin = new(0, 0, 0, 10), Cursor = Cursors.IBeam };
    private readonly DockPanel _headLeft = new(), _pageHost = new();
    private readonly TextBox _composer = Edit(14.5, true), _ruleIn = Edit(14), _checkIn = Edit(12.5), _termIn = Edit(12.5), _commitIn = Edit(13);
    private readonly TextBox _termOut = ReadBox(Muted, 130), _filePreview = ReadBox(Muted, double.NaN);
    private readonly ScrollViewer _chatScroll = Scroller(), _pageScroll = Scroller();
    private readonly Border _termPanel = new() { Background = Hex("#0E0C0A"), BorderBrush = Line, BorderThickness = new(0, 1, 0, 0) };
    private readonly Border _rightPane = new() { Width = 380, Background = Side, BorderBrush = Line, BorderThickness = new(1, 0, 0, 0) };
    private readonly Grid _changesGrid = new(), _filesGrid = new() { Visibility = Visibility.Collapsed };
    private readonly RichTextBox _diffView = new() { IsReadOnly = true, Background = Brushes.Transparent, Foreground = Fg, BorderThickness = new(0), FontFamily = Mono, FontSize = 11.5, VerticalScrollBarVisibility = ScrollBarVisibility.Hidden, HorizontalScrollBarVisibility = ScrollBarVisibility.Hidden };
    private readonly Popup _menu = new() { StaysOpen = false, AllowsTransparency = true, Placement = PlacementMode.Top, VerticalOffset = -6 };
    private Button _send = null!, _optionsBtn = null!, _branchBtn = null!, _folderBtn = null!;
    private readonly StackPanel _ruleAdd = new() { MaxWidth = 720, Margin = new(28, 6, 28, 0) };

    private readonly List<ProjectItem> _projects = [];
    private readonly List<TaskItem> _tasks = [];
    private readonly List<RuleItem> _rules = [];
    private readonly List<NodeItem> _nodes = [];
    private readonly List<Fact> _facts = [];
    private readonly List<ObjectItem> _objects = [];
    private readonly List<NoteItem> _notes = [];
    private readonly List<ObjectKindCount> _objectKinds = [];
    private readonly List<AppItem> _apps = [];
    private readonly List<ApprovalItem> _approvals = [];
    private readonly HashSet<string> _later = [], _sendingApprovals = [];
    private List<HarnessItem> _harnesses = [];
    private List<string> _buildChanges = [];
    private readonly List<LocalThread> _localThreads = [];
    private readonly Dictionary<string, string> _authCodes = [];
    private readonly HashSet<int> _openSteps = [];
    private List<string> _files = [];
    private List<ProviderInfo> _providers = [new("codex", "Codex", true, false, false, "Checking…"), new("claude", "Claude Code", true, false, false, "Checking…"), new("antigravity", "Antigravity", true, false, false, "Checking…")];
    private List<ChatEntry> _log = [];
    private List<(string Code, string Path)> _gitChanges = [];

    private string _page = "chat", _selectedProject = "", _runTarget = "all", _provider = "codex", _mode = "build", _effort = "default", _gitBranch = "", _statusNote = "", _boardSig = "", _pageSig = "", _lastChatSig = "",
        _dataTab = "all", _confirmApp = "", _buildNote = "", _serverError = "", _lastFailure = "", _bannerSig = "";
    private int? _selectedChat, _rawTarget;
    private int _nextLocalId = -1, _confirmRule, _confirmObj, _rulesTab, _stateMisses;
    private long _now;
    private string? _selectedChange, _selectedFile;
    private bool _pollingState, _pollingChat, _quitting, _showRight, _showTerm, _wasWaiting, _planning, _rawActive, _hasOlder, _loadingOlder, _reinstalling, _direct, _dashboard = true, _online = true, _startingLocal, _digestOpen;
    private string _pairTicket = "";
    private readonly List<JsonNode> _rawRows = [];
    private Process? _daemon;
    private System.Windows.Forms.NotifyIcon? _tray;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(3) }, _noteTimer = new() { Interval = TimeSpan.FromSeconds(6) };

    public MainWindow() {
        Title = "Hive"; Width = 1240; Height = 800; MinWidth = 900; MinHeight = 600; Background = Bg; Foreground = Fg; FontFamily = Sans; FontSize = 13.5; UseLayoutRounding = true;
        SourceInitialized += (_, _) => {
            DarkTitle(this);
            try {
                var hwnd = new WindowInteropHelper(this).Handle;
                HwndSource.FromHwnd(hwnd)?.AddHook(HotKeyHook);
                RegisterHotKey(hwnd, PointHotKey, 0x4003, 0x20);
            } catch { }
        };
        Closing += (_, a) => { if (!_quitting) { a.Cancel = true; Hide(); } };
        Application.Current.DispatcherUnhandledException += (_, a) => { a.Handled = true; SetStatus(a.Exception.Message); };
        BuildUi(); SetupShortcuts(); SetupTray(); StartDaemon();
        _noteTimer.Tick += (_, _) => SetStatus("");
        _timer.Tick += async (_, _) => { await RefreshStateAsync(); await RefreshChatAsync(); };
        _timer.Start();
        Loaded += async (_, _) => { (OnBoard ? _ideaIn : _composer).Focus(); await RefreshAllAsync(); };
    }

    private static string HomeDir => Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    private string ActiveCwd => _projects.FirstOrDefault(x => x.Slug == _selectedProject && !string.IsNullOrWhiteSpace(x.Path) && Directory.Exists(x.Path))?.Path ?? (Directory.Exists(Path.Combine(HomeDir, "hive")) ? Path.Combine(HomeDir, "hive") : HomeDir);
    private bool InFolder => _page == "chat" && (_runTarget == "local" || _selectedChat is < 0);
    private bool Waiting => _selectedChat is { } id
        ? (id < 0 ? _localThreads.FirstOrDefault(x => x.Id == id)?.Running ?? false : _tasks.FirstOrDefault(x => x.Id == id)?.Status == "working")
        : !_direct && _runTarget == "all" && _planning;
    private bool OnBoard => _page == "chat" && _dashboard && _selectedChat == null;
    private IEnumerable<TaskItem> BoardTasks => _tasks.Where(t => t.Status != "dropped");
    private string ApprovalKey(ApprovalItem a) => BoardTasks.FirstOrDefault(t => t.Id == a.Task)?.SessionKey ?? "approval:" + a.Id;
    private int NeedsCount => BoardTasks.Where(t => t.Status == "needs").Select(t => t.SessionKey).Union(_approvals.Select(ApprovalKey)).Count();
    private string HeaderTitle() => _selectedChat is { } id ? (id < 0 ? _localThreads.FirstOrDefault(x => x.Id == id)?.Title ?? "" : _tasks.FirstOrDefault(x => x.Id == id)?.Title ?? $"Objective #{id}")
            : _runTarget == "local" ? _projects.FirstOrDefault(x => x.Slug == _selectedProject)?.Title ?? "This PC" : "Hive";

    private void BuildUi() {
        var root = new DockPanel { AllowDrop = true };
        root.PreviewDragOver += (_, e) => { e.Effects = e.Data.GetDataPresent(DataFormats.FileDrop) ? DragDropEffects.Copy : DragDropEffects.None; e.Handled = true; };
        root.PreviewDrop += (_, e) => { if (e.Data.GetData(DataFormats.FileDrop) is string[] paths) AttachFiles(paths); e.Handled = true; };

        var head = new DockPanel { Height = 56, Margin = new(16, 0, 16, 0) };
        AddDock(head, Dock.Right, _headTools); head.Children.Add(_headLeft);
        AddDock(root, Dock.Top, head); AddDock(root, Dock.Top, Hair());
        _note.Visibility = Visibility.Collapsed; _note.HorizontalAlignment = HorizontalAlignment.Center; AddDock(root, Dock.Top, _note);
        BuildRightPane(); AddDock(root, Dock.Right, _rightPane);
        var center = new DockPanel { Background = Bg };
        var notices = Scroller(); notices.MaxHeight = 300; notices.Content = _banners; AddDock(center, Dock.Top, notices);

        var term = new StackPanel { Margin = new(14, 10, 14, 12) };
        _termIn.FontFamily = Mono;
        _termIn.KeyDown += async (_, a) => { if (a.Key == Key.Enter) await RunTerminalCommandAsync(); };
        var termField = Field(_termIn, "Command", 32); termField.Margin = new(0, 8, 0, 0);
        AddChildren(term, _termHdr, _termOut, termField);
        _termPanel.Child = term; AddDock(center, Dock.Bottom, _termPanel);

        // The message box: one calm frame, one options menu, and a send button that turns honey only when there is something to send.
        _composer.MinHeight = 24; _composer.MaxHeight = 190;
        _composer.TextChanged += (_, _) => UpdateSend();
        _composer.PreviewKeyDown += async (_, a) => { if (a.Key == Key.Enter && Keyboard.Modifiers == ModifierKeys.None) { a.Handled = true; await SendAsync(); } };
        _send = new Button { Width = 30, Height = 30, BorderThickness = new(0), Cursor = Cursors.Hand, Template = Tpl(15), HorizontalContentAlignment = HorizontalAlignment.Center };
        _send.Click += async (_, _) => await SendAsync(); AutomationProperties.SetName(_send, "Send");
        var optBody = Row(0, 0, 0, 0); AddChildren(optBody, Glyph(IcoOptions, Muted, 15), _optSummary);
        _optionsBtn = Plain(optBody, OpenMenu, pad: new(6, 5, 8, 5)); _optionsBtn.HorizontalAlignment = HorizontalAlignment.Left; _optionsBtn.ToolTip = "Options"; AutomationProperties.SetName(_optionsBtn, "Options");
        var bar = new DockPanel { Margin = new(-6, 8, 0, 0) }; AddDock(bar, Dock.Right, _send); AddDock(bar, Dock.Left, Pill("Attach", () => {
            var picker = new OpenFileDialog { Multiselect = true, Title = "Attach pictures or files" };
            if (picker.ShowDialog() == true) AttachFiles(picker.FileNames);
            return Task.CompletedTask;
        })); _folderBtn = Pill("", FolderPillAsync); _folderBtn.Margin = new(6, 0, 0, 0); AddDock(bar, Dock.Left, _folderBtn); bar.Children.Add(_optionsBtn);
        var inner = new StackPanel(); AddChildren(inner, _attachmentList, Hinted(_composer, _hint, false), bar, _menu); AutomationProperties.SetName(_composer, "Message");
        var box = new Border { Background = Card, BorderBrush = Strong, BorderThickness = new(1), CornerRadius = new(22), Padding = new(16, 13, 9, 9), Child = inner, Cursor = Cursors.IBeam };
        box.MouseLeftButtonDown += (_, _) => _composer.Focus();
        AddChildren(_composerHost, _needsStack, box);
        AddDock(center, Dock.Bottom, _composerHost);

        // Ideas: only the Idea Space; agents live in their own tab. Enter or Ctrl+Enter only saves a note; Shift+Enter is a new line.
        _ideaIn.MinHeight = 24; _ideaIn.MaxHeight = 220;
        _ideaIn.PreviewKeyDown += async (_, a) => { if (a.Key == Key.Enter && Keyboard.Modifiers is ModifierKeys.None or ModifierKeys.Control) { a.Handled = true; await SaveNoteAsync(); } };
        _ideaBox.Child = Hinted(_ideaIn, Lbl("Capture an idea, thought, or note…", Faint, 15), false); _ideaBox.MouseLeftButtonDown += (_, _) => _ideaIn.Focus();
        AddChildren(_home, _ideaHead, _ideaBox, _ideaList);

        _checkIn.FontFamily = Mono;
        foreach (var input in new[] { _ruleIn, _checkIn }) input.KeyDown += async (_, a) => { if (a.Key == Key.Enter) await AddRuleAsync(); };
        var add = Pill("Add", AddRuleAsync, true); add.Margin = new(8, 0, 0, 0);
        var check = Field(_checkIn, "Check command (optional) that passes when the rule is followed", 32);
        check.Margin = new(0, 6, 0, 0); check.Visibility = Visibility.Collapsed;
        _ruleIn.TextChanged += (_, _) => check.Visibility = _ruleIn.Text.Length > 0 || _checkIn.Text.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        AddChildren(_ruleAdd, DockPair(add, Dock.Right, Field(_ruleIn, "Something Hive should always do")), check);
        AddDock(_pageHost, Dock.Top, _ruleAdd);
        _pageScroll.Content = _pageStack; _pageHost.Children.Add(_pageScroll);

        _chatScroll.ScrollChanged += async (_, e) => {
            if (_page == "chat" && e.VerticalChange < 0 && _chatScroll.VerticalOffset <= 160)
                await LoadOlderAsync();
        };
        var body = new Grid(); _chatScroll.Content = _chatStack; body.Children.Add(_chatScroll); body.Children.Add(_pageHost);
        center.Children.Add(body); root.Children.Add(center);
        Content = root; UpdateSend(); Render();
    }

    private void BuildRightPane() {
        var dock = new DockPanel();
        var tabs = new DockPanel { Margin = new(8, 10, 12, 6) };
        _branchBtn = Pill("", OpenBranchDialog); _branchBtn.Visibility = Visibility.Collapsed; AddDock(tabs, Dock.Right, _branchBtn);
        var tabRow = Row(0, 0, 0, 0);
        AddChildren(tabRow, Plain(_tabChanges, () => ShowFiles(false), pad: new(8, 5, 8, 5)), Plain(_tabFiles, () => ShowFiles(true), pad: new(8, 5, 8, 5)));
        tabs.Children.Add(tabRow); AddDock(dock, Dock.Top, tabs);

        _changesGrid.RowDefinitions.Add(new() { Height = GridLength.Auto }); _changesGrid.RowDefinitions.Add(new() { Height = GridLength.Auto }); _changesGrid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        var gitCtrl = new StackPanel { Margin = new(12, 2, 12, 8) };
        _commitIn.KeyDown += async (_, a) => { if (a.Key == Key.Enter) await CommitAsync(); };
        var commit = Pill("Commit", CommitAsync, true); commit.Margin = new(8, 0, 0, 0);
        var gitBtns = Row(0, 8, 0, 0);
        foreach (var (label, op) in new[] { ("Push", "push"), ("Pull", "pull"), ("Draft PR", "pr"), ("Revert", "revert") }) {
            var b = Pill(label, () => RunGitAsync(op, op == "revert" ? _selectedChange ?? "" : "")); b.Margin = new(0, 0, 6, 0); gitBtns.Children.Add(b);
        }
        AddChildren(gitCtrl, DockPair(commit, Dock.Right, Field(_commitIn, "Commit message", 32)), gitBtns);
        var changes = Scroller(); changes.Content = _changesStack; changes.Margin = new(6, 0, 6, 8); changes.MaxHeight = 170;
        PlaceRows(_changesGrid, gitCtrl, changes, _diffView);

        _filesGrid.RowDefinitions.Add(new() { Height = GridLength.Auto }); _filesGrid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        var files = Scroller(); files.Content = _filesStack; files.Margin = new(6, 0, 6, 0); files.MaxHeight = 240;
        _filePreview.Margin = new(14, 8, 14, 8);
        PlaceRows(_filesGrid, files, _filePreview);

        var host = new Grid(); host.Children.Add(_changesGrid); host.Children.Add(_filesGrid);
        dock.Children.Add(host); _rightPane.Child = dock;
    }

    private Task ShowFiles(bool files) {
        _changesGrid.Visibility = files ? Visibility.Collapsed : Visibility.Visible; _filesGrid.Visibility = files ? Visibility.Visible : Visibility.Collapsed;
        _tabChanges.Foreground = files ? Muted : Fg; _tabFiles.Foreground = files ? Fg : Muted;
        return Task.CompletedTask;
    }

    private async Task CommitAsync() { var m = _commitIn.Text.Trim(); _commitIn.Text = ""; await RunGitAsync("commit", m); }

    // Where you are.
    private void ResetRemoteChat() { _rawRows.Clear(); _rawActive = false; _rawTarget = null; _hasOlder = false; _loadingOlder = false; _lastChatSig = ""; _log = []; _openSteps.Clear(); _direct = false; }
    private Task OpenHiveAsync() => OpenHomeAsync(true);
    private Task OpenHomeAsync(bool board) {
        _page = "chat"; _runTarget = "all"; _selectedProject = ""; _selectedChat = null; _dashboard = board;
        ResetRemoteChat(); Render(); if (board) _chatScroll.ScrollToTop(); return RefreshChatAsync();
    }
    private async Task OpenTaskAsync(int id) { _page = "chat"; _runTarget = "all"; _selectedChat = id; _dashboard = true; ResetRemoteChat(); Render(); _chatScroll.ScrollToTop(); await RefreshChatAsync(); }
    private async Task OpenFolderAsync(string slug, bool direct = false) { _page = "chat"; _runTarget = "local"; _selectedProject = slug; _selectedChat = null; _dashboard = true; ResetRemoteChat(); _direct = direct; Render(); await RefreshWorkspaceAsync(); }
    private Task FolderPillAsync() => _runTarget == "local" ? OpenHiveAsync() : AddProjectFolderAsync(true);   // + Folder attaches, × detaches
    private Task OpenLocal(LocalThread lt) {
        _page = "chat"; _runTarget = "local"; _dashboard = false; _provider = lt.Provider; _selectedProject = _projects.FirstOrDefault(x => x.Path == lt.Cwd)?.Slug ?? _selectedProject;
        _selectedChat = lt.Id; ResetRemoteChat(); _log = [.. lt.Log]; Render(); return Task.CompletedTask;
    }
    private async Task ShowPageAsync(string page) {
        _page = page; _confirmRule = 0; _confirmApp = ""; _pageSig = ""; Render(); await RefreshStateAsync();
        if (page == "devices") await Task.WhenAll(DetectHarnessesAsync(), LoadChangelogAsync());
    }
    private async Task ToggleChangesAsync() { _showRight = !_showRight; Render(false); if (_showRight) await RefreshWorkspaceAsync(); }
    private Task ToggleTerminal() { _showTerm = !_showTerm; _termHdr.Text = ActiveCwd; Render(false); if (_showTerm) _termIn.Focus(); return Task.CompletedTask; }

    private void SetupShortcuts() => PreviewKeyDown += async (_, a) => {
        if (Keyboard.Modifiers != ModifierKeys.Control) return;
        switch (a.Key) {
            case Key.K: a.Handled = true; await SearchAsync(); break;
            case Key.N: a.Handled = true; await OpenHiveAsync(); break;
            case Key.O: a.Handled = true; await AddProjectFolderAsync(); break;
            case Key.D when InFolder: a.Handled = true; await ToggleChangesAsync(); break;
            case Key.J when InFolder: a.Handled = true; await ToggleTerminal(); break;
            case Key.R: a.Handled = true; await RefreshAllAsync(); break;
        }
    };

    private void SetupTray() {
        var menu = new System.Windows.Forms.ContextMenuStrip();
        menu.Items.Add("Point at Screen (Ctrl+Alt+Space)", null, (_, _) => Dispatcher.Invoke(StartPointing));
        menu.Items.Add("Open Hive", null, (_, _) => Dispatcher.Invoke(ShowHive));
        menu.Items.Add("Quit Hive", null, (_, _) => Dispatcher.Invoke(QuitApp));
        System.Drawing.Icon? own = null;   // Hive's own icon, the one the app itself carries
        try { own = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath ?? ""); } catch { }
        _tray = new System.Windows.Forms.NotifyIcon { Text = "Hive", Icon = own ?? System.Drawing.SystemIcons.Application, ContextMenuStrip = menu, Visible = true };
        _tray.DoubleClick += (_, _) => Dispatcher.Invoke(ShowHive);
    }

    private const int PointHotKey = 53;
    [DllImport("user32.dll")] private static extern bool RegisterHotKey(IntPtr hwnd, int id, uint modifiers, uint key);
    [DllImport("user32.dll")] private static extern bool UnregisterHotKey(IntPtr hwnd, int id);
    private ScreenPointerOverlay? _pointer;
    private IntPtr HotKeyHook(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled) {
        if (msg == 0x0312 && wParam == PointHotKey) { handled = true; Dispatcher.InvokeAsync(StartPointing); }
        return IntPtr.Zero;
    }
    private void ShowHive() { Show(); if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal; Activate(); }
    private void StartPointing() {
        _pointer?.Close();
        var overlay = new ScreenPointerOverlay(this);
        overlay.Closed += (_, _) => _pointer = null;
        _pointer = overlay; overlay.Show(); overlay.Activate();
    }

    private sealed record ScreenHit(Rect Bounds, string App, string WindowTitle, string Preview, string Context = "", bool Password = false);
    private sealed class ScreenPointerOverlay : Window {
        private const int GwlExStyle = -20, WsExTransparent = 0x20;
        [DllImport("user32.dll")] private static extern int GetWindowLongW(IntPtr hwnd, int index);
        [DllImport("user32.dll")] private static extern int SetWindowLongW(IntPtr hwnd, int index, int value);
        [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int capacity);
        private readonly Border _outline = new() { BorderBrush = Honey, BorderThickness = new(2), CornerRadius = new(7), SnapsToDevicePixels = true };
        private readonly TextBlock _preview = Lbl("", Fg, 14, true);
        private readonly DispatcherTimer _hover = new() { Interval = TimeSpan.FromMilliseconds(65) };
        private readonly Rect _desktop;
        private Point? _down;
        private bool _locked, _probing;
        private IntPtr _hwnd;

        public ScreenPointerOverlay(MainWindow hive) {
            WindowStyle = WindowStyle.None; AllowsTransparency = Topmost = true; ShowInTaskbar = false; ResizeMode = ResizeMode.NoResize;
            Background = new SolidColorBrush(Color.FromArgb(1, 0, 0, 0)); Cursor = Cursors.Cross; FontFamily = Sans;
            var v = System.Windows.Forms.SystemInformation.VirtualScreen;
            _desktop = new Rect(v.X, v.Y, v.Width, v.Height);
            Left = SystemParameters.VirtualScreenLeft; Top = SystemParameters.VirtualScreenTop;
            Width = SystemParameters.VirtualScreenWidth; Height = SystemParameters.VirtualScreenHeight;
            var canvas = new Canvas { IsHitTestVisible = false }; Content = canvas;
            var labels = new StackPanel(); _preview.HorizontalAlignment = HorizontalAlignment.Center;
            AddChildren(labels, _preview, Lbl("Point at anything · Click to select · Drag for region · Esc to cancel", Muted, 12, m: new(0, 4, 0, 0)));
            var capsule = new Border { Background = Bg, BorderBrush = Strong, BorderThickness = new(1), CornerRadius = new(24), Padding = new(20, 10, 20, 10), Width = 470, Child = labels };
            AddChildren(canvas, _outline, capsule);
            Loaded += (_, _) => { _hwnd = new WindowInteropHelper(this).Handle; CaptureMouse(); _hover.Start(); };
            Closed += (_, _) => { _hover.Stop(); if (IsMouseCaptured) ReleaseMouseCapture(); };
            PreviewKeyDown += (_, e) => { if (e.Key == Key.Escape) Close(); };
            MouseRightButtonDown += (_, _) => Close();
            MouseLeftButtonDown += (_, _) => { if (!_locked) _down = CursorPoint(); };
            MouseMove += (_, _) => {
                var end = CursorPoint();
                if (_down is Point start && (end - start).Length > 10) { Draw(Region(start, end)); _preview.Text = "Custom region"; }
            };
            _hover.Tick += async (_, _) => {
                if (_probing || _down != null || _locked) return;
                var p = CursorPoint(); var area = System.Windows.Forms.Screen.FromPoint(new System.Drawing.Point((int)p.X, (int)p.Y)).WorkingArea;
                var pos = PointFromScreen(new(area.Left + area.Width / 2, area.Top));
                Canvas.SetLeft(capsule, pos.X - capsule.Width / 2); Canvas.SetTop(capsule, pos.Y + 16);
                _probing = true;
                var hit = await InspectAsync(p, false);
                _probing = false;
                if (!IsVisible || _locked || _down != null) return;
                Draw(hit?.Bounds ?? Rect.Empty);
                _preview.Text = hit == null ? "Drag to select a region" : $"{hit.App} · {hit.Preview}";
            };
            MouseLeftButtonUp += async (_, _) => {
                if (_locked || _down is not Point start) return;
                var end = CursorPoint(); bool region = (end - start).Length > 10;
                _down = null; _locked = true; _hover.Stop();
                try {
                    var hit = await InspectAsync(start, true);
                    if (!IsVisible) return;
                    if (region) hit = (hit ?? new(Rect.Empty, "Screen", "", "")) with { Bounds = Region(start, end) };
                    if (hit == null || !Draw(hit.Bounds)) {
                        _locked = false; Transparent(false); _hover.Start(); return;
                    }
                    ReleaseMouseCapture(); capsule.Visibility = Visibility.Collapsed; Background = Brushes.Transparent;
                    var bounds = Rect.Intersect(_desktop, hit.Bounds);
                    Opacity = 0;
                    await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
                    await Task.Delay(40);
                    if (!IsVisible) return;
                    var png = hit.Password ? null : await Task.Run(() => Capture(bounds));
                    if (!IsVisible) return;
                    Opacity = 1;
                    new ScreenPointerCard(hive, this, hit with { Bounds = bounds }, region, png).Show();
                } catch (Exception ex) { if (IsVisible) Close(); hive.SetStatus(ex.Message); }
            };
        }

        private static Point CursorPoint() { var p = System.Windows.Forms.Cursor.Position; return new(p.X, p.Y); }
        private static Rect Region(Point a, Point b) => new(Math.Min(a.X, b.X), Math.Min(a.Y, b.Y), Math.Max(1, Math.Abs(b.X - a.X)), Math.Max(1, Math.Abs(b.Y - a.Y)));
        private void Transparent(bool on) {
            int style = GetWindowLongW(_hwnd, GwlExStyle);
            SetWindowLongW(_hwnd, GwlExStyle, on ? style | WsExTransparent : style & ~WsExTransparent);
        }
        private bool Draw(Rect bounds) {
            var r = Rect.Intersect(_desktop, bounds);
            bool valid = !r.IsEmpty && r.Width > 0 && r.Height > 0;
            _outline.Visibility = valid ? Visibility.Visible : Visibility.Hidden;
            if (!valid) return false;
            var origin = PointFromScreen(r.TopLeft); var size = PointFromScreen(r.BottomRight) - origin;
            Canvas.SetLeft(_outline, origin.X); Canvas.SetTop(_outline, origin.Y);
            _outline.Width = size.X; _outline.Height = size.Y; return true;
        }

        // UIA works in physical pixels and can block on another process. Keep it off the dispatcher.
        private async Task<ScreenHit?> InspectAsync(Point p, bool details) {
            Transparent(true);
            AutomationElement? el;
            try { el = await Task.Run(() => AutomationElement.FromPoint(p)); }
            catch { return null; }
            finally { if (IsVisible && !_locked) Transparent(false); }
            return IsVisible && el != null ? await Task.Run(() => Inspect(el, details)) : null;
        }
        private static ScreenHit? Inspect(AutomationElement el, bool details) {
            static string clip(string s, int limit) => s.Length <= limit ? s : s[..limit];
            try {
                if (el.Current.ProcessId == Environment.ProcessId) return null;
                var info = el.Current; var bounds = info.BoundingRectangle; var password = info.IsPassword;
                using var process = Process.GetProcessById(info.ProcessId);
                var app = process.ProcessName;
                string preview = password ? "[redacted password field]" : clip(info.Name, 1000);
                if (!password && (details || preview.Length == 0)) try {
                    if (el.TryGetCurrentPattern(ValuePattern.Pattern, out var pattern) && pattern is ValuePattern value) {
                        string text = clip(value.Current.Value, 1000);
                        if (text.Length > 0 && text != preview) preview = (preview + " " + text).Trim();
                    }
                } catch { }
                if (preview.Length == 0) preview = info.LocalizedControlType;
                if (!details) return new(bounds, app, "", preview);
                var context = new StringBuilder(); var title = process.MainWindowTitle;
                try {
                    var walker = TreeWalker.RawViewWalker;
                    void include(AutomationElement? other) {
                        if (password || other == null || other.Current.ProcessId != info.ProcessId || other.Current.IsPassword || context.Length >= 3500) return;
                        var name = other.Current.Name.Trim();
                        if (name.Length > 0) context.AppendLine(clip(name, 500));
                    }
                    var parent = walker.GetParent(el); include(parent);
                    int handle = info.NativeWindowHandle;
                    for (int i = 0; handle == 0 && i < 8 && parent != null && parent.Current.ProcessId == info.ProcessId; i++) {
                        handle = parent.Current.NativeWindowHandle;
                        if (handle == 0) parent = walker.GetParent(parent);
                    }
                    if (handle != 0) {
                        var buf = new StringBuilder(512);
                        if (GetWindowText(GetAncestor(handle, 2), buf, buf.Capacity) > 0) title = buf.ToString();
                    }
                    var prev = el; var next = el;
                    for (int i = 0; !password && i < 4 && context.Length < 3500; i++) {
                        if (prev != null) include(prev = walker.GetPreviousSibling(prev));
                        if (next != null) include(next = walker.GetNextSibling(next));
                    }
                } catch { } // The target may disappear between UIA calls.
                return new(bounds, app, title, preview, clip(context.ToString(), 3500), password);
            } catch { return null; }
        }

        private static string Capture(Rect r) {
            int x = (int)Math.Floor(r.X), y = (int)Math.Floor(r.Y);
            using var image = new System.Drawing.Bitmap((int)Math.Ceiling(r.Right) - x, (int)Math.Ceiling(r.Bottom) - y, System.Drawing.Imaging.PixelFormat.Format24bppRgb);
            using (var g = System.Drawing.Graphics.FromImage(image)) g.CopyFromScreen(x, y, 0, 0, image.Size);
            using var stream = new MemoryStream();
            image.Save(stream, System.Drawing.Imaging.ImageFormat.Png);
            return Convert.ToBase64String(stream.GetBuffer(), 0, (int)stream.Length);
        }
    }

    private sealed class ScreenPointerCard : Window {
        public ScreenPointerCard(MainWindow hive, ScreenPointerOverlay overlay, ScreenHit hit, bool region, string? png) {
            Owner = overlay; WindowStyle = WindowStyle.None; ResizeMode = ResizeMode.NoResize; AllowsTransparency = Topmost = true;
            ShowInTaskbar = false; Background = Brushes.Transparent; Foreground = Fg; FontFamily = Sans;
            Width = 420; MaxHeight = 480; SizeToContent = SizeToContent.Height;
            var rect = hit.Bounds;
            var area = System.Windows.Forms.Screen.FromPoint(new System.Drawing.Point((int)(rect.Left + rect.Width / 2), (int)(rect.Top + rect.Height / 2))).WorkingArea;
            void position() {
                var scale = VisualTreeHelper.GetDpi(this);
                var w = ActualWidth * scale.DpiScaleX; var h = ActualHeight * scale.DpiScaleY;
                var y = rect.Bottom + 10 + h <= area.Bottom ? rect.Bottom + 10 : rect.Top - h - 10;
                Left = Math.Clamp(rect.Left + (rect.Width - w) / 2, area.Left, Math.Max(area.Left, area.Right - w)) / scale.DpiScaleX;
                Top = Math.Clamp(y, area.Top, Math.Max(area.Top, area.Bottom - h)) / scale.DpiScaleY;
            }
            var input = Edit(14); var hint = Lbl("Ask Hive about this…", Faint, 14);
            var transcript = new StackPanel(); var scroll = Scroller(); scroll.MaxHeight = 336; scroll.Content = transcript;
            var history = new List<ChatEntry>(); string path = "";
            Button? send = null; send = Pill("Send", Submit, true);
            var title = Lbl($"{hit.App} · {(region ? "Custom region" : hit.Preview)}", Honey, 12.5, true);
            var close = IconButton(IcoClose, "Close", false, () => { overlay.Close(); return Task.CompletedTask; });
            var controls = Row(0, 8, 0, 0);
            AddChildren(controls, Pill("Re-point", () => { hive.StartPointing(); return Task.CompletedTask; }), Pill("Open in Hive", () => open(0)));
            var body = new StackPanel();
            AddChildren(body, DockPair(close, Dock.Right, title), scroll, DockPair(send, Dock.Right, Hinted(input, hint, true)), controls);
            Content = new Border { Child = body, Background = Bg, BorderBrush = Strong, BorderThickness = new(1), CornerRadius = new(22), Padding = new(16, 8, 12, 12) };
            SizeChanged += (_, _) => position();
            Loaded += (_, _) => { position(); Activate(); input.Focus(); };
            PreviewKeyDown += (_, e) => { if (e.Key == Key.Escape) overlay.Close(); };
            Closing += (_, _) => { if (overlay.IsVisible) overlay.Dispatcher.InvokeAsync(overlay.Close); };
            input.KeyDown += async (_, e) => { if (e.Key == Key.Enter) { e.Handled = true; await Submit(); } };

            async Task open(int id) {
                overlay.Close(); hive.ShowHive();
                if (id > 0) await hive.OpenTaskAsync(id);
                else await hive.OpenHomeAsync(false);
            }
            async Task Submit() {
                string q = input.Text.Trim();
                if (send?.IsEnabled != true || q.Length == 0) return;
                send.IsEnabled = false; input.Clear(); hint.Text = "Ask a follow-up…";
                if (Width < 440) BeginAnimation(WidthProperty, new DoubleAnimation(440, TimeSpan.FromMilliseconds(180)) { EasingFunction = new QuadraticEase() });
                var wait = Spinner(); wait.HorizontalAlignment = HorizontalAlignment.Left; wait.Margin = new(0, 6, 0, 10);
                AddChildren(transcript, hive.Message(new("owner", q)), wait); scroll.ScrollToEnd();
                try {
                    if (png != null) {
                        var file = await hive.ApiAsync("POST", "/api/files?node=windows&name=screen-point.png", new { data = png }, 120);
                        if (!IsVisible) return;
                        path = Str(file, "path");
                        if (path.Length == 0) throw new IOException("Screenshot upload failed. Try again.");
                        png = null;
                    }
                    var screen_context = new { app = hit.App, window = hit.WindowTitle, preview = hit.Preview, surrounding = hit.Context,
                        region, rect = new { x = rect.X, y = rect.Y, width = rect.Width, height = rect.Height }, screenshot = path };
                    var context = new { pointed = true, app = hit.App, screen_context, provider = hive._provider, effort = hive._effort,
                        history = history.TakeLast(6).Select(e => new { who = e.Who, text = e.Text[..Math.Min(2000, e.Text.Length)] }) };
                    var text = path.Length == 0 ? q : $"{q}\n\nAttachment: {path}";
                    var result = await hive.ApiAsync("POST", "/api/requests?wait=1", new { text, node = "windows", context }, 450);
                    if (!IsVisible) return;
                    if (result == null) throw new IOException(hive._lastFailure);
                    string reply = Str(result, "reply").Trim();
                    if (reply.Length == 0) reply = "Sent to Hive.";
                    history.Add(new("owner", q)); history.Add(new("hive", reply));
                    transcript.Children.Add(hive.Prose(reply, 10));
                    if (result["tasks"] is JsonArray tasks) foreach (var t in tasks) {
                        int id = (int)Num(t, "id"); if (id <= 0) continue;
                        var chip = Plain(Lbl($"#{id}  {Str(t, "title")}", Honey, 13, true), () => open(id), () => true, radius: 14);
                        chip.Margin = new(0, 0, 0, 8); transcript.Children.Add(chip);
                    }
                    _ = hive.RefreshStateAsync();
                } catch (Exception ex) {
                    transcript.Children.Add(new TextBlock { Text = ex.Message, Foreground = Alert, TextWrapping = TextWrapping.Wrap });
                    if (input.Text.Length == 0) input.Text = q;
                } finally {
                    transcript.Children.Remove(wait); scroll.ScrollToEnd(); send.IsEnabled = true;
                    if (IsActive) input.Focus();
                }
            }
        }
    }

    private void StartDaemon() {
        var exe = new[] { Path.Combine(AppContext.BaseDirectory, "hive.exe"), Path.Combine(AppContext.BaseDirectory, "hive-windows.exe") }.FirstOrDefault(File.Exists);
        if (exe != null) try { _daemon = Process.Start(new ProcessStartInfo(exe, "daemon") { UseShellExecute = false, CreateNoWindow = true }); } catch { }
    }

    private void QuitApp() {
        _quitting = true; _timer.Stop();
        try { UnregisterHotKey(new WindowInteropHelper(this).Handle, PointHotKey); } catch { }
        _pointer?.Close();
        try { if (_daemon is { HasExited: false }) _daemon.Kill(true); } catch { }
        if (_tray != null) { _tray.Visible = false; _tray.Dispose(); }
        Application.Current.Shutdown();
    }

    private static (string BaseUrl, string Token)? LoadNodeConf() {
        try {
            var path = Path.Combine(HomeDir, ".config", "hive", "node.json");
            if (!File.Exists(path)) return null;
            using var doc = JsonDocument.Parse(File.ReadAllText(path));
            var srv = doc.RootElement.GetProperty("server").GetString() ?? "";
            var tok = doc.RootElement.GetProperty("token").GetString() ?? "";
            return string.IsNullOrEmpty(srv) || string.IsNullOrEmpty(tok) ? null : (srv.StartsWith("http://127.0.0.1:8790", StringComparison.OrdinalIgnoreCase) ? "http://127.0.0.1:8790" : "http://127.0.0.1:8791", tok);
        } catch { return null; }
    }

    // Every call re-reads node.json, so a server started or paired meanwhile is used at once; why a call failed feeds the offline banner.
    private async Task<JsonNode?> ApiAsync(string method, string path, object? body = null, int timeoutSec = 20) {
        var conf = LoadNodeConf(); if (conf == null) { _lastFailure = "This PC isn't connected to a Hive Server yet."; return null; }
        try {
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(timeoutSec));
            using var req = new HttpRequestMessage(new HttpMethod(method), conf.Value.BaseUrl + path);
            req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", conf.Value.Token);
            if (body != null) req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
            using var resp = await Http.SendAsync(req, cts.Token);
            var node = JsonNode.Parse(await resp.Content.ReadAsStringAsync(cts.Token));
            if (resp.IsSuccessStatusCode) return node;
            var err = Str(node, "error"); _lastFailure = err.Length > 0 ? err : $"Hive Server answered {(int)resp.StatusCode}.";
            if (err.Length > 0) SetStatus(err);
            return null;
        } catch (Exception e) {
            _lastFailure = e switch { OperationCanceledException => "Hive Server didn't answer in time.", JsonException => "Hive Server sent a reply this app can't read.", _ => e.Message };
            return null;
        }
    }

    private static string Str(JsonNode? n, string key) { try { return n?[key]?.GetValue<string>() ?? ""; } catch { return ""; } }
    private static long Num(JsonNode? n, string key) {
        try { return n?[key] is JsonValue v ? (v.TryGetValue<long>(out var l) ? l : v.TryGetValue<double>(out var d) ? (long)d : 0) : 0; } catch { return 0; }
    }

    private Task RefreshAllAsync() => Task.WhenAll(RefreshProvidersAsync(), RefreshStateAsync(), RefreshChatAsync(), InFolder ? RefreshWorkspaceAsync() : Task.CompletedTask);

    private void ApplyAccounts(JsonNode? node) {
        if (node is not JsonObject || node["accounts"] is not JsonArray arr) return;
        var next = arr.Select(a => {
            var l = a is JsonObject ? a["login"] : null;
            return new ProviderInfo(Str(a, "id"), Str(a, "label"), Flag(a, "installed"), Flag(a, "signed_in"), Flag(a, "default"), Str(a, "detail"),
                Str(l, "url"), Str(l, "code"), Str(l, "error"), Flag(l, "needs_code"), Str(l, "state") == "pending");
        }).ToList();
        var changed = !next.SequenceEqual(_providers); _providers = next;
        if (_providers.FirstOrDefault(x => x.Id == _provider)?.SignedIn != true && (_providers.FirstOrDefault(x => x.IsDefault && x.SignedIn) ?? _providers.FirstOrDefault(x => x.SignedIn)) is { } pick) _provider = pick.Id;
        UpdateOptions();
        if (changed && _page == "accounts") RenderPage();
    }
    private static bool Flag(JsonNode? n, string key) { try { return n?[key]?.GetValue<bool>() ?? false; } catch { return false; } }

    private async Task RefreshProvidersAsync() => ApplyAccounts(await ApiAsync("GET", "/api/accounts"));

    private async Task LoginProviderAsync(string id) {
        SetStatus("Starting sign-in…");
        var res = await ApiAsync("POST", "/api/accounts/login", new { provider = id }, 25);
        if (res != null) { SetStatus(""); ApplyAccounts(res); }
        OpenUrl(_providers.FirstOrDefault(x => x.Id == id)?.LoginUrl ?? "");
    }

    private async Task SubmitAccountCodeAsync(string id, string code) {
        if (string.IsNullOrWhiteSpace(code)) return;
        SetStatus("Completing sign-in…");
        var res = await ApiAsync("POST", "/api/accounts/code", new { provider = id, code = code.Trim() }, 25);
        if (res != null) { SetStatus(""); _authCodes.Remove(id); ApplyAccounts(res); }
    }

    private async Task SetDefaultProviderAsync(string id) {
        var v = await ApiAsync("POST", "/api/accounts/default", new { provider = id });
        if (v != null) { ApplyAccounts(v); _provider = id; UpdateOptions(); }
    }

    private static string Summary(string text) => Regex.IsMatch(text, "\\{\\s*\"") ? "" : Regex.Replace(text.Trim(), @"^\[working\]\s*", "");

    private async Task RefreshStateAsync() {
        if (_pollingState) return; _pollingState = true;
        try {
            var state = await ApiAsync("GET", "/api/state?view=dashboard");
            _stateMisses = state is JsonObject ? 0 : _stateMisses + 1;   // offline only after two misses in a row, so one slow poll never flashes the banner
            _online = _stateMisses < 2; _serverError = _online ? "" : _lastFailure;
            if (state is JsonObject obj) {
                _projects.Clear();
                if (obj["projects"] is JsonArray ps) foreach (var n in ps) { var slug = Str(n, "slug"); var title = Str(n, "title"); _projects.Add(new(slug, string.IsNullOrWhiteSpace(title) ? slug : title, Str(n, "path"))); }
                _tasks.Clear();
                if (obj["tasks"] is JsonArray ts) foreach (var n in ts) {
                    var at = Num(n, "updated");
                    _tasks.Add(new((int)Num(n, "id"), Str(n, "title"), Str(n, "status"), Str(n, "project"), Summary(Str(n, "need")), at > 0 ? at : Num(n, "at"), Str(n, "mode"),
                        (int)Num(n, "agent_id"), Str(n, "agent_role"), Str(n, "agent_kind"), Str(n, "agent_name"), (int)Num(n, "tool_calls"), (int)Num(n, "tool_errors"),
                        Summary(Str(n, "quote")), Summary(Str(n, "outcome")), Summary(Str(n, "progress")), Num(n, "has_view") != 0,
                        Str(n, "last_log_who") is "command" or "tool-item" ? "" : Summary(Str(n, "last_log")), Summary(Str(n, "why")), Num(n, "request_id")));
                }
                _notes.Clear();
                if (obj["notes"] is JsonArray nts) foreach (var n in nts) {
                    var d = n?["data"]; var text = Str(d, "text");
                    _notes.Add(new((int)Num(n, "id"), Str(n, "scope"), Str(n, "status"), text.Length > 0 ? text : Str(n, "title"), (int)Num(d, "task_id"), Num(d, "request_id"), Num(n, "updated")));
                }
                foreach (var note in _notes.ToList())   // a handed note links to the agent its request became, once that agent exists
                    if (note is { Status: "handed", TaskId: 0, RequestId: > 0 } && _tasks.FirstOrDefault(t => t.RequestId == note.RequestId) is { } ht
                        && await ApiAsync("PATCH", $"/api/objects/{note.Id}", new { data = new { text = note.Text, request_id = note.RequestId, task_id = ht.Id } }) != null)
                        _notes[_notes.IndexOf(note)] = note with { TaskId = ht.Id };
                _approvals.Clear();
                if (obj["approvals"] is JsonArray apr) foreach (var n in apr) if (Str(n, "status") == "pending")
                    _approvals.Add(new(Str(n, "id"), (int)Num(n, "task_id"), Str(n, "tool"), Str(n, "summary"), Str(n, "target_app"), Str(n, "target_url"), Str(n, "task_title"), n?["detail"]?.ToString()));
                _nodes.Clear();
                if (obj["nodes"] is JsonArray ns) foreach (var n in ns) _nodes.Add(new(Str(n, "name"), Str(n, "kind"), Num(n, "seen")));
                _objects.Clear();
                if (obj["objects"] is JsonArray objs) foreach (var n in objs) {
                    var pairs = n?["data"] is JsonObject d ? string.Join(" · ", d.OrderBy(kv => kv.Key, StringComparer.Ordinal).Take(5).Select(kv => $"{kv.Key}: {kv.Value}")) : "";
                    _objects.Add(new((int)Num(n, "id"), Str(n, "kind"), Str(n, "scope"), Str(n, "status"), Str(n, "title"), pairs, Flag(n, "has_view")));
                }
                _objectKinds.Clear();
                if (obj["object_kinds"] is JsonArray oks) foreach (var n in oks) if (Str(n, "kind").Length > 0) _objectKinds.Add(new(Str(n, "kind"), (int)Num(n, "count")));
                _apps.Clear();
                if (obj["apps"] is JsonArray aps) foreach (var n in aps) _apps.Add(new(Str(n, "slug"), Str(n, "title"), Str(n, "description")));
                _planning = Flag(obj, "planning");
                _now = Num(obj, "now");
            }
            if (_now <= 0) _now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            if (BannerSig() != _bannerSig) RenderBanners();
            if (_page == "accounts") await RefreshProvidersAsync();
            if (_page == "rules" && await ApiAsync("GET", "/api/rules") is JsonArray rs) {
                _rules.Clear();
                foreach (var n in rs) if (n is JsonObject o && (o["active"] == null || Num(n, "active") != 0)) _rules.Add(new((int)Num(n, "id"), Str(n, "text"), Str(n, "scope"), Str(n, "code"), Str(n, "check_cmd").Trim(), Str(n, "when_json").Trim()));
            }
            if (_page == "knowledge" && await ApiAsync("GET", "/api/memory") is JsonObject mem) {
                _facts.Clear();
                foreach (var (sec, name) in new[] { ("profile", "Facts"), ("contacts", "Contacts"), ("playbooks", "Playbooks") })
                    if (mem[sec] is JsonArray rows) foreach (var r in rows) {
                        var raw = Str(r, "key");
                        if (sec == "profile" && (raw.StartsWith("ledger:", StringComparison.Ordinal) || raw == "chat.selection")) continue;   // Hide internal profile keys from Data.
                        string first(params string[] keys) => keys.Select(k => Str(r, k)).FirstOrDefault(v => v.Length > 0) ?? "";
                        var key = raw.Replace('_', ' '); if (key.Length == 0) key = first("name", "title", "host");
                        var value = first("value", "steps"); if (value.Length == 0) value = string.Join(" · ", new[] { "relation", "email", "phone", "org", "notes" }.Select(k => Str(r, k)).Where(v => v.Length > 0));
                        _facts.Add(new(name, key, value));
                    }
            }
            var boardSig = $"{_planning}|{_now / 60_000}|{_bannerSig}|{string.Join("|", _tasks)}|{string.Join("|", _notes)}";
            if (boardSig != _boardSig) {
                _boardSig = boardSig; RenderHeader(); RenderNeeds();
                if (_page == "chat" && (_dashboard || Waiting != _wasWaiting)) RenderChat(false);
            }
            var pageSig = $"{_page}|{_rulesTab}|{_dataTab}|{_reinstalling}|{_pairTicket}|" + string.Join("|", _page switch {
                "rules" => _rules.Select(x => $"{x.Id}{x.Text}{x.Scope}{x.IsExtension}{x.CheckCmd}{x.WhenJson}"),
                "knowledge" => _facts.Select(x => x.Key + x.Value).Concat(_objects.Select(o => $"{o.Id}{o.Kind}{o.Title}{o.Status}{o.Summary}")),
                "devices" => _nodes.Select(x => $"{x.Name}{x.Kind}{(_now - x.Seen) / 60_000}"),
                "apps" => _apps.Select(x => x.Slug + x.Title + x.Description), "agents" => new[] { boardSig }, _ => Enumerable.Empty<string>()
            });
            // An approval being answered on Agents keeps its typing; the page redraws once focus leaves.
            if (pageSig != _pageSig && !(_page == "agents" && _pageStack.IsKeyboardFocusWithin && Keyboard.FocusedElement is TextBox)) { _pageSig = pageSig; if (_page is "agents" or "rules" or "knowledge" or "devices" or "apps") RenderPage(); }
        } finally { _pollingState = false; }
    }

    private static (string Label, string Detail) StepDetail(JsonNode? v, string fallback) {
        if (v is not JsonObject o) {
            var line = fallback.Split('\n')[0];
            return (line.Length > 120 ? line[..120] : line, "");
        }
        var name = new[] { Str(o, "tool"), Str(o, "command"), Str(o, "type"), fallback }.First(x => x.Length > 0);
        var argSummary = "";
        var parts = new List<string>();
        if (o["arguments"] is JsonObject args && args.Count > 0) {
            var pairs = new List<string>();
            foreach (var kv in args.OrderBy(x => x.Key, StringComparer.Ordinal)) {
                var val = (kv.Value?.ToString() ?? "").Replace('\n', ' ').Trim();
                if (val.Length > 40) val = val[..40];
                if (val.Length > 0) pairs.Add($"{kv.Key}={val}");
            }
            if (pairs.Count > 0) argSummary = $"({string.Join(", ", pairs.Take(3))})";
            var json = args.ToJsonString();
            if (json != "{}") parts.Add("Args: " + (json.Length > 400 ? json[..400] : json));
        }
        var output = Str(o, "output").Trim();
        if (output.Length > 0) parts.Add("Output:\n" + (output.Length > 800 ? output[..800] : output));
        var st = Str(o, "status");
        var suffix = st == "failed" ? " · failed" : st == "inProgress" ? " · running" : "";
        var label = $"{name}{argSummary}".Split('\n')[0];
        if (label.Length > 130) label = label[..130];
        return (label + suffix, string.Join("\n", parts));
    }

    // The log as people read it: hidden plumbing dropped, each tool call one short line with expandable details, a task's lines tagged with its title.
    private static List<ChatEntry> Entries(IEnumerable<JsonNode?> rows, bool inTask) {
        var list = new List<ChatEntry>(); var calls = new Dictionary<string, int>();
        foreach (var r in rows) {
            var who = Str(r, "who"); var text = Regex.Replace(Str(r, "text"), "<!--[\\s\\S]*?-->", "").Trim();
            if (HiddenWho.Contains(who) || text.Length == 0) continue;
            if (who is ("agent" or "progress" or "needs you" or "done") && text.StartsWith('{') && Summary(text).Length == 0) continue;
            if (who is not ("tool-item" or "tool" or "gate" or "image" or "command")) {
                int tid = inTask ? 0 : (int)Num(r, "task_id"); var tag = "";
                if (tid > 0) {
                    var title = Str(r, "task_title"); var lead = $"Task #{tid} ({title}) ";
                    if (text.StartsWith(lead, StringComparison.Ordinal)) text = text[lead.Length..];
                    if (text.StartsWith("done: ", StringComparison.Ordinal)) { text = text[6..]; who = "done"; }
                    tag = title.Length == 0 ? $"Task #{tid}" : title;
                }
                list.Add(new(who, text, tid, tag)); continue;
            }
            if (who == "command") {
                var nl = text.IndexOf('\n');
                var first = nl >= 0 ? text[..nl] : text;
                if (first.Length > 120) first = first[..120];
                var rest = nl >= 0 ? text[(nl + 1)..].Trim() : "";
                if (rest.Length > 800) rest = rest[..800];
                list.Add(new("tool", first, 0, "", rest)); continue;
            }
            JsonNode? v = null; try { v = JsonNode.Parse(text); } catch { }
            var (label, detail) = StepDetail(v, text);
            if (label.StartsWith('{') && Summary(label).Length == 0) continue;
            if (who == "tool-item" && v is JsonObject o && o["id"] is { } callId) {
                var key = callId.ToJsonString();
                if (calls.TryGetValue(key, out var at)) { list[at] = list[at] with { Text = label, Detail = detail }; continue; }
                calls[key] = list.Count;
            }
            list.Add(new("tool", label, 0, "", detail));
        }
        return list;
    }

    private async Task RefreshChatAsync() {
        if (_page != "chat") return;
        if (_selectedChat is < 0) {
            if (_localThreads.FirstOrDefault(x => x.Id == _selectedChat) is { } lt) {
                var localSig = $"{lt.Id}|{lt.Log.Count}|{(lt.Log.Count > 0 ? lt.Log[^1].Text.Length : 0)}|{lt.Running}";
                if (localSig != _lastChatSig) { _lastChatSig = localSig; _log = [.. lt.Log]; RenderChat(); }
            }
            return;
        }
        if ((_selectedChat == null && _runTarget != "all") || _pollingChat || _direct) return;
        _pollingChat = true; var target = _selectedChat;
        var after = (_rawActive && _rawTarget == target && _rawRows.Count > 0) ? Num(_rawRows[^1], "id") : 0;
        try {
            var rows = target is > 0 ? (await ApiAsync("GET", $"/api/tasks/{target}?session=1&after={after}"))?["log"] as JsonArray
                : await ApiAsync("GET", after > 0 ? $"/api/orchestrator?after={after}" : "/api/orchestrator?page=recent") as JsonArray;
            if (_page == "chat" && _selectedChat == target && (target != null || _runTarget == "all") && !_direct && rows != null) {
                if (!_rawActive || _rawTarget != target || after == 0) {
                    _rawRows.Clear();
                    foreach (var row in rows) if (row != null) _rawRows.Add(row);
                    _rawTarget = target; _rawActive = true;
                    _hasOlder = target == null && rows.Count >= 25;
                } else if (rows.Count > 0) {
                    var seen = _rawRows.Select(x => Num(x, "id")).Where(x => x > 0).ToHashSet();
                    foreach (var row in rows) if (row != null && !seen.Contains(Num(row, "id"))) _rawRows.Add(row);
                }
                var next = Entries(_rawRows, target != null);
                var lastId = _rawRows.Count > 0 ? Num(_rawRows[^1], "id") : 0;
                var sig = $"{target}|{_hasOlder}|{_loadingOlder}|{next.Count}|{lastId}|{(next.Count > 0 ? next[^1].Text.Length : 0)}";
                if (sig != _lastChatSig) { _lastChatSig = sig; _log = next; if (!OnBoard) RenderChat(); }
            }
        } finally { _pollingChat = false; }
    }

    private async Task LoadOlderAsync() {
        if (_selectedChat != null || _runTarget != "all" || !_hasOlder || _loadingOlder || _rawRows.Count == 0) return;
        var oldest = Num(_rawRows[0], "id"); if (oldest <= 0) return;
        _loadingOlder = true;
        try {
            if (await ApiAsync("GET", $"/api/orchestrator?page=recent&before={oldest}") is JsonArray rows && _selectedChat == null && _runTarget == "all") {
                _hasOlder = rows.Count >= 25;
                if (rows.Count > 0) {
                    var seen = _rawRows.Select(x => Num(x, "id")).Where(x => x > 0).ToHashSet();
                    var fresh = rows.Where(r => r != null && !seen.Contains(Num(r, "id"))).Cast<JsonNode>().ToList();
                    _rawRows.InsertRange(0, fresh);
                    _log = Entries(_rawRows, false);
                    var lastId = _rawRows.Count > 0 ? Num(_rawRows[^1], "id") : 0;
                    _lastChatSig = $"|{_hasOlder}|False|{_log.Count}|{lastId}|{(_log.Count > 0 ? _log[^1].Text.Length : 0)}";
                }
            }
        } finally {
            var height = _chatScroll.ExtentHeight;
            var offset = _chatScroll.VerticalOffset;
            RenderChat(false);
            _chatScroll.UpdateLayout();
            _chatScroll.ScrollToVerticalOffset(offset + _chatScroll.ExtentHeight - height);
            _loadingOlder = false;
        }
    }

    private async Task LoadPairTicketAsync(bool rotate) {
        var res = await ApiAsync(rotate ? "POST" : "GET", "/api/pair/ticket", rotate ? new { } : null);
        if (res != null) {
            var t = Str(res, "ticket");
            if (t.Length > 0) { _pairTicket = t; if (rotate) SetStatus("Generated a new pairing code."); RenderPage(); }
        }
    }

    private async Task ReinstallServerAsync() {
        if (_reinstalling) return;
        _reinstalling = true; SetStatus("Testing & rebuilding Hive Server…"); RenderPage();
        try {
            var res = await ApiAsync("POST", "/api/reinstall", new { pull = true }, 600);
            if (res != null) {
                var msg = Str(res, "message"); if (msg.Length == 0) msg = Str(res, "text");
                SetStatus(msg.Length > 0 ? msg.Split('\n')[0] : "Reinstalled Hive Server. Restarting…");   // the change list shows under the button
                var (from, to) = (Str(res, "previous"), Str(res, "commit"));
                ShowBuild(from.Length > 0 && from != to ? $"What changed · {from} → {to}" : $"Latest in this build · {to}", res);
            } else if (_statusNote == "Testing & rebuilding Hive Server…") SetStatus("Reinstall failed or server unreachable.");
        } finally { _reinstalling = false; RenderPage(); }
    }

    private async Task LoadChangelogAsync() { if (await ApiAsync("GET", "/api/changelog") is JsonObject r) ShowBuild("What’s in this build", r); }
    private void ShowBuild(string note, JsonNode r) {
        _buildNote = note; _buildChanges = r["changes"] is JsonArray a ? a.Select(x => x is JsonValue v && v.TryGetValue<string>(out var c) ? c : "").Where(c => c.Length > 0).ToList() : [];
        if (_page == "devices") RenderPage();
    }

    private async Task RefreshWorkspaceAsync() {
        var (cwd, sel) = (ActiveCwd, _selectedChange);
        var (br, ch, diff, fls) = await Task.Run(() => {
            var (_, st) = RunGitCmd("status --porcelain=v1 -b", cwd);
            var b = ""; var c = new List<(string, string)>();
            foreach (var raw in st.Split('\n', StringSplitOptions.RemoveEmptyEntries)) { var l = raw.TrimEnd('\r'); if (l.StartsWith("## ")) b = l[3..].Split("...")[0]; else if (l.Length >= 4) c.Add((l[..2].Trim(), l[3..].Trim())); }
            string d;
            if (!string.IsNullOrEmpty(sel)) { (_, d) = RunGitCmd($"diff --no-color HEAD -- \"{sel.Replace("\"", "\\\"")}\"", cwd); if (string.IsNullOrWhiteSpace(d)) { var f = Path.Combine(cwd, sel); d = File.Exists(f) ? string.Join("\n", File.ReadLines(f).Take(250).Select(x => "+ " + x)) : ""; } }
            else { (_, d) = RunGitCmd("diff --no-color", cwd); if (d.Length > 100_000) d = d[..100_000]; }
            var (okLs, ls) = RunGitCmd("ls-files --cached --others --exclude-standard", cwd);
            var fs = okLs ? ls.Split('\n', StringSplitOptions.RemoveEmptyEntries).Select(x => x.TrimEnd('\r')).Take(300).ToList() : Directory.EnumerateFiles(cwd).Select(x => Path.GetFileName(x)).Where(x => x != null).Cast<string>().Take(200).ToList();
            return (b, c, d, fs);
        });
        (_gitBranch, _gitChanges, _files) = (br, ch, fls);
        _branchBtn.Content = br; _branchBtn.Visibility = br.Length == 0 ? Visibility.Collapsed : Visibility.Visible;
        _tabChanges.Text = ch.Count > 0 ? $"Changes  {ch.Count}" : "Changes";
        if (ch.Count > 0 && !_showRight) { _showRight = true; Render(false); } else RenderHeader();
        RenderChanges(); RenderFiles();
        var doc = new FlowDocument { PageWidth = 2000 }; var para = new Paragraph { Margin = new(8, 6, 8, 6), LineHeight = 16 };
        foreach (var raw in (string.IsNullOrWhiteSpace(diff) ? "No changes." : diff).Split('\n')) { var l = raw.TrimEnd('\r'); para.Inlines.Add(new Run(l + "\n") { Foreground = l.StartsWith('+') ? Good : l.StartsWith('-') ? Alert : l.StartsWith("@@") ? Link : Muted }); }
        doc.Blocks.Add(para); _diffView.Document = doc;
    }

    private void RenderChanges() {
        _changesStack.Children.Clear();
        foreach (var (code, file) in _gitChanges) _changesStack.Children.Add(FileRow($"{code,-2} {file}", file == _selectedChange, async () => { _selectedChange = file; await RefreshWorkspaceAsync(); }));
    }
    private void RenderFiles() {
        _filesStack.Children.Clear();
        foreach (var file in _files) _filesStack.Children.Add(FileRow(file, file == _selectedFile, () => OpenFileAsync(file)));
    }

    private async Task OpenFileAsync(string rel) {
        _selectedFile = rel; RenderFiles(); var full = Path.Combine(ActiveCwd, rel);
        var text = await Task.Run(() => { try { var r = File.ReadAllText(full); return r.Length > 60_000 ? r[..60_000] : r; } catch { return "(unreadable)"; } });
        if (_selectedFile == rel) _filePreview.Text = text;
    }

    // Pick a folder to work in; with `attach` it goes on the session being started. A known folder is reused, a new one remembered once.
    private async Task AddProjectFolderAsync(bool attach = false) {
        var dlg = new OpenFolderDialog { Title = attach ? "Work in a folder" : "Open a folder" }; if (dlg.ShowDialog() != true) return;
        var path = dlg.FolderName;
        if (_projects.FirstOrDefault(x => string.Equals(x.Path, path, StringComparison.OrdinalIgnoreCase)) is { } known) { await OpenFolderAsync(known.Slug, attach); return; }
        var name = Path.GetFileName(path.TrimEnd('\\', '/')); var slug = name.ToLowerInvariant().Replace(' ', '-');
        _projects.Insert(0, new(slug, name, path));
        await OpenFolderAsync(slug, attach);
        await ApiAsync("POST", "/api/projects", new { slug, title = name, path, default_nodes = new[] { "windows", "vm" } });
        await RefreshStateAsync();
    }

    private Task OpenBranchDialog() {
        var win = new Window { Title = "Branch", Width = 360, SizeToContent = SizeToContent.Height, Background = Side, Foreground = Fg, FontFamily = Sans, WindowStartupLocation = WindowStartupLocation.CenterOwner, Owner = this, ResizeMode = ResizeMode.NoResize, ShowInTaskbar = false };
        win.SourceInitialized += (_, _) => DarkTitle(win);
        var name = Edit(13.5); name.Text = _gitBranch;
        var go = Pill("Switch", async () => { var raw = name.Text.Trim(); win.Close(); if (raw.StartsWith('+')) await RunGitAsync("checkout", raw[1..], true); else if (raw.Length > 0) await RunGitAsync("checkout", raw); }, true); go.Margin = new(8, 0, 0, 0);
        var row = Row(0, 14, 0, 0); row.HorizontalAlignment = HorizontalAlignment.Right;
        AddChildren(row, Pill("Cancel", () => { win.Close(); return Task.CompletedTask; }), go);
        var stack = new StackPanel { Margin = new(18) };
        AddChildren(stack, Field(name, "Branch name"), Lbl("Start with + to create a new branch.", Faint, 12, m: new(2, 8, 0, 0)), row);
        win.Content = stack; win.ShowDialog(); return Task.CompletedTask;
    }

    private async Task RunGitAsync(string op, string arg = "", bool create = false) {
        string? ps = op switch {
            "commit" => string.IsNullOrWhiteSpace(arg) ? null : $"git add -A; git commit -m \"{arg.Replace("\"", "\\\"")}\"",
            "push" => "git push", "pull" => "git pull --rebase", "pr" => "gh pr create --draft --fill",
            "revert" => string.IsNullOrWhiteSpace(arg) ? null : $"git checkout -- \"{arg}\" 2>$null; if ($LASTEXITCODE -ne 0) {{ Remove-Item -Force \"{arg}\" }}",
            "checkout" => string.IsNullOrWhiteSpace(arg) ? null : $"git checkout {(create ? "-b " : "")}\"{arg}\"",
            _ => null
        };
        if (ps == null) { SetStatus(op == "commit" ? "Write a commit message first." : op == "revert" ? "Pick a changed file first." : "Nothing to do."); return; }
        var cwd = ActiveCwd; SetStatus($"git {op}…");
        var (ok, outp) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", ps], cwd));
        var b = outp.Trim().Replace('\n', ' '); if (b.Length > 80) b = b[..80];
        SetStatus($"git {op} {(ok ? "done" : "failed")}: {b}"); await RefreshWorkspaceAsync();
    }

    private async Task RunTerminalCommandAsync() {
        var cmd = _termIn.Text.Trim(); if (string.IsNullOrEmpty(cmd)) return;
        var cwd = ActiveCwd; _termIn.Text = ""; _termOut.AppendText($"{(_termOut.Text.Length > 0 ? "\n" : "")}$ {cmd}\n");
        var (_, outp) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", cmd], cwd));
        _termOut.AppendText(outp + (outp.EndsWith('\n') ? "" : "\n")); _termOut.ScrollToEnd(); await RefreshWorkspaceAsync();
    }

    private static string? HiveExe => new[] { Path.Combine(AppContext.BaseDirectory, "hive.exe"), Path.Combine(AppContext.BaseDirectory, "hive-windows.exe"), FindCli("hive") }.FirstOrDefault(x => x != null && File.Exists(x));

    // Start Hive Server on this PC; `hive local-start` writes the node config every call re-reads. The server it leaves running
    // can hold the helper's output pipes open, so this waits for the helper to exit and never for the end of its output.
    private async Task RunLocallyAsync() {
        if (_startingLocal) return;
        if (HiveExe is not { } bin) { SetStatus("Hive's helper is missing. Reinstall Hive."); return; }
        _startingLocal = true; RenderBanners(); SetStatus("Starting Hive on this PC…");
        var said = "";
        try {
            using var p = Process.Start(MakeCliStartInfo(bin, ["local-start"], HomeDir)) ?? throw new IOException("Couldn't start Hive's helper.");
            p.StandardInput.Close();
            var output = Task.WhenAll(p.StandardOutput.ReadToEndAsync(), p.StandardError.ReadToEndAsync());
            using (var cts = new CancellationTokenSource(TimeSpan.FromMinutes(5))) await p.WaitForExitAsync(cts.Token);
            await Task.WhenAny(output, Task.Delay(1000));
            if (p.ExitCode != 0) said = (output.IsCompletedSuccessfully ? string.Concat(output.Result).Trim() : "") is { Length: > 0 } err ? err : "Couldn't start Hive on this PC.";
        } catch (Exception e) { said = e is OperationCanceledException ? "Starting Hive on this PC took too long." : e.Message; }
        said = said.Replace("\r", "").Replace('\n', ' ');
        _startingLocal = false; RenderBanners(); SetStatus(said.Length > 110 ? said[..110] : said);
        await RefreshAllAsync();
    }

    private async Task RetryAsync() { SetStatus("Checking…"); await RefreshAllAsync(); SetStatus(_online ? "" : "Still offline."); }

    private async Task ConnectAllHarnessesAsync() {
        if (HiveExe is not { } bin) { SetStatus("Hive's helper is missing. Reinstall Hive."); return; }
        SetStatus("Connecting…");
        var (_, outp) = await Task.Run(() => RunSync(bin, ["connect", "all"], HomeDir));
        var b = outp.Replace("\r", "").Replace("\n", " · ").Trim(); SetStatus(b.Length > 110 ? b[..110] : b);
        await DetectHarnessesAsync();
    }

    // The coding tools on this PC, and whether Hive's MCP and hooks reach them.
    private async Task DetectHarnessesAsync() {
        if (HiveExe is not { } bin) return;
        var (_, outp) = await Task.Run(() => RunSync(bin, ["detect"], HomeDir));
        try { if (JsonNode.Parse(outp) is JsonArray found) _harnesses = found.Select(n => new HarnessItem(Str(n, "name"), Flag(n, "installed"), Flag(n, "mcp"), Flag(n, "hooks"))).ToList(); } catch { return; }
        if (_page == "devices") RenderPage();
    }

    private readonly List<string> _attachments = [];
    private readonly WrapPanel _attachmentList = new();
    private bool _sending;
    private void AttachFiles(IEnumerable<string> paths) {
        foreach (var path in paths) {
            if (!File.Exists(path)) continue;
            if (new FileInfo(path).Length > 25 * 1024 * 1024) { SetStatus("Attachments must be 25 MB or smaller"); continue; }
            _attachments.Add(path);
        }
        RenderAttachments();
    }
    private void RenderAttachments() {
        _attachmentList.Children.Clear();
        foreach (var path in _attachments.ToArray()) {
            var button = Pill(Path.GetFileName(path) + " ×", () => { _attachments.Remove(path); RenderAttachments(); return Task.CompletedTask; });
            button.ToolTip = "Remove attachment"; _attachmentList.Children.Add(button);
        }
        UpdateSend();
    }
    private async Task SendAsync() {
        var draft = _composer.Text; var batch = _attachments.ToArray(); var tid = _selectedChat;
        var canLocal = _runTarget == "local" && Directory.Exists(ActiveCwd) && FindCli(_provider == "antigravity" ? "agy" : _provider) != null;
        var local = tid is < 0 || (tid == null && canLocal);
        var fresh = !local && _direct && tid == null;   // attached local folders run the chosen CLI directly (zero Orchestrator); remote/non-CLI falls back to Hive Server
        if (_sending || (string.IsNullOrWhiteSpace(draft) && batch.Length == 0)) return;
        _sending = true; UpdateSend();
        try {
            var parts = new List<string> { draft.Trim() };
            foreach (var path in batch) {
                if (new FileInfo(path).Length > 25 * 1024 * 1024) throw new IOException("Attachments must be 25 MB or smaller");
                var data = Convert.ToBase64String(await File.ReadAllBytesAsync(path));
                var result = await ApiAsync("POST", $"/api/files?node=windows&name={Uri.EscapeDataString(Path.GetFileName(path))}", new { data }, 120);
                var uploaded = result?["path"]?.GetValue<string>();
                if (uploaded == null) throw new IOException($"Couldn't attach {Path.GetFileName(path)}");
                parts.Add($"Attachment: {(local ? path : uploaded)}");
            }
            var text = string.Join("\n\n", parts.Where(x => x.Length > 0));
            if (local) await SendLocalAsync(text);
            else {
                var body = _mode == "plan" ? $"[PLAN MODE: outline a plan and wait before editing]\n{text}" : text;
                var ok = tid is > 0 ? await ApiAsync("POST", $"/api/tasks/{tid}/message", new { text = body }, 30)
                    : fresh ? await ApiAsync("POST", "/api/sessions", new { prompt = body, provider = _provider, effort = _effort, folder = _runTarget == "local" ? ActiveCwd : "", project = _runTarget == "local" ? _selectedProject : "" }, 30)
                    : await ApiAsync("POST", "/api/requests", new { text = body, node = "windows", context = new { project = _selectedProject, folder = ActiveCwd, mode = _mode, effort = _effort, provider = _provider } }, 30);
                if (ok == null) throw new IOException("Can't reach Hive Server; your draft is saved.");
                if (fresh && _direct && Num(ok, "id") is > 0 and var id) await OpenTaskAsync((int)id);
            }
            if (_composer.Text == draft) _composer.Text = "";
            foreach (var path in batch) _attachments.Remove(path);
            RenderAttachments(); SetStatus(""); await RefreshStateAsync(); await RefreshChatAsync();
        } catch (Exception e) { SetStatus(e.Message); }
        finally { _sending = false; UpdateSend(); }
    }

    private async Task SendLocalAsync(string text) {
        LocalThread lt;
        if (_selectedChat is < 0 && _localThreads.FirstOrDefault(x => x.Id == _selectedChat) is { } ex) { lt = ex; lt.Running = true; lt.Log.Add(new("owner", text)); }
        else { lt = new() { Id = _nextLocalId--, Provider = _provider, Cwd = ActiveCwd, Title = text.Length > 36 ? text[..36] : text, Running = true }; lt.Log.Add(new("owner", text)); _localThreads.Insert(0, lt); _selectedChat = lt.Id; }
        _dashboard = false; _log = [.. lt.Log]; Render();
        var (prov, cwd, sid, mode, effort) = (lt.Provider, lt.Cwd, lt.SessionId, _mode, _effort);
        await Task.Run(async () => {
            var bin = FindCli(prov == "antigravity" ? "agy" : prov);
            if (bin == null) { await Dispatcher.InvokeAsync(() => AppendLocal(lt, "needs you", $"{prov} is not installed on this PC.", true)); return; }
            using var proc = new Process { StartInfo = MakeCliStartInfo(bin, BuildLocalArgs(prov, text, cwd, mode, effort, sid), cwd) };
            try { proc.Start(); } catch (Exception err) { await Dispatcher.InvokeAsync(() => AppendLocal(lt, "needs you", err.Message, true)); return; }
            proc.StandardInput.Close(); var errTask = proc.StandardError.ReadToEndAsync(); bool saw = false;
            while (await proc.StandardOutput.ReadLineAsync() is { } line) {
                try { if (JsonNode.Parse(line) is JsonObject v) { var curSaw = saw; saw |= await Dispatcher.InvokeAsync(() => HandleLocalEvent(lt, prov, v, curSaw)); } } catch { }
            }
            await proc.WaitForExitAsync(); var errText = (await errTask).Trim();
            await Dispatcher.InvokeAsync(() => {
                if (proc.ExitCode != 0 && !saw) AppendLocal(lt, "needs you", string.IsNullOrEmpty(errText) ? $"{prov} stopped with an error." : errText, true);
                else { lt.Running = false; Render(false); _ = RefreshWorkspaceAsync(); }
            });
        });
    }

    private static List<string> BuildLocalArgs(string prov, string text, string cwd, string mode, string effort, string? sid) {
        if (prov == "codex") {
            if (sid != null) return ["exec", "resume", sid, "--json", text];
            var a = new List<string> { "exec", "--json", "--skip-git-repo-check", "--cd", cwd };
            a.AddRange(mode == "plan" ? new[] { "-s", "read-only", text } : new[] { "--dangerously-bypass-approvals-and-sandbox", text });
            return a;
        }
        if (prov == "claude") { var a = new List<string> { "-p", text, "--output-format", "stream-json", "--verbose", "--permission-mode", mode == "plan" ? "plan" : "bypassPermissions" }; if (mode != "plan") a.Add("--dangerously-skip-permissions"); if (sid != null) a.AddRange(["--resume", sid]); return a; }
        var ag = new List<string> { "--output-format", "stream-json" };
        if (mode != "plan") ag.Add("--dangerously-skip-permissions"); else ag.AddRange(["--mode", "plan"]);
        if (effort is "fast" or "deep") ag.AddRange(["--effort", effort == "fast" ? "low" : "high"]);
        if (sid != null) ag.AddRange(["--conversation", sid]);
        ag.AddRange(["--print", text]); return ag;
    }

    private bool HandleLocalEvent(LocalThread lt, string prov, JsonObject v, bool saw) {
        if (prov == "codex") {
            if (v["type"]?.GetValue<string>() == "thread.started" && v["thread_id"]?.GetValue<string>() is { } s) lt.SessionId = s;
            if (v["type"]?.GetValue<string>() == "item.completed" && v["item"] is JsonObject it) {
                var k = it["type"]?.GetValue<string>() ?? "";
                if (k == "agent_message" && it["text"]?.GetValue<string>() is { Length: > 0 } t) { AppendLocal(lt, "agent", t); return true; }
                if (k is "command_execution" or "file_change") AppendLocal(lt, "tool", $"{k}: {it["command"]?.GetValue<string>() ?? ""}");
            }
        } else if (prov == "claude") {
            if (v["type"]?.GetValue<string>() == "system" && v["session_id"]?.GetValue<string>() is { } s) lt.SessionId = s;
            if (v["type"]?.GetValue<string>() == "assistant" && v["message"]?["content"] is JsonArray bs)
                foreach (var b in bs) if (b?["type"]?.GetValue<string>() == "text" && b["text"]?.GetValue<string>() is { } t && !string.IsNullOrWhiteSpace(t)) { AppendLocal(lt, "agent", t); saw = true; }
                    else if (b?["type"]?.GetValue<string>() == "tool_use" && b["name"]?.GetValue<string>() is { } n) AppendLocal(lt, "tool", n);
        } else {
            if ((v["conversation_id"]?.GetValue<string>() ?? v["result"]?["conversation_id"]?.GetValue<string>()) is { } c) lt.SessionId = c;
            if (v["event"]?.GetValue<string>() == "step_update" && v["step_update"]?["text_delta"]?.GetValue<string>() is { Length: > 0 } d) {
                if (lt.Log.Count > 0 && lt.Log[^1].Who == "agent") lt.Log[^1] = new("agent", lt.Log[^1].Text + d); else lt.Log.Add(new("agent", d));
                if (_selectedChat == lt.Id) { _log = [.. lt.Log]; RenderChat(); } return true;
            }
            if (v["event"]?.GetValue<string>() == "result" && !saw && v["result"]?["response"]?.GetValue<string>() is { Length: > 0 } r) { AppendLocal(lt, "agent", r); return true; }
        }
        return saw;
    }

    private void AppendLocal(LocalThread lt, string who, string text, bool done = false) {
        lt.Log.Add(new(who, text));
        if (done) { lt.Running = false; RenderHeader(); _ = RefreshWorkspaceAsync(); }
        if (_selectedChat == lt.Id) { _log = [.. lt.Log]; RenderChat(); }
    }

    private async Task AddRuleAsync() {
        var t = _ruleIn.Text.Trim(); if (t.Length == 0) return; var check = _checkIn.Text.Trim(); _checkIn.Text = ""; _ruleIn.Text = "";
        await ApiAsync("POST", "/api/rules", new { text = t, quote = t, scope = "", check_cmd = check });
        await RefreshStateAsync();
    }

    private async Task SettleTaskAsync(int id) {
        if (await ApiAsync("POST", $"/api/tasks/{id}/end", new { done = true, outcome = "Closed from Board" }) == null) SetStatus(_lastFailure);
        await RefreshStateAsync();
    }

    // Drawing the window.
    private void Render(bool toEnd = true) {
        RenderHeader(); RenderBanners();
        var chat = _page == "chat";
        _chatScroll.Visibility = chat ? Visibility.Visible : Visibility.Collapsed;
        _composerHost.Visibility = chat && !OnBoard ? Visibility.Visible : Visibility.Collapsed;   // Home has no chatbox; tasks, folders and Activity do
        _pageHost.Visibility = chat ? Visibility.Collapsed : Visibility.Visible;
        if (_page != "rules") _ruleAdd.Visibility = Visibility.Collapsed;
        _banners.MaxWidth = chat ? 760 : 720; UpdateFolderPill(chat && _selectedChat == null);
        _rightPane.Visibility = InFolder && _showRight ? Visibility.Visible : Visibility.Collapsed;
        _termPanel.Visibility = InFolder && _showTerm ? Visibility.Visible : Visibility.Collapsed;
        _hint.Text = _selectedChat != null ? "Steer or reply…" : InFolder ? $"Ask or delegate in {HeaderTitle()}…" : "Ask or delegate anything…";
        RenderNeeds(); UpdateOptions();
        if (chat) RenderChat(toEnd); else RenderPage();
    }

    // Where a new session works: no folder until you attach one with + Folder; then its name, with × to detach.
    private void UpdateFolderPill(bool starting) {
        var attached = _runTarget == "local";
        var label = Row(0, 0, 0, 0); var g = Glyph(attached ? IcoFolder : IcoPlus, Muted, 13); g.Margin = new(0, 0, 6, 0);
        AddChildren(label, g, Lbl(attached ? (_projects.FirstOrDefault(x => x.Slug == _selectedProject)?.Title ?? "Folder") + " ×" : "Folder", Fg, 12.5));
        _folderBtn.Content = label; _folderBtn.ToolTip = attached ? ActiveCwd : "Work in a folder";
        _folderBtn.Visibility = starting ? Visibility.Visible : Visibility.Collapsed; AutomationProperties.SetName(_folderBtn, attached ? "Detach folder" : "+ Folder");
    }

    private Task SearchAsync() {
        var input = Edit(14); var hits = new StackPanel(); var scroll = Scroller(); scroll.MaxHeight = 360; scroll.Content = hits;
        var panel = new StackPanel { Width = 510, Margin = new(12) }; AddChildren(panel, Field(input, "Search sessions, tasks, rules and data", 36, IcoSearch), scroll);
        var popup = new Popup { PlacementTarget = this, Placement = PlacementMode.Center, AllowsTransparency = true, StaysOpen = false, Child = CardBox(panel) };
        void search() {
            hits.Children.Clear(); var q = input.Text.Trim();
            bool match(string title) => title.Contains(q, StringComparison.OrdinalIgnoreCase);
            void add(string title, Func<Task> open) => hits.Children.Add(Plain(Lbl(title, Fg, 13), () => { popup.IsOpen = false; return open(); }));
            foreach (var l in _localThreads.Where(l => match(l.Title))) add(l.Title, () => OpenLocal(l));
            foreach (var t in BoardTasks.Where(t => match(t.Title) || match("#" + t.Id)).OrderByDescending(t => t.Updated)) add($"#{t.Id}  {t.Title}", () => OpenTaskAsync(t.Id));
            if (match("Rules")) add("Rules", () => ShowPageAsync("rules"));
            if (match("Data")) add("Data", () => ShowPageAsync("knowledge"));
            if (hits.Children.Count == 0) hits.Children.Add(Lbl("No matches", Muted, 13, m: new(10)));
            scroll.ScrollToTop();
        }
        input.TextChanged += (_, _) => search();
        panel.PreviewKeyDown += (_, e) => {
            if (e.Key == Key.Escape) popup.IsOpen = false;
            if (e.Key == Key.Enter && input.IsKeyboardFocused && hits.Children[0] is Button b) b.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        };
        popup.Opened += (_, _) => input.Focus(); search(); popup.IsOpen = true; return Task.CompletedTask;
    }

    private static Border StatusChip(string status) => status switch {
        "needs" => Chip("Needs You", Alert, AlertBg), "working" => Chip("Working", Honey, HoneyBg),
        "done" => Chip("Done", Good, GoodBg), _ => Chip(status, Muted, HoverBg)
    };

    private void RenderHeader() {
        _headLeft.Children.Clear(); _headTools.Children.Clear();
        Button nav(string label, string icon, Func<Task> go, bool on = false, int count = 0) {
            var row = Row(0, 0, 0, 0); AddChildren(row, Glyph(icon, on ? Honey : Muted, 15), Lbl(label, on ? Fg : Muted, 12.5, true, new(6, 0, 0, 0)));
            if (count > 0) { var c = Chip(count.ToString(), Muted, HoverBg); c.Margin = new(7, 0, 0, 0); row.Children.Add(c); }   // one quiet count, never an alert
            var b = Plain(row, go, () => on, new(9, 6, 9, 6), 15); b.VerticalAlignment = VerticalAlignment.Center; AutomationProperties.SetName(b, label); return b;
        }
        AddDock(_headLeft, Dock.Left, new System.Windows.Shapes.Polygon { Points = new PointCollection { new(5, 0), new(15, 0), new(20, 9), new(15, 18), new(5, 18), new(0, 9) }, Fill = Honey, Margin = new(0, 0, 10, 0), VerticalAlignment = VerticalAlignment.Center });
        var opened = _page == "chat" && _selectedChat != null;
        var task = opened ? _tasks.FirstOrDefault(x => x.Id == _selectedChat) : null;
        _headLeft.LastChildFill = opened;
        if (opened) {
            AddDock(_headLeft, Dock.Left, Pill("← Agents", () => ShowPageAsync("agents")));
            var status = task?.Status ?? (_selectedChat < 0 ? Waiting ? "working" : "local" : "loading");
            if (task != null) AddDock(_headLeft, Dock.Right, Chip(task.Badge, Fg, HoverBg));
            var chip = StatusChip(status); chip.Margin = new(0, 0, 6, 0); AddDock(_headLeft, Dock.Right, chip);
            _headLeft.Children.Add(Lbl(HeaderTitle(), Fg, 14, true, new(10, 0, 8, 0)));
        } else {
            AddDock(_headLeft, Dock.Left, nav("Ideas", IcoBoard, OpenHiveAsync, OnBoard));
            AddDock(_headLeft, Dock.Left, nav("Agents", IcoPerson, () => ShowPageAsync("agents"), _page == "agents", NeedsCount));
            foreach (var (id, label, glyph) in new[] { ("rules", "Rules", IcoRules), ("knowledge", "Data", IcoBook), ("devices", "Devices", IcoDevices) })
                AddDock(_headLeft, Dock.Left, nav(label, glyph, () => ShowPageAsync(id), _page == id));
        }
        var search = nav("Ctrl+K", IcoSearch, SearchAsync); search.ToolTip = "Search (Ctrl+K)"; AutomationProperties.SetName(search, "Search");
        if (task != null) {
            var panes = Row(2, 2, 2, 2);
            AddChildren(panes, Plain("Workspace", () => { RenderWorkspace(); return Task.CompletedTask; }, () => _dashboard, radius: 14),
                Plain("Activity", ShowActivity, () => !_dashboard, radius: 14));
            _headTools.Children.Add(CardBox(panes));
        }
        var options = new StackPanel { Margin = new(6), MinWidth = 150 };
        var menu = new Popup { Child = CardBox(options), Placement = PlacementMode.Bottom, AllowsTransparency = true, StaysOpen = false };
        void item(string title, Func<Task> action) => options.Children.Add(Plain(Lbl(title, Fg, 13), () => { menu.IsOpen = false; return action(); }));
        if (task != null && (task.Status is "needs" or "working" || Pending.Contains(task.Status)))
            item("Drop", async () => { await ApiAsync("POST", $"/api/tasks/{task.Id}/drop"); await RefreshStateAsync(); });
        if (!opened && !InFolder) item("Activity", () => OpenHomeAsync(false));
        if (task != null && _projects.FirstOrDefault(p => p.Slug == task.Project && Directory.Exists(p.Path)) is { } project)
            item("Open Folder", () => OpenFolderAsync(project.Slug));
        else item("Open Folder…", () => AddProjectFolderAsync());
        if (InFolder) { item("Changes", ToggleChangesAsync); item("Terminal", ToggleTerminal); }
        item("Apps", () => ShowPageAsync("apps"));
        item("Accounts", () => ShowPageAsync("accounts"));
        var more = Pill("⋯", () => { menu.IsOpen = true; return Task.CompletedTask; });
        menu.PlacementTarget = more; more.Margin = new(10, 0, 6, 0); AutomationProperties.SetName(more, "More");
        AddChildren(_headTools, more, search);
    }

    private void RenderWorkspace() { _dashboard = true; Render(false); _chatScroll.ScrollToTop(); }
    private Task ShowActivity() { _dashboard = false; Render(); return Task.CompletedTask; }

    // On Hive's own chat, whatever is waiting on you sits right above the box: one click to answer it.
    private void RenderNeeds() {
        _needsStack.Children.Clear();
        if (_page != "chat") return;   // a task's state never shows over the other pages
        if (_selectedChat == null && _runTarget == "all" && !_direct && !_dashboard) {
            foreach (var nt in _tasks.Where(x => x.Status == "needs").Take(2)) _needsStack.Children.Add(NeedsCard(nt));
        } else if (_selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) is { Status: "needs" } cur && cur.NeedsSummary.Length > 0)
            _needsStack.Children.Add(new Border { Background = AlertBg, BorderBrush = AlertLine, BorderThickness = new(1), CornerRadius = new(16), Padding = new(14, 10, 14, 10), Margin = new(0, 0, 0, 8), Child = new TextBlock { Text = cur.NeedsSummary, FontSize = 13.5, TextWrapping = TextWrapping.Wrap, LineHeight = 20 } });
    }

    // A task waiting on you: its title, and why it stopped with what it needs. One click opens it.
    private Button NeedsCard(TaskItem nt) {
        var badge = Chip(nt.Badge, Fg, HoverBg); badge.HorizontalAlignment = HorizontalAlignment.Left;
        var s = new StackPanel(); AddChildren(s, badge, new TextBlock { Text = nt.Title, Foreground = Fg, FontSize = 13.5, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap, MaxHeight = 40, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 6, 0, 0) });
        s.Children.Add(new TextBlock { Text = nt.NeedsSummary.Length == 0 ? "Needs you" : nt.NeedsSummary, Foreground = Muted, FontSize = 13, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 56, Margin = new(0, 2, 0, 0) });
        var b = new Button { Content = s, Background = AlertBg, BorderBrush = AlertLine, BorderThickness = new(1), Padding = new(14, 10, 14, 10), Margin = new(0, 0, 0, 8), Cursor = Cursors.Hand, Template = Tpl(16), HorizontalContentAlignment = HorizontalAlignment.Stretch };
        b.Click += async (_, _) => await OpenTaskAsync(nt.Id); AutomationProperties.SetName(b, nt.Title); return b;
    }

    // Above every page: Hive Server being unreachable (with two ways back), otherwise each approval an agent is waiting on.
    private string BannerSig() => $"{_online}|{_serverError}|{_startingLocal}|{string.Join("|", _approvals)}";
    private void RenderBanners() {
        _bannerSig = BannerSig(); _banners.Children.Clear();
        if (!_online) {
            var local = Pill(_startingLocal ? "Starting…" : "Run Locally", RunLocallyAsync, true); local.IsEnabled = !_startingLocal;
            _banners.Children.Add(Banner(AlertBg, AlertLine, "Hive Server is offline", _serverError, Pill("Retry", RetryAsync), local));
            return;
        }
        if (!OnBoard && _page != "agents") foreach (var a in _approvals.Where(a => !_later.Contains(a.Id))) _banners.Children.Add(ApprovalBanner(a));
    }

    private Border ApprovalBanner(ApprovalItem a) {
        var task = _tasks.FirstOrDefault(t => t.Id == a.Task);
        var content = new StackPanel { Margin = new(14, 10, 14, 10) };
        var card = CardBox(content); card.Margin = new(0, 0, 0, 8);
        var header = Row(0, 0, 0, 6);
        AddChildren(header, Chip(task?.Badge ?? "Hive", Fg, HoverBg), Chip(a.Rescue ? "Needs you" : "One-way door", Honey, HoneyBg));
        if (task?.Project.Length > 0) header.Children.Add(Chip(task.Project, Muted, HoverBg));
        AddChildren(content, header, Lbl(a.Title.Length > 0 ? a.Title : task?.Title ?? "Hive", Fg, 14, true));
        if (_later.Contains(a.Id)) {
            content.Children.Add(Pill("Review", () => { _later.Remove(a.Id); Render(false); return Task.CompletedTask; }));
            return card;
        }
        content.Children.Add(new TextBlock { Text = a.Summary, TextWrapping = TextWrapping.Wrap, Margin = new(0, 6, 0, 6) });
        var detail = string.IsNullOrEmpty(a.Detail) ? (a.TargetUrl.Length > 0 ? a.TargetUrl : a.TargetApp) : a.Detail;
        if (detail.Length > 0) {
            var raw = ReadBox(Muted, 90); raw.Text = detail; raw.VerticalScrollBarVisibility = ScrollBarVisibility.Auto;
            content.Children.Add(new Expander { Header = "Details", Foreground = Muted, Content = raw, Cursor = Cursors.Hand });
        }
        var input = Edit(13);
        async Task send(string action) {
            var comment = input.Text.Trim();
            if (action == "comment" && comment.Length == 0) { input.Focus(); return; }
            if (!_sendingApprovals.Add(a.Id)) return;
            card.IsEnabled = false;
            var result = await ApiAsync("POST", $"/api/approvals/{Uri.EscapeDataString(a.Id)}/decide", new { action, comment, approved = action == "approve" });
            _sendingApprovals.Remove(a.Id); card.IsEnabled = true;
            if (result == null) { SetStatus(_lastFailure); return; }
            input.Clear();
            if (Str(result, "status") != "pending") { _approvals.Remove(a); Render(false); }
            await RefreshStateAsync();
        }
        var acts = Row(0, 8, 0, 0);
        if (a.Rescue && a.TargetUrl.Length > 0) acts.Children.Add(Pill("Open tab", () => { OpenUrl(a.TargetUrl); return Task.CompletedTask; }));
        AddChildren(acts, Pill(a.Rescue ? "Done" : "Approve once", () => send("approve"), true), Pill("Deny", () => send("deny")),
            Pill("Later", () => { _later.Add(a.Id); Render(false); return Task.CompletedTask; }));
        foreach (Button b in acts.Children) b.Margin = new(0, 0, 8, 0);
        content.Children.Add(acts);
        if (a.Detail != null) {
            input.KeyDown += async (_, e) => { if (e.Key == Key.Enter) { e.Handled = true; await send("comment"); } };
            var steer = DockPair(Pill("Send", () => send("comment")), Dock.Right, Field(input, "Steer this task…", 32));
            steer.Margin = new(0, 8, 0, 0); content.Children.Add(steer);
        }
        return card;
    }

    private Button Quiet(string text, Func<Task> tap) { var b = Plain(Lbl(text, Muted, 12), tap, pad: new(7, 3, 7, 3)); b.HorizontalAlignment = HorizontalAlignment.Left; return b; }
    private Button DelNote(NoteItem n) => Remove(false, "Remove note", () => NoteAsync("DELETE", $"/api/objects/{n.Id}"));

    // Ideas: one calm centered column, the capture box and your notes, newest first. Nothing about agents shows here.
    private void RenderBoard() {
        if (_home.Parent == null) { _chatStack.Children.Clear(); _chatStack.Children.Add(_home); }   // kept across redraws, so a note being typed keeps its focus
        _ideaHead.Children.Clear(); _ideaList.Children.Clear();
        var open = _notes.Where(n => n.Status is "open" or "handed").OrderByDescending(n => n.Updated).ToList();
        var fresh = open.Count(n => n.Status == "open");
        var head = new DockPanel { Margin = new(2, 6, 0, 10) };
        if (fresh >= 4) AddDock(head, Dock.Right, Quiet("Organize", OrganizeNotesAsync));
        var title = Row(0, 0, 0, 0); title.Children.Add(Lbl("Idea Space", Fg, 15, true));
        if (fresh > 0) title.Children.Add(Lbl(fresh.ToString(), Faint, 12.5, m: new(8, 1, 0, 0)));
        head.Children.Add(title); _ideaHead.Children.Add(head);
        foreach (var n in open) {
            var tid = n.TaskId;   // backfilled from its request on each state read
            var body = new StackPanel();
            body.Children.Add(new TextBlock { Text = n.Text, FontSize = 14.5, LineHeight = 21, MaxHeight = 84, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis });
            var meta = Row(0, 4, 0, 0); meta.Children.Add(Lbl(Ago(_now, n.Updated), Faint, 11.5));
            if (n.Scope.Length > 0) { var c = Chip(n.Scope.Replace("project:", ""), Muted, HoverBg); c.Margin = new(8, 0, 0, 0); meta.Children.Add(c); }
            if (n.Status == "handed") { var l = Plain(Lbl(tid > 0 ? $"→ Agent #{tid}" : "Handed", Link, 12), () => tid > 0 ? OpenTaskAsync(tid) : Task.CompletedTask, pad: new(6, 1, 6, 1)); l.Margin = new(4, 0, 0, 0); meta.Children.Add(l); }
            body.Children.Add(meta);
            var acts = Row(8, 0, 0, 0); acts.VerticalAlignment = VerticalAlignment.Top; acts.Opacity = 0;   // quiet until hovered (a tap counts)
            acts.Children.Add(Quiet("✓ Done", () => NoteAsync("PATCH", $"/api/objects/{n.Id}", new { status = "done" })));
            if (n.Status != "handed") acts.Children.Add(Quiet("→ Hand to Agent", () => HandNoteAsync(n)));
            acts.Children.Add(DelNote(n));
            var row = new Border { Padding = new(12, 9, 6, 9), CornerRadius = new(12), Background = Brushes.Transparent, Child = DockPair(acts, Dock.Right, body) };
            row.MouseEnter += (_, _) => { acts.Opacity = 1; row.Background = Card; }; row.MouseLeave += (_, _) => { acts.Opacity = 0; row.Background = Brushes.Transparent; };
            _ideaList.Children.Add(row);
        }
    }

    // Agents: + New Agent / + Folder, what needs you (why and what it needs), what is running, and one quiet Digest line.
    private void RenderAgents() {
        int rank(TaskItem t) => t.Status switch { "needs" => 0, "working" => 1, "idle" or "open" or "queued" => 2, "done" => 3, _ => 4 };
        var sessions = BoardTasks.OrderByDescending(t => t.Updated).GroupBy(t => t.SessionKey).Select(g => g.MinBy(rank)!).ToLookup(rank);
        Button taskRow(TaskItem t, string trail) => Plain(DockPair(Lbl(trail, Faint, 11.5, m: new(8, 0, 0, 0)), Dock.Right, Lbl(t.Title, Fg, 13.5)), () => OpenTaskAsync(t.Id), pad: new(10, 7, 10, 7));
        var add = Row(0, 18, 0, 0);
        AddChildren(add, Quiet("+ New Agent", async () => { await OpenHomeAsync(false); _composer.Focus(); }), Quiet("+ Folder", () => AddProjectFolderAsync(true)));
        _pageStack.Children.Add(add);
        if (NeedsCount > 0) {
            _pageStack.Children.Add(Section("Needs You"));
            foreach (var a in _approvals) _pageStack.Children.Add(ApprovalBanner(a));
            foreach (var t in sessions[0]) _pageStack.Children.Add(NeedsCard(t));
        }
        var running = _localThreads.Where(l => l.Running).ToList();
        if (sessions[1].Any() || running.Count > 0) {
            _pageStack.Children.Add(Section("Active Now"));
            foreach (var t in sessions[1]) {
                var info = new StackPanel { Margin = new(8, 0, 0, 0) }; info.Children.Add(Lbl(t.Title, Fg, 13.5, true));
                var badges = Row(0, 4, 0, 0); badges.Children.Add(Chip(t.Badge, Fg, HoverBg));
                if (t.Project.Length > 0) { var p = Chip(t.Project, Muted, HoverBg); p.Margin = new(6, 0, 0, 0); p.MaxWidth = 150; badges.Children.Add(p); }
                info.Children.Add(badges);
                var outcome = new[] { t.Progress, t.LastLog, t.Outcome, t.Quote }.FirstOrDefault(x => x.Length > 0);
                if (outcome != null) info.Children.Add(Lbl(Regex.Replace(outcome, @"\s+", " "), Muted, 12, m: new(0, 4, 0, 0)));
                var spin = Spinner(); spin.VerticalAlignment = VerticalAlignment.Top; spin.Margin = new(0, 3, 0, 0);
                var b = Plain(DockPair(spin, Dock.Left, info), () => OpenTaskAsync(t.Id), pad: new(10, 8, 10, 8), radius: 12);
                b.ToolTip = t.Title; AutomationProperties.SetName(b, t.Title); _pageStack.Children.Add(b);
            }
            foreach (var l in running) _pageStack.Children.Add(Plain(DockPair(Spinner(), Dock.Left, Lbl(l.Title, Fg, 13.5, true, new(8, 0, 0, 0))), () => OpenLocal(l), pad: new(10, 8, 10, 8), radius: 12));
        }
        if (_pageStack.Children.Count == 1) _pageStack.Children.Add(Lbl("No agents running. Hand any idea to one when you want help.", Faint, 12.5, m: new(10, 14, 0, 0)));
        // Everything that no longer needs you folds into one line: Paused (one-click Done), Finished, and checked-off notes.
        var paused = sessions[2].ToList(); var finished = sessions[3].ToList(); var checkedOff = _notes.Where(n => n.Status == "done").OrderByDescending(n => n.Updated).ToList();
        if (paused.Count + finished.Count + checkedOff.Count == 0) return;
        var line = Row(0, 0, 0, 0); AddChildren(line, Lbl($"{paused.Count} paused · {finished.Count} finished", Faint, 12.5), Lbl(_digestOpen ? "Digest ▴" : "Digest ▾", Muted, 12.5, true, new(10, 0, 0, 0)));
        var toggle = Plain(line, () => { _digestOpen = !_digestOpen; RenderPage(); return Task.CompletedTask; }, pad: new(8, 5, 8, 5));
        toggle.HorizontalAlignment = HorizontalAlignment.Left; toggle.Margin = new(4, 24, 0, 6); _pageStack.Children.Add(toggle);
        if (!_digestOpen) return;
        var rows = new StackPanel { Margin = new(4) };
        foreach (var t in paused) { var done = Pill("Done", () => SettleTaskAsync(t.Id)); done.Margin = new(6, 0, 4, 0); rows.Children.Add(DockPair(done, Dock.Right, taskRow(t, t.Status + (t.Updated > 0 ? " · " + Ago(_now, t.Updated) : "")))); }
        foreach (var t in finished.Take(12)) rows.Children.Add(taskRow(t, Ago(_now, t.Updated)));
        foreach (var n in checkedOff.Take(12)) rows.Children.Add(DockPair(DelNote(n), Dock.Right, Lbl("✓  " + Regex.Replace(n.Text, @"\s+", " "), Muted, 13, m: new(10, 7, 8, 7))));
        _pageStack.Children.Add(CardBox(rows));
    }

    // Notes are plain Data objects (kind "note"); each change is followed by a fresh state read, so Home redraws at once.
    private async Task<bool> NoteAsync(string method, string path, object? body = null) {
        var ok = await ApiAsync(method, path, body) != null; if (!ok) SetStatus(_lastFailure);
        while (_pollingState) await Task.Delay(50);
        await RefreshStateAsync(); return ok;
    }
    private async Task SaveNoteAsync() {   // only ever saves the thought; never starts an agent
        var text = _ideaIn.Text.Trim(); if (text.Length == 0) return;
        var title = text.Split('\n')[0].Trim(); if (title.Length > 120) title = title[..120];
        _ideaIn.Clear();
        if (!await NoteAsync("POST", "/api/objects", new { kind = "note", scope = _selectedProject.Length > 0 ? "project:" + _selectedProject : "", status = "open", title, data = new { text } }) && _ideaIn.Text.Length == 0) _ideaIn.Text = text;
        _ideaIn.Focus();
    }
    private async Task<long> AskHiveAsync(string text) => Num(await ApiAsync("POST", "/api/requests", new { text, node = "windows", context = new { project = _selectedProject } }, 30), "id");
    private async Task HandNoteAsync(NoteItem n) {
        var rid = await AskHiveAsync(n.Text);
        if (rid <= 0) { SetStatus(_lastFailure); return; }
        await NoteAsync("PATCH", $"/api/objects/{n.Id}", new { status = "handed", data = new { text = n.Text, request_id = rid } });
    }
    private async Task OrganizeNotesAsync() {
        var notes = string.Join("\n", _notes.Where(n => n.Status == "open").Select(n => "- " + Regex.Replace(n.Text, @"\s+", " ")));
        if (await AskHiveAsync("Organize my Idea Space notes: cluster related ideas, surface connections, and save the result as structured Hive objects. Don't delete or edit my notes.\n\n" + notes) <= 0) { SetStatus(_lastFailure); return; }
        SetStatus("Hive is organizing your notes…"); _noteTimer.Start();
    }

    // Who a line speaks for: an outside tool's session is that tool, never Orchestrator; a Direct session's agent is its AI.
    private string Speaker(ChatEntry e) {
        var t = _tasks.FirstOrDefault(x => x.Id == (e.Task > 0 ? e.Task : _selectedChat ?? 0));
        if (t is { External: true }) return t.Source;
        if (e.Who is "hive" or "orchestrator") return "Orchestrator";
        return t is { Mode: "direct", AgentKind: var kind } && _providers.FirstOrDefault(p => p.Id == kind) is { } ai ? ai.Label : "Worker";
    }

    private void RenderChat(bool toEnd = true) {
        _chatStack.MaxWidth = OnBoard ? 720 : _dashboard ? 840 : 760;
        if (OnBoard) { RenderBoard(); return; }
        _chatStack.Children.Clear();
        if (_dashboard && _selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) is { } obj) {
            var hero = new StackPanel { Margin = new(16, 14, 16, 14) };
            var meta = Row(0, 0, 0, 8);
            AddChildren(meta, Chip(obj.Badge, Fg, HoverBg), StatusChip(obj.Status));
            if (obj.Project.Length > 0) { var c = Chip(obj.Project, Muted, HoverBg); c.MaxWidth = 220; c.Margin = new(0, 0, 6, 0); meta.Children.Add(c); }
            if (obj.Receipt.Length > 0) meta.Children.Add(Lbl(obj.Receipt, Faint, 12, m: new(0, 2, 0, 0)));
            hero.Children.Add(meta);
            var latest = new[] { obj.Status == "needs" ? obj.NeedsSummary : "", obj.Outcome, obj.Progress, obj.LastLog }.FirstOrDefault(x => x.Length > 0);
            hero.Children.Add(new TextBlock { Text = obj.Quote.Length > 0 ? obj.Quote : obj.Title, FontSize = 14.5, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, LineHeight = 22, MaxHeight = 110 });
            if (latest != null) hero.Children.Add(new TextBlock { Text = latest, FontSize = 13.5, Foreground = Honey, TextWrapping = TextWrapping.Wrap, MaxHeight = 80, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 8, 0, 0) });
            if (obj.HasView) {
                var openHtml = Pill("Open live HTML dashboard", () => { if (LoadNodeConf() is { } c) OpenUrl($"{c.BaseUrl}/api/tasks/{obj.Id}/view?key={Uri.EscapeDataString(c.Token)}"); return Task.CompletedTask; }, true);
                openHtml.Margin = new(0, 8, 0, 0); hero.Children.Add(openHtml);
            }
            _chatStack.Children.Add(CardBox(hero));
            var sessTasks = BoardTasks.Where(t => t.SessionKey == obj.SessionKey).ToList();
            if (sessTasks.Count > 0) {
                var rows = new StackPanel { Margin = new(4) };
                foreach (var t in sessTasks) {
                    var done = t.Status == "done";
                    var circle = new Border { Width = 16, Height = 16, CornerRadius = new(8), BorderThickness = new(1.5), BorderBrush = done ? Good : Strong };
                    if (done) circle.Child = Glyph(IcoCheck, Good, 10, 2);
                    var check = Plain(circle, () => SettleTaskAsync(t.Id), pad: new(8)); check.IsEnabled = !done;
                    AutomationProperties.SetName(check, done ? $"Task #{t.Id} done" : $"Mark task #{t.Id} done");
                    var info = new StackPanel(); info.Children.Add(Lbl(t.Title, Fg, 14, true));
                    var detail = done && t.Outcome.Length > 0 ? t.Outcome : t.Progress.Length > 0 ? t.Progress : t.Outcome;
                    if (detail.Length > 0 && t.Id != obj.Id) info.Children.Add(Lbl(Regex.Replace(detail.Trim(), @"\s+", " "), Muted, 12.5, m: new(0, 2, 8, 0)));
                    var metaRow = Row(8, 0, 0, 0); AddChildren(metaRow, Lbl($"#{t.Id}", Faint, 12, m: new(0, 0, 8, 0)), StatusChip(t.Status));
                    var open = Plain(DockPair(metaRow, Dock.Right, info), () => OpenTaskAsync(t.Id), () => t.Id == obj.Id);
                    AutomationProperties.SetName(open, t.Title); rows.Children.Add(DockPair(check, Dock.Left, open));
                }
                AddChildren(_chatStack, Section("Session tasks", sessTasks.Count), CardBox(rows));
            }
            var updates = _log.AsEnumerable().Reverse().Where(e => e.Who is "progress" or "agent" or "needs you" or "done")
                .Select(e => Summary(e.Text)).Where(x => x.Length > 0 && x != latest && x != obj.Quote).Distinct().Take(5);
            _chatStack.Children.Add(DockPair(Plain(Lbl("View full activity", Muted, 12.5), ShowActivity), Dock.Right, Section("Recent updates")));
            var list = new StackPanel();
            foreach (var text in updates) list.Children.Add(new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 60, Margin = new(16, 8, 16, 8) });
            if (list.Children.Count > 0) _chatStack.Children.Add(CardBox(list));
            return;
        }
        for (int i = 0; i < _log.Count; i++) {
            if (_log[i].Who != "tool") { _chatStack.Children.Add(Message(_log[i])); continue; }
            int start = i; while (i + 1 < _log.Count && _log[i + 1].Who == "tool") i++;
            _chatStack.Children.Add(Steps(start, _log.GetRange(start, i - start + 1)));
        }
        _wasWaiting = Waiting;
        if (_wasWaiting) { var sp = Spinner(); sp.HorizontalAlignment = HorizontalAlignment.Left; sp.Margin = new(0, 2, 0, 16); _chatStack.Children.Add(sp); }
        else if (_log.Count == 0 && _direct) _chatStack.Children.Add(new TextBlock { Text = "Straight to one agent, no Orchestrator", Foreground = Faint, FontSize = 13, HorizontalAlignment = HorizontalAlignment.Center, Margin = new(0, 48, 0, 0) });
        else if (_log.Count == 0 && _selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) is { } cur) {
            var st = Lbl(cur.Status == "open" ? "Waiting to start…" : char.ToUpperInvariant(cur.Status[0]) + cur.Status[1..], Faint, 13);
            st.HorizontalAlignment = HorizontalAlignment.Center; st.Margin = new(0, 48, 0, 0);
            _chatStack.Children.Add(st);
        }
        if (toEnd) _chatScroll.ScrollToEnd();
    }

    private FrameworkElement Message(ChatEntry e) {
        if (e.Who is "session input" or "model input") {
            var input = ReadBox(Muted, double.NaN); input.Text = e.Text;
            return new Expander { Header = e.Who == "session input" ? "Worker instructions · Orchestrator" : "Worker turn input", Content = input, Margin = new(0, 0, 0, 16), Cursor = Cursors.Hand };
        }
        if (_selectedChat == null && e.Task > 0 && e.Text.StartsWith("New task #"))
            return Pill($"Open worker #{e.Task} · {e.Tag}", () => OpenTaskAsync(e.Task));
        if (e.Who.StartsWith("owner", StringComparison.OrdinalIgnoreCase))
            return new Border { Background = HoverBg, CornerRadius = new(18), Padding = new(14, 9, 14, 9), Margin = new(0, 0, 0, 18), MaxWidth = 560, HorizontalAlignment = HorizontalAlignment.Right, Child = Prose(e.Text, 0) };
        var s = new StackPanel { Margin = new(0, 0, 0, 12) };
        s.Children.Add(Lbl(Speaker(e), Muted, 12));
        if (e.Task > 0) { var open = Plain(Lbl(e.Tag, e.Who == "done" ? Good : Muted, 13, true), () => OpenTaskAsync(e.Task), pad: new(0, 0, 0, 5)); open.HorizontalAlignment = HorizontalAlignment.Left; open.Background = Brushes.Transparent; s.Children.Add(open); }
        else if (e.Who == "done") s.Children.Add(Lbl("Done", Good, 13, true, new(0, 0, 0, 5)));
        else if (e.Who == "needs you") s.Children.Add(Lbl("Needs you", Alert, 13, true, new(0, 0, 0, 5)));
        foreach (var (code, text) in Blocks(e.Text)) {
            if (!code) { s.Children.Add(Prose(text, 6)); continue; }
            var view = new TextBox { Text = text, IsReadOnly = true, BorderThickness = new(0), Background = Brushes.Transparent, Foreground = Muted, FontFamily = Mono, FontSize = 12.5, HorizontalScrollBarVisibility = ScrollBarVisibility.Hidden, VerticalScrollBarVisibility = ScrollBarVisibility.Disabled };
            view.PreviewMouseWheel += (src, a) => { a.Handled = true; _chatScroll.RaiseEvent(new MouseWheelEventArgs(a.MouseDevice, a.Timestamp, a.Delta) { RoutedEvent = UIElement.MouseWheelEvent, Source = src }); };
            s.Children.Add(new Border { Background = Card, CornerRadius = new(10), Padding = new(12), Margin = new(0, 2, 0, 8), Child = view });
        }
        return s;
    }

    // Tool calls fold away, and expand to show arguments and output.
    private FrameworkElement Steps(int key, List<ChatEntry> items) {
        var single = items.Count == 1;
        var canOpen = !single || items[0].Detail.Length > 0;
        var open = canOpen && _openSteps.Contains(key);
        var s = new StackPanel { Margin = new(0, 0, 0, 12) };
        if (canOpen) {
            var head = Row(0, 0, 0, 0); var arrow = Glyph(open ? IcoDown : IcoRight, Faint, 11); arrow.Margin = new(5, 1, 0, 0);
            var title = Lbl(single ? items[0].Text : $"{items.Count} steps", Faint, single ? 12 : 12.5);
            if (single) title.FontFamily = Mono;
            AddChildren(head, title, arrow);
            var toggle = Plain(head, () => { if (!_openSteps.Add(key)) _openSteps.Remove(key); RenderChat(false); return Task.CompletedTask; }, pad: new(0, 2, 6, 2));
            toggle.HorizontalAlignment = HorizontalAlignment.Left; s.Children.Add(toggle);
        } else {
            s.Children.Add(new TextBlock { Text = items[0].Text, FontFamily = Mono, FontSize = 12, Foreground = Faint, TextTrimming = TextTrimming.CharacterEllipsis });
        }
        if (open) foreach (var it in items) {
            if (!single) s.Children.Add(new TextBlock { Text = it.Text, FontFamily = Mono, FontSize = 12, Foreground = Muted, TextWrapping = TextWrapping.Wrap, Margin = new(8, 5, 0, 2) });
            if (it.Detail.Length > 0) {
                var box = ReadBox(Faint, double.NaN); box.Text = it.Detail; box.FontSize = 11.5;
                s.Children.Add(new Border { Background = Card, CornerRadius = new(8), Padding = new(8), Margin = new(8, 2, 0, 6), Child = box });
            }
        }
        return s;
    }

    private static IEnumerable<(bool Code, string Text)> Blocks(string text) {
        var parts = text.Split("```");
        for (int i = 0; i < parts.Length; i++) {
            var p = parts[i];
            if (i % 2 == 1) { var nl = p.IndexOf('\n'); if (nl >= 0 && !p[..nl].Contains(' ')) p = p[(nl + 1)..]; p = p.Trim('\n', '\r'); if (p.Length > 0) yield return (true, p); }
            else { p = Regex.Replace(Regex.Replace(p.Trim(), @"(?m)^(\s*)[-*] ", "$1• "), @"(?m)^#{1,6} +(.+)$", "**$1**"); if (p.Length > 0) yield return (false, p); }
        }
    }

    // Plain reading text with the little markdown agents actually write: bold, code, links. Right-click copies it.
    private TextBlock Prose(string text, double below) {
        var t = new TextBlock { TextWrapping = TextWrapping.Wrap, FontSize = 14.5, LineHeight = 22, Margin = new(0, 0, 0, below) };
        int at = 0;
        foreach (Match m in Md.Matches(text)) {
            if (m.Index > at) t.Inlines.Add(new Run(text[at..m.Index]));
            at = m.Index + m.Length;
            if (m.Groups[1].Success) t.Inlines.Add(new Run(m.Groups[1].Value) { FontWeight = FontWeights.SemiBold });
            else if (m.Groups[2].Success) t.Inlines.Add(new Run(m.Groups[2].Value) { FontFamily = Mono, FontSize = 13, Background = Card });
            else {
                var url = m.Groups[4].Success ? m.Groups[4].Value : m.Groups[5].Value.TrimEnd('.', ',', ';', ':', '!', '?');
                if (!m.Groups[4].Success) at = m.Index + url.Length;
                var link = new Hyperlink(new Run(m.Groups[3].Success ? m.Groups[3].Value : url)) { Foreground = Link, Cursor = Cursors.Hand };
                link.Click += (_, _) => OpenUrl(url); t.Inlines.Add(link);
            }
        }
        if (at < text.Length) t.Inlines.Add(new Run(text[at..]));
        t.MouseRightButtonUp += (_, _) => { try { Clipboard.SetText(text); SetStatus("Copied"); } catch { } };
        return t;
    }

    private void RenderPage() {
        _pageStack.Children.Clear();
        if (_page == "agents") RenderAgents();
        else if (_page == "rules") {
            var agentRules = _rules.Where(x => !x.IsExtension).ToList();
            var siteTweaks = _rules.Where(x => x.IsExtension).ToList();
            _ruleAdd.Visibility = _rulesTab == 0 ? Visibility.Visible : Visibility.Collapsed;
            var tabs = Row(0, 10, 0, 4);
            Button tabBtn(string title, int count, int idx) {
                var active = _rulesTab == idx;
                var b = Plain(Lbl(count > 0 ? $"{title} ({count})" : title, active ? Fg : Muted, 13, active), () => { _rulesTab = idx; _confirmRule = 0; RenderPage(); return Task.CompletedTask; }, () => active, new(12, 6, 12, 6), 14);
                b.Margin = new(0, 0, 6, 0); return b;
            }
            AddChildren(tabs, tabBtn("Agent rules", agentRules.Count, 0), tabBtn("Meta-extension", siteTweaks.Count, 1));
            _pageStack.Children.Add(tabs);
            var activeList = _rulesTab == 0 ? agentRules : siteTweaks;
            if (activeList.Count == 0) _pageStack.Children.Add(Lbl(_rulesTab == 0 ? "No agent rules yet." : "No browser Meta-extensions yet.", Faint, 13.5, m: new(2, 16, 0, 0)));
            foreach (var g in activeList.GroupBy(x => x.Scope).OrderBy(x => x.Key, StringComparer.Ordinal)) {
                _pageStack.Children.Add(Section(ScopeName(g.Key)));
                var rows = new StackPanel();
                foreach (var r in g) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    var sure = _confirmRule == r.Id;
                    var del = Remove(sure, "Remove rule", async () => { if (sure) { _confirmRule = 0; await ApiAsync("DELETE", $"/api/rules/{r.Id}"); await RefreshStateAsync(); } else { _confirmRule = r.Id; RenderPage(); } });
                    var id = Lbl($"R{r.Id}", Faint, 11.5, m: new(10, 3, 4, 0)); id.VerticalAlignment = VerticalAlignment.Top;
                    var row = new DockPanel { Margin = new(14, 11, 8, 11) }; AddDock(row, Dock.Right, del); AddDock(row, Dock.Right, id);
                    var body = new StackPanel(); body.Children.Add(new TextBlock { Text = r.Text, FontSize = 14, TextWrapping = TextWrapping.Wrap, LineHeight = 21 });
                    if (r.CheckCmd.Length > 0) {   // an executable rule: its check command proves it was followed
                        var exe = Chip("Executable", Good, GoodBg); exe.Margin = new(10, 2, 0, 0); exe.VerticalAlignment = VerticalAlignment.Top; AddDock(row, Dock.Right, exe);
                        body.Children.Add(new TextBlock { Text = r.CheckCmd, FontFamily = Mono, FontSize = 11.5, Foreground = Faint, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 4, 0, 0) });
                    }
                    if (r.WhenJson.Length > 0) {
                        var tr = Chip("Triggered", Muted, HoverBg); tr.Margin = new(6, 2, 0, 0); tr.VerticalAlignment = VerticalAlignment.Top; AddDock(row, Dock.Right, tr);
                    }
                    row.Children.Add(body); rows.Children.Add(row);
                }
                _pageStack.Children.Add(CardBox(rows));
            }
        } else if (_page == "knowledge") {
            var baseSecs = new[] { "Facts", "Contacts", "Playbooks" }.Where(n => _facts.Any(x => x.Section == n)).ToList();
            var pills = new List<(string Key, string Label)> { ("all", "All") };
            foreach (var n in baseSecs) pills.Add((n.ToLowerInvariant(), n));
            foreach (var k in _objectKinds) pills.Add(($"obj:{k.Kind}", $"{k.Kind.Replace('_', ' ')} ({k.Count})"));
            if (pills.Count > 1) {
                var bar = new WrapPanel { Margin = new(0, 10, 0, 0) };
                foreach (var (k, lbl) in pills) {
                    var on = _dataTab == k;
                    var b = Plain(Lbl(lbl, on ? Fg : Muted, 13, on), () => { _dataTab = k; RenderPage(); return Task.CompletedTask; }, () => on, new(12, 6, 12, 6), 14);
                    b.Margin = new(0, 0, 6, 6); bar.Children.Add(b);
                }
                _pageStack.Children.Add(bar);
            }
            foreach (var name in new[] { "Facts", "Contacts", "Playbooks" }) {
                if (_dataTab != "all" && _dataTab != name.ToLowerInvariant()) continue;
                var facts = _facts.Where(x => x.Section == name).ToList(); if (facts.Count == 0) continue;
                _pageStack.Children.Add(Section(name));
                var rows = new StackPanel();
                foreach (var f in facts) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    var key = new TextBlock { Text = f.Key, Width = 170, FontSize = 14, FontWeight = FontWeights.Medium, TextWrapping = TextWrapping.Wrap, Margin = new(0, 0, 14, 0) };
                    rows.Children.Add(new DockPanel { Margin = new(14, 11, 14, 11), Children = { Docked(key, Dock.Left), new TextBlock { Text = f.Value, FontSize = 14, Foreground = Muted, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, LineHeight = 21, MaxHeight = 126 } } });
                }
                _pageStack.Children.Add(CardBox(rows));
            }
            foreach (var kc in _objectKinds) {
                if (_dataTab != "all" && _dataTab != $"obj:{kc.Kind}") continue;
                var list = _objects.Where(o => o.Kind == kc.Kind).ToList(); if (list.Count == 0) continue;
                _pageStack.Children.Add(Section(kc.Kind.Replace('_', ' '), kc.Count));
                var rows = new StackPanel();
                foreach (var o in list) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    var sure = _confirmObj == o.Id;
                    var acts = Row(0, 0, 0, 0);
                    if (o.HasView) acts.Children.Add(Pill("Open view", () => { if (LoadNodeConf() is { } c) OpenUrl($"{c.BaseUrl}/api/objects/{o.Id}/view?key={Uri.EscapeDataString(c.Token)}"); return Task.CompletedTask; }));
                    var del = Remove(sure, "Delete object", async () => { if (sure) { _confirmObj = 0; await ApiAsync("DELETE", $"/api/objects/{o.Id}"); await RefreshStateAsync(); } else { _confirmObj = o.Id; RenderPage(); } });
                    del.Margin = new(8, 0, 0, 0); acts.Children.Add(del);
                    rows.Children.Add(Listing(o.Title.Length > 0 ? o.Title : $"#{o.Id}", o.Summary, acts));
                }
                _pageStack.Children.Add(CardBox(rows));
            }
        } else if (_page == "apps") {
            _pageStack.Children.Add(Section("Installed apps & add-ons"));
            _pageStack.Children.Add(new TextBlock { Text = "Agents automatically discover and install add-ons when a request needs them.", Foreground = Faint, FontSize = 12.5, Margin = new(4, 0, 4, 8) });
            var rows = new StackPanel();
            foreach (var a in _apps) {
                if (rows.Children.Count > 0) rows.Children.Add(Hair());
                var sure = _confirmApp == a.Slug;
                var acts = Row(0, 0, 0, 0);
                acts.Children.Add(Pill("Open", () => { if (LoadNodeConf() is { } c) OpenUrl($"{c.BaseUrl}/app/{a.Slug}?key={Uri.EscapeDataString(c.Token)}"); return Task.CompletedTask; }, true));
                var del = Remove(sure, "Remove app", async () => { if (sure) { _confirmApp = ""; await ApiAsync("DELETE", $"/api/apps/{a.Slug}"); await RefreshStateAsync(); } else { _confirmApp = a.Slug; RenderPage(); } });
                del.Margin = new(8, 0, 0, 0); del.VerticalAlignment = VerticalAlignment.Center; acts.Children.Add(del);
                rows.Children.Add(Listing(a.Title.Length > 0 ? a.Title : a.Slug, a.Description, acts));
            }
            if (_apps.Count == 0) rows.Children.Add(Lbl("No apps or add-ons yet. Ask Hive to build an app or enable a capability.", Faint, 13.5, m: new(14, 14, 14, 14)));
            _pageStack.Children.Add(CardBox(rows));
        } else if (_page == "devices") {
            if (_pairTicket.Length == 0) _ = LoadPairTicketAsync(false);
            _pageStack.Children.Add(Section("Connect another device"));
            var copyBtn = Pill("Copy link", () => { if (_pairTicket.Length > 0) { Clipboard.SetText(_pairTicket); SetStatus("Copied pairing link to clipboard."); } return Task.CompletedTask; }, primary: true);
            copyBtn.IsEnabled = _pairTicket.Length > 0;
            var newBtn = Pill("New code", () => LoadPairTicketAsync(true)); newBtn.Margin = new(8, 0, 0, 0);
            var pairBtns = Row(0, 0, 0, 0); pairBtns.Children.Add(copyBtn); pairBtns.Children.Add(newBtn);
            var pairText = new StackPanel { Margin = new(0, 10, 12, 10) };
            AddChildren(pairText, Lbl("Peer-to-peer pairing link", Fg, 14, true), Lbl(_pairTicket.Length > 0 ? _pairTicket : "Starting P2P endpoint…", Faint, 11.5, m: new(0, 2, 0, 0)));
            var ext = Listing("Browser extension", "Hive-Browser.zip for Chrome, Edge or Brave: unzip it, then Load unpacked.", Pill("Download", () => { OpenUrl(ExtensionUrl); return Task.CompletedTask; }));
            var pairCard = new StackPanel(); AddChildren(pairCard, new DockPanel { Margin = new(14, 2, 14, 2), Children = { Docked(pairBtns, Dock.Right), pairText } }, Hair(), ext);
            _pageStack.Children.Add(CardBox(pairCard));
            _pageStack.Children.Add(new TextBlock { Text = "Tip: an old laptop left plugged in with Hive running keeps your agents working 24/7.", Foreground = Faint, FontSize = 12.5, TextWrapping = TextWrapping.Wrap, Margin = new(10, 8, 10, 0) });
            _pageStack.Children.Add(Section("Hive Server"));
            var reinstallBtn = Pill(_reinstalling ? "Reinstalling…" : "Reinstall", ReinstallServerAsync);
            reinstallBtn.IsEnabled = !_reinstalling;
            var srvText = new StackPanel { Margin = new(0, 10, 12, 10) };
            AddChildren(srvText, Lbl("Rebuild & restart server", Fg, 14, true), Lbl("Pull latest main (when clean), run workspace tests, rebuild, and restart.", Faint, 12, m: new(0, 2, 0, 0)));
            var srv = new StackPanel(); srv.Children.Add(new DockPanel { Margin = new(14, 2, 14, 2), Children = { Docked(reinstallBtn, Dock.Right), srvText } });
            if (_buildChanges.Count > 0) {
                var notes = new StackPanel { Margin = new(14, 10, 14, 12) }; notes.Children.Add(Lbl(_buildNote, Faint, 11.5, true, new(0, 0, 0, 4)));
                foreach (var c in _buildChanges) notes.Children.Add(new TextBlock { Text = "•  " + c, Foreground = Muted, FontSize = 13, LineHeight = 19, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 0) });
                AddChildren(srv, Hair(), notes);
            }
            _pageStack.Children.Add(CardBox(srv));
            if (_harnesses.Count > 0) {
                var connect = Pill("Connect all", ConnectAllHarnessesAsync, true); connect.Margin = new(0, 8, 0, 0);
                _pageStack.Children.Add(DockPair(connect, Dock.Right, Section("Connected coding harnesses")));
                var rows = new StackPanel();
                foreach (var h in _harnesses) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    var state = Row(0, 0, 0, 0);
                    if (!h.Installed) state.Children.Add(Lbl("Not installed", Faint, 12.5));
                    if (h.Mcp) state.Children.Add(Chip("MCP", Good, GoodBg));
                    if (h.Hooks) { var k = Chip("Hooks", Good, GoodBg); k.Margin = new(6, 0, 0, 0); state.Children.Add(k); }
                    rows.Children.Add(new DockPanel { Height = 48, Margin = new(14, 0, 14, 0), Children = { Docked(state, Dock.Right), Lbl(h.Name, h.Installed ? Fg : Faint, 14) } });
                }
                _pageStack.Children.Add(CardBox(rows));
            }
            if (_nodes.Count > 0) {
                _pageStack.Children.Add(Section("Connected devices"));
                var rows = new StackPanel();
                foreach (var n in _nodes) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    FrameworkElement state = _now - n.Seen < 90_000 ? (FrameworkElement)Chip("Connected", Good, GoodBg) : Lbl(Ago(_now, n.Seen), Faint, 12.5);
                    rows.Children.Add(new DockPanel { Height = 48, Margin = new(14, 0, 14, 0), Children = { Docked(state, Dock.Right), Lbl(n.Name.Length == 0 ? n.Kind : n.Name, Fg, 14) } });
                }
                _pageStack.Children.Add(CardBox(rows));
            }
        } else if (_page == "accounts") {
            _pageStack.Children.Add(Section("On Hive Server"));
            var rows = new StackPanel();
            foreach (var p in _providers) {
                if (rows.Children.Count > 0) rows.Children.Add(Hair());
                var box = new StackPanel { Margin = new(14, 12, 14, 12) };
                var right = Row(0, 0, 0, 0);
                if (p.SignedIn) {
                    if (p.IsDefault) right.Children.Add(Chip("Default", Honey, HoneyBg)); else right.Children.Add(Pill("Set default", () => SetDefaultProviderAsync(p.Id)));
                    var ok = Chip("Signed in", Good, GoodBg); ok.Margin = new(8, 0, 0, 0); right.Children.Add(ok);
                } else if (p.Installed && p.Detail != "Checking…") right.Children.Add(Pill(p.Pending ? "Retry" : "Sign in", () => LoginProviderAsync(p.Id), true));
                var names = new StackPanel(); AddChildren(names, Lbl(p.Label, Fg, 14, true), Lbl(p.Detail, Faint, 12, m: new(0, 2, 0, 0)));
                box.Children.Add(DockPair(right, Dock.Right, names));
                if (p.Pending) {
                    var more = Row(0, 10, 0, 0);
                    if (p.LoginUrl.Length > 0) more.Children.Add(Pill("Open sign-in page", () => { OpenUrl(p.LoginUrl); return Task.CompletedTask; }));
                    if (p.LoginCode.Length > 0) more.Children.Add(new TextBox { Text = $"Code: {p.LoginCode}", IsReadOnly = true, Background = Brushes.Transparent, BorderThickness = new(0), Foreground = Honey, FontFamily = Mono, FontSize = 13, Margin = new(10, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center });
                    if (more.Children.Count > 0) box.Children.Add(more);
                    if (p.NeedsCode) {
                        var code = Edit(13.5); code.Text = _authCodes.GetValueOrDefault(p.Id, ""); code.TextChanged += (_, _) => _authCodes[p.Id] = code.Text;
                        code.KeyDown += async (_, a) => { if (a.Key == Key.Enter) await SubmitAccountCodeAsync(p.Id, code.Text); };
                        var submit = Pill("Submit", () => SubmitAccountCodeAsync(p.Id, code.Text), true); submit.Margin = new(8, 0, 0, 0);
                        var line = DockPair(submit, Dock.Right, Field(code, "Paste sign-in code or callback URL…")); line.Margin = new(0, 10, 0, 0); box.Children.Add(line);
                    }
                }
                if (p.LoginError.Length > 0) box.Children.Add(new TextBlock { Text = p.LoginError, Foreground = Alert, FontSize = 12, TextWrapping = TextWrapping.Wrap, Margin = new(0, 8, 0, 0) });
                rows.Children.Add(box);
            }
            _pageStack.Children.Add(CardBox(rows));
            var share = CardBox(new DockPanel { Height = 52, Margin = new(14, 0, 14, 0), Children = { Docked(Pill("Connect", ConnectAllHarnessesAsync), Dock.Right), Lbl("Share Hive’s rules and Data with local CLIs", Fg, 14) } });
            share.Margin = new(0, 12, 0, 0); _pageStack.Children.Add(share);
        }
    }

    // One quiet menu for the choices that rarely change: which AI, plan first, how hard to think.
    private Task OpenMenu() {
        var s = new StackPanel { MinWidth = 190 };
        void item(string text, bool on, Action pick) {
            var line = new DockPanel(); var mark = Glyph(IcoCheck, on ? Honey : Brushes.Transparent, 13); mark.Margin = new(0, 0, 8, 0);
            AddDock(line, Dock.Left, mark); line.Children.Add(Lbl(text, Fg, 13));
            var b = Plain(line, () => { pick(); _menu.IsOpen = false; UpdateOptions(); return Task.CompletedTask; }, pad: new(10, 6, 14, 6)); AutomationProperties.SetName(b, text); s.Children.Add(b);
        }
        void gap() => s.Children.Add(new Border { Height = 1, Background = Line, Margin = new(4, 5, 4, 5) });
        if (_selectedChat is not < 0) {
            s.Children.Add(Lbl("AI", Faint, 11.5, true, new(10, 6, 10, 3)));
            var ready = _providers.Where(x => x.SignedIn).ToList();
            foreach (var p in ready.Count > 0 ? ready : _providers) item(p.Label, p.Id == _provider, () => _provider = p.Id);
            gap();
        }
        item("Plan first", _mode == "plan", () => _mode = _mode == "plan" ? "build" : "plan");
        gap();
        s.Children.Add(Lbl("Effort", Faint, 11.5, true, new(10, 4, 10, 3)));
        foreach (var (id, label) in new[] { ("fast", "Fast"), ("default", "Default"), ("deep", "Deep") }) item(label, _effort == id, () => _effort = id);
        if (InFolder && (_selectedFile ?? _selectedChange) is { Length: > 0 } file) { gap(); item($"Mention {Path.GetFileName(file)}", false, () => _composer.Text += (_composer.Text.Length == 0 ? "" : " ") + $"@{file} "); }
        _menu.Child = new Border { Background = Card, BorderBrush = Strong, BorderThickness = new(1), CornerRadius = new(12), Padding = new(6), Child = s };
        _menu.PlacementTarget = _optionsBtn; _menu.IsOpen = true;
        return Task.CompletedTask;
    }

    private void UpdateOptions() {
        var parts = new List<string>();
        if (_providers.FirstOrDefault(x => x.Id == _provider) is { } ai) parts.Add(ai.Label);
        if (_mode == "plan") parts.Add("Plan");
        if (_effort != "default") parts.Add(char.ToUpperInvariant(_effort[0]) + _effort[1..]);
        _optSummary.Text = string.Join(" · ", parts);
    }

    private void UpdateSend() {
        var blank = string.IsNullOrWhiteSpace(_composer.Text) && _attachments.Count == 0;
        _send.Background = blank ? Sel : Honey; _send.Content = Glyph(IcoUp, blank ? Faint : HoneyInk, 14, 2); _send.IsEnabled = !blank && !_sending;
    }

    // A note in the top bar. Finished notes clear themselves; one still in progress (ending in …) stays until it is replaced.
    private void SetStatus(string note) { _statusNote = note; _note.Text = note; _note.Visibility = note.Length > 0 ? Visibility.Visible : Visibility.Collapsed; _noteTimer.Stop(); if (note.Length > 0 && !note.EndsWith('…')) _noteTimer.Start(); }

    private static string? FindCli(string name) {
        var dirs = (Environment.GetEnvironmentVariable("PATH") ?? "").Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries)
            .Concat([Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "npm"), Path.Combine(HomeDir, ".local", "bin"), Path.Combine(HomeDir, ".claude", "local")]);
        string[] exts = [".exe", ".cmd", ".bat", ""];
        return dirs.SelectMany(d => exts.Select(e => Path.Combine(d, name + e))).FirstOrDefault(File.Exists);
    }

    private static ProcessStartInfo MakeCliStartInfo(string exe, List<string> args, string cwd) {
        var script = exe.EndsWith(".cmd", StringComparison.OrdinalIgnoreCase) || exe.EndsWith(".bat", StringComparison.OrdinalIgnoreCase);
        var psi = new ProcessStartInfo { FileName = script ? "cmd.exe" : exe, WorkingDirectory = cwd, UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true };
        if (script) { psi.ArgumentList.Add("/c"); psi.ArgumentList.Add(exe); }
        foreach (var a in args) psi.ArgumentList.Add(a);
        return psi;
    }

    private static (bool Ok, string Out) RunGitCmd(string args, string cwd) => RunSync("git", [], cwd, args);
    private static (bool Ok, string Out) RunSync(string exe, List<string> args, string cwd, string? raw = null) {
        try {
            var psi = raw != null ? new ProcessStartInfo(exe, raw) { WorkingDirectory = cwd, UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true } : MakeCliStartInfo(exe, args, cwd);
            using var p = Process.Start(psi); if (p == null) return (false, "Failed to start process.");
            p.StandardInput.Close(); var o = p.StandardOutput.ReadToEndAsync(); var e = p.StandardError.ReadToEndAsync();
            p.WaitForExit(); return (p.ExitCode == 0, o.Result + e.Result);
        } catch (Exception ex) { return (false, ex.Message); }
    }

    private static void OpenUrl(string url) {
        if (!url.StartsWith("http://", StringComparison.OrdinalIgnoreCase) && !url.StartsWith("https://", StringComparison.OrdinalIgnoreCase)) return;
        try { Process.Start(new ProcessStartInfo(url) { UseShellExecute = true }); } catch { }
    }

    private static string Ago(long now, long at) { var m = (now - at) / 60_000; return at <= 0 ? "" : m < 1 ? "now" : m < 60 ? $"{m}m" : m < 1440 ? $"{m / 60}h" : $"{m / 1440}d"; }
    // A rule's exact scope: Global, a folder's full path (C:\… or /Users/…), or the scope as stored (project:…, site:…, app:…, node:…).
    private static string ScopeName(string scope) => scope.Length == 0 ? "Global" : scope.StartsWith("folder:", StringComparison.Ordinal) ? scope[7..] : scope;

    // The few pieces every screen is built from.
    private static FontFamily LoadSans() {
        try { return new FontFamily(new Uri("pack://application:,,,/"), "./fonts/#Inter, Segoe UI Variable Text, Segoe UI"); } catch { return new FontFamily("Segoe UI Variable Text, Segoe UI"); }
    }
    private static void DarkTitle(Window w) {
        var h = new WindowInteropHelper(w).Handle; int on = 1, ink = 0x000F1114;   // title bar in the window's own ink (colour is 0x00BBGGRR)
        _ = DwmSetWindowAttribute(h, 20, ref on, sizeof(int)); _ = DwmSetWindowAttribute(h, 35, ref ink, sizeof(int));
    }
    private static SolidColorBrush Hex(string h) => (SolidColorBrush)new BrushConverter().ConvertFrom(h)!;
    private static Geometry Geo(string data) { try { return Geometry.Parse(data); } catch { return Geometry.Empty; } }
    private static Viewbox Glyph(string data, Brush stroke, double size = 16, double weight = 1.5) => new() {
        Width = size, Height = size, VerticalAlignment = VerticalAlignment.Center,
        Child = new Canvas { Width = 16, Height = 16, Children = { new System.Windows.Shapes.Path { Data = Geo(data), Stroke = stroke, StrokeThickness = weight, StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round, StrokeLineJoin = PenLineJoin.Round } } }
    };
    private static FrameworkElement Spinner() {
        var turn = new RotateTransform();
        turn.BeginAnimation(RotateTransform.AngleProperty, new DoubleAnimation(0, 360, TimeSpan.FromSeconds(0.9)) { RepeatBehavior = RepeatBehavior.Forever });
        return new System.Windows.Shapes.Path { Data = Geo("M6.5,1 A5.5,5.5 0 1 1 1,6.5"), Stroke = Honey, StrokeThickness = 1.6, StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round, Width = 13, Height = 13, RenderTransformOrigin = new(0.5, 0.5), RenderTransform = turn, VerticalAlignment = VerticalAlignment.Center };
    }
    private static TextBlock Lbl(string t, Brush fg, double sz, bool bold = false, Thickness? m = null) => new() { Text = t, Foreground = fg, FontSize = sz, FontWeight = bold ? FontWeights.SemiBold : FontWeights.Normal, VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis, Margin = m ?? default };
    private static StackPanel Row(double l, double t, double r, double b) => new() { Orientation = Orientation.Horizontal, Margin = new(l, t, r, b) };
    private static Border Hair() => new() { Height = 1, Background = Line };
    private static Border CardBox(UIElement child) => new() { Background = Card, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(14), Child = child };
    private static Border Chip(string text, Brush fg, Brush bg) => new() { Background = bg, CornerRadius = new(9), Padding = new(8, 2, 8, 2), VerticalAlignment = VerticalAlignment.Center, Child = Lbl(text, fg, 11.5, true) };
    private static StackPanel Section(string text, int count = 0) {
        var row = Row(10, 16, 10, 6); row.Children.Add(Lbl(text, Faint, 11.5, true));
        if (count > 0) row.Children.Add(Badge(count));
        return row;
    }
    private static Border Badge(int count) => new() { Background = Honey, CornerRadius = new(8), Padding = new(6, 0, 6, 0), Margin = new(7, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center, Child = Lbl(count.ToString(), HoneyInk, 11, true) };
    // A strip across the top: what happened, up to two lines of detail, and the buttons that deal with it.
    private static Border Banner(Brush bg, Brush line, string title, string detail, params Button[] acts) {
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center }; text.Children.Add(Lbl(title, Fg, 13.5, true));
        if (detail.Length > 0) text.Children.Add(new TextBlock { Text = detail, Foreground = Muted, FontSize = 12.5, LineHeight = 18, LineStackingStrategy = LineStackingStrategy.BlockLineHeight, MaxHeight = 36, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 2, 0, 0) });
        var row = Row(12, 0, 0, 0); row.VerticalAlignment = VerticalAlignment.Center;
        foreach (var b in acts) { if (row.Children.Count > 0) b.Margin = new(8, 0, 0, 0); row.Children.Add(b); }
        return new Border { Background = bg, BorderBrush = line, BorderThickness = new(1), CornerRadius = new(16), Padding = new(14, 10, 10, 10), Margin = new(0, 0, 0, 8), Child = DockPair(row, Dock.Right, text) };
    }
    // A titled row with a short description and its action on the right (apps, add-ons, the browser extension).
    private static DockPanel Listing(string title, string description, UIElement action) {
        var names = new StackPanel { Margin = new(0, 10, 12, 10) }; names.Children.Add(Lbl(title, Fg, 14, true));
        if (description.Length > 0) names.Children.Add(new TextBlock { Text = description, Foreground = Faint, FontSize = 12, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 34, Margin = new(0, 2, 0, 0) });
        return new DockPanel { Margin = new(14, 2, 14, 2), Children = { Docked(action, Dock.Right), names } };
    }
    private static ScrollViewer Scroller() => new() { VerticalScrollBarVisibility = ScrollBarVisibility.Hidden, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled, Focusable = false };
    private static DockPanel DockPair(UIElement docked, Dock side, UIElement fill) { var d = new DockPanel(); AddDock(d, side, docked); d.Children.Add(fill); return d; }
    private static UIElement Docked(UIElement el, Dock side) { DockPanel.SetDock(el, side); return el; }
    private static void AddDock(DockPanel d, Dock side, UIElement el) { DockPanel.SetDock(el, side); d.Children.Add(el); }
    private static void AddChildren(Panel p, params UIElement[] els) { foreach (var e in els) p.Children.Add(e); }
    private static void PlaceRows(Grid g, params UIElement[] els) { for (int i = 0; i < els.Length; i++) { Grid.SetRow(els[i], i); g.Children.Add(els[i]); } }

    // Every button shares one bare shape, so nothing falls back to Windows' own grey chrome.
    private static ControlTemplate Tpl(double radius) {
        if (Templates.TryGetValue(radius, out var made)) return made;
        var frame = new FrameworkElementFactory(typeof(Border));
        frame.SetValue(Border.CornerRadiusProperty, new CornerRadius(radius));
        foreach (var (dp, name) in new[] { (Border.BackgroundProperty, "Background"), (Border.BorderBrushProperty, "BorderBrush"), (Border.BorderThicknessProperty, "BorderThickness"), (Border.PaddingProperty, "Padding") })
            frame.SetBinding(dp, new Binding(name) { RelativeSource = RelativeSource.TemplatedParent });
        var content = new FrameworkElementFactory(typeof(ContentPresenter));
        content.SetBinding(FrameworkElement.HorizontalAlignmentProperty, new Binding("HorizontalContentAlignment") { RelativeSource = RelativeSource.TemplatedParent });
        content.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center);
        frame.AppendChild(content);
        return Templates[radius] = new ControlTemplate(typeof(Button)) { VisualTree = frame };
    }
    private static Button Plain(object content, Func<Task> tap, Func<bool>? on = null, Thickness? pad = null, double radius = 8) {
        Brush rest() => on?.Invoke() == true ? Sel : Brushes.Transparent;
        var b = new Button { Content = content, Background = rest(), Foreground = Fg, BorderThickness = new(0), Padding = pad ?? new(10, 7, 10, 7), Cursor = Cursors.Hand, Template = Tpl(radius), HorizontalContentAlignment = HorizontalAlignment.Stretch };
        b.MouseEnter += (_, _) => b.Background = on?.Invoke() == true ? Sel : HoverBg; b.MouseLeave += (_, _) => b.Background = rest();
        b.Click += async (_, _) => await tap();
        return b;
    }
    private static Button Pill(string text, Func<Task> tap, bool primary = false) {
        var b = new Button { Content = text, Background = primary ? Honey : Card, Foreground = primary ? HoneyInk : Fg, BorderBrush = primary ? Honey : Strong, BorderThickness = new(1), Padding = new(13, 0, 13, 0), Height = 30, FontSize = 12.5, FontWeight = primary ? FontWeights.SemiBold : FontWeights.Medium, Cursor = Cursors.Hand, Template = Tpl(15), HorizontalContentAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
        b.MouseEnter += (_, _) => b.Background = primary ? HoneyHi : HoverBg; b.MouseLeave += (_, _) => b.Background = primary ? Honey : Card;
        b.Click += async (_, _) => await tap();
        return b;
    }
    private static Button IconButton(string glyph, string tip, bool on, Func<Task> tap) {
        var b = Plain(Glyph(glyph, on ? Fg : Muted), tap, () => on, new(0));
        b.Width = 30; b.Height = 30; b.Margin = new(6, 0, 0, 0); b.ToolTip = tip; b.HorizontalContentAlignment = HorizontalAlignment.Center; AutomationProperties.SetName(b, tip);
        return b;
    }
    // Removing takes two clicks: ✕, then a red Delete.
    private static Button Remove(bool sure, string name, Func<Task> tap) {
        var b = new Button { Content = sure ? (object)Lbl("Delete", Alert, 12, true) : Glyph(IcoClose, Faint, 12), Background = sure ? AlertBg : Brushes.Transparent, BorderThickness = new(0), Padding = new(7, 3, 7, 3), Cursor = Cursors.Hand, Template = Tpl(10), VerticalAlignment = VerticalAlignment.Top, HorizontalContentAlignment = HorizontalAlignment.Center };
        b.Click += async (_, _) => await tap(); AutomationProperties.SetName(b, sure ? "Delete" : name);
        return b;
    }
    private static Button FileRow(string text, bool on, Func<Task> tap) =>
        Plain(new TextBlock { Text = text, FontFamily = Mono, FontSize = 12, Foreground = on ? Fg : Muted, TextTrimming = TextTrimming.CharacterEllipsis }, tap, () => on, new(10, 4, 10, 4), 6);

    // Text fields carry no frame of their own; the frame is drawn once around them, so focus never adds a second outline.
    private static TextBox Edit(double size, bool multi = false) => new() {
        Background = Brushes.Transparent, Foreground = Fg, CaretBrush = Fg, SelectionBrush = Honey, BorderThickness = new(0), Padding = new(0), FontSize = size, AcceptsReturn = multi,
        TextWrapping = multi ? TextWrapping.Wrap : TextWrapping.NoWrap, VerticalScrollBarVisibility = ScrollBarVisibility.Hidden, HorizontalScrollBarVisibility = multi ? ScrollBarVisibility.Disabled : ScrollBarVisibility.Hidden, FocusVisualStyle = null
    };
    private static Grid Hinted(TextBox box, TextBlock hint, bool center) {
        hint.IsHitTestVisible = false; hint.Margin = new(2, 0, 0, 0); AutomationProperties.SetName(box, hint.Text);
        hint.VerticalAlignment = box.VerticalAlignment = center ? VerticalAlignment.Center : VerticalAlignment.Top;
        void sync() => hint.Visibility = box.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        box.TextChanged += (_, _) => sync(); sync();
        var g = new Grid(); g.Children.Add(hint); g.Children.Add(box); return g;
    }
    private static Border Field(TextBox box, string hint, double height = 36, string? glyph = null) {
        UIElement inside = Hinted(box, Lbl(hint, Faint, box.FontSize), true);
        if (glyph != null) { var g = Glyph(glyph, Faint, 14); g.Margin = new(0, 0, 7, 0); inside = DockPair(g, Dock.Left, inside); }
        return new Border { Background = Bg, BorderBrush = Strong, BorderThickness = new(1), CornerRadius = new(10), Padding = new(11, 0, 11, 0), Height = height, Child = inside };
    }
    private static TextBox ReadBox(Brush fg, double h) => new() { IsReadOnly = true, Background = Brushes.Transparent, Foreground = fg, BorderThickness = new(0), FontFamily = Mono, FontSize = 12, Height = h, VerticalScrollBarVisibility = ScrollBarVisibility.Hidden, HorizontalScrollBarVisibility = ScrollBarVisibility.Hidden, TextWrapping = TextWrapping.Wrap };
}
