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
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Microsoft.Win32;

namespace HiveIDE;

public static class Program {
    [STAThread]
    public static void Main(string[] args) {
        var bg = args.Any(a => a.Equals("--background", StringComparison.OrdinalIgnoreCase));
        var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
        var win = new MainWindow(bg);
        if (bg) app.Run(); else app.Run(win);
    }
}

sealed record ProviderInfo(string Id, string Label, bool Installed, bool SignedIn, bool IsDefault, string Detail,
    string LoginUrl = "", string LoginCode = "", string LoginError = "", bool NeedsCode = false, bool Pending = false);
sealed record ChatEntry(string Who, string Text, int Task = 0, string Tag = "", string Detail = "", int Origin = 0, long LogId = 0, bool Truncated = false);
sealed record ProjectItem(string Slug, string Title, string Path);
sealed record ClarifyOpt(int Index, string Label, string Detail, bool Recommended);
sealed record TaskItem(int Id, string Title, string Status, string Project, string Need, long Updated, string Mode = "",
    int AgentId = 0, string AgentRole = "", string AgentKind = "", string AgentName = "", int ToolCalls = 0, int ToolErrors = 0,
    string Quote = "", string Outcome = "", string Progress = "", bool HasView = false, string LastLog = "", string Why = "", long RequestId = 0,
    int ChecksPassed = 0, int ChecksFailed = 0, string DiffStat = "", string ContextTrigger = "", string ContextNote = "", string ContextRules = "", int ContextRuleCount = 0, long Tokens = 0, string Device = "", string SessionTitle = "", int ParentTaskId = 0, string Provider = "", string AgentModel = "", string AgentEffort = "", List<ClarifyOpt>? Clarify = null, bool? NeedsIsError = null, bool IsSystemService = false, long ReviewedAt = 0, int UnreadUpdates = 0) {
    public bool IsDoneReviewed => Status != "done" || ReviewedAt >= Updated;
    public bool IsBackgroundService => IsSystemService || Title.StartsWith("Index My Life (Incremental", StringComparison.OrdinalIgnoreCase);
    public bool EffectiveNeedsIsError => NeedsIsError ?? false;
    public string DisplayTitle => SessionTitle.Length > 0 ? SessionTitle : Title;
    public string NeedsSummary => Why.Length > 0 && Need.Length > 0 && !Need.Contains(Why[..Math.Min(24, Why.Length)], StringComparison.OrdinalIgnoreCase) ? $"{Why} — {Need}" : Why.Length > 0 ? Why : Need;
    public string SessionKey => External && AgentName.Length > 0 ? "x:" + AgentName : AgentId > 0 ? "a" + AgentId : "t" + Id;
    private static readonly string[][] Harnesses = [["antigravity", "Antigravity"], ["claude", "Claude Code"], ["codex", "Codex"], ["cursor", "Cursor"], ["gemini", "Gemini CLI"]];
    private string Harness => Harnesses.FirstOrDefault(h => AgentName.StartsWith(h[0], StringComparison.OrdinalIgnoreCase))?[1] ?? "";
    public bool External => AgentRole == "external" || Mode == "external" || (AgentRole != "worker" && AgentName.Contains(':') && Harness.Length > 0);
    public string Source => External ? (Harness.Length > 0 ? Harness : "External") : Mode == "direct" ? "Direct" : "Orchestrator";
    public string Badge => External ? Source : "Hive";
    private static string TriggerLabel(string raw) => raw.Trim().ToLowerInvariant() switch {
        "pre_tool" or "pretooluse" or "before_edit" => "before edit", "on_prompt" or "userpromptsubmit" or "prompt" => "on prompt",
        "before_commit" or "pre_commit" => "before commit", "after_compact" or "precompact" => "after compact", "session_start" or "sessionstart" => "session start",
        var s => s.Replace('_', ' ')
    };
    public (string Line, string Help, bool Warn) ProofStrip {
        get {
            var parts = new List<string>(); var help = new List<string>();
            if (ToolCalls > 0) { var s = $"{ToolCalls} tool{(ToolCalls == 1 ? "" : "s")}" + (ToolErrors > 0 ? $" ({ToolErrors} error{(ToolErrors == 1 ? "" : "s")})" : ""); parts.Add(s); help.Add(s); }
            if (ChecksPassed > 0 && ChecksFailed > 0) { parts.Add($"{ChecksPassed} check{(ChecksPassed == 1 ? "" : "s")} passed, {ChecksFailed} failed"); help.Add($"Checks: {ChecksPassed} passed, {ChecksFailed} failed"); }
            else if (ChecksPassed > 0) { var s = $"{ChecksPassed} check{(ChecksPassed == 1 ? "" : "s")} passed"; parts.Add(s); help.Add($"Checks: {ChecksPassed} passed"); }
            else if (ChecksFailed > 0) { var s = $"{ChecksFailed} check{(ChecksFailed == 1 ? "" : "s")} failed"; parts.Add(s); help.Add($"Checks: {ChecksFailed} failed"); }
            if (DiffStat.Length > 0) { parts.Add(DiffStat.Split(" across ")[0]); help.Add($"Diff: {DiffStat}"); }
            var trig = TriggerLabel(ContextTrigger);
            if (ContextRuleCount > 0) {
                var rulePreview = ContextRulesPreview.Length > 0 ? $" ({ContextRulesPreview})" : trig.Length > 0 ? $" ({trig})" : "";
                parts.Add($"{ContextRuleCount} rule{(ContextRuleCount == 1 ? "" : "s")}{(ContextRulesPreview.Length > 0 ? "" : " injected")}{rulePreview}");
                help.Add((ContextRules.Length > 0 ? $"Injected rules: {ContextRules}" : $"Injected rules: {ContextRuleCount}") + (trig.Length > 0 ? $" ({trig})" : ""));
            } else if (trig.Length > 0) { parts.Add($"context injected ({trig})"); help.Add($"Trigger: {trig}"); }
            else if (ContextNote.Length > 0) parts.Add(ContextNote);
            if (ContextNote.Length > 0) help.Add(ContextNote);
            if (Tokens > 0) {
                var tok = Tokens >= 1_000_000 ? (Tokens / 1_000_000.0).ToString("0.#", System.Globalization.CultureInfo.InvariantCulture) + "M tok" : Tokens >= 1000 ? (Tokens / 1000.0).ToString("0.#", System.Globalization.CultureInfo.InvariantCulture) + "k tok" : $"{Tokens} tok";
                parts.Add(tok); help.Add($"Tokens: {Tokens:N0}");
            }
            return (string.Join("  ", parts), string.Join("\n", help), ChecksFailed > 0 || ToolErrors > 0);
        }
    }
    private string ContextRulesPreview => ContextRules.Length == 0 ? "" : ContextRules.Split(", ", StringSplitOptions.RemoveEmptyEntries) is var list && list.Length <= 3 ? ContextRules : string.Join(", ", list.Take(3)) + $", +{list.Length - 3}";
}
sealed record ApprovalItem(string Id, int Task, string Tool, string Action, string Summary, string TargetApp, string TargetUrl, string Title, string? Detail, bool? CanAlwaysAllowFlag = null) {
    public bool Rescue => Tool == "human_rescue";
    public bool CanAlwaysAllow => !Rescue && (CanAlwaysAllowFlag ?? Action is not ("payment_card" or "destructive_shell" or "git_push" or "install_addon" or "outbound_message" or "one_way_door" or "rescue"));
}
sealed record DataOrigin(int TaskId, string SessionTitle, string Source, string Context, long RecordedAt) {
    public static readonly DataOrigin Empty = new(0, "", "", "", 0);
    public bool IsEmpty => TaskId <= 0 && SessionTitle.Length == 0 && Source.Length == 0 && Context.Length == 0;
    public string Label => SessionTitle.Length > 0 && Source.Length > 0 && SessionTitle != Source ? $"{SessionTitle} ({Source})" : SessionTitle.Length > 0 ? SessionTitle : Source;
}
sealed record ObjectItem(int Id, string Kind, string Scope, string Status, string Title, string Summary, bool HasView, string Text = "", long Updated = 0, string Why = "", string Action = "", string ActionLabel = "", string ActionSummary = "", DataOrigin? Origin = null);
sealed record SubagentItem(string Id, string Kind, int TaskId, string Name, string Status, string Prompt, string Summary, string Device, long Updated, string Model = "", string Effort = "", bool HasHistory = false, string Activity = "");
sealed record ObjectKindCount(string Kind, int Count);
sealed record RuleCodeRef(string Path, int Line, string Kind) { public string Label => Kind == "tag" && Line > 0 ? $"{Path}:{Line}" : Path; }
sealed class AuditStep(string id, string title, string detail, bool enabled = true) { public string Id { get; } = id; public string Title { get; } = title; public string Detail { get; } = detail; public bool Enabled { get; set; } = enabled; }
sealed class CodebaseAuditPlan(string folder, string name, int codeFiles, int totalLoc, int testFiles, int gitCommits, int findingsTotal, bool hasPropertyTests, List<(string Dir, int Files, int Loc)> dirs, List<(string Path, int Loc)> hotspots, List<AuditStep> steps) {
    public string Folder { get; } = folder; public string Name { get; } = name; public int CodeFiles { get; } = codeFiles; public int TotalLoc { get; } = totalLoc; public int TestFiles { get; } = testFiles;
    public int GitCommits { get; } = gitCommits; public int FindingsTotal { get; } = findingsTotal; public bool HasPropertyTests { get; } = hasPropertyTests;
    public List<(string Dir, int Files, int Loc)> Dirs { get; } = dirs; public List<(string Path, int Loc)> Hotspots { get; } = hotspots; public List<AuditStep> Steps { get; } = steps;
}
sealed record RuleItem(int Id, string Text, string Scope, string Code, string CheckCmd = "", string WhenJson = "", int Hits = 0, int Fails = 0, int Overrides = 0, bool Noisy = false, string RefsKey = "", List<RuleCodeRef>? CodeRefs = null, int Acks = 0, int Exposures = 0, string EnforcementMode = "active_guidance", bool UnusedNoise = false) { public bool IsExtension => !string.IsNullOrWhiteSpace(Code); }
sealed record NodeItem(string Name, string Kind, long Seen);
sealed record AlwaysOnItem(string Id, string Name, string Status, long LastRunAt, int PendingEvents, int IntervalHours);
sealed record Fact(string Section, string Key, string Value, DataOrigin? Origin = null, string Category = "", int Exposures = 0, int Acks = 0, int MemId = 0);
sealed record AppItem(string Slug, string Title, string Description);
sealed record HarnessItem(string Name, bool Installed, bool Mcp, bool Hooks);
sealed class LocalThread {
    public int Id { get; init; } public string Provider { get; init; } = ""; public string Cwd { get; init; } = ""; public string Title { get; set; } = "";
    public string? SessionId { get; set; } public bool Running { get; set; } public List<ChatEntry> Log { get; } = [];
}

public sealed partial class MainWindow : Window {
    [DllImport("dwmapi.dll")] private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int val, int size);

    // Hive's look, shared by every surface: obsidian dark, crisp cool text, blue accent, Inter throughout. Dark only.
    private static readonly SolidColorBrush Bg = Hex("#0E0F12"), Side = Hex("#111318"), Card = Hex("#15171C"), HoverBg = Hex("#1D2027"),
        Sel = Hex("#242934"), Line = Hex("#23262F"), Strong = Hex("#353A47"), Fg = Hex("#F3F4F6"), Muted = Hex("#9CA3AF"), Faint = Hex("#6B7280"),
        Honey = Hex("#5B9BF8"), HoneyHi = Hex("#78AEFA"), HoneyInk = Hex("#07101E"), HoneyBg = Hex("#14223B"), Link = Hex("#8AB8FF"),
        Alert = Hex("#F08A6C"), AlertBg = Hex("#2A1814"), AlertLine = Hex("#553026"), Good = Hex("#8FC79A"), GoodBg = Hex("#17251B");
    private static readonly FontFamily Sans = LoadSans(), Mono = new("Cascadia Code, Consolas, Courier New");
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(660) };
    private static readonly HashSet<string> Pending = ["open", "queued", "idle"];
    private static readonly HashSet<string> HiddenWho = ["orchestrator input", "session configuration", "model input", "tool result", "monitor", "context"];
    private static readonly Dictionary<double, ControlTemplate> Templates = [];
    private static readonly Regex Md = new(@"\*\*(.+?)\*\*|`([^`\n]+)`|\[([^\]\n]+)\]\((https?://[^\s)]+)\)|(https?://[^\s<>)\]]+)", RegexOptions.Compiled);
    private const string ExtensionUrl = "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip";

    // Icons are drawn, not typed, so they look the same on every PC.
    private const string IcoSearch = "M2.5,7 A4.5,4.5 0 1 1 11.5,7 A4.5,4.5 0 1 1 2.5,7 Z M10.4,10.4 L13.5,13.5",
        IcoBook = "M8,3.6 C6.6,2.7 4.7,2.4 2.5,2.6 V12.2 C4.7,12 6.6,12.3 8,13.2 C9.4,12.3 11.3,12 13.5,12.2 V2.6 C11.3,2.4 9.4,2.7 8,3.6 Z M8,3.6 V13.2",
        IcoDevices = "M3,3 H9.2 A1.4,1.4 0 0 1 10.6,4.4 V8.6 A1.4,1.4 0 0 1 9.2,10 H3 A1.4,1.4 0 0 1 1.6,8.6 V4.4 A1.4,1.4 0 0 1 3,3 Z M1,12.6 H9.4 M12.4,6 H13.8 A1,1 0 0 1 14.8,7 V12 A1,1 0 0 1 13.8,13 H12.4 A1,1 0 0 1 11.4,12 V7 A1,1 0 0 1 12.4,6 Z",
        IcoPerson = "M1.5,8 A6.5,6.5 0 1 1 14.5,8 A6.5,6.5 0 1 1 1.5,8 Z M6.1,6.6 A1.9,1.9 0 1 1 9.9,6.6 A1.9,1.9 0 1 1 6.1,6.6 Z M4.4,12.4 C5.1,10.9 6.4,10.3 8,10.3 C9.6,10.3 10.9,10.9 11.6,12.4",
        IcoFolder = "M1.8,4.2 A1,1 0 0 1 2.8,3.2 H6 L7.4,4.8 H13.2 A1,1 0 0 1 14.2,5.8 V11.8 A1,1 0 0 1 13.2,12.8 H2.8 A1,1 0 0 1 1.8,11.8 Z",
        IcoPlus = "M8,3.5 V12.5 M3.5,8 H12.5", IcoUp = "M8,13 V3 M3.5,7.5 L8,3 L12.5,7.5", IcoClose = "M4,4 L12,12 M12,4 L4,12",
        IcoOptions = "M2,5 H9 M12,5 H14 M2,11 H4 M7,11 H14 M9,5 A1.5,1.5 0 1 1 12,5 A1.5,1.5 0 1 1 9,5 Z M4,11 A1.5,1.5 0 1 1 7,11 A1.5,1.5 0 1 1 4,11 Z",
        IcoRight = "M6,3.5 L10.5,8 L6,12.5", IcoDown = "M3.5,6 L8,10.5 L12.5,6", IcoCheck = "M3,8.5 L6.5,12 L13,4.5",
        IcoCamera = "M2.2,5.2 H5 L6.2,3.4 H9.8 L11,5.2 H13.8 A1.2,1.2 0 0 1 15,6.4 V12.4 A1.2,1.2 0 0 1 13.8,13.6 H2.2 A1.2,1.2 0 0 1 1,12.4 V6.4 A1.2,1.2 0 0 1 2.2,5.2 Z M8,7 A2.2,2.2 0 1 1 8,11.4 A2.2,2.2 0 1 1 8,7 Z";

    private readonly TextBlock _note = Lbl("", Muted, 12.5), _termHdr = Lbl("", Faint, 11.5), _hint = Lbl("Ask or delegate anything…", Faint, 14.5), _optSummary = Lbl("", Muted, 12.5, m: new(6, 0, 0, 0));
    private readonly StackPanel _chatStack = new() { MaxWidth = 760, Margin = new(28, 18, 28, 12) },
        _pageStack = new() { MaxWidth = 720, Margin = new(28, 0, 28, 30) }, _needsStack = new(), _headTools = Row(0, 0, 0, 0),
        _composerHost = new() { MaxWidth = 760, Margin = new(28, 0, 28, 20) }, _banners = new() { MaxWidth = 760, Margin = new(28, 0, 28, 0) }, _subStack = new();
    private readonly DockPanel _headLeft = new(), _pageHost = new();
    private readonly TextBox _composer = Edit(14.5, true), _ruleIn = Edit(14), _checkIn = Edit(12.5), _termIn = Edit(12.5);
    private readonly TextBox _termOut = ReadBox(Muted, 130);
    private readonly ScrollViewer _chatScroll = Scroller(), _pageScroll = Scroller(), _subScroll = Scroller();
    private readonly Border _termPanel = new() { Background = Hex("#0E0C0A"), BorderBrush = Line, BorderThickness = new(0, 1, 0, 0) },
        _subRail = new() { Width = 310, BorderBrush = Line, BorderThickness = new(1, 0, 0, 0), Background = Bg, Visibility = Visibility.Collapsed };
    private readonly Popup _menu = new() { StaysOpen = false, AllowsTransparency = true, Placement = PlacementMode.Top, VerticalOffset = -6 };
    private Button _send = null!, _optionsBtn = null!, _folderBtn = null!;
    private readonly StackPanel _ruleAdd = new() { MaxWidth = 720, Margin = new(28, 6, 28, 0) };

    private readonly List<ProjectItem> _projects = [];
    private readonly List<TaskItem> _tasks = [];
    private readonly List<RuleItem> _rules = [];
    private readonly List<NodeItem> _nodes = [];
    private readonly List<AlwaysOnItem> _alwaysOn = [];
    private readonly List<Fact> _facts = [];
    private readonly List<ObjectItem> _objects = [];
    private readonly List<ObjectKindCount> _objectKinds = [];
    private readonly List<AppItem> _apps = [];
    private readonly List<ApprovalItem> _approvals = [];
    private readonly HashSet<string> _later = [], _sendingApprovals = [];
    private List<HarnessItem> _harnesses = [];
    private List<string> _buildChanges = [];
    private readonly List<LocalThread> _localThreads = [];
    private readonly Dictionary<string, string> _authCodes = [];
    private readonly HashSet<int> _openSteps = [], _openRefs = [];
    private readonly List<SubagentItem> _subagents = [];
    private readonly HashSet<string> _openSubs = [];
    private string _subSig = "";
    private CodebaseAuditPlan? _auditPlan;
    private List<ProviderInfo> _providers = [new("codex", "Codex", true, false, false, "Checking…"), new("claude", "Claude Code", true, false, false, "Checking…"), new("antigravity", "Antigravity", true, false, false, "Checking…")];
    private readonly Dictionary<string, Dictionary<string, List<string>>> _modelEfforts = [];
    private List<string> EffortsFor(string prov, string model = "") =>
        _modelEfforts.TryGetValue(prov, out var m) ? (m.TryGetValue(model, out var l) && l.Count > 0 ? l : m.TryGetValue("*", out var d) && d.Count > 0 ? d : ["low", "medium", "high"]) : ["low", "medium", "high"];
    private List<ChatEntry> _log = [];

    private string _page = "agents", _selectedProject = "", _runTarget = "all", _provider = "codex", _mode = "build", _effort = "default", _statusNote = "", _boardSig = "", _pageSig = "", _lastChatSig = "",
        _dataTab = "all", _confirmApp = "", _buildNote = "", _serverError = "", _lastFailure = "", _bannerSig = "", _voiceRunOn = "auto", _voiceModel = "";
    private int? _selectedChat, _rawTarget;
    private bool _loadingAuditPlan, _capturing, _voiceLoaded, _voiceVmInstalled, _voiceSaving, _devMode;
    private int _nextLocalId = -1, _confirmRule, _confirmObj, _rulesTab, _stateMisses;
    private long _now;
    private bool _pollingState, _pollingChat, _quitting, _showTerm, _wasWaiting, _planning, _rawActive, _hasOlder, _loadingOlder, _direct, _dashboard = true, _online = true, _startingLocal, _digestOpen, _subRailOpen = true;
    private string _pairTicket = "";
    private readonly List<JsonNode> _rawRows = [];
    private Process? _daemon;
    private System.Windows.Forms.NotifyIcon? _tray;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(3) }, _noteTimer = new() { Interval = TimeSpan.FromSeconds(6) };

    public MainWindow(bool startInBackground = false) {
        Title = "Hive"; Width = 1240; Height = 800; MinWidth = 900; MinHeight = 600; Background = Bg; Foreground = Fg; FontFamily = Sans; FontSize = 13.5; UseLayoutRounding = true;
        SourceInitialized += (_, _) => DarkTitle(this);
        Closing += (_, a) => { if (!_quitting) { a.Cancel = true; Hide(); TrySilentIdleRelaunch(); } };
        Application.Current.DispatcherUnhandledException += (_, a) => { a.Handled = true; SetStatus(a.Exception.Message); };
        BuildUi(); SetupShortcuts(); SetupTray(); StartDaemon(); StartIdleUpdateWatcher();
        SystemEvents.PowerModeChanged += OnPowerModeChanged;
        _noteTimer.Tick += (_, _) => SetStatus("");
        _timer.Tick += async (_, _) => { await RefreshStateAsync(); await RefreshChatAsync(); };
        _timer.Start();
        if (!startInBackground) Loaded += async (_, _) => { if (_page == "chat") _composer.Focus(); await RefreshAllAsync(); };
    }

    private static string HomeDir => Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
    private string ActiveCwd => _projects.FirstOrDefault(x => x.Slug == _selectedProject && !string.IsNullOrWhiteSpace(x.Path) && Directory.Exists(x.Path))?.Path ?? (Directory.Exists(Path.Combine(HomeDir, "hive")) ? Path.Combine(HomeDir, "hive") : HomeDir);
    private bool InFolder => _page == "chat" && (_runTarget == "local" || _selectedChat is < 0);
    private bool VmConnected => _online && (IsRemoteNode || _nodes.Any(n => n.Kind == "vm" && _now - n.Seen < 90_000));
    private bool Waiting => _selectedChat is { } id
        ? (id < 0 ? _localThreads.FirstOrDefault(x => x.Id == id)?.Running ?? false : _tasks.FirstOrDefault(x => x.Id == id)?.Status == "working")
        : !_direct && _runTarget == "all" && _planning;
    private bool OnBoard => _page == "chat" && _dashboard && _selectedChat == null;
    private IEnumerable<TaskItem> BoardTasks => _tasks.Where(t => t.Status != "dropped" && !(t.IsBackgroundService && t.Status != "needs"));
    private ILookup<int, TaskItem> GroupedSessions() {
        var live = BoardTasks.ToList();
        var ids = live.Select(t => t.Id).ToHashSet();
        static int Rank(TaskItem t) => t.Status switch { "needs" => 0, "working" => 1, "idle" or "open" or "queued" => 2, "done" => 3, _ => 4 };
        return live.Where(t => !(t.ParentTaskId > 0 && t.ParentTaskId != t.Id && ids.Contains(t.ParentTaskId) && t.Status != "needs"))
            .OrderByDescending(t => t.Updated).GroupBy(t => t.SessionKey).Select(g => g.MinBy(Rank)!).ToLookup(Rank);
    }
    private string ApprovalKey(ApprovalItem a) => BoardTasks.FirstOrDefault(t => t.Id == a.Task)?.SessionKey ?? "approval:" + a.Id;
    private int NeedsCount => BoardTasks.Where(t => t.Status == "needs").Select(t => t.SessionKey).Union(_approvals.Select(ApprovalKey)).Count();
    private int ActiveAgentsCount => BoardTasks.Where(t => t.Status is "needs" or "working").Select(t => t.SessionKey).Union(_approvals.Select(ApprovalKey)).Count();
    private string HeaderTitle() => _selectedChat is { } id ? (id < 0 ? _localThreads.FirstOrDefault(x => x.Id == id)?.Title ?? "" : _tasks.FirstOrDefault(x => x.Id == id)?.DisplayTitle ?? $"Objective #{id}")
            : _runTarget == "local" ? _projects.FirstOrDefault(x => x.Slug == _selectedProject)?.Title ?? "This PC" : _direct ? "New agent" : "Hive";

    private void BuildUi() {
        var root = new DockPanel { AllowDrop = true };
        root.PreviewDragOver += (_, e) => { e.Effects = e.Data.GetDataPresent(DataFormats.FileDrop) ? DragDropEffects.Copy : DragDropEffects.None; e.Handled = true; };
        root.PreviewDrop += (_, e) => { if (e.Data.GetData(DataFormats.FileDrop) is string[] paths) AttachFiles(paths); e.Handled = true; };

        var head = new DockPanel { Height = 56, Margin = new(16, 0, 16, 0) };
        AddDock(head, Dock.Right, _headTools); head.Children.Add(_headLeft);
        AddDock(root, Dock.Top, head); AddDock(root, Dock.Top, Hair());
        _note.Visibility = Visibility.Collapsed; _note.HorizontalAlignment = HorizontalAlignment.Center; AddDock(root, Dock.Top, _note);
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
        _composer.TextChanged += (_, _) => { UpdateSend(); if (!_suppressDraft) SaveDraft(ActiveDraftKey, _composer.Text); };
        _composer.PreviewKeyDown += async (_, a) => {
            if (a.Key == Key.Enter && Keyboard.Modifiers == ModifierKeys.None) { a.Handled = true; await SendAsync(); return; }
            if (a.Key == Key.V && Keyboard.Modifiers == ModifierKeys.Control) {
                if (Clipboard.ContainsFileDropList()) { AttachFiles(Clipboard.GetFileDropList().Cast<string>()); a.Handled = true; return; }
                if (Clipboard.ContainsImage() && (!Clipboard.ContainsText() || string.IsNullOrWhiteSpace(Clipboard.GetText()))) {
                    try {
                        var img = Clipboard.GetImage(); var enc = new PngBitmapEncoder(); enc.Frames.Add(BitmapFrame.Create(img));
                        var path = Path.Combine(Path.GetTempPath(), $"hive-paste-{Guid.NewGuid():N}.png");
                        using (var fs = File.Create(path)) enc.Save(fs);
                        AttachFiles([path]); a.Handled = true;
                    } catch { SetStatus("Couldn't read pasted picture"); }
                }
            }
        };
        _send = Hand(new Button { Width = 30, Height = 30, BorderThickness = new(0), Template = Tpl(15), HorizontalContentAlignment = HorizontalAlignment.Center });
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
        var body = new Grid(); _chatScroll.Content = _chatStack; _subScroll.Content = _subStack; _subRail.Child = _subScroll;
        body.Children.Add(_chatScroll); body.Children.Add(_pageHost);
        var stage = new DockPanel(); AddDock(stage, Dock.Right, _subRail); stage.Children.Add(body);
        center.Children.Add(stage); root.Children.Add(center);
        Content = root; UpdateSend(); Render();
    }

    // Where you are.
    private void ResetRemoteChat() { _rawRows.Clear(); _rawActive = false; _rawTarget = null; _hasOlder = false; _loadingOlder = false; _lastChatSig = ""; _log = []; _openSteps.Clear(); _subagents.Clear(); _openSubs.Clear(); _subSig = ""; _openSubId = null; _openSubLog = []; _direct = false; _auditPlan = null; }
    private Task OpenHiveAsync() => ShowPageAsync("agents");
    private readonly Dictionary<string, string> _drafts = [];
    private CancellationTokenSource? _draftCts;
    private bool _suppressDraft;
    private string ActiveDraftKey => _selectedChat is { } id ? $"chat:{id}" : _runTarget == "local" && _selectedProject.Length > 0 ? $"folder:{_selectedProject}" : "chat:new";
    private void RestoreDraft() { _suppressDraft = true; _composer.Text = _drafts.GetValueOrDefault(ActiveDraftKey, ""); _suppressDraft = false; UpdateSend(); }
    private void SaveDraft(string key, string text) {
        if (string.IsNullOrWhiteSpace(text)) _drafts.Remove(key); else _drafts[key] = text;
        _draftCts?.Cancel(); var cts = _draftCts = new CancellationTokenSource();
        _ = Task.Delay(350, cts.Token).ContinueWith(_ => Dispatcher.InvokeAsync(() => ApiAsync("POST", "/api/drafts", new { key, text })), TaskContinuationOptions.OnlyOnRanToCompletion);
    }
    private Task OpenHomeAsync(bool board, bool direct = false) {
        _page = "chat"; _runTarget = "all"; _selectedProject = ""; _selectedChat = null; _dashboard = board;
        ResetRemoteChat(); _direct = direct; RestoreDraft(); Render(); if (board) _chatScroll.ScrollToTop(); return direct ? Task.CompletedTask : RefreshChatAsync();
    }
    private async Task OpenTaskAsync(int id) { _page = "chat"; _runTarget = "all"; _selectedChat = id; _dashboard = true; ResetRemoteChat(); RestoreDraft(); Render(); _chatScroll.ScrollToTop(); await RefreshChatAsync(); }
    private Task OpenFolderAsync(string slug, bool direct = false) { _page = "chat"; _runTarget = "local"; _selectedProject = slug; _selectedChat = null; _dashboard = true; ResetRemoteChat(); _direct = direct; RestoreDraft(); Render(); return Task.CompletedTask; }
    private Task FolderPillAsync() => _runTarget == "local" ? OpenHiveAsync() : AddProjectFolderAsync(true);   // + Folder attaches, × detaches
    private Task OpenLocal(LocalThread lt) {
        _page = "chat"; _runTarget = "local"; _dashboard = false; _provider = lt.Provider; _selectedProject = _projects.FirstOrDefault(x => x.Path == lt.Cwd)?.Slug ?? _selectedProject;
        _selectedChat = lt.Id; ResetRemoteChat(); _log = [.. lt.Log]; Render(); return Task.CompletedTask;
    }
    private async Task ShowPageAsync(string page) {
        _page = page; _confirmRule = 0; _confirmApp = ""; _pageSig = ""; Render(); await RefreshStateAsync();
        if (page == "devices") await Task.WhenAll(DetectHarnessesAsync(), LoadChangelogAsync(), LoadVoiceStatusAsync());
    }
    private Task ToggleTerminal() { _showTerm = !_showTerm; _termHdr.Text = ActiveCwd; Render(false); if (_showTerm) _termIn.Focus(); return Task.CompletedTask; }

    private void SetupShortcuts() => PreviewKeyDown += async (_, a) => {
        if (Keyboard.Modifiers != ModifierKeys.Control) return;
        switch (a.Key) {
            case Key.K: a.Handled = true; await SearchAsync(); break;
            case Key.N: a.Handled = true; await OpenHiveAsync(); break;
            case Key.O: a.Handled = true; await AddProjectFolderAsync(); break;
            case Key.J when InFolder: a.Handled = true; await ToggleTerminal(); break;
            case Key.R: a.Handled = true; await RefreshAllAsync(); break;
        }
    };

    private void SetupTray() {
        var menu = new System.Windows.Forms.ContextMenuStrip();
        menu.Items.Add("Open Hive", null, (_, _) => Dispatcher.Invoke(ShowHive));
        menu.Items.Add("Quit Hive", null, (_, _) => Dispatcher.Invoke(QuitApp));
        System.Drawing.Icon? own = null;   // Hive's own icon, the one the app itself carries
        try { own = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath ?? ""); } catch { }
        _tray = new System.Windows.Forms.NotifyIcon { Text = "Hive", Icon = own ?? System.Drawing.SystemIcons.Application, ContextMenuStrip = menu, Visible = true };
        _tray.DoubleClick += (_, _) => Dispatcher.Invoke(ShowHive);
    }

    private void ShowHive() { Show(); if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal; Activate(); }

    private void StartDaemon() {
        var exe = new[] { Path.Combine(AppContext.BaseDirectory, "hive.exe"), Path.Combine(AppContext.BaseDirectory, "hive-windows.exe") }.FirstOrDefault(File.Exists);
        if (exe != null) try { _daemon = Process.Start(new ProcessStartInfo(exe, "daemon") { UseShellExecute = false, CreateNoWindow = true }); } catch { }
    }

    private void QuitApp() {
        _quitting = true; _timer.Stop();
        SystemEvents.PowerModeChanged -= OnPowerModeChanged;
        try { if (_daemon is { HasExited: false }) _daemon.Kill(true); } catch { }
        if (_tray != null) { _tray.Visible = false; _tray.Dispose(); }
        Application.Current.Shutdown();
    }
    private void OnPowerModeChanged(object? s, PowerModeChangedEventArgs e) {
        if (e.Mode is PowerModes.Suspend or PowerModes.Resume)
            _ = Dispatcher.InvokeAsync(() => ApiAsync("POST", "/api/life/sync", new { kind = "life_pulse", @event = e.Mode == PowerModes.Suspend ? "sleep" : "wake", at = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() }));
    }

    private static readonly object NodeConfLock = new();
    private static (DateTime Mtime, long Len, (string BaseUrl, string Token)? Conf)? _nodeConfCache;

    private static (string BaseUrl, string Token)? LoadNodeConf() {
        try {
            var path = Path.Combine(HomeDir, ".config", "hive", "node.json");
            var info = new FileInfo(path);
            if (!info.Exists) { lock (NodeConfLock) _nodeConfCache = null; return null; }
            var (mtime, len) = (info.LastWriteTimeUtc, info.Length);
            lock (NodeConfLock) if (_nodeConfCache is { } c && c.Mtime == mtime && c.Len == len) return c.Conf;
            using var doc = JsonDocument.Parse(File.ReadAllText(path));
            var srv = (doc.RootElement.GetProperty("server").GetString() ?? "").Trim().TrimEnd('/');
            var tok = doc.RootElement.GetProperty("token").GetString() ?? "";
            var isHttp = srv.StartsWith("https://", StringComparison.OrdinalIgnoreCase) || srv.StartsWith("http://", StringComparison.OrdinalIgnoreCase);
            (string BaseUrl, string Token)? conf = !isHttp || string.IsNullOrEmpty(tok) ? null : (srv, tok);
            lock (NodeConfLock) _nodeConfCache = (mtime, len, conf);
            return conf;
        } catch { return null; }
    }

    // Cached by node.json mtime, so a server started or paired meanwhile is used at once; why a call failed feeds the offline banner.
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
    private static long Val(JsonNode? v) {
        try { return v is JsonValue jv ? (jv.TryGetValue<long>(out var l) ? l : jv.TryGetValue<double>(out var d) ? (long)d : 0) : 0; } catch { return 0; }
    }
    private static long Num(JsonNode? n, string key) => Val(n?[key]);

    private Task RefreshAllAsync() => Task.WhenAll(RefreshProvidersAsync(), RefreshStateAsync(), RefreshChatAsync());

    private void ApplyAccounts(JsonNode? node) {
        if (node is not JsonObject || node["accounts"] is not JsonArray arr) return;
        var next = arr.Select(a => {
            var l = a is JsonObject ? a["login"] : null;
            return new ProviderInfo(Str(a, "id"), Str(a, "label"), Flag(a, "installed"), Flag(a, "signed_in"), Flag(a, "default"), Str(a, "detail"),
                Str(l, "url"), Str(l, "code"), Str(l, "error"), Flag(l, "needs_code"), Str(l, "state") == "pending");
        }).ToList();
        var changed = !next.SequenceEqual(_providers); _providers = next;
        if (node["efforts"] is JsonObject eo) {
            _modelEfforts.Clear();
            foreach (var (pk, pv) in eo) if (pv is JsonObject po) {
                var dm = new Dictionary<string, List<string>>();
                foreach (var (mk, mv) in po) if (mv is JsonArray ma) dm[mk] = ma.Select(x => x?.GetValue<string>() ?? "").Where(x => x.Length > 0).ToList();
                _modelEfforts[pk] = dm;
            }
        }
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

    private static TaskItem ParseTask(JsonNode? n, Dictionary<int, long> usageMap, Dictionary<int, long> prevTok) {
        var tid = (int)Num(n, "id"); var aid = (int)Num(n, "agent_id"); var at = Num(n, "updated");
        var tc = (int)Num(n, "tool_calls");
        if (tc <= 0) tc = n?["tools_used"] is JsonArray tua ? tua.Count : (int)Num(n, "tools_used");
        var ci = n?["context_inject"] as JsonObject;
        if (ci == null && Str(n, "context_inject") is { Length: > 0 } rawCi) try { ci = JsonNode.Parse(rawCi) as JsonObject; } catch { }
        var ruleIds = (ci?["rule_ids"] as JsonArray ?? ci?["rules"] as JsonArray ?? n?["rules_injected"] as JsonArray)?.Select(x => (int)Val(x)).Where(x => x > 0).ToList() ?? [];
        var ruleCount = Math.Max(ruleIds.Count, Math.Max((int)Num(ci, "count"), (int)Num(n, "rules_injected")));
        var rawTok = Num(n, "tokens") is > 0 and var t1 ? t1 : Num(n, "total_tokens") is > 0 and var t2 ? t2 : Num(n?["usage"], "total");
        if (rawTok <= 0 && n?["tokens"] is JsonObject to) rawTok = Num(to, "total") is > 0 and var tt ? tt : Num(to, "input") + Num(to, "output");
        if (rawTok <= 0) usageMap.TryGetValue(aid, out rawTok);
        var tok = rawTok > 0 ? rawTok : prevTok.GetValueOrDefault(tid);
        var clarify = n?["clarify"]?["options"] is JsonArray ca ? ca.Select((o, i) => new ClarifyOpt(i, Str(o, "label"), Str(o, "detail"), Flag(o, "recommended"))).Where(o => o.Label.Length > 0).ToList() : null;
        return new(tid, Str(n, "title"), Str(n, "status"), Str(n, "project"), Summary(Str(n, "need")), at > 0 ? at : Num(n, "at"), Str(n, "mode"),
            aid, Str(n, "agent_role"), Str(n, "agent_kind"), Str(n, "agent_name"), tc, (int)Num(n, "tool_errors"),
            Summary(Str(n, "quote")), Summary(Str(n, "outcome")), Summary(Str(n, "progress")), Num(n, "has_view") != 0,
            Str(n, "last_log_who") is "command" or "tool-item" ? "" : Summary(Str(n, "last_log")), Summary(Str(n, "why")), Num(n, "request_id"),
            (int)Num(n, "checks_passed"), (int)Num(n, "checks_failed"), Str(n, "diff_stat").Trim(), Str(ci, "trigger"), Str(ci, "note").Trim(),
            string.Join(", ", ruleIds.Select(id => $"R{id}")), ruleCount, tok, Str(n, "device"), Str(n, "session_title"), (int)Num(n, "parent_task_id"),
            Str(n, "provider") is { Length: > 0 } pv ? pv : Str(n, "agent_kind"), Str(n, "agent_model"), Str(n, "agent_effort"), clarify, n?["needs_is_error"] is JsonValue nv && nv.TryGetValue<bool>(out var ne) ? ne : null, Flag(n, "is_system_service"), Num(n, "reviewed_at"), (int)Num(n, "unread_updates"));
    }

    private static DataOrigin ParseOrigin(JsonNode? o) => o is JsonObject ? new((int)Num(o, "task_id"), Str(o, "session_title"), Str(o, "source"), Str(o, "context"), Num(o, "recorded_at")) : DataOrigin.Empty;
    private static ObjectItem ParseObjItem(JsonNode? n) {
        var d = n?["data"] as JsonObject;
        var kind = Str(n, "kind");
        var sum = kind == "transcript" ? "" : (Str(n, "summary") is { Length: > 0 } sv ? sv : FormatObjectSummary(kind, d));
        return new((int)Num(n, "id"), kind, Str(n, "scope"), Str(n, "status"), Str(n, "title"), sum, Flag(n, "has_view"),
            Str(d, "text"), Num(n, "updated"), Str(d, "why"), Str(d, "action"), Str(n, "action_label"), Str(n, "action_summary"), ParseOrigin(n?["origin"] ?? d?["_origin"]));
    }

    private static List<RuleItem> ParseRules(JsonArray rs) {
        var list = new List<RuleItem>();
        foreach (var n in rs) {
            if (n is not JsonObject o || (o["active"] != null && Num(n, "active") == 0)) continue;
            var refs = (o["code_refs"] as JsonArray)?.Select(rf => new RuleCodeRef(Str(rf, "path").Trim(), (int)Num(rf, "line"), Str(rf, "kind").Trim()))
                .Where(rf => rf.Path.Length > 0).ToList() ?? [];
            list.Add(new((int)Num(n, "id"), Str(n, "text"), Str(n, "scope"), Str(n, "code"), Str(n, "check_cmd").Trim(), Str(n, "when_json").Trim(),
                (int)Num(n, "hits"), (int)Num(n, "fails"), (int)Num(n, "overrides"), Flag(n, "noisy") || Num(n, "noisy") != 0,
                string.Join(",", refs.Select(rf => rf.Label)), refs, (int)Num(n, "acks"), Math.Max((int)Num(n, "exposures"), (int)Num(n, "hits")), Str(n, "enforcement_mode") is { Length: > 0 } em ? em : "active_guidance", Flag(n, "unused_noise") || Num(n, "unused_noise") != 0));
        }
        return list;
    }

    private async Task RefreshStateAsync() {
        if (_pollingState) return; _pollingState = true;
        try {
            var state = await ApiAsync("GET", "/api/state?view=dashboard");
            _stateMisses = state is JsonObject ? 0 : _stateMisses + 1;   // offline only after two misses in a row, so one slow poll never flashes the banner
            _online = _stateMisses < 2; _serverError = _online ? "" : _lastFailure;
            if (state is JsonObject obj) {
                _projects.Clear();
                if (obj["projects"] is JsonArray ps) foreach (var n in ps) { var slug = Str(n, "slug"); var title = Str(n, "title"); _projects.Add(new(slug, string.IsNullOrWhiteSpace(title) ? slug : title, Str(n, "path"))); }
                var usageMap = new Dictionary<int, long>();
                if (obj["agents"] is JsonArray ags) foreach (var a in ags) {
                    var aid = (int)Num(a, "id"); if (aid <= 0 || Str(a, "usage") is not { Length: > 0 } raw) continue;
                    try {
                        if (JsonNode.Parse(raw) is JsonObject uo) {
                            var sum = uo.Sum(kv => Num(kv.Value, "total"));
                            if (sum > 0) usageMap[aid] = sum;
                        }
                    } catch { }
                }
                var prevTok = _tasks.GroupBy(t => t.Id).ToDictionary(g => g.Key, g => g.Max(t => t.Tokens));
                _tasks.Clear();
                if (obj["tasks"] is JsonArray ts) foreach (var n in ts) _tasks.Add(ParseTask(n, usageMap, prevTok));
                if (obj["rules"] is JsonArray srs && _page != "rules") { _rules.Clear(); _rules.AddRange(ParseRules(srs)); }
                _approvals.Clear();
                if (obj["approvals"] is JsonArray apr) foreach (var n in apr) if (Str(n, "status") == "pending") {
                    bool? canAlways = n?["can_always_allow"] is JsonValue cv ? (cv.TryGetValue<bool>(out var cb) ? cb : Val(cv) != 0) : null;
                    _approvals.Add(new(Str(n, "id"), (int)Num(n, "task_id"), Str(n, "tool"), Str(n, "action"), Str(n, "summary"), Str(n, "target_app"), Str(n, "target_url"), Str(n, "task_title"), n?["detail"]?.ToString(), canAlways));
                }
                _nodes.Clear();
                if (obj["nodes"] is JsonArray ns) foreach (var n in ns) _nodes.Add(new(Str(n, "name"), Str(n, "kind"), Num(n, "seen")));
                _alwaysOn.Clear();
                if (obj["always_on_agents"] is JsonArray ao) foreach (var a in ao) if (Str(a, "id").Length > 0) _alwaysOn.Add(new(Str(a, "id"), Str(a, "name"), Str(a, "status"), Num(a, "last_run_at"), (int)Num(a, "pending_events"), (int)Num(a, "interval_hours")));
                _objects.Clear();
                if (obj["objects"] is JsonArray objs) foreach (var n in objs) _objects.Add(ParseObjItem(n));
                _objectKinds.Clear();
                if (obj["object_kinds"] is JsonArray oks) foreach (var n in oks) if (Str(n, "kind").Length > 0) _objectKinds.Add(new(Str(n, "kind"), (int)Num(n, "count")));
                _apps.Clear();
                if (obj["apps"] is JsonArray aps) foreach (var n in aps) _apps.Add(new(Str(n, "slug"), Str(n, "title"), Str(n, "description")));
                _planning = Flag(obj, "planning"); _devMode = Flag(obj, "developer_mode");
                _lifePlanner = obj["life_planner"] as JsonObject; _lifePlannerJson = _lifePlanner?.ToJsonString() ?? "";
                _now = Num(obj, "now");
            }
            if (_now <= 0) _now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            if (BannerSig() != _bannerSig) RenderBanners();
            if (_page == "accounts") await RefreshProvidersAsync();
            if (_page == "devices" && !_voiceLoaded) await LoadVoiceStatusAsync();
            if (_page == "rules" && await ApiAsync("GET", "/api/rules") is JsonArray rs) { _rules.Clear(); _rules.AddRange(ParseRules(rs)); }
            if (_page is "rules" or "knowledge" && await ApiAsync("GET", "/api/knowledge/health") is JsonObject hlth) _kbHealth = hlth;
            if (_page == "knowledge") {
                if (_objectKinds.FirstOrDefault(k => k.Kind == "transcript") is { Count: > 0 } tc && _objects.Count(o => o.Kind == "transcript") < tc.Count
                    && await ApiAsync("GET", "/api/objects?kind=transcript&limit=60") is JsonObject tr && tr["objects"] is JsonArray trs) {
                    var seenIds = _objects.Select(o => o.Id).ToHashSet();
                    foreach (var t in trs) { var item = ParseObjItem(t); if (seenIds.Add(item.Id)) _objects.Add(item); }
                }
                if (await ApiAsync("GET", "/api/memory") is JsonObject mem) {
                    _facts.Clear();
                    foreach (var (sec, name) in new[] { ("profile", "Facts"), ("contacts", "Contacts"), ("playbooks", "Playbooks") })
                        if (mem[sec] is JsonArray rows) foreach (var r in rows) {
                            var raw = Str(r, "key");
                            if (sec == "profile" && (raw.StartsWith("ledger:", StringComparison.Ordinal) || raw == "chat.selection")) continue;   // Hide internal profile keys from Data.
                            string first(params string[] keys) => keys.Select(k => Str(r, k)).FirstOrDefault(v => v.Length > 0) ?? "";
                            var key = raw.Replace('_', ' '); if (key.Length == 0) key = first("name", "title", "host");
                            var value = first("value", "steps"); if (value.Length == 0) value = string.Join(" · ", new[] { "relation", "email", "phone", "org", "notes" }.Select(k => Str(r, k)).Where(v => v.Length > 0));
                            _facts.Add(new(name, key, value, ParseOrigin(r?["origin"]), Str(r, "category"), (int)Num(r, "exposures"), (int)Num(r, "acks"), (int)Num(r, "id")));
                        }
                }
                await LoadCredentialsAsync();
            }
            var boardSig = $"{_planning}|{_now / 60_000}|{_bannerSig}|{string.Join("|", _tasks)}|{_lifePlannerJson}";
            if (boardSig != _boardSig) {
                _boardSig = boardSig; RenderHeader(); RenderNeeds();
                if (_page == "chat" && (_dashboard || Waiting != _wasWaiting)) RenderChat(false);
            }
            var pageSig = $"{_page}|{_rulesTab}|{_dataTab}|{VmConnected}|{_pairTicket}|{string.Join(",", _openRefs.Order())}|{_showManager}|{_managerSec}|{_managerBusy}|{_usageKey}|{_usageLoading}|{_kbHealth?.ToJsonString().Length ?? 0}|{_voiceLoaded}|{_voiceVmInstalled}|{_voiceSaving}|{_voiceRunOn}|{_voiceModel}|{_devMode}|{_lifePlannerJson}|" + string.Join("|", _page switch {
                "rules" => _rules.Select(x => $"{x.Id}{x.Text}{x.Scope}{x.IsExtension}{x.CheckCmd}{x.WhenJson}{x.Hits}{x.Fails}{x.Overrides}{x.Noisy}{x.Acks}{x.Exposures}{x.EnforcementMode}{x.UnusedNoise}{x.RefsKey}"),
                "knowledge" => _facts.Select(x => $"{x.Key}{x.Value}{x.Category}{x.Exposures}{x.Acks}{x.Origin?.Label}").Concat(_objects.Select(o => $"{o.Id}{o.Kind}{o.Title}{o.Status}{o.Summary}{o.Text}{o.Origin?.Label}")).Concat(_creds.Select(c => $"{c.Kind}{c.Site}{c.User}{c.Label}")).Append($"{_showLearn}{_showAddLogin}{_kbOpenId}"),
                "devices" => _nodes.Select(x => $"{x.Name}{x.Kind}{(_now - x.Seen) / 60_000}"),
                "apps" => _apps.Select(x => x.Slug + x.Title + x.Description), "agents" => new[] { boardSig }, _ => Enumerable.Empty<string>()
            });
            // An approval being answered on Agents keeps its typing; the page redraws once focus leaves.
            if (pageSig != _pageSig && !((_page is "agents" or "knowledge") && _pageStack.IsKeyboardFocusWithin && Keyboard.FocusedElement is TextBox or PasswordBox)) { _pageSig = pageSig; if (_page is "agents" or "rules" or "knowledge" or "devices" or "apps") RenderPage(); }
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
            var who = Str(r, "who"); var text = who == "session input" ? Str(r, "text") : Regex.Replace(Str(r, "text"), "<!--[\\s\\S]*?-->", "").Trim();
            if (HiddenWho.Contains(who) || text.Length == 0) continue;
            if (who is ("agent" or "progress" or "needs you" or "done") && text.StartsWith('{') && Summary(text).Length == 0) continue;
            if (who == "subagent") {
                var subLine = FormatSubagentLog(text);
                if (subLine.Length > 0) list.Add(new("subagent", subLine));
                continue;
            }
            if (who == "files") {
                var (fl, fd) = FormatFilesStep(text);
                if (fl.Length > 0) list.Add(new("tool", fl, 0, "", fd));
                continue;
            }
            if (who is not ("tool-item" or "tool" or "gate" or "image" or "command")) {
                int tid = inTask ? 0 : (int)Num(r, "task_id"); var tag = "";
                if (tid > 0) {
                    var title = Str(r, "task_title"); var lead = $"Task #{tid} ({title}) ";
                    if (text.StartsWith(lead, StringComparison.Ordinal)) text = text[lead.Length..];
                    if (text.StartsWith("done: ", StringComparison.Ordinal)) { text = text[6..]; who = "done"; }
                    tag = title.Length == 0 ? $"Task #{tid}" : title;
                }
                list.Add(new(who, text, tid, tag, Origin: (int)Num(r, "task_id"), LogId: Num(r, "id"), Truncated: Flag(r, "truncated"))); continue;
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
            JsonArray? rows;
            if (target is > 0) {
                var resp = await ApiAsync("GET", $"/api/tasks/{target}?session=1&after={after}");
                rows = resp?["log"] as JsonArray;
                if (resp?["subagents"] is JsonArray sa) UpdateSubagents(target.Value, sa);
                if (Num(resp?["usage"], "total") is > 0 and var tok && _tasks.FindIndex(x => x.Id == target) is >= 0 and var ti && tok > _tasks[ti].Tokens) {
                    _tasks[ti] = _tasks[ti] with { Tokens = tok };
                    if (_page == "chat" && _selectedChat == target && _dashboard) RenderChat(false);
                }
            } else rows = await ApiAsync("GET", after > 0 ? $"/api/orchestrator?after={after}" : "/api/orchestrator?page=recent") as JsonArray;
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

    private async Task LoadChangelogAsync() { if (await ApiAsync("GET", "/api/changelog") is JsonObject r) ShowBuild("What’s in this build", r); }
    private void ShowBuild(string note, JsonNode r) {
        _buildNote = note; _buildChanges = r["changes"] is JsonArray a ? a.Select(x => x is JsonValue v && v.TryGetValue<string>(out var c) ? c : "").Where(c => c.Length > 0).ToList() : [];
        if (_page == "devices") RenderPage();
    }
    private void ApplyVoiceStatus(JsonNode? res) {
        if (res is not JsonObject obj) return;
        _voiceLoaded = true; _voiceVmInstalled = Flag(obj, "vm_installed"); _voiceModel = Str(obj, "model");
        if (obj["settings"] is JsonObject st) {
            if (Str(st, "run_on") is { Length: > 0 } ro) _voiceRunOn = ro;
            if (Str(st, "model") is { Length: > 0 } m) _voiceModel = m;
        }
    }
    private async Task LoadVoiceStatusAsync() { ApplyVoiceStatus(await ApiAsync("GET", "/api/voice/status")); if (_page == "devices") RenderPage(); }
    private async Task SetVoiceRunOnAsync(string runOn) {
        if (_voiceSaving || runOn == _voiceRunOn) return;
        _voiceSaving = true; RenderPage();
        try {
            var res = await ApiAsync("POST", "/api/voice/settings", new { run_on = runOn });
            if (res != null) { ApplyVoiceStatus(res); SetStatus($"Voice set to {runOn}"); }
        } finally { _voiceSaving = false; if (_page == "devices") RenderPage(); }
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

    private async Task RunTerminalCommandAsync() {
        var cmd = _termIn.Text.Trim(); if (string.IsNullOrEmpty(cmd)) return;
        var cwd = ActiveCwd; _termIn.Text = ""; _termOut.AppendText($"{(_termOut.Text.Length > 0 ? "\n" : "")}$ {cmd}\n");
        var (_, outp) = await Task.Run(() => RunSync("powershell.exe", ["-NoProfile", "-Command", cmd], cwd));
        _termOut.AppendText(outp + (outp.EndsWith('\n') ? "" : "\n")); _termOut.ScrollToEnd();
    }

    private static string? HiveExe => new[] { Path.Combine(AppContext.BaseDirectory, "hive.exe"), Path.Combine(AppContext.BaseDirectory, "hive-windows.exe"), FindCli("hive") }.FirstOrDefault(x => x != null && File.Exists(x));

    private bool IsRemoteNode => LoadNodeConf()?.BaseUrl is { Length: > 0 } u && !u.StartsWith("http://127.0.0.1:8790", StringComparison.OrdinalIgnoreCase) && !u.StartsWith("http://localhost:8790", StringComparison.OrdinalIgnoreCase);
    private bool HasSavedVmBackup => !IsRemoteNode && File.Exists(Path.Combine(HomeDir, ".config", "hive", "node-vm-backup.json"));
    private async Task ReconnectVmAsync() {
        if (_startingLocal || HiveExe is not { } bin) return;
        _startingLocal = true; RenderBanners(); SetStatus("Reconnecting to Cloud VM…");
        var (ok, outp) = await Task.Run(() => RunSync(bin, ["reconnect-vm"], HomeDir)); lock (NodeConfLock) _nodeConfCache = null;
        _startingLocal = false; RenderBanners(); SetStatus(ok ? "Reconnected to Cloud VM." : outp.Replace("\r", "").Replace('\n', ' ').Trim()); await RefreshAllAsync();
    }
    private async Task RunLocallyAsync() {
        if (_startingLocal || HiveExe is not { } bin) { if (HiveExe == null) SetStatus("Hive's helper is missing. Install Hive again."); return; }
        _startingLocal = true; RenderBanners(); SetStatus("Starting Hive on this PC…"); var said = "";
        try {
            using var p = Process.Start(MakeCliStartInfo(bin, ["local-start"], HomeDir)) ?? throw new IOException("Couldn't start Hive's helper.");
            p.StandardInput.Close(); var output = Task.WhenAll(p.StandardOutput.ReadToEndAsync(), p.StandardError.ReadToEndAsync());
            using (var cts = new CancellationTokenSource(TimeSpan.FromMinutes(5))) await p.WaitForExitAsync(cts.Token);
            await Task.WhenAny(output, Task.Delay(1000));
            if (p.ExitCode != 0) said = (output.IsCompletedSuccessfully ? string.Concat(output.Result).Trim() : "") is { Length: > 0 } err ? err : "Couldn't start Hive on this PC.";
        } catch (Exception e) { said = e is OperationCanceledException ? "Starting Hive on this PC took too long." : e.Message; }
        lock (NodeConfLock) _nodeConfCache = null; said = said.Replace("\r", "").Replace('\n', ' '); _startingLocal = false; RenderBanners(); SetStatus(said.Length > 110 ? said[..110] : said); await RefreshAllAsync();
    }
    private async Task RetryAsync() { SetStatus("Checking…"); await RefreshAllAsync(); SetStatus(_online ? "" : "Still offline."); }

    private async Task ConnectAllHarnessesAsync() {
        if (HiveExe is not { } bin) { SetStatus("Hive's helper is missing. Install Hive again."); return; }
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
    private async Task CaptureScreenshotAsync() {
        if (_capturing) return;
        _capturing = true;
        try {
            var screen = System.Windows.Forms.Screen.PrimaryScreen;
            if (screen == null || screen.Bounds.Width <= 0 || screen.Bounds.Height <= 0) { SetStatus("No screen found."); return; }
            var b = screen.Bounds;
            var path = Path.Combine(Path.GetTempPath(), $"screenshot-{DateTime.Now:yyyyMMdd-HHmmss-fff}.png");
            await Task.Run(() => {
                using var bmp = new System.Drawing.Bitmap(b.Width, b.Height);
                using (var g = System.Drawing.Graphics.FromImage(bmp))
                    g.CopyFromScreen(b.Left, b.Top, 0, 0, b.Size, System.Drawing.CopyPixelOperation.SourceCopy);
                bmp.Save(path, System.Drawing.Imaging.ImageFormat.Png);
            });
            if (_page != "chat" || OnBoard) await OpenHomeAsync(false);
            AttachFiles([path]); _composer.Focus(); SetStatus("Screenshot attached");
        } catch (Exception e) { SetStatus("Screenshot failed: " + e.Message); }
        finally { _capturing = false; }
    }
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
        var local = tid is < 0 || (!VmConnected && tid == null && canLocal);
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
                var onDev = VmConnected && _runTarget == "local" && !string.IsNullOrEmpty(ActiveCwd);
                var ok = tid is > 0 ? await ApiAsync("POST", $"/api/tasks/{tid}/message", new { text, mode = _mode }, 30)
                    : fresh ? await ApiAsync("POST", "/api/sessions", new { prompt = text, mode = _mode, provider = _provider, effort = _effort == "default" ? "" : _effort, folder = _runTarget == "local" ? ActiveCwd : "", project = _runTarget == "local" ? _selectedProject : "", node = "windows", edit_on_device = onDev, nodes = onDev ? new[] { "vm", "windows" } : new[] { "vm" } }, 30)
                    : await ApiAsync("POST", "/api/requests", new { text, node = "windows", context = new { project = _selectedProject, folder = ActiveCwd, mode = _mode, effort = _effort == "default" ? "" : _effort, provider = _provider } }, 30);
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
                else { lt.Running = false; Render(false); }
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
        if (!string.IsNullOrWhiteSpace(effort) && effort != "default") ag.AddRange(["--effort", effort]);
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
        if (done) { lt.Running = false; RenderHeader(); }
        if (_selectedChat == lt.Id) { _log = [.. lt.Log]; RenderChat(); }
    }

    private async Task AddRuleAsync() {
        var t = _ruleIn.Text.Trim(); if (t.Length == 0) return; var check = _checkIn.Text.Trim(); _checkIn.Text = ""; _ruleIn.Text = "";
        await ApiAsync("POST", "/api/rules", new { text = t, quote = t, scope = "", check_cmd = check });
        await RefreshStateAsync();
    }

    private async Task OverrideRuleAsync(int id) {
        var res = await ApiAsync("POST", $"/api/rules/{id}/override", new { });
        if (res != null) {
            var ov = (int)Num(res, "overrides"); var noisy = Flag(res, "noisy") || Num(res, "noisy") != 0;
            if (_rules.FindIndex(x => x.Id == id) is >= 0 and var i)
                _rules[i] = _rules[i] with { Overrides = ov, Noisy = noisy };
            if (!noisy) SetStatus($"Flagged R{id} ({ov} override{(ov == 1 ? "" : "s")})");
            if (_page == "rules") RenderPage();
        }
        await RefreshStateAsync();
    }

    private async Task LoadAuditPlanAsync() {
        if (!InFolder || _loadingAuditPlan) return;
        _loadingAuditPlan = true; Render(false);
        try {
            JsonNode? raw = null;
            if (Directory.Exists(ActiveCwd) && HiveExe is { } bin) {
                var (ok, outp) = await Task.Run(() => RunSync(bin, ["audit", ActiveCwd], ActiveCwd));
                if (ok) try { raw = JsonNode.Parse(outp); } catch { }
            }
            raw ??= await ApiAsync("POST", "/api/audit/plan", new { folder = ActiveCwd, project = _selectedProject }, 30);
            if (raw == null) { SetStatus("Couldn't scan this folder for an audit plan."); return; }
            var dirs = (raw["dirs"] as JsonArray)?.Select(d => (Str(d, "dir"), (int)Num(d, "files"), (int)Num(d, "loc"))).Where(x => x.Item1.Length > 0).ToList() ?? [];
            var spots = (raw["hotspots"] as JsonArray)?.Select(h => (Str(h, "path"), (int)Num(h, "loc"))).Where(x => x.Item1.Length > 0).ToList() ?? [];
            var steps = (raw["steps"] as JsonArray)?.Select(s => new AuditStep(Str(s, "id"), Str(s, "title"), Str(s, "detail"), Flag(s, "enabled"))).ToList() ?? [];
            _auditPlan = new(Str(raw, "folder"), Str(raw, "name"), (int)Num(raw, "code_files"), (int)Num(raw, "total_loc"), (int)Num(raw, "test_files"), (int)Num(raw, "git_commits"), (int)Num(raw, "findings_total"), Flag(raw, "has_property_tests"), dirs, spots, steps);
        } finally { _loadingAuditPlan = false; Render(false); }
    }

    private async Task StartAuditAsync() {
        if (_auditPlan is not { } p) return;
        var chosen = p.Steps.Where(s => s.Enabled).ToList();
        if (chosen.Count == 0) { SetStatus("Select at least one audit step."); return; }
        var prompt = $"Audit codebase: {p.Name}";
        if (!VmConnected && Directory.Exists(ActiveCwd) && FindCli(_provider == "antigravity" ? "agy" : _provider) != null) { _auditPlan = null; Render(false); await SendLocalAsync(prompt + "\n" + string.Join("\n", chosen.Select((s, i) => $"{i + 1}. {s.Title} — {s.Detail}"))); return; }
        var plan = new { folder = p.Folder, name = p.Name, code_files = p.CodeFiles, total_loc = p.TotalLoc, test_files = p.TestFiles, git_commits = p.GitCommits, findings_total = p.FindingsTotal, has_property_tests = p.HasPropertyTests, dirs = p.Dirs.Select(d => new { dir = d.Dir, files = d.Files, loc = d.Loc }).ToArray(), hotspots = p.Hotspots.Select(h => new { path = h.Path, loc = h.Loc }).ToArray(), steps = chosen.Select(s => new { id = s.Id, title = s.Title, detail = s.Detail, enabled = true }).ToArray() };
        var onDev = VmConnected && _runTarget == "local" && !string.IsNullOrEmpty(ActiveCwd);
        var res = await ApiAsync("POST", "/api/sessions", new { prompt, mode = _mode, provider = _provider, effort = _effort == "default" ? "" : _effort, folder = p.Folder.Length > 0 ? p.Folder : ActiveCwd, project = _selectedProject, node = "windows", edit_on_device = onDev, nodes = onDev ? new[] { "vm", "windows" } : new[] { "vm" }, audit_plan = plan }, 30);
        if (res == null) { SetStatus(_lastFailure.Length > 0 ? _lastFailure : "Can't reach Hive Server."); return; }
        _auditPlan = null; await RefreshStateAsync();
        if (Num(res, "id") is > 0 and var id) await OpenTaskAsync((int)id); else Render(false);
    }

    private async Task SettleTaskAsync(int id) {
        if (await ApiAsync("POST", $"/api/tasks/{id}/end", new { done = true, manual = true, outcome = "Closed from Board" }) == null) SetStatus(_lastFailure);
        await RefreshStateAsync();
    }
    private async Task PauseTaskAsync(int id) { if (await ApiAsync("POST", $"/api/tasks/{id}/pause") == null) SetStatus(_lastFailure); else SetStatus("Paused agent."); await RefreshStateAsync(); }
    private async Task ResumeTaskAsync(int id) { if (await ApiAsync("POST", $"/api/tasks/{id}/resume") == null) SetStatus(_lastFailure); else SetStatus("Resumed agent."); await RefreshStateAsync(); }

    // Drawing the window.
    private void Render(bool toEnd = true) {
        RenderHeader(); RenderBanners(); RenderSubRail();
        var chat = _page == "chat";
        _chatScroll.Visibility = chat ? Visibility.Visible : Visibility.Collapsed;
        _composerHost.Visibility = chat && !OnBoard ? Visibility.Visible : Visibility.Collapsed;   // Home has no chatbox; tasks, folders and Activity do
        _pageHost.Visibility = chat ? Visibility.Collapsed : Visibility.Visible;
        if (_page != "rules") _ruleAdd.Visibility = Visibility.Collapsed;
        _banners.MaxWidth = chat ? 760 : 720; UpdateFolderPill(chat && _selectedChat == null);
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
            if (match("Rules")) add("Rules (in Knowledge Base)", () => ShowPageAsync("knowledge"));
            if (match("Knowledge Base") || match("Data")) add("Knowledge Base", () => ShowPageAsync("knowledge"));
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

    // Who a line speaks for: an outside tool's session is that tool, never Orchestrator; a Direct session's agent is its AI.
    private string Speaker(ChatEntry e) {
        var t = _tasks.FirstOrDefault(x => x.Id == (e.Task > 0 ? e.Task : _selectedChat ?? 0));
        if (t is { External: true }) return t.Source;
        if (e.Who is "hive" or "orchestrator") return "Orchestrator";
        return t is { Mode: "direct", AgentKind: var kind } && _providers.FirstOrDefault(p => p.Id == kind) is { } ai ? ai.Label : "Worker";
    }

    private void RenderChat(bool toEnd = true) {
        _chatStack.MaxWidth = _dashboard ? 840 : 760;
        if (OnBoard) { _ = ShowPageAsync("agents"); return; }
        _chatStack.Children.Clear();
        if (InFolder && _auditPlan is { } ap) {
            var box = new StackPanel { Margin = new(16, 14, 16, 14) };
            box.Children.Add(DockPair(Remove(false, "Close audit plan", () => { _auditPlan = null; Render(false); return Task.CompletedTask; }), Dock.Right, Lbl($"Codebase Audit Plan · {ap.Name}", Fg, 15, true)));
            box.Children.Add(Lbl($"{ap.CodeFiles} files · {ap.TotalLoc} LOC · {ap.GitCommits} commits · {ap.TestFiles} tests ({(ap.HasPropertyTests ? "property tests present" : "0 property tests")}) · {ap.Hotspots.Count} hotspots · {ap.FindingsTotal} flags", Muted, 12.5, m: new(0, 6, 0, 10)));
            foreach (var st in ap.Steps) {
                var row = new StackPanel(); row.Children.Add(Lbl((st.Enabled ? "✓ " : "○ ") + st.Title, st.Enabled ? Fg : Muted, 13.5, true));
                row.Children.Add(Lbl(st.Detail, Muted, 12, m: new(0, 2, 0, 0)));
                box.Children.Add(Plain(row, () => { st.Enabled = !st.Enabled; RenderChat(false); return Task.CompletedTask; }, () => st.Enabled, new(10, 8, 10, 8), 10));
            }
            var acts = Row(0, 12, 0, 0);
            var start = Pill("Start audit", StartAuditAsync, true); start.Margin = new(0, 0, 8, 0);
            AddChildren(acts, start, Pill("Close", () => { _auditPlan = null; Render(false); return Task.CompletedTask; }));
            box.Children.Add(acts); _chatStack.Children.Add(CardBox(box)); return;
        }
        var managed = !InFolder && _selectedChat is > 0 && _tasks.Any(t => t.Id == _selectedChat && t.AgentRole != "external" && t.Mode != "external");
        bool IsReply(ChatEntry e) => managed && e.Who == "agent" && (e.Origin == 0 || e.Origin == _selectedChat);
        var replies = _log.Where(IsReply).Reverse().ToList();
        var replyTexts = replies.Select(e => e.Text).ToHashSet();
        bool InLogs(ChatEntry e) => !IsReply(e) && !(e.Who == "done" && replyTexts.Contains(e.Text));
        if (_dashboard && _selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) == null) {
            _chatStack.Children.Add(Lbl("Starting agent…", Muted, 14, m: new(14, 24, 14, 14))); return;
        }
        if (_dashboard && _selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) is { } obj) {
            var hero = new StackPanel { Margin = new(16, 14, 16, 14) };
            var heroMeta = string.Join(" · ", new[] { obj.Device, obj.Project }.Where(x => x.Length > 0));
            var meta = new DockPanel { Margin = new(0, 0, 0, 8) };
            if (obj.Updated > 0) AddDock(meta, Dock.Right, Lbl($"Updated {Ago(_now, obj.Updated)}", Faint, 12));
            if (heroMeta.Length > 0) meta.Children.Add(Lbl(heroMeta, Faint, 12));
            hero.Children.Add(meta);
            var latest = new[] { obj.Status == "needs" ? obj.NeedsSummary : "", obj.Outcome, obj.Progress, obj.LastLog }.FirstOrDefault(x => x.Length > 0);
            hero.Children.Add(new TextBlock { Text = obj.Quote.Length > 0 ? obj.Quote : obj.Title, FontSize = 14.5, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, LineHeight = 22, MaxHeight = 110 });
            if (latest != null && !replyTexts.Contains(latest)) hero.Children.Add(new TextBlock { Text = latest, FontSize = 13.5, Foreground = Honey, TextWrapping = TextWrapping.Wrap, MaxHeight = 80, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 8, 0, 0) });
            if (obj.HasView) {
                var openHtml = Pill("Open live HTML dashboard", () => { OpenAuthed($"/api/tasks/{obj.Id}/view"); return Task.CompletedTask; }, true);
                openHtml.Margin = new(0, 8, 0, 0); hero.Children.Add(openHtml);
            }
            if (obj.ProofStrip is { Line.Length: > 0 } proof) {
                var h = Hair(); h.Margin = new(0, 10, 0, 8);
                var pl = Lbl(proof.Line, proof.Warn ? Alert : Muted, 12); pl.ToolTip = proof.Help;
                AddChildren(hero, h, pl);
            }
            _chatStack.Children.Add(CardBox(hero));
            if (replies.Count > 0) {
                _chatStack.Children.Add(Prose(replies[0].Text, 12));
                if (replies.Count > 1) {
                    var earlier = new StackPanel();
                    foreach (var reply in replies.Skip(1)) earlier.Children.Add(Prose(reply.Text, 10));
                    _chatStack.Children.Add(new Expander { Header = "Earlier replies", Content = earlier, Margin = new(0, 0, 0, 12) });
                }
            }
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
            var updates = _log.Where(InLogs).Reverse().Where(e => e.Who is "progress" or "agent" or "needs you" or "done")
                .Select(e => Summary(e.Text)).Where(x => x.Length > 0 && x != latest && x != obj.Quote).Distinct().Take(5);
            _chatStack.Children.Add(DockPair(Plain(Lbl("View logs", Muted, 12.5), ShowActivity), Dock.Right, Section("Recent updates")));
            var list = new StackPanel();
            foreach (var text in updates) list.Children.Add(new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 60, Margin = new(16, 8, 16, 8) });
            if (list.Children.Count > 0) _chatStack.Children.Add(CardBox(list));
            return;
        }
        for (int i = 0; i < _log.Count; i++) {
            if (!InLogs(_log[i])) continue;
            if (_log[i].Who != "tool") { _chatStack.Children.Add(Message(_log[i])); continue; }
            int start = i; while (i + 1 < _log.Count && _log[i + 1].Who == "tool") i++;
            _chatStack.Children.Add(Steps(start, _log.GetRange(start, i - start + 1)));
        }
        _wasWaiting = Waiting;
        if (_wasWaiting) { var sp = Spinner(); sp.HorizontalAlignment = HorizontalAlignment.Left; sp.Margin = new(0, 2, 0, 16); _chatStack.Children.Add(sp); }
        else if (_log.Count == 0 && (_direct || InFolder)) {
            var empty = new StackPanel { HorizontalAlignment = HorizontalAlignment.Center, Margin = new(0, 48, 0, 0) };
            empty.Children.Add(new TextBlock { Text = "Start a new agent", Foreground = Faint, FontSize = 13, HorizontalAlignment = HorizontalAlignment.Center });
            _chatStack.Children.Add(empty);
        }
        else if (_log.Count == 0 && _selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) is { } cur) {
            var st = Lbl(cur.Status == "open" ? "Waiting to start…" : cur.Status.Length > 0 ? char.ToUpperInvariant(cur.Status[0]) + cur.Status[1..] : "", Faint, 13);
            st.HorizontalAlignment = HorizontalAlignment.Center; st.Margin = new(0, 48, 0, 0);
            _chatStack.Children.Add(st);
        }
        if (toEnd) _chatScroll.ScrollToEnd();
    }

    private FrameworkElement Message(ChatEntry e) {
        if (e.Who == "subagent")
            return new TextBlock { Text = e.Text, FontFamily = Mono, FontSize = 12, Foreground = Muted, TextWrapping = TextWrapping.Wrap, Margin = new(0, 0, 0, 12) };
        if (e.Who == "session input") {
            var input = ReadBox(Muted, double.NaN); input.Text = e.Text;
            input.MaxHeight = 300;
            input.VerticalScrollBarVisibility = ScrollBarVisibility.Auto;
            var label = "Agent instructions";
            var panel = new Expander { Header = label, Content = input, Margin = new(0, 0, 0, 16), Cursor = Cursors.Hand };
            bool loading = false, loaded = false;
            if (e.Truncated && e.Origin > 0 && e.LogId > 0) panel.Expanded += async (_, _) => {
                if (loading || loaded) return;
                loading = true;
                panel.Header = label + " · Loading…";
                try {
                    var result = await ApiAsync("GET", $"/api/tasks/{e.Origin}/inputs/{e.LogId}");
                    if (Str(result, "text") is { Length: > 0 } text) { input.Text = text; loaded = true; }
                } finally {
                    loading = false;
                    panel.Header = loaded ? label : label + " · Reopen to retry";
                }
            };
            return panel;
        }
        if (_selectedChat == null && e.Task > 0 && e.Text.StartsWith("New task #"))
            return Pill($"Open worker #{e.Task} · {e.Tag}", () => OpenTaskAsync(e.Task));
        if (e.Who.StartsWith("owner", StringComparison.OrdinalIgnoreCase))
            return new Border { Background = HoverBg, CornerRadius = new(18), Padding = new(14, 9, 14, 9), Margin = new(0, 0, 0, 18), MaxWidth = 560, HorizontalAlignment = HorizontalAlignment.Right, Child = Prose(e.Text, 0) };
        var s = new StackPanel { Margin = new(0, 0, 0, 12) };
        s.Children.Add(Lbl(Speaker(e), Muted, 12));
        if (e.Task > 0) { var open = Plain(Lbl(e.Tag, e.Who == "done" ? Good : Muted, 13, true), () => OpenTaskAsync(e.Task), pad: new(0, 0, 0, 5)); open.HorizontalAlignment = HorizontalAlignment.Left; open.Background = Brushes.Transparent; s.Children.Add(open); }
        else if (e.Who == "done") s.Children.Add(Lbl("Done", Good, 13, true, new(0, 0, 0, 5)));
        else if (e.Who == "needs you") s.Children.Add(Lbl("Waiting on your input", Honey, 13, true, new(0, 0, 0, 5)));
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

    // One quiet menu for the choices that rarely change: which AI, plan first, how hard to think.
    private Task OpenMenu() {
        var s = new StackPanel { MinWidth = 190 };
        void item(string text, bool on, Action pick) {
            var line = new DockPanel(); var mark = Glyph(IcoCheck, on ? Honey : Brushes.Transparent, 13); mark.Margin = new(0, 0, 8, 0);
            AddDock(line, Dock.Left, mark); line.Children.Add(Lbl(text, Fg, 13));
            var b = Plain(line, () => { pick(); _menu.IsOpen = false; UpdateOptions(); return Task.CompletedTask; }, pad: new(10, 6, 14, 6)); AutomationProperties.SetName(b, text); s.Children.Add(b);
        }
        void gap() => s.Children.Add(new Border { Height = 1, Background = Line, Margin = new(4, 5, 4, 5) });
        var activeTask = _selectedChat is > 0 ? _tasks.FirstOrDefault(x => x.Id == _selectedChat) : null;
        var curProv = activeTask?.Provider is { Length: > 0 } ap ? ap : _provider;
        var curEff = activeTask?.AgentEffort is { Length: > 0 } ae && ae != "default" ? ae : _effort;
        if (_selectedChat is not < 0) {
            s.Children.Add(Lbl("AI", Faint, 11.5, true, new(10, 6, 10, 3)));
            var ready = _providers.Where(x => x.SignedIn).ToList();
            foreach (var p in ready.Count > 0 ? ready : _providers) item(p.Label, p.Id == curProv, () => { if (activeTask != null) _ = UpdateTaskConfigAsync(activeTask.Id, provider: p.Id); else { _provider = p.Id; if (p.Id != "codex" && _effort == "ultra") _effort = "max"; } });
            gap();
        }
        item("Plan first", _mode == "plan", () => _mode = _mode == "plan" ? "build" : "plan");
        gap();
        s.Children.Add(Lbl("Effort", Faint, 11.5, true, new(10, 4, 10, 3)));
        var effList = EffortsFor(curProv, activeTask?.AgentModel ?? "");
        foreach (var id in effList)
            item(id == "xhigh" ? "Extra high" : char.ToUpperInvariant(id[0]) + id[1..], curEff == id, () => { if (activeTask != null) _ = UpdateTaskConfigAsync(activeTask.Id, effort: id, resume: activeTask.Status is "needs" or "queued"); else _effort = id; });
        _menu.Child = new Border { Background = Card, BorderBrush = Strong, BorderThickness = new(1), CornerRadius = new(12), Padding = new(6), Child = s };
        _menu.PlacementTarget = _optionsBtn; _menu.IsOpen = true;
        return Task.CompletedTask;
    }

    private void UpdateOptions() {
        var activeTask = _selectedChat is > 0 ? _tasks.FirstOrDefault(x => x.Id == _selectedChat) : null;
        var curProv = activeTask?.Provider is { Length: > 0 } ap ? ap : _provider;
        var curModel = activeTask?.AgentModel ?? "";
        var curEff = activeTask?.AgentEffort is { Length: > 0 } ae && ae != "default" ? ae : _effort;
        var parts = new List<string>();
        if (_providers.FirstOrDefault(x => x.Id == curProv) is { } ai) parts.Add(ai.Label);
        else if (curProv.Length > 0) parts.Add(char.ToUpperInvariant(curProv[0]) + curProv[1..]);
        if (curModel.Length > 0) parts.Add(curModel);
        if (_mode == "plan") parts.Add("Plan");
        if (curEff != "default" && curEff.Length > 0) parts.Add(curEff == "xhigh" ? "Extra high" : char.ToUpperInvariant(curEff[0]) + curEff[1..]);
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

    private static ProcessStartInfo MakeCliStartInfo(string exe, IReadOnlyList<string> args, string cwd) {
        var script = exe.EndsWith(".cmd", StringComparison.OrdinalIgnoreCase) || exe.EndsWith(".bat", StringComparison.OrdinalIgnoreCase);
        var psi = new ProcessStartInfo { FileName = script ? "cmd.exe" : exe, WorkingDirectory = cwd, UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true };
        if (script) { psi.ArgumentList.Add("/c"); psi.ArgumentList.Add(exe); }
        foreach (var a in args) psi.ArgumentList.Add(a);
        return psi;
    }

    private static (bool Ok, string Out) RunSync(string exe, IReadOnlyList<string> args, string cwd) {
        try {
            using var p = Process.Start(MakeCliStartInfo(exe, args, cwd)); if (p == null) return (false, "Failed to start process.");
            p.StandardInput.Close(); var o = p.StandardOutput.ReadToEndAsync(); var e = p.StandardError.ReadToEndAsync();
            p.WaitForExit(); return (p.ExitCode == 0, o.Result + e.Result);
        } catch (Exception ex) { return (false, ex.Message); }
    }

    private static void OpenAuthed(string path) { if (LoadNodeConf() is { } c) OpenUrl($"{c.BaseUrl}{path}?key={Uri.EscapeDataString(c.Token)}"); }
    private static void OpenUrl(string url) {
        if (!url.StartsWith("http://", StringComparison.OrdinalIgnoreCase) && !url.StartsWith("https://", StringComparison.OrdinalIgnoreCase)) return;
        try { Process.Start(new ProcessStartInfo(url) { UseShellExecute = true }); } catch { }
    }

    private static string Ago(long now, long at) { var m = (now - at) / 60_000; return at <= 0 ? "" : m < 1 ? "now" : m < 60 ? $"{m}m" : m < 1440 ? $"{m / 60}h" : $"{m / 1440}d"; }
    private static string ScopeName(string scope) {
        if (scope.Length == 0) return "Global";
        if (!scope.StartsWith("folder:", StringComparison.Ordinal)) return scope;
        var p = scope[7..];
        var segs = p.Split('/', StringSplitOptions.RemoveEmptyEntries);
        return segs.Length >= 3 && (segs[0] == "Users" || segs[0] == "home") ? "~/" + string.Join("/", segs[2..]) : p;
    }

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
    private static Border Badge(int count) => new() { Background = HoverBg, CornerRadius = new(8), Padding = new(6, 0, 6, 0), Margin = new(7, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center, Child = Lbl(count.ToString(), Muted, 11, true) };
    // A strip across the top: what happened, up to two lines of detail, and the buttons that deal with it.
    private static Border Banner(Brush bg, Brush line, string title, string detail, params Button[] acts) {
        var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center }; text.Children.Add(Lbl(title, Fg, 13.5, true));
        if (detail.Length > 0) text.Children.Add(new TextBlock { Text = detail, Foreground = Muted, FontSize = 12.5, LineHeight = 18, LineStackingStrategy = LineStackingStrategy.BlockLineHeight, MaxHeight = 36, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 2, 0, 0) });
        var row = Row(12, 0, 0, 0); row.VerticalAlignment = VerticalAlignment.Center;
        foreach (var b in acts) { if (row.Children.Count > 0) b.Margin = new(8, 0, 0, 0); row.Children.Add(b); }
        return new Border { Background = bg, BorderBrush = line, BorderThickness = new(1), CornerRadius = new(16), Padding = new(14, 10, 10, 10), Margin = new(0, 0, 0, 8), Child = DockPair(row, Dock.Right, text) };
    }
    // A titled row with a short description and its action on the right (apps, add-ons, the browser extension).
    private static DockPanel Listing(string title, string description, UIElement action, double maxDescHeight = 34) {
        var names = new StackPanel { Margin = new(0, 10, 12, 10) }; names.Children.Add(Lbl(title, Fg, 14, true));
        if (description.Length > 0) names.Children.Add(new TextBlock { Text = description, Foreground = Faint, FontSize = 12, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = maxDescHeight, Margin = new(0, 2, 0, 0) });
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
    // @hive-rule:R165
    private static Button Hand(Button b) { b.Cursor = b.IsEnabled ? Cursors.Hand : null; b.IsEnabledChanged += (_, _) => b.Cursor = b.IsEnabled ? Cursors.Hand : null; return b; }
    private static Button Plain(object content, Func<Task> tap, Func<bool>? on = null, Thickness? pad = null, double radius = 8) {
        Brush rest() => on?.Invoke() == true ? Sel : Brushes.Transparent;
        var b = Hand(new Button { Content = content, Background = rest(), Foreground = Fg, BorderThickness = new(0), Padding = pad ?? new(10, 7, 10, 7), Template = Tpl(radius), HorizontalContentAlignment = HorizontalAlignment.Stretch });
        b.MouseEnter += (_, _) => b.Background = on?.Invoke() == true ? Sel : HoverBg; b.MouseLeave += (_, _) => b.Background = rest();
        b.Click += async (_, _) => await tap();
        return b;
    }
    private static Button Pill(string text, Func<Task> tap, bool primary = false) {
        var b = Hand(new Button { Content = text, Background = primary ? Honey : Card, Foreground = primary ? HoneyInk : Fg, BorderBrush = primary ? Honey : Strong, BorderThickness = new(1), Padding = new(13, 0, 13, 0), Height = 30, FontSize = 12.5, FontWeight = primary ? FontWeights.SemiBold : FontWeights.Medium, Template = Tpl(15), HorizontalContentAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center });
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
        var b = Hand(new Button { Content = sure ? (object)Lbl("Delete", Alert, 12, true) : Glyph(IcoClose, Faint, 12), Background = sure ? AlertBg : Brushes.Transparent, BorderThickness = new(0), Padding = new(7, 3, 7, 3), Template = Tpl(10), VerticalAlignment = VerticalAlignment.Top, HorizontalContentAlignment = HorizontalAlignment.Center });
        b.Click += async (_, _) => await tap(); AutomationProperties.SetName(b, sure ? "Delete" : name);
        return b;
    }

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
