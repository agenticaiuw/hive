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

public static class Program {
    [STAThread]
    public static void Main(string[] args) =>
        new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown }.Run(new MainWindow());
}

sealed record ProviderInfo(string Id, string Label, bool Installed, bool SignedIn, bool IsDefault, string Detail,
    string LoginUrl = "", string LoginCode = "", string LoginError = "", bool NeedsCode = false, bool Pending = false);
sealed record ChatEntry(string Who, string Text);
sealed record ProjectItem(string Slug, string Title, string Path);
sealed record TaskItem(int Id, string Title, string Status, string Project);
sealed record RuleItem(int Id, string Text, string Scope);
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

    private static readonly SolidColorBrush Bg = Hex("#14110F"), Panel = Hex("#181512"), Card = Hex("#1C1916"),
        OwnerCard = Hex("#25211D"), Line = Hex("#2D2924"), Fg = Hex("#F6F1E6"), Muted = Hex("#B5ADA2"),
        Honey = Hex("#F0B43A"), Good = Hex("#8FC79A"), Alert = Hex("#F08A6C"), Link = Hex("#E8C58C"), Select = Hex("#2B2212");
    private static readonly FontFamily Mono = new("Cascadia Code, Consolas, Courier New");
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(440) };

    private readonly ComboBox _projectBox = Combo(150), _modeBox = Combo(74), _effortBox = Combo(84), _targetBox = Combo(108), _providerBox = Combo(116);
    private readonly Button _branchBtn = Btn("⎇ —"), _dropBtn = Btn("Drop", true);
    private readonly TextBlock _nodesLbl = Lbl("● Server", Muted, 11.5), _chatHdr = Lbl("", Fg, 13.5, true), _termHdr = Lbl("", Honey, 11, true), _statusLbl = Lbl("", Muted, 11.5);
    private readonly StackPanel _sideTabs = Row(8, 8, 8, 4), _sideList = new() { Margin = new(6, 0, 6, 12) }, _chatStack = new() { Margin = new(14) };
    private readonly Grid _sideAdd = new() { Margin = new(8, 2, 8, 4), Visibility = Visibility.Collapsed }, _changesGrid = new(), _filesGrid = new() { Visibility = Visibility.Collapsed };
    private readonly TextBox _sideIn = Box(), _composer = Box(true), _termIn = Box(), _commitIn = Box();
    private readonly TextBox _termOut = ReadBox(Good, 115, "$ Ready"), _filePreview = ReadBox(Fg, double.NaN, "Click a file above to inspect it.");
    private readonly ScrollViewer _chatScroll = new() { VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
    private readonly Border _termPanel = new() { Background = Hex("#0E0C0A"), BorderBrush = Line, BorderThickness = new(0, 1, 0, 0), Visibility = Visibility.Collapsed };
    private readonly Border _rightPane = new() { Width = 360, Background = Panel, BorderBrush = Line, BorderThickness = new(1, 0, 0, 0) };
    private readonly ListBox _changesList = ListBoxOf(155), _filesList = ListBoxOf(200);
    private readonly RichTextBox _diffView = new() { IsReadOnly = true, Background = Hex("#0E0C0A"), Foreground = Fg, BorderThickness = new(0), FontFamily = Mono, FontSize = 11, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto };

    private readonly List<ProjectItem> _projects = [];
    private readonly List<TaskItem> _tasks = [];
    private readonly List<RuleItem> _rules = [];
    private readonly List<string> _memoryLines = [], _onlineNodes = [], _files = [];
    private readonly List<LocalThread> _localThreads = [];
    private List<ProviderInfo> _providers = [new("codex", "Codex", true, false, false, "Checking…"), new("claude", "Claude Code", true, false, false, "Checking…"), new("antigravity", "Antigravity", true, false, false, "Checking…")];
    private List<ChatEntry> _log = [];
    private List<(string Code, string Path)> _gitChanges = [];

    private string _selectedProject = "", _runTarget = "all", _provider = "codex", _mode = "build", _effort = "default", _gitBranch = "", _statusNote = "", _lastStateSig = "", _lastChatSig = "";
    private int? _selectedChat;
    private int _sidebarTab, _nextLocalId = -1;
    private string? _selectedChange, _selectedFile;
    private bool _pollingState, _pollingChat, _quitting, _syncingProv;
    private Process? _daemon;
    private System.Windows.Forms.NotifyIcon? _tray;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(3) };

    public MainWindow() {
        Title = "Hive"; Width = 1360; Height = 840; MinWidth = 960; MinHeight = 620; Background = Bg; Foreground = Fg;
        SourceInitialized += (_, _) => { int d = 1; _ = DwmSetWindowAttribute(new WindowInteropHelper(this).Handle, 20, ref d, sizeof(int)); };
        Closing += (_, e) => { if (!_quitting) { e.Cancel = true; Hide(); } };
        BuildUi(); SetupShortcuts(); SetupTray(); StartDaemon();
        _timer.Tick += async (_, _) => { await RefreshStateAsync(); await RefreshChatAsync(); };
        _timer.Start();
        Loaded += async (_, _) => await RefreshAllAsync();
    }

    private static string HomeDir => Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    private string ActiveCwd => _projects.FirstOrDefault(x => x.Slug == _selectedProject && !string.IsNullOrWhiteSpace(x.Path) && Directory.Exists(x.Path))?.Path ?? (Directory.Exists(Path.Combine(HomeDir, "hive")) ? Path.Combine(HomeDir, "hive") : HomeDir);

    private void BuildUi() {
        var root = new DockPanel();
        var topLeft = Row(0, 0, 0, 0);
        topLeft.Children.Add(Lbl("Hive", Honey, 15, true, new(0, 0, 10, 0)));
        Fill(_projectBox, ["All Projects"]);
        _projectBox.SelectionChanged += async (_, _) => { var i = _projectBox.SelectedIndex; _selectedProject = i > 0 && i - 1 < _projects.Count ? _projects[i - 1].Slug : ""; RenderSidebar(); await RefreshWorkspaceAsync(); };
        Fill(_modeBox, ["Build", "Plan"]); _modeBox.Margin = new(6, 0, 0, 0);
        _modeBox.SelectionChanged += (_, _) => _mode = _modeBox.SelectedIndex == 1 ? "plan" : "build";
        Fill(_effortBox, ["Default", "Fast", "Deep"]); _effortBox.Margin = new(6, 0, 0, 0);
        _effortBox.SelectionChanged += (_, _) => _effort = _effortBox.SelectedIndex switch { 1 => "fast", 2 => "deep", _ => "default" };
        _branchBtn.Margin = new(6, 0, 0, 0); _branchBtn.Click += (_, _) => OpenBranchDialog();
        AddChildren(topLeft, _projectBox, OnClick(Btn("+ Folder", m: 6), AddProjectFolderAsync), _branchBtn, _modeBox, _effortBox, OnClick(Btn("+ Thread", m: 6), StartNewLocalThread));

        var topRight = Row(0, 0, 0, 0); _nodesLbl.Margin = new(0, 0, 10, 0);
        AddChildren(topRight, _nodesLbl,
            OnClick(Btn("Changes"), async () => { _rightPane.Visibility = _rightPane.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible; if (_rightPane.Visibility == Visibility.Visible) await RefreshWorkspaceAsync(); }),
            OnClick(Btn("Terminal", m: 6), ToggleTerminal), OnClick(Btn("↻", m: 6), RefreshAllAsync));
        AddDock(root, Dock.Top, Bar(DockPair(topRight, Dock.Right, topLeft), bottom: true));

        var sideDock = new DockPanel();
        string[] tabs = ["Threads", "Accounts", "Rules", "Memory"];
        for (int i = 0; i < tabs.Length; i++) { int idx = i; _sideTabs.Children.Add(OnClick(Btn(tabs[i], true, m: i == 0 ? 0 : 4), async () => { _sidebarTab = idx; UpdateSidebarChrome(); await RefreshStateAsync(); RenderSidebar(); })); }
        AddDock(sideDock, Dock.Top, _sideTabs);
        _sideIn.KeyDown += async (_, e) => { if (e.Key == Key.Enter) await AddRuleOrMemoryAsync(); };
        ColGrid(_sideAdd, _sideIn, OnClick(Btn("+", true, m: 4), AddRuleOrMemoryAsync));
        AddDock(sideDock, Dock.Top, _sideAdd);
        sideDock.Children.Add(new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Content = _sideList });
        AddDock(root, Dock.Left, new Border { Width = 264, Background = Panel, BorderBrush = Line, BorderThickness = new(0, 0, 1, 0), Child = sideDock });

        BuildRightPane(); AddDock(root, Dock.Right, _rightPane);

        var center = new DockPanel { Background = Bg };
        _dropBtn.Visibility = Visibility.Collapsed;
        _dropBtn.Click += async (_, _) => { if (_selectedChat is > 0) { await ApiAsync("POST", $"/api/tasks/{_selectedChat}/drop"); await RefreshStateAsync(); } };
        AddDock(center, Dock.Top, Bar(DockPair(_dropBtn, Dock.Right, _chatHdr), bottom: true, pad: new(14, 9, 14, 9)));

        var termStack = new StackPanel { Margin = new(8) };
        _termIn.FontFamily = Mono; _termIn.Margin = new(0, 4, 0, 0);
        _termIn.KeyDown += async (_, e) => { if (e.Key == Key.Enter) await RunTerminalCommandAsync(); };
        AddChildren(termStack, DockPair(OnClick(Btn("Clear", true), () => { _termOut.Text = "$ Ready"; return Task.CompletedTask; }), Dock.Right, _termHdr), _termOut, _termIn);
        _termPanel.Child = termStack; AddDock(center, Dock.Bottom, _termPanel);

        var compStack = new StackPanel();
        _composer.Height = 64;
        _composer.KeyDown += async (_, e) => { if (e.Key == Key.Enter && (Keyboard.Modifiers & ModifierKeys.Control) != 0) { e.Handled = true; await SendAsync(); } };
        Fill(_targetBox, ["All Devices", "This Folder"]);
        _targetBox.SelectionChanged += async (_, _) => {
            _runTarget = _targetBox.SelectedIndex == 1 ? "local" : "all";
            if (_runTarget == "all") { if (_selectedChat is < 0) _selectedChat = null; _lastChatSig = ""; UpdateChatHeader(); RenderSidebar(); await RefreshChatAsync(); }
            else { if (_selectedChat is null or >= 0) { _selectedChat = null; _log = []; RenderChat(); } UpdateChatHeader(); RenderSidebar(); }
        };
        Fill(_providerBox, ["Codex", "Claude Code", "Antigravity"]); _providerBox.Margin = new(6, 0, 0, 0);
        _providerBox.SelectionChanged += (_, _) => { if (!_syncingProv) { _provider = _providerBox.SelectedIndex switch { 1 => "claude", 2 => "antigravity", _ => "codex" }; UpdateChatHeader(); } };
        var leftComp = Row(0, 0, 8, 0);
        AddChildren(leftComp, _targetBox, _providerBox, OnClick(Btn("@ File", true, m: 6), () => { var f = _selectedFile ?? _selectedChange; if (!string.IsNullOrEmpty(f)) _composer.Text += (string.IsNullOrEmpty(_composer.Text) ? "" : " ") + $"@{f} "; return Task.CompletedTask; }));
        var compRow = new DockPanel { Margin = new(0, 6, 0, 0) };
        AddDock(compRow, Dock.Right, OnClick(Btn("Send ↵", accent: true), SendAsync));
        AddDock(compRow, Dock.Left, leftComp); compRow.Children.Add(_statusLbl);
        AddChildren(compStack, _composer, compRow);
        AddDock(center, Dock.Bottom, Bar(compStack, top: true, pad: new(10)));

        _chatScroll.Content = _chatStack; center.Children.Add(_chatScroll); root.Children.Add(center);
        Content = root; UpdateSidebarChrome(); UpdateChatHeader(); RenderChat(); RenderSidebar();
    }

    private void BuildRightPane() {
        var dock = new DockPanel();
        var tabs = Row(8, 8, 8, 6);
        AddChildren(tabs, OnClick(Btn("Changes", true), () => { _changesGrid.Visibility = Visibility.Visible; _filesGrid.Visibility = Visibility.Collapsed; return Task.CompletedTask; }),
            OnClick(Btn("Files", true, m: 6), () => { _changesGrid.Visibility = Visibility.Collapsed; _filesGrid.Visibility = Visibility.Visible; return Task.CompletedTask; }));
        AddDock(dock, Dock.Top, tabs);

        _changesGrid.RowDefinitions.Add(new() { Height = GridLength.Auto }); _changesGrid.RowDefinitions.Add(new() { Height = new(160) }); _changesGrid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        var gitCtrl = new StackPanel { Margin = new(8, 0, 8, 6) };
        var commitRow = new Grid();
        _commitIn.KeyDown += async (_, e) => { if (e.Key == Key.Enter) { var m = _commitIn.Text.Trim(); _commitIn.Text = ""; await RunGitAsync("commit", m); } };
        ColGrid(commitRow, _commitIn, OnClick(Btn("Commit", true, m: 4), async () => { var m = _commitIn.Text.Trim(); _commitIn.Text = ""; await RunGitAsync("commit", m); }));
        var gitBtns = Row(0, 6, 0, 0);
        AddChildren(gitBtns, OnClick(Btn("Push", true), () => RunGitAsync("push")), OnClick(Btn("Pull", true, m: 6), () => RunGitAsync("pull")),
            OnClick(Btn("Draft PR", true, m: 6), () => RunGitAsync("pr")), OnClick(Btn("Revert", true, m: 6), () => RunGitAsync("revert", _selectedChange ?? "")));
        AddChildren(gitCtrl, commitRow, gitBtns);
        _changesList.SelectionChanged += async (_, _) => { var i = _changesList.SelectedIndex; if (i >= 0 && i < _gitChanges.Count) { _selectedChange = _gitChanges[i].Path; await RefreshWorkspaceAsync(); } };
        PlaceRows(_changesGrid, gitCtrl, _changesList, _diffView);

        _filesGrid.RowDefinitions.Add(new() { Height = new(200) }); _filesGrid.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        _filesList.SelectionChanged += async (_, _) => { var i = _filesList.SelectedIndex; if (i >= 0 && i < _files.Count) await OpenFileAsync(_files[i]); };
        PlaceRows(_filesGrid, _filesList, _filePreview);

        var host = new Grid(); host.Children.Add(_changesGrid); host.Children.Add(_filesGrid);
        dock.Children.Add(host); _rightPane.Child = dock;
    }

    private Task StartNewLocalThread() { _runTarget = "local"; _targetBox.SelectedIndex = 1; _selectedChat = null; _log = []; UpdateChatHeader(); RenderSidebar(); RenderChat(); return Task.CompletedTask; }
    private Task ToggleTerminal() { _termPanel.Visibility = _termPanel.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible; _termHdr.Text = $"TERMINAL · {ActiveCwd}"; return Task.CompletedTask; }

    private void SetupShortcuts() => KeyDown += async (_, e) => {
        if ((Keyboard.Modifiers & ModifierKeys.Control) == 0) return;
        if (e.Key == Key.N) await StartNewLocalThread();
        else if (e.Key == Key.D) _rightPane.Visibility = _rightPane.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible;
        else if (e.Key == Key.J) await ToggleTerminal();
        else if (e.Key == Key.R) await RefreshAllAsync();
    };

    private void SetupTray() {
        var menu = new System.Windows.Forms.ContextMenuStrip();
        menu.Items.Add("Open Hive", null, (_, _) => Dispatcher.Invoke(() => { Show(); WindowState = WindowState.Normal; Activate(); }));
        menu.Items.Add("Quit Hive", null, (_, _) => Dispatcher.Invoke(QuitApp));
        _tray = new System.Windows.Forms.NotifyIcon { Text = "Hive", Icon = System.Drawing.SystemIcons.Application, ContextMenuStrip = menu, Visible = true };
        _tray.DoubleClick += (_, _) => Dispatcher.Invoke(() => { Show(); WindowState = WindowState.Normal; Activate(); });
    }

    private void StartDaemon() {
        var exe = new[] { Path.Combine(AppContext.BaseDirectory, "hive.exe"), Path.Combine(AppContext.BaseDirectory, "hive-windows.exe") }.FirstOrDefault(File.Exists);
        if (exe != null) try { _daemon = Process.Start(new ProcessStartInfo(exe, "daemon") { UseShellExecute = false, CreateNoWindow = true }); } catch { }
    }

    private void QuitApp() {
        _quitting = true; _timer.Stop();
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

    private async Task<JsonNode?> ApiAsync(string method, string path, object? body = null, int timeoutSec = 20) {
        var conf = LoadNodeConf(); if (conf == null) return null;
        try {
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(timeoutSec));
            using var req = new HttpRequestMessage(new HttpMethod(method), conf.Value.BaseUrl + path);
            req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", conf.Value.Token);
            if (body != null) req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
            using var resp = await Http.SendAsync(req, cts.Token);
            var node = JsonNode.Parse(await resp.Content.ReadAsStringAsync(cts.Token));
            if (resp.IsSuccessStatusCode) return node;
            if (node?["error"]?.GetValue<string>() is { Length: > 0 } err) SetStatus(err);
            return null;
        } catch { return null; }
    }

    private Task RefreshAllAsync() => Task.WhenAll(RefreshProvidersAsync(), RefreshStateAsync(), RefreshChatAsync(), RefreshWorkspaceAsync());

    private void ApplyAccounts(JsonNode? node) {
        if (node?["accounts"] is not JsonArray arr) return;
        _providers = arr.Select(a => {
            var l = a?["login"];
            return new ProviderInfo(a?["id"]?.GetValue<string>() ?? "", a?["label"]?.GetValue<string>() ?? "", a?["installed"]?.GetValue<bool>() ?? false,
                a?["signed_in"]?.GetValue<bool>() ?? false, a?["default"]?.GetValue<bool>() ?? false, a?["detail"]?.GetValue<string>() ?? "",
                l?["url"]?.GetValue<string>() ?? "", l?["code"]?.GetValue<string>() ?? "", l?["error"]?.GetValue<string>() ?? "",
                l?["needs_code"]?.GetValue<bool>() ?? false, l?["state"]?.GetValue<string>() == "pending");
        }).ToList();
        if (_providers.FirstOrDefault(p => p.Id == _provider)?.SignedIn != true) {
            var pick = _providers.FirstOrDefault(p => p.IsDefault && p.SignedIn) ?? _providers.FirstOrDefault(p => p.SignedIn);
            if (pick != null) SelectProvider(pick.Id);
        }
        UpdateStatusBar();
        if (_sidebarTab == 1) RenderSidebar();
    }

    private void SelectProvider(string id) { _provider = id; _syncingProv = true; _providerBox.SelectedIndex = id == "claude" ? 1 : id == "antigravity" ? 2 : 0; _syncingProv = false; UpdateChatHeader(); }
    private async Task RefreshProvidersAsync() => ApplyAccounts(await ApiAsync("GET", "/api/accounts"));

    private async Task LoginProviderAsync(string id) {
        SetStatus($"Starting server sign-in for {id}…");
        var res = await ApiAsync("POST", "/api/accounts/login", new { provider = id }, 25);
        if (res != null) { SetStatus(""); ApplyAccounts(res); }
        var url = _providers.FirstOrDefault(p => p.Id == id)?.LoginUrl ?? "";
        if (!string.IsNullOrEmpty(url)) try { Process.Start(new ProcessStartInfo(url) { UseShellExecute = true }); } catch { }
    }

    private async Task SubmitAccountCodeAsync(string id, string code) {
        if (string.IsNullOrWhiteSpace(code)) return;
        SetStatus("Completing sign-in…");
        var res = await ApiAsync("POST", "/api/accounts/code", new { provider = id, code = code.Trim() }, 25);
        if (res != null) { SetStatus(""); ApplyAccounts(res); }
    }

    private async Task SetDefaultProviderAsync(string id) {
        var v = await ApiAsync("POST", "/api/accounts/default", new { provider = id });
        if (v != null) { ApplyAccounts(v); SelectProvider(id); }
    }

    private async Task RefreshStateAsync() {
        if (_pollingState) return; _pollingState = true;
        try {
            if (await ApiAsync("GET", "/api/state?view=dashboard") is JsonObject obj) {
                _projects.Clear();
                if (obj["projects"] is JsonArray ps) foreach (var n in ps) { var slug = n?["slug"]?.GetValue<string>() ?? ""; var t = n?["title"]?.GetValue<string>(); _projects.Add(new(slug, string.IsNullOrWhiteSpace(t) ? slug : t, n?["path"]?.GetValue<string>() ?? "")); }
                _tasks.Clear();
                if (obj["tasks"] is JsonArray ts) foreach (var n in ts.Take(60)) _tasks.Add(new(n?["id"]?.GetValue<int>() ?? 0, n?["title"]?.GetValue<string>() ?? "", n?["status"]?.GetValue<string>() ?? "", n?["project"]?.GetValue<string>() ?? ""));
                _onlineNodes.Clear();
                if (obj["nodes"] is JsonArray ns) { var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(); foreach (var n in ns) if (n?["name"]?.GetValue<string>() is { Length: > 0 } nm && now - (n["seen"]?.GetValue<long>() ?? 0) < 90_000) _onlineNodes.Add(nm); }
            }
            if (_sidebarTab == 1) await RefreshProvidersAsync();
            if (_sidebarTab == 2 && await ApiAsync("GET", "/api/rules") is JsonArray rs) { _rules.Clear(); foreach (var n in rs) if ((n?["active"]?.GetValue<int>() ?? 1) != 0) _rules.Add(new(n?["id"]?.GetValue<int>() ?? 0, n?["text"]?.GetValue<string>() ?? "", n?["scope"]?.GetValue<string>() ?? "")); }
            if (_sidebarTab == 3 && await ApiAsync("GET", "/api/memory") is JsonObject m) {
                _memoryLines.Clear();
                foreach (var sec in new[] { "profile", "contacts", "playbooks" }) if (m[sec] is JsonArray arr && arr.Count > 0) {
                    _memoryLines.Add($"— {sec.ToUpperInvariant()} —");
                    foreach (var r in arr.Take(20)) _memoryLines.Add($"{r?["key"]?.GetValue<string>() ?? r?["name"]?.GetValue<string>() ?? r?["host"]?.GetValue<string>()}: {r?["value"]?.GetValue<string>() ?? r?["email"]?.GetValue<string>() ?? r?["steps"]?.GetValue<string>()}");
                }
            }
            var sig = $"{_sidebarTab}|{_projects.Count}|{_tasks.Count}|{_rules.Count}|{_memoryLines.Count}|{string.Join(",", _onlineNodes)}|{_tasks.FirstOrDefault()?.Status}";
            _nodesLbl.Text = _onlineNodes.Count == 0 ? "● Server" : "● " + string.Join("  ● ", _onlineNodes.Take(3));
            var want = new List<string> { "All Projects" }; want.AddRange(_projects.Select(p => p.Title));
            if (_projectBox.Items.Count != want.Count || !want.SequenceEqual(_projectBox.Items.Cast<string>())) { Fill(_projectBox, want); var idx = _projects.FindIndex(p => p.Slug == _selectedProject); _projectBox.SelectedIndex = idx >= 0 ? idx + 1 : 0; }
            if (sig != _lastStateSig) { _lastStateSig = sig; RenderSidebar(); UpdateChatHeader(); }
        } finally { _pollingState = false; }
    }

    private async Task RefreshChatAsync() {
        if (_selectedChat is < 0) { if (_localThreads.FirstOrDefault(x => x.Id == _selectedChat) is { } lt) { _log = [.. lt.Log]; RenderChat(); } return; }
        if ((_selectedChat == null && _runTarget != "all") || _pollingChat) return;
        _pollingChat = true; var target = _selectedChat;
        try {
            var rows = target is > 0 ? (await ApiAsync("GET", $"/api/tasks/{target}?session=1&after=0"))?["log"] as JsonArray : await ApiAsync("GET", "/api/orchestrator?page=recent") as JsonArray;
            if (_selectedChat == target && (target != null || _runTarget == "all") && rows != null) {
                var next = rows.Select(r => new ChatEntry(r?["who"]?.GetValue<string>() ?? "", (r?["text"]?.GetValue<string>() ?? "").Trim())).Where(e => e.Who != "orchestrator input" && !string.IsNullOrEmpty(e.Text)).ToList();
                var sig = $"{target}|{next.Count}|{(next.Count > 0 ? next[^1].Text.Length : 0)}";
                if (sig != _lastChatSig) { _lastChatSig = sig; _log = next; RenderChat(); }
            }
        } finally { _pollingChat = false; }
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
        _branchBtn.Content = string.IsNullOrEmpty(br) ? "⎇ —" : $"⎇ {br} ({ch.Count})";
        _changesList.Items.Clear(); foreach (var (code, path) in ch) _changesList.Items.Add($"{code}  {path}");
        var doc = new FlowDocument { PageWidth = 2000 }; var para = new Paragraph { Margin = new(6), LineHeight = 15 };
        foreach (var raw in (string.IsNullOrWhiteSpace(diff) ? "Working tree clean." : diff).Split('\n')) { var l = raw.TrimEnd('\r'); para.Inlines.Add(new Run(l + "\n") { Foreground = l.StartsWith('+') ? Good : l.StartsWith('-') ? Alert : l.StartsWith("@@") ? Link : Fg }); }
        doc.Blocks.Add(para); _diffView.Document = doc;
        _filesList.Items.Clear(); foreach (var f in fls) _filesList.Items.Add($"📄 {f}");
    }

    private async Task OpenFileAsync(string rel) {
        _selectedFile = rel; var full = Path.Combine(ActiveCwd, rel);
        var text = await Task.Run(() => { try { var r = File.ReadAllText(full); return r.Length > 60_000 ? r[..60_000] : r; } catch { return "(unreadable)"; } });
        if (_selectedFile == rel) _filePreview.Text = text;
    }

    private async Task AddProjectFolderAsync() {
        var dlg = new OpenFolderDialog { Title = "Add Project Folder" }; if (dlg.ShowDialog() != true) return;
        var path = dlg.FolderName; var name = Path.GetFileName(path.TrimEnd('\\', '/')); var slug = name.ToLowerInvariant().Replace(' ', '-');
        _selectedProject = slug; _projects.Insert(0, new(slug, name, path));
        await RefreshWorkspaceAsync();
        await ApiAsync("POST", "/api/projects", new { slug, title = name, path, default_nodes = new[] { "windows", "vm" } });
        await RefreshStateAsync();
    }

    private void OpenBranchDialog() {
        var win = new Window { Title = "Switch or create git branch", Width = 340, Height = 165, Background = Panel, Foreground = Fg, WindowStartupLocation = WindowStartupLocation.CenterOwner, Owner = this, ResizeMode = ResizeMode.NoResize };
        var stack = new StackPanel { Margin = new(16) }; var box = Box(); box.Text = _gitBranch;
        var row = Row(0, 12, 0, 0); row.HorizontalAlignment = HorizontalAlignment.Right;
        AddChildren(row, OnClick(Btn("Cancel"), () => { win.Close(); return Task.CompletedTask; }),
            OnClick(Btn("Checkout", accent: true, m: 8), async () => { var raw = box.Text.Trim(); win.Close(); if (raw.StartsWith('+')) await RunGitAsync("checkout", raw[1..], true); else if (!string.IsNullOrEmpty(raw)) await RunGitAsync("checkout", raw); }));
        AddChildren(stack, Lbl("Prefix with '+' to create a new branch.", Muted, 11.5, m: new(0, 0, 0, 8)), box, row);
        win.Content = stack; win.ShowDialog();
    }

    private async Task RunGitAsync(string op, string arg = "", bool create = false) {
        string? ps = op switch {
            "commit" => string.IsNullOrWhiteSpace(arg) ? null : $"git add -A; git commit -m \"{arg.Replace("\"", "\\\"")}\"",
            "push" => "git push", "pull" => "git pull --rebase", "pr" => "gh pr create --draft --fill",
            "revert" => string.IsNullOrWhiteSpace(arg) ? null : $"git checkout -- \"{arg}\" 2>$null; if ($LASTEXITCODE -ne 0) {{ Remove-Item -Force \"{arg}\" }}",
            "checkout" => string.IsNullOrWhiteSpace(arg) ? null : $"git checkout {(create ? "-b " : "")}\"{arg}\"",
            _ => null
        };
        if (ps == null) { SetStatus("Missing git argument."); return; }
        var cwd = ActiveCwd; SetStatus($"git {op}…");
        var (ok, outp) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", ps], cwd));
        var b = outp.Trim().Replace('\n', ' '); if (b.Length > 80) b = b[..80];
        SetStatus($"git {op} {(ok ? "ok" : "failed")}: {b}"); await RefreshWorkspaceAsync();
    }

    private async Task RunTerminalCommandAsync() {
        var cmd = _termIn.Text.Trim(); if (string.IsNullOrEmpty(cmd)) return;
        var cwd = ActiveCwd; _termIn.Text = ""; _termOut.AppendText($"\n$ {cmd}\n");
        var (_, outp) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", cmd], cwd));
        _termOut.AppendText(outp + (outp.EndsWith('\n') ? "" : "\n")); _termOut.ScrollToEnd(); await RefreshWorkspaceAsync();
    }

    private async Task ConnectAllHarnessesAsync() {
        var bin = new[] { Path.Combine(AppContext.BaseDirectory, "hive.exe"), Path.Combine(AppContext.BaseDirectory, "hive-windows.exe"), FindCli("hive") }.FirstOrDefault(x => x != null && File.Exists(x));
        if (bin == null) { SetStatus("hive.exe not found."); return; }
        SetStatus("Wiring MCP + hooks…");
        var (_, outp) = await Task.Run(() => RunSync(bin, ["connect", "all"], HomeDir));
        var b = outp.Replace("\r", "").Replace("\n", " · ").Trim(); SetStatus(b.Length > 110 ? b[..110] : b);
    }

    private async Task SendAsync() {
        var text = _composer.Text.Trim(); if (string.IsNullOrEmpty(text)) return; _composer.Text = "";
        if (_runTarget == "local" || _selectedChat is < 0) { await SendLocalAsync(text); return; }
        var body = _mode == "plan" ? $"[PLAN MODE: outline a plan and wait before editing]\n{text}" : text;
        SetStatus("Sending to Orchestrator…");
        var ok = _selectedChat is > 0 ? await ApiAsync("POST", $"/api/tasks/{_selectedChat}/message", new { text = body }, 30)
            : await ApiAsync("POST", "/api/requests?wait=1", new { text = body, node = "windows", context = new { project = _selectedProject, folder = ActiveCwd, mode = _mode, effort = _effort, provider = _provider } }, 430);
        if (ok != null) SetStatus(""); else if (_statusNote == "Sending to Orchestrator…") SetStatus("Server unreachable");
        await RefreshStateAsync(); await RefreshChatAsync();
    }

    private async Task SendLocalAsync(string text) {
        LocalThread lt;
        if (_selectedChat is < 0 && _localThreads.FirstOrDefault(x => x.Id == _selectedChat) is { } ex) { lt = ex; lt.Running = true; lt.Log.Add(new("owner", text)); }
        else { lt = new() { Id = _nextLocalId--, Provider = _provider, Cwd = ActiveCwd, Title = text.Length > 36 ? text[..36] : text, Running = true }; lt.Log.Add(new("owner", text)); _localThreads.Insert(0, lt); _selectedChat = lt.Id; }
        _log = [.. lt.Log]; RenderSidebar(); UpdateChatHeader(); RenderChat(); SetStatus($"Running {lt.Provider}…");
        var (prov, cwd, sid, mode, effort) = (lt.Provider, lt.Cwd, lt.SessionId, _mode, _effort);
        await Task.Run(async () => {
            var bin = FindCli(prov == "antigravity" ? "agy" : prov);
            if (bin == null) { await Dispatcher.InvokeAsync(() => AppendLocal(lt, "needs you", $"{prov} CLI not found locally.", true)); return; }
            using var proc = new Process { StartInfo = MakeCliStartInfo(bin, BuildLocalArgs(prov, text, cwd, mode, effort, sid), cwd) };
            try { proc.Start(); } catch (Exception ex) { await Dispatcher.InvokeAsync(() => AppendLocal(lt, "needs you", ex.Message, true)); return; }
            proc.StandardInput.Close(); var errTask = proc.StandardError.ReadToEndAsync(); bool saw = false;
            while (await proc.StandardOutput.ReadLineAsync() is { } line) {
                try { if (JsonNode.Parse(line) is JsonObject v) { var curSaw = saw; saw |= await Dispatcher.InvokeAsync(() => HandleLocalEvent(lt, prov, v, curSaw)); } } catch { }
            }
            await proc.WaitForExitAsync(); var err = (await errTask).Trim();
            await Dispatcher.InvokeAsync(() => {
                if (proc.ExitCode != 0 && !saw) AppendLocal(lt, "needs you", string.IsNullOrEmpty(err) ? $"{prov} failed." : err, true);
                else { lt.Running = false; SetStatus(""); RenderSidebar(); _ = RefreshWorkspaceAsync(); }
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
                    else if (b?["type"]?.GetValue<string>() == "tool_use" && b["name"]?.GetValue<string>() is { } n) AppendLocal(lt, "tool", $"▸ {n}");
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
        if (done) { lt.Running = false; SetStatus(""); RenderSidebar(); _ = RefreshWorkspaceAsync(); }
        if (_selectedChat == lt.Id) { _log = [.. lt.Log]; RenderChat(); }
    }

    private async Task AddRuleOrMemoryAsync() {
        var t = _sideIn.Text.Trim(); if (string.IsNullOrEmpty(t)) return; _sideIn.Text = "";
        if (_sidebarTab == 2) await ApiAsync("POST", "/api/rules", new { text = t, quote = t, scope = string.IsNullOrEmpty(_selectedProject) ? "" : $"project:{_selectedProject}" });
        else if (_sidebarTab == 3) { var p = t.Split(':', 2); await ApiAsync("POST", "/api/memory", new { action = "save_profile", key = p.Length == 2 ? p[0].Trim() : "note", value = p.Length == 2 ? p[1].Trim() : t }); }
        await RefreshStateAsync();
    }

    private void UpdateSidebarChrome() {
        for (int i = 0; i < _sideTabs.Children.Count; i++) if (_sideTabs.Children[i] is Button b) b.Background = i == _sidebarTab ? Select : Card;
        _sideAdd.Visibility = _sidebarTab is 2 or 3 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void RenderSidebar() {
        _sideList.Children.Clear();
        if (_sidebarTab == 0) {
            AddSideRow("★ Hive", _selectedChat == null && _runTarget == "all", async () => { _runTarget = "all"; _targetBox.SelectedIndex = 0; _selectedChat = null; _lastChatSig = ""; UpdateChatHeader(); RenderSidebar(); await RefreshChatAsync(); });
            if (_localThreads.Count > 0) {
                AddSideHdr("LOCAL THREADS");
                foreach (var lt in _localThreads) AddSideRow($"{(lt.Running ? "🟡" : "🟢")} [{lt.Provider}] {lt.Title}", _selectedChat == lt.Id, () => { _runTarget = "local"; _targetBox.SelectedIndex = 1; SelectProvider(lt.Provider); _selectedChat = lt.Id; _log = [.. lt.Log]; RenderSidebar(); RenderChat(); return Task.CompletedTask; });
            }
            AddSideHdr("HIVE TASKS");
            foreach (var t in _tasks.Where(x => string.IsNullOrEmpty(_selectedProject) || x.Project == _selectedProject)) {
                var dot = t.Status == "needs" ? "🔴" : t.Status is "working" or "open" ? "🟡" : "○";
                AddSideRow($"{dot} {(string.IsNullOrEmpty(t.Project) ? "" : $"[{t.Project}] ")}{t.Title}", _selectedChat == t.Id, async () => { _runTarget = "all"; _targetBox.SelectedIndex = 0; _selectedChat = t.Id; _lastChatSig = ""; UpdateChatHeader(); RenderSidebar(); await RefreshChatAsync(); });
            }
        } else if (_sidebarTab == 1) {
            AddSideHdr("ON HIVE SERVER");
            foreach (var p in _providers) AddServerAccountCard(p);
            var wire = OnClick(Btn("⚡ Wire MCP + Hooks (All)"), ConnectAllHarnessesAsync); wire.Margin = new(4, 10, 4, 0); _sideList.Children.Add(wire);
        } else if (_sidebarTab == 2) {
            foreach (var r in _rules) {
                var row = DockPair(OnClick(Btn("×", true), async () => { await ApiAsync("DELETE", $"/api/rules/{r.Id}"); await RefreshStateAsync(); }), Dock.Right, new TextBlock { Text = $"R{r.Id} {(string.IsNullOrEmpty(r.Scope) ? "" : $"[{r.Scope}] ")}{r.Text}", Foreground = Fg, FontSize = 11.5, TextWrapping = TextWrapping.Wrap });
                row.Margin = new(4, 3, 4, 3); _sideList.Children.Add(row);
            }
        } else foreach (var l in _memoryLines) _sideList.Children.Add(new TextBlock { Text = l, Foreground = l.StartsWith('—') ? Honey : Fg, FontSize = 11.5, TextWrapping = TextWrapping.Wrap, Margin = new(4, 2, 4, 2) });
    }

    private void AddSideHdr(string text) => _sideList.Children.Add(Lbl(text, Muted, 10, true, new(6, 10, 6, 4)));
    private void AddSideRow(string title, bool sel, Func<Task> tap) {
        var b = new Button { Content = new TextBlock { Text = title, TextTrimming = TextTrimming.CharacterEllipsis, Foreground = Fg, FontSize = 12.5 }, HorizontalContentAlignment = HorizontalAlignment.Left, Background = sel ? Select : Brushes.Transparent, BorderThickness = new(0), Padding = new(8, 6, 8, 6), Margin = new(0, 1, 0, 1), Cursor = Cursors.Hand };
        b.Click += async (_, _) => await tap(); _sideList.Children.Add(b);
    }

    private void AddServerAccountCard(ProviderInfo p) {
        var stack = new StackPanel(); var title = Row(0, 0, 0, 0);
        AddChildren(title, Lbl("● ", p.SignedIn ? Good : Alert, 11), Lbl(p.Label, Fg, 13, true));
        stack.Children.Add(p.IsDefault ? DockPair(Lbl("Default", Honey, 10.5), Dock.Right, title) : title);
        stack.Children.Add(Lbl(p.Detail, Muted, 11.5, m: new(0, 3, 0, 6)));
        var btns = Row(0, 0, 0, 0);
        if (p.SignedIn) {
            if (!p.IsDefault) btns.Children.Add(OnClick(Btn("Set default", true), () => SetDefaultProviderAsync(p.Id)));
            btns.Children.Add(OnClick(Btn("Use", true, m: p.IsDefault ? 0 : 6), () => { SelectProvider(p.Id); _sidebarTab = 0; UpdateSidebarChrome(); RenderSidebar(); return Task.CompletedTask; }));
        } else if (p.Installed && p.Detail != "Checking…") btns.Children.Add(OnClick(Btn(p.Pending ? "Retry" : "Sign in", true, true), () => LoginProviderAsync(p.Id)));
        if (btns.Children.Count > 0) stack.Children.Add(btns);
        if (p.Pending) {
            if (!string.IsNullOrEmpty(p.LoginUrl)) { var open = OnClick(Btn("Open sign-in page", true), () => { try { Process.Start(new ProcessStartInfo(p.LoginUrl) { UseShellExecute = true }); } catch { } return Task.CompletedTask; }); open.Margin = new(0, 6, 0, 0); stack.Children.Add(open); }
            if (!string.IsNullOrEmpty(p.LoginCode)) stack.Children.Add(new TextBox { Text = $"Code: {p.LoginCode}", IsReadOnly = true, Background = Brushes.Transparent, BorderThickness = new(0), Foreground = Honey, FontFamily = Mono, FontSize = 12, Margin = new(0, 4, 0, 0) });
            if (p.NeedsCode) { var g = new Grid { Margin = new(0, 6, 0, 0) }; var inp = Box(); inp.KeyDown += async (_, e) => { if (e.Key == Key.Enter) await SubmitAccountCodeAsync(p.Id, inp.Text); }; ColGrid(g, inp, OnClick(Btn("Submit", true, true, m: 4), () => SubmitAccountCodeAsync(p.Id, inp.Text))); stack.Children.Add(g); }
        }
        if (!string.IsNullOrEmpty(p.LoginError)) stack.Children.Add(Lbl(p.LoginError, Alert, 11, m: new(0, 4, 0, 0)));
        _sideList.Children.Add(new Border { Background = Card, CornerRadius = new(8), Padding = new(10), Margin = new(4), Child = stack });
    }

    private void UpdateChatHeader() {
        _dropBtn.Visibility = _selectedChat is > 0 ? Visibility.Visible : Visibility.Collapsed;
        _chatHdr.Text = _selectedChat is < 0 ? (_localThreads.FirstOrDefault(x => x.Id == _selectedChat) is { } lt ? $"{lt.Provider.ToUpperInvariant()} · {lt.Title}" : "Local thread")
            : _selectedChat is > 0 ? (_tasks.FirstOrDefault(x => x.Id == _selectedChat) is { } t ? $"#{t.Id} · {t.Title} [{t.Status}]" : $"Task #{_selectedChat}")
            : _runTarget == "all" ? $"Hive · {_providers.FirstOrDefault(p => p.Id == _provider)?.Label ?? _provider}" : $"{_provider.ToUpperInvariant()} · This Folder";
    }

    private void RenderChat() {
        _chatStack.Children.Clear();
        if (_log.Count == 0) { _chatStack.Children.Add(new TextBlock { Text = "Ask Hive anything, or switch to This Folder to run locally.", Foreground = Muted, FontSize = 13, Margin = new(0, 18, 0, 0), TextWrapping = TextWrapping.Wrap }); return; }
        foreach (var e in _log) {
            var isOwner = e.Who.StartsWith("owner", StringComparison.OrdinalIgnoreCase);
            var s = new StackPanel();
            s.Children.Add(Lbl(e.Who.ToUpperInvariant(), isOwner ? Honey : e.Who == "needs you" ? Alert : e.Who == "tool" ? Muted : Link, 10.5, true, new(0, 0, 0, 4)));
            s.Children.Add(new TextBox { Text = e.Text, IsReadOnly = true, BorderThickness = new(0), Background = Brushes.Transparent, Foreground = Fg, FontFamily = e.Who == "tool" ? Mono : FontFamily, FontSize = e.Who == "tool" ? 11.5 : 13, TextWrapping = TextWrapping.Wrap });
            _chatStack.Children.Add(new Border { Background = isOwner ? OwnerCard : Card, CornerRadius = new(8), Padding = new(10), Margin = new(0, 0, 0, 8), Child = s });
        }
        _chatScroll.ScrollToEnd();
    }

    private void SetStatus(string note) { _statusNote = note; UpdateStatusBar(); }
    private void UpdateStatusBar() => _statusLbl.Text = string.IsNullOrEmpty(_statusNote) ? string.Join(" · ", _providers.Select(p => $"{p.Label} {(p.SignedIn ? "✓" : "○")}")) : _statusNote;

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

    private static SolidColorBrush Hex(string h) => (SolidColorBrush)new BrushConverter().ConvertFrom(h)!;
    private static TextBlock Lbl(string t, Brush fg, double sz, bool bold = false, Thickness? m = null) => new() { Text = t, Foreground = fg, FontSize = sz, FontWeight = bold ? FontWeights.SemiBold : FontWeights.Normal, VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis, Margin = m ?? default };
    private static StackPanel Row(double l, double t, double r, double b) => new() { Orientation = Orientation.Horizontal, Margin = new(l, t, r, b) };
    private static Border Bar(UIElement child, bool top = false, bool bottom = false, Thickness? pad = null) => new() { Background = Panel, BorderBrush = Line, BorderThickness = new(0, top ? 1 : 0, 0, bottom ? 1 : 0), Padding = pad ?? new(12, 8, 12, 8), Child = child };
    private static DockPanel DockPair(UIElement docked, Dock side, UIElement fill) { var d = new DockPanel(); AddDock(d, side, docked); d.Children.Add(fill); return d; }
    private static void AddDock(DockPanel d, Dock side, UIElement el) { DockPanel.SetDock(el, side); d.Children.Add(el); }
    private static void AddChildren(Panel p, params UIElement[] els) { foreach (var e in els) p.Children.Add(e); }
    private static void ColGrid(Grid g, UIElement a, UIElement b) { g.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) }); g.ColumnDefinitions.Add(new() { Width = GridLength.Auto }); Grid.SetColumn(a, 0); Grid.SetColumn(b, 1); g.Children.Add(a); g.Children.Add(b); }
    private static void PlaceRows(Grid g, params UIElement[] els) { for (int i = 0; i < els.Length; i++) { Grid.SetRow(els[i], i); g.Children.Add(els[i]); } }
    private static ComboBox Combo(double w) => new() { Width = w, Background = Card, Foreground = Brushes.Black, BorderBrush = Line, FontSize = 12, VerticalContentAlignment = VerticalAlignment.Center };
    private static void Fill(ComboBox cb, IEnumerable<string> items) { cb.Items.Clear(); foreach (var s in items) cb.Items.Add(s); cb.SelectedIndex = 0; }
    private static Button Btn(string t, bool small = false, bool accent = false, double m = 0) => new() { Content = t, Background = accent ? Honey : Card, Foreground = accent ? Hex("#1D1404") : Fg, BorderBrush = accent ? Honey : Line, BorderThickness = new(1), Padding = small ? new(8, 3, 8, 3) : new(10, 4, 10, 4), Margin = new(m, 0, 0, 0), FontSize = small ? 11.5 : 12.5, FontWeight = accent ? FontWeights.SemiBold : FontWeights.Normal, Cursor = Cursors.Hand };
    private static Button OnClick(Button b, Func<Task> fn) { b.Click += async (_, _) => await fn(); return b; }
    private static TextBox Box(bool multi = false) => new() { Background = Card, Foreground = Fg, CaretBrush = Honey, BorderBrush = Line, BorderThickness = new(1), Padding = new(6, 4, 6, 4), FontSize = 12.5, AcceptsReturn = multi, TextWrapping = multi ? TextWrapping.Wrap : TextWrapping.NoWrap, VerticalScrollBarVisibility = multi ? ScrollBarVisibility.Auto : ScrollBarVisibility.Hidden };
    private static TextBox ReadBox(Brush fg, double h, string text) => new() { IsReadOnly = true, Background = Hex("#0E0C0A"), Foreground = fg, BorderThickness = new(0), FontFamily = Mono, FontSize = 11.5, Height = h, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, TextWrapping = TextWrapping.Wrap, Text = text };
    private static ListBox ListBoxOf(double h) => new() { Height = h, Background = Brushes.Transparent, Foreground = Fg, BorderThickness = new(0), FontFamily = Mono, FontSize = 11.5 };
}
