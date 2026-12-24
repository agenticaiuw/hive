using System.Diagnostics;
using System.IO;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;

namespace HiveIDE;

public sealed partial class MainWindow {
    private sealed record SavedCred(string Kind, string Site, string User, string Label, string Brand, string Last4) { public string Id => Kind == "card" ? $"card:{Label}" : $"login:{Site}:{User}"; }
    private readonly List<SavedCred> _creds = [];
    private bool _showLearn, _showAddLogin, _showManager, _showRuleAdd, _managerBusy, _usageLoading;
    private string _learnFocus = "", _learnProvider = "", _learnEffort = "xhigh", _confirmCred = "", _credQuery = "", _kbOpenId = "", _managerSec = "", _usageKey = "";
    private JsonObject? _kbHealth;
    private readonly Dictionary<string, JsonArray> _usageCache = [];
    private async Task ToggleUsageAsync(string kind, int id) {
        if (id <= 0) return;
        var key = $"{kind}:{id}";
        if (_usageKey == key) { _usageKey = ""; RenderPage(); return; }
        _usageKey = key; _usageLoading = true; RenderPage();
        try { if (await ApiAsync("GET", $"/api/telemetry/usage?kind={kind}&id={id}") is JsonObject r && r["events"] is JsonArray evs) _usageCache[key] = evs; else _usageCache.TryAdd(key, []); }
        finally { _usageLoading = false; RenderPage(); }
    }
    private FrameworkElement UsageDrawer(string key) {
        var inner = new StackPanel { Margin = new(10, 7, 10, 7) };
        var evs = _usageCache.GetValueOrDefault(key);
        if (_usageLoading && (evs == null || evs.Count == 0)) inner.Children.Add(Lbl("Loading usage history…", Faint, 11.5));
        else if (evs == null || evs.Count == 0) inner.Children.Add(Lbl("No detailed usage context recorded yet.", Faint, 11.5));
        else foreach (var n in evs.Take(12)) {
            var kind = Str(n, "kind"); var ok = kind is "ack" or "check"; var bad = kind == "fail";
            var tid = (int)Num(n, "task_id"); var title = Str(n, "session_title"); if (title.Length == 0) title = tid > 0 ? $"Session #{tid}" : Str(n, "trigger");
            var meta = string.Join(" · ", new[] { Str(n, "trigger"), Num(n, "at") > 0 ? Ago(_now, Num(n, "at")) : "" }.Where(x => x.Length > 0));
            var r = new DockPanel { Margin = new(0, 2, 0, 2) };
            AddDock(r, Dock.Left, Chip(kind.Length > 0 ? kind : "shown", ok ? Good : (bad ? Alert : Muted), ok ? GoodBg : (bad ? AlertBg : HoverBg)));
            if (tid > 0) AddDock(r, Dock.Right, Pill("Open session ›", () => OpenTaskAsync(tid)));
            var mid = new StackPanel { Margin = new(8, 0, 8, 0) };
            mid.Children.Add(new TextBlock { Text = meta.Length > 0 ? $"{title} · {meta}" : title, Foreground = Fg, FontSize = 11.5, TextWrapping = TextWrapping.Wrap });
            if (Str(n, "note") is { Length: > 0 } note) mid.Children.Add(new TextBlock { Text = note, Foreground = Muted, FontSize = 11, TextWrapping = TextWrapping.Wrap });
            r.Children.Add(mid); inner.Children.Add(r);
        }
        return new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Margin = new(0, 6, 0, 0), Child = inner };
    }
    private Button ManagerButton() {
        var n = (_kbHealth?["open_decisions"] as JsonArray)?.Count ?? 0;
        return Pill(n > 0 ? $"Manager · {n}" : "Manager", () => { _showManager = !_showManager; RenderPage(); return Task.CompletedTask; });
    }
    private FrameworkElement ManagerPanel() {
        var box = new StackPanel { Margin = new(14, 12, 14, 12) };
        var rr = _kbHealth?["rules"]; var mm = _kbHealth?["memories"];
        var stats = $"{Num(rr, "active")} rules · {Num(mm, "active")} memories · {Num(rr, "archived") + Num(mm, "archived")} archived";
        var run = Pill(_managerBusy ? "Running…" : "Run consolidation", async () => {
            if (_managerBusy) return; _managerBusy = true; RenderPage();
            try { await ApiAsync("POST", "/api/knowledge/consolidate", new JsonObject(), 120); SetStatus("Consolidation complete"); }
            finally { _managerBusy = false; await RefreshStateAsync(); }
        }); run.IsEnabled = !_managerBusy;
        var openKb = Pill("Knowledge Base ›", () => ShowPageAsync("knowledge")); openKb.Margin = new(6, 0, 0, 0);
        var acts = Row(0, 0, 0, 0); AddChildren(acts, run, openKb);
        var hdr = Row(0, 0, 0, 0); AddChildren(hdr, Lbl("Ambient Manager", Fg, 14, true), Lbl(stats, Faint, 11.5, m: new(8, 2, 0, 0)));
        box.Children.Add(DockPair(acts, Dock.Right, hdr));
        var cardBox = CardBox(box); cardBox.Margin = new(0, 4, 0, 10); return cardBox;
    }
    private JsonObject? _lifePlanner; private string _lifePlannerJson = "";
    private readonly HashSet<string> _learnExclude = [];
    private static readonly (string Id, string Title)[] LearnExclusions = [
        ("photos", "Photos"), ("finances", "Finances"), ("messages", "Private messages"), ("public_web", "Public web"),
    ];
    private async Task LoadCredentialsAsync() {
        if (await ApiAsync("GET", "/api/credentials") is JsonObject co && co["credentials"] is JsonArray arr) {
            _creds.Clear();
            foreach (var c in arr) _creds.Add(new(Str(c, "kind"), Str(c, "site"), Str(c, "username"), Str(c, "label"), Str(c, "brand"), Str(c, "last4")));
        }
    }
    private string ActiveLearnProvider => _learnProvider.Length > 0 ? _learnProvider : (_providers.FirstOrDefault(p => p.IsDefault && p.SignedIn)?.Id ?? _providers.FirstOrDefault(p => p.SignedIn)?.Id ?? _provider);
    private async Task StartPersonalAuditAsync() {
        var excl = new JsonArray();
        foreach (var ex in _learnExclude.OrderBy(x => x, StringComparer.Ordinal)) excl.Add(ex);
        var syncOn = _kbHealth?["index_life"]?["enabled"]?.GetValue<bool>() ?? true;
        var body = new JsonObject { ["title"] = "Index My Life", ["node"] = "windows", ["personal_audit"] = new JsonObject { ["exclude"] = excl, ["mode"] = "full", ["focus"] = _learnFocus.Trim(), ["continuous"] = syncOn } };
        var prov = ActiveLearnProvider;
        if (prov.Length > 0) body["provider"] = prov;
        if (_learnEffort.Length > 0 && _learnEffort != "default") body["effort"] = _learnEffort;
        if (await ApiAsync("POST", "/api/sessions", body, 30) is JsonObject res && (int)Num(res, "id") is var tid and > 0) {
            _showLearn = false; _learnFocus = ""; SetStatus("Started Index My Life"); await RefreshStateAsync(); await OpenTaskAsync(tid);
        }
    }
    private static Border StatusChip(string status, bool isErr = false) => status switch {
        "needs" => isErr ? Chip("Needs attention", Alert, AlertBg) : Chip("Choose", Honey, HoneyBg), "working" => Chip("Working", Honey, HoneyBg),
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
        var opened = _page == "chat" && (_selectedChat != null || _direct);
        var task = opened ? _tasks.FirstOrDefault(x => x.Id == _selectedChat) : null;
        _headLeft.LastChildFill = opened;
        if (opened) {
            AddDock(_headLeft, Dock.Left, Pill("← Agents", () => ShowPageAsync("agents")));
            var status = task?.Status ?? (_selectedChat < 0 ? Waiting ? "working" : "local" : "loading");
            if (task != null) AddDock(_headLeft, Dock.Right, Chip(task.Badge, Fg, HoverBg));
            if (_selectedChat != null) { var chip = StatusChip(status, task?.EffectiveNeedsIsError == true); chip.Margin = new(0, 0, 6, 0); AddDock(_headLeft, Dock.Right, chip); }
            _headLeft.Children.Add(Lbl(HeaderTitle(), Fg, 14, true, new(10, 0, 8, 0)));
        } else {
            AddDock(_headLeft, Dock.Left, nav("Agents", IcoPerson, () => ShowPageAsync("agents"), _page == "agents", ActiveAgentsCount));
            foreach (var (id, label, glyph) in new[] { ("knowledge", "Knowledge Base", IcoBook), ("devices", "Settings", IcoDevices) })
                AddDock(_headLeft, Dock.Left, nav(label, glyph, () => ShowPageAsync(id), _page == id));
        }
        var search = nav("Ctrl+K", IcoSearch, SearchAsync); search.ToolTip = "Search (Ctrl+K)"; AutomationProperties.SetName(search, "Search");
        if (task != null) {
            if (task.Status is "working" or "open") { var pb = Pill("Pause", () => PauseTaskAsync(task.Id)); pb.Margin = new(0, 0, 6, 0); _headTools.Children.Add(pb); }
            else if (task.Status is "idle" or "queued") { var rb = Pill("Resume", () => ResumeTaskAsync(task.Id), primary: true); rb.Margin = new(0, 0, 6, 0); _headTools.Children.Add(rb); }
            var panes = Row(2, 2, 2, 2);
            AddChildren(panes, Plain("Workspace", () => { RenderWorkspace(); return Task.CompletedTask; }, () => _dashboard, radius: 14),
                Plain("Logs", ShowActivity, () => !_dashboard, radius: 14));
            _headTools.Children.Add(CardBox(panes));
        }
        if (InFolder) {
            var ab = Pill(_loadingAuditPlan ? "Scanning…" : (_auditPlan == null ? "Audit codebase" : "Hide audit"), () => _auditPlan == null ? LoadAuditPlanAsync() : Task.Run(() => Dispatcher.Invoke(() => { _auditPlan = null; Render(false); })));
            ab.IsEnabled = !_loadingAuditPlan; ab.Margin = new(0, 0, 6, 0); _headTools.Children.Add(ab);
        }
        var options = new StackPanel { Margin = new(6), MinWidth = 150 };
        var menu = new Popup { Child = CardBox(options), Placement = PlacementMode.Bottom, AllowsTransparency = true, StaysOpen = false };
        void item(string title, Func<Task> action) => options.Children.Add(Plain(Lbl(title, Fg, 13), () => { menu.IsOpen = false; return action(); }));
        if (task != null && (task.Status is "needs" or "working" || Pending.Contains(task.Status)))
            item("Drop", async () => { await ApiAsync("POST", $"/api/tasks/{task.Id}/drop"); await RefreshStateAsync(); });
        if (!opened && !InFolder) item("Logs", () => OpenHomeAsync(false));
        if (task != null && _projects.FirstOrDefault(p => p.Slug == task.Project && Directory.Exists(p.Path)) is { } project)
            item("Open Folder", () => OpenFolderAsync(project.Slug));
        else item("Open Folder…", () => AddProjectFolderAsync());
        if (InFolder) { item("Terminal", ToggleTerminal); }
        item("Apps", () => ShowPageAsync("apps"));
        item("Accounts", () => ShowPageAsync("accounts"));
        var shot = IconButton(IcoCamera, "Take full-screen screenshot", false, CaptureScreenshotAsync);
        var more = Pill("⋯", () => { menu.IsOpen = true; return Task.CompletedTask; });
        menu.PlacementTarget = more; more.Margin = new(6, 0, 6, 0); AutomationProperties.SetName(more, "More");
        AddChildren(_headTools, shot, more, search);
    }

    private void RenderWorkspace() { _dashboard = true; Render(false); _chatScroll.ScrollToTop(); }
    private Task ShowActivity() { _dashboard = false; Render(); return Task.CompletedTask; }

    // On Hive's own chat, whatever is waiting on you sits right above the box: one click to answer it.
    private void RenderNeeds() {
        _needsStack.Children.Clear();
        if (_page != "chat") return;   // a task's state never shows over the other pages
        if (_selectedChat == null && _runTarget == "all" && !_direct && !_dashboard) {
            foreach (var nt in _tasks.Where(x => x.Status == "needs").Take(2)) _needsStack.Children.Add(NeedsCard(nt));
        } else if (_selectedChat is > 0 && _tasks.FirstOrDefault(x => x.Id == _selectedChat) is { } cur && (cur.Status == "needs" || (cur.Status == "queued" && cur.Why.Length > 0)) && cur.NeedsSummary.Length > 0 && !(_dashboard && cur.HasView && !cur.EffectiveNeedsIsError)) {
            var isErr = cur.EffectiveNeedsIsError;
            var box = new StackPanel();
            box.Children.Add(new TextBlock { Text = isErr ? cur.NeedsSummary : (cur.Need.Length > 0 ? cur.Need : cur.Why), FontSize = 13, TextWrapping = TextWrapping.Wrap, LineHeight = 19, MaxHeight = isErr ? 240 : 42, TextTrimming = TextTrimming.CharacterEllipsis });
            if (isErr) {
                if (cur.AgentRole != "external") {
                    var curProv = cur.Provider is "agy" ? "antigravity" : cur.Provider is "claude-agent" ? "claude" : cur.Provider;
                    var alts = _providers.Where(p => p.SignedIn && !string.Equals(p.Id, curProv, StringComparison.OrdinalIgnoreCase)).ToList();
                    if (alts.Count > 0) {
                        var row = new WrapPanel { Margin = new(0, 8, 0, 0) };
                        foreach (var alt in alts) {
                            var btn = Pill($"Switch to {alt.Label} & retry", () => UpdateTaskConfigAsync(cur.Id, provider: alt.Id, resume: true), primary: alt.IsDefault);
                            btn.Margin = new(0, 0, 6, 4); row.Children.Add(btn);
                        }
                        box.Children.Add(row);
                    }
                }
            } else {
                var row = new WrapPanel { Margin = new(0, 8, 0, 0) };
                if (!_dashboard && cur.HasView) {
                    var wb = Pill("Choose in Workspace ›", () => { RenderWorkspace(); return Task.CompletedTask; }, primary: true);
                    wb.Margin = new(0, 0, 6, 4); row.Children.Add(wb);
                }
                if (cur.Clarify is { Count: > 0 } opts) {
                    foreach (var o in opts.Take(3)) {
                        var btn = Pill(o.Label, async () => {
                            await ApiAsync("POST", $"/api/tasks/{cur.Id}/clarify", new JsonObject { ["option_index"] = o.Index, ["choice"] = o.Label, ["detail"] = o.Detail });
                            await RefreshStateAsync(); await RefreshChatAsync();
                        }, primary: o.Recommended && (_dashboard || !cur.HasView));
                        if (o.Detail.Length > 0) btn.ToolTip = o.Detail;
                        btn.Margin = new(0, 0, 6, 4); row.Children.Add(btn);
                    }
                }
                if (row.Children.Count > 0) box.Children.Add(row);
            }
            _needsStack.Children.Add(new Border { Background = isErr ? AlertBg : Card, BorderBrush = isErr ? AlertLine : Honey, BorderThickness = new(1), CornerRadius = new(16), Padding = new(14, 10, 14, 10), Margin = new(0, 0, 0, 8), Child = box });
        }
    }

    // A task waiting on you: its title, and why it stopped with what it needs. One click opens it.
    private Button NeedsCard(TaskItem nt) {
        var isErr = nt.EffectiveNeedsIsError;
        var badge = Chip(nt.Badge, Fg, HoverBg); badge.HorizontalAlignment = HorizontalAlignment.Left;
        var s = new StackPanel(); AddChildren(s, badge, new TextBlock { Text = nt.Title, Foreground = Fg, FontSize = 13.5, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap, MaxHeight = 40, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 6, 0, 0) });
        s.Children.Add(new TextBlock { Text = nt.NeedsSummary.Length == 0 ? "Waiting on your choice" : nt.NeedsSummary, Foreground = Muted, FontSize = 13, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 42, Margin = new(0, 2, 0, 0) });
        if (nt.ProofStrip is { Line.Length: > 0 } proof) { var p = Lbl(proof.Line, proof.Warn ? Alert : Faint, 11.5, m: new(0, 4, 0, 0)); p.ToolTip = proof.Help; s.Children.Add(p); }
        var b = Hand(new Button { Content = s, Background = isErr ? AlertBg : Card, BorderBrush = isErr ? AlertLine : Honey, BorderThickness = new(1), Padding = new(14, 10, 14, 10), Margin = new(0, 0, 0, 8), Template = Tpl(16), HorizontalContentAlignment = HorizontalAlignment.Stretch });
        b.Click += async (_, _) => await OpenTaskAsync(nt.Id); AutomationProperties.SetName(b, nt.Title); return b;
    }

    private string BannerSig() => $"{_online}|{_serverError}|{_startingLocal}|{IsRemoteNode}|{HasSavedVmBackup}|{string.Join("|", _approvals)}";
    private void RenderBanners() {
        _bannerSig = BannerSig(); _banners.Children.Clear();
        if (HasSavedVmBackup) { var rec = Pill(_startingLocal ? "Reconnecting…" : "Reconnect to Cloud VM", ReconnectVmAsync, true); rec.IsEnabled = !_startingLocal; _banners.Children.Add(Banner(Card, Line, "Running locally on this PC", "Your Cloud VM data is still safe on your VM.", rec)); }
        if (!_online) {
            if (IsRemoteNode) { _banners.Children.Add(Banner(AlertBg, AlertLine, "Can’t reach Hive Server", _serverError, Pill("Retry Connection", RetryAsync, true))); }
            else { var local = Pill(_startingLocal ? "Starting…" : "Run Locally", RunLocallyAsync, true); local.IsEnabled = !_startingLocal; _banners.Children.Add(Banner(AlertBg, AlertLine, "Hive Server is offline", _serverError, Pill("Retry", RetryAsync), local)); }
            return;
        }
        if (!OnBoard && _page != "agents") foreach (var a in _approvals.Where(a => !_later.Contains(a.Id))) _banners.Children.Add(ApprovalBanner(a));
    }
    private Border ApprovalBanner(ApprovalItem a) {
        var task = _tasks.FirstOrDefault(t => t.Id == a.Task); var content = new StackPanel { Margin = new(14, 10, 14, 10) }; var card = CardBox(content); card.Margin = new(0, 0, 0, 8);
        var summary = a.Summary.Trim();
        foreach (var pfx in new[] { "Run on Mac:", "Run on Windows:", "Run on VM:" }) if (summary.StartsWith(pfx, StringComparison.OrdinalIgnoreCase)) summary = summary[pfx.Length..].Trim();
        var headline = string.IsNullOrEmpty(summary) ? (a.Title.Length > 0 ? a.Title : task?.Title ?? "Approval needed") : summary;
        var header = DockPair(Chip(a.Rescue ? "Ready for you" : "Approval", Honey, HoneyBg), Dock.Right, Lbl(headline, Fg, 14, true));
        content.Children.Add(header);
        var detail = string.IsNullOrEmpty(a.Detail) ? (a.TargetUrl.Length > 0 ? a.TargetUrl : a.TargetApp) : a.Detail;
        if (detail.Length > 0 && !string.Equals(detail.Trim(), headline, StringComparison.Ordinal)) {
            var detBox = new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Padding = new(8, 6, 8, 6), Margin = new(0, 4, 0, 4), Visibility = Visibility.Collapsed };
            var raw = ReadBox(Fg, 84); raw.Text = detail; raw.FontFamily = Mono; raw.FontSize = 11.5; raw.VerticalScrollBarVisibility = ScrollBarVisibility.Auto;
            detBox.Child = raw;
            var detToggle = Pill("Show details", () => { detBox.Visibility = detBox.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible; return Task.CompletedTask; });
            detToggle.Margin = new(0, 4, 0, 0);
            content.Children.Add(detToggle);
            content.Children.Add(detBox);
        }
        var input = Edit(13);
        var steer = DockPair(Pill("Send", () => send("comment")), Dock.Right, Field(input, "Add a comment or steer…", 32));
        steer.Margin = new(0, 8, 0, 0);
        steer.Visibility = Visibility.Collapsed;
        async Task send(string action, bool alwaysAllow = false) {
            var comment = input.Text.Trim();
            if (action == "comment" && comment.Length == 0) { input.Focus(); return; }
            if (!_sendingApprovals.Add(a.Id)) return;
            card.IsEnabled = false;
            object body = alwaysAllow ? new { action, comment, approved = true, always_allow = true } : new { action, comment, approved = action == "approve" };
            var result = await ApiAsync("POST", $"/api/approvals/{Uri.EscapeDataString(a.Id)}/decide", body);
            _sendingApprovals.Remove(a.Id); card.IsEnabled = true;
            if (result == null) { SetStatus(_lastFailure); return; }
            input.Clear();
            steer.Visibility = Visibility.Collapsed;
            if (Str(result, "status") != "pending") { _approvals.Remove(a); Render(false); }
            await RefreshStateAsync();
        }
        var acts = Row(0, 8, 0, 0);
        if (a.Rescue && a.TargetUrl.Length > 0) acts.Children.Add(Pill("Open tab", () => { OpenUrl(a.TargetUrl); return Task.CompletedTask; }));
        acts.Children.Add(Pill(a.Rescue ? "Done" : "Approve once", () => send("approve"), true));
        acts.Children.Add(Pill("Comment", () => { steer.Visibility = steer.Visibility == Visibility.Visible ? Visibility.Collapsed : Visibility.Visible; if (steer.Visibility == Visibility.Visible) input.Focus(); return Task.CompletedTask; }));
        acts.Children.Add(Pill("Ignore", () => send("ignore")));
        foreach (Button b in acts.Children) b.Margin = new(0, 0, 8, 0);
        content.Children.Add(acts);
        input.KeyDown += async (_, e) => { if (e.Key == Key.Enter) { e.Handled = true; await send("comment"); } };
        content.Children.Add(steer);
        return card;
    }

    private Button Quiet(string text, Func<Task> tap) { var b = Plain(Lbl(text, Muted, 12), tap, pad: new(7, 3, 7, 3)); b.HorizontalAlignment = HorizontalAlignment.Left; return b; }

    // Agents: + New Agent, pending approvals, compact Life Coach, ONE unified Agents list, Always-On, and Digest.
    private void RenderAgents() {
        var sessions = GroupedSessions();
        static string RowMeta(TaskItem t) => string.Join(" / ", new[] { t.Badge, t.Device, t.Project.Length > 0 && !t.Project.Equals(t.DisplayTitle, StringComparison.OrdinalIgnoreCase) ? t.Project : "" }.Where(x => x.Length > 0));
        static bool IsPanelTaskUnread(TaskItem t) => (t.Status is "done" or "needs") && !(t.ReviewedAt > 0 && t.ReviewedAt >= t.Updated);
        static bool IsScheduled(TaskItem t) => (t.Status is "idle" or "open" or "queued" or "waiting_on")
            && (t.Progress.Contains("[scheduled]", StringComparison.OrdinalIgnoreCase)
                || (t.Status == "queued" && (t.Progress.Contains("queued on always-on", StringComparison.OrdinalIgnoreCase)
                    || t.Progress.Contains("auto-retry", StringComparison.OrdinalIgnoreCase)
                    || t.Need.Contains("auto-resum", StringComparison.OrdinalIgnoreCase))));
        static bool IsSessionReviewed(TaskItem t) => t.ReviewedAt > 0 && t.ReviewedAt >= t.Updated;
        static bool IsReviewablePending(TaskItem t) => (t.Status is "idle" or "open" or "waiting_on" or "queued") && !IsScheduled(t);
        var live = BoardTasks.ToList();
        var liveIds = live.Select(t => t.Id).ToHashSet();
        var sessionGroups = live
            .Where(t => !(t.ParentTaskId > 0 && t.ParentTaskId != t.Id && liveIds.Contains(t.ParentTaskId) && t.Status != "needs"))
            .GroupBy(t => t.SessionKey)
            .ToDictionary(g => g.Key, g => g.ToList());
        int UnreadFor(TaskItem t) { if (!sessionGroups.TryGetValue(t.SessionKey, out var g)) return 0; var c = g.Where(x => x.Mode == "checklist").ToList(); return (c.Count > 0 ? c : g).Count(IsPanelTaskUnread); }
        long LatestFor(TaskItem t) => sessionGroups.TryGetValue(t.SessionKey, out var g) ? g.Max(x => x.Updated) : t.Updated;
        Button taskRow(TaskItem t, string trail) {
            var meta = Row(8, 0, 0, 0);
            meta.Children.Add(Lbl(RowMeta(t), Faint, 11.5, m: new(0, 2, 0, 0)));
            meta.Children.Add(Lbl(trail, Faint, 11.5, m: new(8, 2, 0, 0)));
            var col = new StackPanel();
            col.Children.Add(DockPair(meta, Dock.Right, Lbl(t.DisplayTitle, Fg, 13.5)));
            var prev = new[] { t.Outcome, t.Status != "done" ? t.Progress : "", t.Status != "done" ? t.LastLog : "", t.Status != "done" ? t.Need : "" }.FirstOrDefault(x => x.Length > 0 && !x.Equals(t.DisplayTitle, StringComparison.OrdinalIgnoreCase)) ?? "";
            if (prev.Length > 0) col.Children.Add(new TextBlock { Text = prev, Foreground = Muted, FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 2, 0, 0) });
            return Plain(col, () => OpenTaskAsync(t.Id), pad: new(10, 7, 10, 7));
        }
        var add = Row(0, 18, 0, 0);
        AddChildren(add, Quiet("+ New Agent", async () => { await OpenHomeAsync(false, direct: true); _composer.Focus(); }));
        _pageStack.Children.Add(add);
        foreach (var a in _approvals) _pageStack.Children.Add(ApprovalBanner(a));
        if (_lifePlanner is { } lp && Str(lp, "mode") != "off") {
            var runningLp = Flag(lp, "running"); var planObj = lp["plan"] as JsonObject;
            var items = (planObj?["items"] as JsonArray)?.OfType<JsonObject>().ToList() ?? [];
            var pend = items.Where(x => Str(x, "status") == "pending").ToList();
            var appl = items.Where(x => Str(x, "status") == "applied" && Str(x, "external_id").Length > 0).ToList();
            if (runningLp || pend.Count > 0 || (appl.Count > 0 && _now - Num(planObj, "applied_at") < 86_400_000)) {
                _pageStack.Children.Add(Section("Life Coach"));
                var box = new StackPanel { Margin = new(14, 10, 14, 10) };
                if (runningLp) box.Children.Add(Lbl("Preparing tomorrow & upcoming focus…", Muted, 13));
                else if (pend.Count > 0) {
                    var calN = pend.Count(x => Str(x, "kind") == "calendar"); var remN = pend.Count - calN;
                    var acts = Row(0, 0, 0, 0);
                    var go = Pill("Review ›", () => { OpenAuthed("/api/life/view?tab=plan&section=schedule"); return Task.CompletedTask; }); go.Margin = new(0, 0, 6, 0);
                    AddChildren(acts, go, Pill("Dismiss", async () => { await ApiAsync("POST", "/api/life/action", new { kind = "planner_dismiss" }); await RefreshStateAsync(); }));
                    box.Children.Add(DockPair(acts, Dock.Right, Lbl($"Schedule ready ({calN} block{(calN == 1 ? "" : "s")}, {remN} reminder{(remN == 1 ? "" : "s")})", Fg, 13)));
                } else {
                    var acts = Row(0, 0, 0, 0);
                    var chk = Pill("Open Coach ›", () => { OpenAuthed("/api/life/view?tab=plan"); return Task.CompletedTask; }); chk.Margin = new(0, 0, 6, 0);
                    AddChildren(acts, chk, Pill("Undo", async () => { await ApiAsync("POST", "/api/life/action", new { kind = "planner_undo" }, 60); await RefreshStateAsync(); }));
                    box.Children.Add(DockPair(acts, Dock.Right, Lbl($"Synced {appl.Count} items to Calendar & Reminders", Muted, 12.5)));
                }
                _pageStack.Children.Add(CardBox(box));
            }
        }
        var allSessions = sessions[0].Concat(sessions[1]).Concat(sessions[2]).Concat(sessions[3]).Concat(sessions[4].Where(t => t.Status == "waiting_on")).ToList();
        var agents = new List<(TaskItem Task, int Unread, long Latest)>();
        var scheduled = new List<TaskItem>(); var paused = new List<TaskItem>(); var finished = new List<TaskItem>();
        foreach (var t in allSessions) {
            var unread = UnreadFor(t);
            var hasUnread = unread > 0 || (IsReviewablePending(t) && !IsSessionReviewed(t));
            if (t.Status is "needs" or "working" || hasUnread) agents.Add((t, unread, LatestFor(t)));
            else if (t.Status == "done") finished.Add(t);
            else if (t.Status is "idle" or "open" or "queued" or "waiting_on") {
                if (IsScheduled(t)) scheduled.Add(t); else paused.Add(t);
            }
        }
        static int AgentRank(TaskItem t) => t.Status == "needs" ? 0 : t.Status == "working" ? 1 : 2;
        agents = agents.OrderBy(a => AgentRank(a.Task)).ThenByDescending(a => a.Latest).ThenByDescending(a => a.Task.Id).ToList();
        var running = _localThreads.Where(l => l.Running).ToList();
        if (agents.Count > 0 || running.Count > 0) {
            _pageStack.Children.Add(Section("Agents"));
            foreach (var (t, unread, latest) in agents) {
                var titleRow = Row(0, 0, 0, 0);
                if (t.Status == "working") { var spin = Spinner(); spin.Margin = new(0, 0, 7, 0); titleRow.Children.Add(spin); }
                else if (t.Status == "needs") titleRow.Children.Add(new System.Windows.Shapes.Ellipse { Width = 6, Height = 6, Fill = Honey, VerticalAlignment = VerticalAlignment.Center, Margin = new(0, 0, 7, 0) });
                else if (t.Status == "waiting_on") titleRow.Children.Add(Lbl("◷", Muted, 11.5, m: new(0, 0, 6, 0)));
                titleRow.Children.Add(Lbl(t.DisplayTitle, Fg, 13.5, true));
                if (t.Status == "waiting_on") { var up = Chip("Up next", Muted, HoverBg); up.Margin = new(7, 0, 0, 0); titleRow.Children.Add(up); }
                var trail = Row(8, 0, 0, 0);
                if (unread > 0) { var ub = Chip($"{unread} unread", Honey, HoneyBg); ub.Margin = new(0, 0, 8, 0); trail.Children.Add(ub); }
                var metaTxt = RowMeta(t);
                if (metaTxt.Length > 0) trail.Children.Add(Lbl(metaTxt, Faint, 11.5, m: new(0, 0, 8, 0)));
                trail.Children.Add(Lbl(Ago(_now, latest), Faint, 11.5));
                var col = new StackPanel();
                col.Children.Add(DockPair(trail, Dock.Right, titleRow));
                var detail = t.Status == "needs"
                    ? t.NeedsSummary
                    : new[] { t.Status == "working" ? t.Progress : t.Outcome, t.Progress, t.LastLog, t.Title != t.DisplayTitle ? t.Title : "", t.Quote }
                        .FirstOrDefault(x => x.Length > 0 && !x.Equals(t.DisplayTitle, StringComparison.OrdinalIgnoreCase)) ?? "";
                if (detail.Length > 0) col.Children.Add(new TextBlock { Text = Regex.Replace(detail, @"\s+", " "), Foreground = Muted, FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 3, 0, 0) });
                var b = Plain(col, () => OpenTaskAsync(t.Id), pad: new(12, 9, 12, 9), radius: 12);
                b.ToolTip = "Open Workspace"; AutomationProperties.SetName(b, t.DisplayTitle);
                var card = CardBox(b); card.CornerRadius = new(12); card.Margin = new(0, 0, 0, 6);
                _pageStack.Children.Add(card);
            }
            foreach (var l in running) _pageStack.Children.Add(Plain(DockPair(Spinner(), Dock.Left, Lbl(l.Title, Fg, 13.5, true, new(8, 0, 0, 0))), () => OpenLocal(l), pad: new(10, 8, 10, 8), radius: 12));
        }
        if (_alwaysOn.Count > 0) {
            _pageStack.Children.Add(Section("Always-On Agents"));
            var svcRows = new StackPanel();
            foreach (var a in _alwaysOn) {
                if (svcRows.Children.Count > 0) svcRows.Children.Add(Hair());
                var col = new StackPanel(); var top = Row(0, 0, 0, 0);
                top.Children.Add(Lbl(a.Name, Fg, 13, true));
                var chip = Chip(a.Status, a.Status is "running" or "active" ? Good : Muted, HoverBg); chip.Margin = new(8, 0, 0, 0); top.Children.Add(chip);
                col.Children.Add(top);
                col.Children.Add(Lbl((a.LastRunAt > 0 ? $"Last pass {Ago(_now, a.LastRunAt)}" : "Watching live") + (a.PendingEvents > 0 ? $" ({a.PendingEvents} queued)" : ""), Faint, 11.5, m: new(0, 2, 0, 0)));
                var act = Pill("Logs ›", () => { OpenAuthed("/api/knowledge/view?tab=agents"); return Task.CompletedTask; });
                svcRows.Children.Add(new Border { Padding = new(12, 9, 12, 9), Child = DockPair(act, Dock.Right, col) });
            }
            _pageStack.Children.Add(CardBox(svcRows));
        }
        if (_approvals.Count == 0 && agents.Count == 0 && running.Count == 0 && _alwaysOn.Count == 0) _pageStack.Children.Add(Lbl("No active agents", Faint, 12.5, m: new(10, 14, 0, 0)));
        if (scheduled.Count + paused.Count + finished.Count == 0) return;
        var parts = new[] { scheduled.Count > 0 ? $"{scheduled.Count} scheduled" : "", paused.Count > 0 ? $"{paused.Count} paused" : "", finished.Count > 0 ? $"{finished.Count} finished" : "" }.Where(x => x.Length > 0);
        var line = Row(0, 0, 0, 0);
        foreach (var part in parts) line.Children.Add(Lbl(part, Faint, 12.5, m: new(0, 0, 10, 0)));
        line.Children.Add(Lbl(_digestOpen ? "Digest ▴" : "Digest ▾", Muted, 12.5, true));
        var toggle = Plain(line, () => { _digestOpen = !_digestOpen; RenderPage(); return Task.CompletedTask; }, pad: new(8, 5, 8, 5));
        toggle.HorizontalAlignment = HorizontalAlignment.Left; toggle.Margin = new(4, 24, 0, 6); _pageStack.Children.Add(toggle);
        if (!_digestOpen) return;
        var rows = new StackPanel { Margin = new(4) };
        foreach (var t in scheduled) { var acts = Row(6, 0, 4, 0); var res = Pill("Run now", () => ResumeTaskAsync(t.Id)); res.Margin = new(0, 0, 6, 0); AddChildren(acts, res, Pill("Done", () => SettleTaskAsync(t.Id))); rows.Children.Add(DockPair(acts, Dock.Right, taskRow(t, "scheduled" + (t.Updated > 0 ? " " + Ago(_now, t.Updated) : "")))); }
        foreach (var t in paused) {
            var acts = Row(6, 0, 4, 0);
            if (IsReviewablePending(t) && IsSessionReviewed(t)) { var ret = Pill("Return to review", async () => { await ApiAsync("POST", $"/api/tasks/{t.Id}/review", new { reviewed = false }); await RefreshStateAsync(); }); ret.Margin = new(0, 0, 6, 0); acts.Children.Add(ret); }
            var res = Pill("Resume", () => ResumeTaskAsync(t.Id)); res.Margin = new(0, 0, 6, 0); AddChildren(acts, res, Pill("Done", () => SettleTaskAsync(t.Id)));
            rows.Children.Add(DockPair(acts, Dock.Right, taskRow(t, t.Status + (t.Updated > 0 ? " " + Ago(_now, t.Updated) : ""))));
        }
        foreach (var t in finished) {
            var restore = Pill("Return to review", async () => { await ApiAsync("POST", $"/api/tasks/{t.Id}/review", new { reviewed = false }); await RefreshStateAsync(); });
            rows.Children.Add(DockPair(restore, Dock.Right, taskRow(t, Ago(_now, t.Updated))));
        }
        _pageStack.Children.Add(CardBox(rows));
    }

    private static string FormatObjectSummary(string kind, JsonObject? d) {
        if (kind == "transcript" || d == null) return "";
        return string.Join(" · ", d.Where(kv => kv.Key is not ("at" or "ts" or "updated" or "synced_at" or "target")).Select(kv => kv.Value switch {
            JsonValue v when v.TryGetValue<string>(out var s) && s.Trim().Length > 0 => $"{kv.Key.Replace('_', ' ')}: {(s.Trim().Length > 100 ? s.Trim()[..100] : s.Trim())}",
            JsonValue v when v.TryGetValue<double>(out var num) => $"{kv.Key.Replace('_', ' ')}: {num}",
            JsonArray a => $"{a.Count} {kv.Key.Replace('_', ' ')}",
            JsonObject o => $"{o.Count} {kv.Key.Replace('_', ' ')}",
            _ => ""
        }).Where(x => x.Length > 0).Take(3));
    }
    private static string FormatSubagentLog(string raw) {
        try {
            var v = JsonNode.Parse(raw) as JsonObject;
            var name = Str(v, "name"); if (name.Length == 0) name = "Subagent";
            var st = Str(v, "status");
            var info = Str(v, "summary") is { Length: > 0 } s ? s : Str(v, "prompt");
            var head = st.Length > 0 ? $"Subagent · {name} · {st}" : $"Subagent · {name}";
            return info.Length > 0 ? $"{head} — {info}" : head;
        } catch { return raw.Length > 0 ? $"Subagent · {raw}" : ""; }
    }
    private string? _openSubId;
    private List<ChatEntry> _openSubLog = [];
    private static (string, string) FormatFilesStep(string text) {
        static string Tail(string p) { var s = p.Split(['/', '\\'], StringSplitOptions.RemoveEmptyEntries); return s.Length >= 2 ? $"{s[^2]}/{s[^1]}" : s.LastOrDefault() ?? p; }
        if (text.StartsWith('{')) try {
            if (JsonNode.Parse(text) is JsonObject o) {
                if (o["changes"] is JsonArray arr && arr.Count > 0) {
                    var labels = new List<string>(); var paths = new List<string>();
                    foreach (var ch in arr.Take(6)) {
                        var p = Str(ch, "path"); if (p.Length == 0) continue;
                        var v = Str(ch, "kind").ToLowerInvariant() switch { "add" or "create" => "Created", "delete" or "remove" => "Deleted", "move" or "rename" => "Moved", _ => "Updated" };
                        labels.Add($"{v} {Tail(p)}"); paths.Add(p);
                    }
                    return (labels.Count > 0 ? string.Join(", ", labels) + (arr.Count > 6 ? $" (+{arr.Count - 6} more)" : "") : "", string.Join("\n", paths));
                }
                var sp = Str(o, "path") is { Length: > 0 } p1 ? p1 : Str(o, "file_path");
                return sp.Length > 0 ? ($"Updated {Tail(sp)}", sp) : ("", "");
            }
        } catch { }
        var first = text.Split('\n')[0].Trim();
        return first.StartsWith('/') || first.StartsWith('~') ? ($"Updated {Tail(first)}", first) : (first.Length > 130 ? first[..130] : first, "");
    }
    private async Task UpdateTaskConfigAsync(int tid, string? provider = null, string? model = null, string? effort = null, bool resume = false) {
        var body = new Dictionary<string, object>();
        if (!string.IsNullOrEmpty(provider)) body["provider"] = provider;
        if (model != null) body["model"] = model;
        if (effort != null) body["effort"] = effort;
        if (resume) body["resume"] = true;
        if (body.Count == 0) return;
        if (await ApiAsync("POST", $"/api/tasks/{tid}/config", body, 15) is JsonObject r) {
            var resumed = Flag(r, "resumed");
            SetStatus(resumed ? "Switched — resuming now" : "Updated — applies on next turn");
            await RefreshStateAsync(); UpdateOptions();
            if (resumed) await RefreshChatAsync();
        }
    }
    private void UpdateSubagents(int tid, JsonArray arr) {
        if (_selectedChat != tid) return;
        var next = arr.Select(x => new SubagentItem(Str(x, "id"), Str(x, "kind"), (int)Num(x, "task_id"), Str(x, "name"), Str(x, "status"), Str(x, "prompt"), Str(x, "summary"), Str(x, "device"), Num(x, "updated"), Str(x, "model"), Str(x, "effort"), Flag(x, "has_history"), Str(x, "activity"))).ToList();
        var sig = string.Join("|", next.Select(x => $"{x.Id}:{x.Name}:{x.Status}:{x.Activity}:{x.Summary}:{x.Model}:{x.Effort}"));
        if (sig == _subSig) return;
        _subSig = sig; _subagents.Clear(); _subagents.AddRange(next);
        RenderSubRail();
    }
    private async Task OpenSubagentHistoryAsync(SubagentItem sub, bool reload = false) {
        if (sub.Kind == "child_task" && sub.TaskId > 0) { await OpenTaskAsync(sub.TaskId); return; }
        if (!reload && _openSubId == sub.Id) { _openSubId = null; _openSubLog = []; RenderSubRail(); return; }
        if (_selectedChat is not { } tid || tid <= 0) return;
        _subRailOpen = true; _openSubId = sub.Id; if (!reload) _openSubLog = []; RenderSubRail();
        if (await ApiAsync("GET", $"/api/tasks/{tid}/subagent/{Uri.EscapeDataString(sub.Id)}", null, 30) is JsonObject resp && resp["log"] is JsonArray arr && _openSubId == sub.Id) {
            _openSubLog = Entries(arr, true); RenderSubRail();
        }
    }
    private void RenderSubRail() {
        var show = _page == "chat" && _selectedChat is > 0 && _subagents.Count > 0 && !OnBoard;
        _subRail.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        _subStack.Children.Clear();
        if (!show) return;
        if (!_subRailOpen) {
            _subRail.Width = 44;
            var btn = Pill($"{_subagents.Count}", () => { _subRailOpen = true; RenderSubRail(); return Task.CompletedTask; });
            btn.ToolTip = $"Show {_subagents.Count} subagent(s)"; btn.Margin = new(6, 12, 6, 0);
            _subStack.Children.Add(btn);
            return;
        }
        var openSub = _openSubId != null ? _subagents.FirstOrDefault(x => x.Id == _openSubId) : null;
        _subRail.Width = openSub != null ? 400 : 310;
        var hide = Quiet("Hide ›", () => { _subRailOpen = false; RenderSubRail(); return Task.CompletedTask; });
        if (openSub != null) {
            var back = Quiet("‹ Subagents", () => { _openSubId = null; _openSubLog = []; RenderSubRail(); return Task.CompletedTask; });
            var right = Row(0, 0, 0, 0); AddChildren(right, Quiet("↻", () => OpenSubagentHistoryAsync(openSub, true)), hide);
            var top = DockPair(right, Dock.Right, back); top.Margin = new(12, 10, 12, 8);
            var title = Lbl(openSub.Name.Length > 0 ? openSub.Name : "Subagent", Fg, 13.5, true, new(14, 0, 14, 8));
            AddChildren(_subStack, top, title, Hair());
            var box = new StackPanel { Margin = new(14, 10, 14, 14) };
            if (_openSubLog.Count == 0) box.Children.Add(Lbl("Loading subagent history…", Faint, 12.5));
            else foreach (var e in _openSubLog.TakeLast(60)) box.Children.Add(Lbl($"{(e.Who == "owner" ? "Prompt" : e.Who == "tool" ? "Step" : openSub.Name)}: {(e.Text.Length > 320 ? e.Text[..320] + "…" : e.Text)}", e.Who == "tool" ? Faint : Muted, 12, m: new(0, 3, 0, 3)));
            _subStack.Children.Add(box);
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () => _subScroll.ScrollToBottom());
            return;
        }
        var hdr = DockPair(hide, Dock.Right, Section("Subagents", _subagents.Count)); hdr.Margin = new(12, 4, 12, 6);
        AddChildren(_subStack, hdr, Hair());
        var parent = _tasks.FirstOrDefault(x => x.Id == _selectedChat);
        var list = new StackPanel { Margin = new(12) };
        static bool IsGen(string s) => s.Trim().ToLowerInvariant() is "" or "completed" or "inprogress" or "in_progress" or "running" or "working" or "done" or "pending" or "closed";
        foreach (var sub in _subagents) {
            var card = new StackPanel { Margin = new(12, 10, 12, 10) };
            var head = Row(0, 0, 0, 4);
            head.Children.Add(Lbl(sub.Name.Length > 0 ? sub.Name : "Subagent", Fg, 13, true, new(0, 0, 6, 0)));
            if (sub.Status.Length > 0) head.Children.Add(StatusChip(sub.Status));
            card.Children.Add(head);
            var live = new[] { sub.Activity, sub.Summary, sub.Prompt }.FirstOrDefault(x => !IsGen(x)) ?? (sub.Status == "done" ? "Finished" : "Working…");
            card.Children.Add(new TextBlock { Text = live, Foreground = Muted, FontSize = 12, TextWrapping = TextWrapping.Wrap, MaxHeight = 52, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 0, 0, 4) });
            var diffModel = (sub.Model.Length > 0 && sub.Model != (parent?.AgentModel ?? "")) || (sub.Effort.Length > 0 && sub.Effort != (parent?.AgentEffort ?? ""));
            var diffDev = sub.Device.Length > 0 && sub.Device != (parent?.Device ?? "");
            var spec = string.Join(" · ", new[] { diffModel ? sub.Model : "", diffModel ? (sub.Effort == "xhigh" ? "Extra high" : sub.Effort) : "", diffDev ? sub.Device : "" }.Where(x => x.Length > 0));
            if (spec.Length > 0) card.Children.Add(Lbl(spec, Faint, 11, m: new(0, 2, 0, 0)));
            var btn = Hand(new Button { Content = card, Background = Card, BorderBrush = Line, BorderThickness = new(1), Padding = new(0), Margin = new(0, 0, 0, 10), Template = Tpl(12), HorizontalContentAlignment = HorizontalAlignment.Stretch });
            btn.Click += async (_, _) => await OpenSubagentHistoryAsync(sub);
            list.Children.Add(btn);
        }
        _subStack.Children.Add(list);
    }
    private void RenderPage() {
        _pageStack.Children.Clear();
        if (_page == "agents") RenderAgents();
        else if (_page == "rules") {
            var agentRules = _rules.Where(x => !x.IsExtension).ToList();
            var siteTweaks = _rules.Where(x => x.IsExtension).ToList();
            _ruleAdd.Visibility = _rulesTab == 0 && _showRuleAdd ? Visibility.Visible : Visibility.Collapsed;
            var rBar = new DockPanel { Margin = new(0, 10, 0, 4) };
            var rightTools = Row(0, 0, 0, 0);
            var mb = ManagerButton(); mb.Margin = new(0, 0, 6, 0); rightTools.Children.Add(mb);
            if (_rulesTab == 0) rightTools.Children.Add(Pill(_showRuleAdd ? "Cancel" : "+ New", () => { _showRuleAdd = !_showRuleAdd; RenderPage(); return Task.CompletedTask; }, primary: !_showRuleAdd));
            AddDock(rBar, Dock.Right, rightTools);
            var tabs = Row(0, 0, 0, 0);
            Button tabBtn(string title, int count, int idx) {
                var active = _rulesTab == idx;
                var b = Plain(Lbl(count > 0 ? $"{title} ({count})" : title, active ? Fg : Muted, 13, active), () => { _rulesTab = idx; _confirmRule = 0; if (idx != 0) _showRuleAdd = false; RenderPage(); return Task.CompletedTask; }, () => active, new(12, 6, 12, 6), 14);
                b.Margin = new(0, 0, 6, 0); return b;
            }
            AddChildren(tabs, tabBtn("Rules", agentRules.Count, 0), tabBtn("Meta", siteTweaks.Count, 1));
            rBar.Children.Add(tabs); _pageStack.Children.Add(rBar);
            if (_showManager) _pageStack.Children.Add(ManagerPanel());
            var activeList = _rulesTab == 0 ? agentRules : siteTweaks;
            if (activeList.Count == 0) _pageStack.Children.Add(Lbl(_rulesTab == 0 ? "No agent rules yet." : "No browser Meta-extensions yet.", Faint, 13.5, m: new(2, 16, 0, 0)));
            foreach (var g in activeList.GroupBy(x => x.Scope).OrderBy(x => x.Key, StringComparer.Ordinal)) {
                _pageStack.Children.Add(Section(ScopeName(g.Key), g.Count()));
                var rows = new StackPanel();
                foreach (var r in g) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    var sure = _confirmRule == r.Id;
                    var del = Remove(sure, "Remove rule", async () => { if (sure) { _confirmRule = 0; await ApiAsync("DELETE", $"/api/rules/{r.Id}"); await RefreshStateAsync(); } else { _confirmRule = r.Id; RenderPage(); } });
                    var id = Lbl($"R{r.Id}", Faint, 11.5, m: new(10, 3, 4, 0)); id.VerticalAlignment = VerticalAlignment.Top;
                    var row = new DockPanel { Margin = new(14, 11, 8, 11) }; AddDock(row, Dock.Right, del); AddDock(row, Dock.Right, id);
                    var body = new StackPanel(); body.Children.Add(new TextBlock { Text = r.Text, FontSize = 14, TextWrapping = TextWrapping.Wrap, LineHeight = 21 });
                    if (r.CheckCmd.Length > 0) body.Children.Add(new TextBlock { Text = r.CheckCmd, FontFamily = Mono, FontSize = 11.5, Foreground = Faint, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 4, 0, 0) });
                    var meta = new WrapPanel { Margin = new(0, 5, 0, 0) };
                    var exp = Math.Max(r.Exposures, r.Hits);
                    var flags = string.Join(" · ", new[] { r.CheckCmd.Length > 0 ? "check script" : "", r.WhenJson.Length > 0 ? "triggered" : "", r.EnforcementMode == "negative_guardrail" ? "guardrail" : "", r.Noisy ? (r.Overrides > 0 ? $"noisy ({r.Overrides})" : "noisy") : "", r.Fails > 0 ? $"{r.Fails} fail{(r.Fails == 1 ? "" : "s")}" : "" }.Where(x => x.Length > 0));
                    if (flags.Length > 0) meta.Children.Add(Lbl(flags, r.Fails > 0 ? Alert : r.Noisy ? Honey : Faint, 11.5, m: new(0, 2, 10, 2)));
                    var refsOpen = _openRefs.Contains(r.Id);
                    if (r.CodeRefs is { Count: > 0 } refs) {
                        var refBtn = Plain(Lbl($"{refs.Count} file{(refs.Count == 1 ? "" : "s")} {(refsOpen ? "▴" : "▾")}", refsOpen ? Fg : Muted, 11.5, true),
                            () => { if (!_openRefs.Add(r.Id)) _openRefs.Remove(r.Id); RenderPage(); return Task.CompletedTask; }, () => refsOpen, new(7, 2, 7, 2), 6);
                        refBtn.Margin = new(0, 0, 6, 2); meta.Children.Add(refBtn);
                    }
                    var uKey = $"rule:{r.Id}"; var uOpen = _usageKey == uKey;
                    if (r.Acks > 0 || exp > 0) {
                        var lbl = r.Acks > 0 ? $"{r.Acks} ack{(r.Acks == 1 ? "" : "s")} · {exp} shown" : $"{exp} shown";
                        var ub = Plain(Lbl(lbl + (uOpen ? " ▴" : " ▾"), uOpen ? Fg : (r.Acks > 0 ? Muted : (r.UnusedNoise ? Honey : Faint)), 11.5, uOpen), () => ToggleUsageAsync("rule", r.Id), () => uOpen, new(7, 2, 7, 2), 6);
                        ub.ToolTip = "Inspect usage history"; ub.Margin = new(0, 0, 6, 2); meta.Children.Add(ub);
                    } else if (!r.IsExtension && r.CheckCmd.Length == 0 && r.Fails == 0) meta.Children.Add(Lbl("unused", Faint, 11.5, m: new(0, 2, 6, 2)));
                    if (meta.Children.Count > 0) body.Children.Add(meta);
                    if (refsOpen && r.CodeRefs is { Count: > 0 } openList) {
                        var refList = new StackPanel { Margin = new(0, 4, 0, 0) };
                        foreach (var rf in openList) {
                            var lbl = rf.Label; var rt = Lbl(lbl, Link, 11.5); rt.FontFamily = Mono;
                            var rb = Plain(rt, () => { Clipboard.SetText(lbl); SetStatus($"Copied {lbl}"); return Task.CompletedTask; }, pad: new(6, 3, 6, 3), radius: 6);
                            rb.HorizontalAlignment = HorizontalAlignment.Left; rb.ToolTip = $"Copy {lbl}"; refList.Children.Add(rb);
                        }
                        body.Children.Add(refList);
                    }
                    if (uOpen) {
                        var drawerBox = new StackPanel();
                        var flagRow = Row(0, 6, 0, 0); flagRow.Children.Add(Quiet("Not useful", () => OverrideRuleAsync(r.Id)));
                        drawerBox.Children.Add(flagRow); drawerBox.Children.Add(UsageDrawer(uKey));
                        body.Children.Add(drawerBox);
                    }
                    row.Children.Add(body); rows.Children.Add(row);
                }
                _pageStack.Children.Add(CardBox(rows));
            }
        } else if (_page == "knowledge") {
            var bar = new DockPanel { Margin = new(0, 10, 0, 8) };
            var right = Row(0, 0, 0, 0);
            var mb = ManagerButton(); mb.Margin = new(0, 0, 6, 0); right.Children.Add(mb);
            right.Children.Add(Pill("Index My Life", () => { _showLearn = !_showLearn; RenderPage(); return Task.CompletedTask; }));
            AddDock(bar, Dock.Right, right);
            var seg = Row(0, 0, 0, 0);
            Button kbTab(string label, string id) {
                var on = _dataTab == id;
                var b = Plain(Lbl(label, on ? Fg : Muted, 12.5, on), () => { _dataTab = id; _kbOpenId = ""; RenderPage(); return Task.CompletedTask; }, () => on, new(11, 5, 11, 5), 7);
                b.Margin = new(0, 0, 2, 0); return b;
            }
            AddChildren(seg, kbTab("Knowledge", "all"), kbTab("Planner", "planner"), kbTab("Life OS", "life_os"), kbTab($"Logins ({_creds.Count})", "vault"));
            bar.Children.Add(CardBox(new Border { Padding = new(2), Child = seg }));
            _pageStack.Children.Add(bar);
            if (_showManager) _pageStack.Children.Add(ManagerPanel());
            if (_showLearn) {
                var box = new StackPanel { Margin = new(14, 12, 14, 12) };
                var syncOn = _kbHealth?["index_life"]?["enabled"]?.GetValue<bool>() ?? true;
                var hdrRight = Row(0, 0, 0, 0);
                var syncBtn = Plain(Lbl(syncOn ? "Continuous sync: On" : "Continuous sync: Off", syncOn ? Good : Muted, 11.5, syncOn), async () => { await ApiAsync("POST", "/api/index-life/config", new JsonObject { ["enabled"] = !syncOn }); await RefreshStateAsync(); }, () => syncOn, new(9, 4, 9, 4), 12);
                syncBtn.Margin = new(0, 0, 8, 0);
                AddChildren(hdrRight, syncBtn, Remove(false, "Close", () => { _showLearn = false; RenderPage(); return Task.CompletedTask; }));
                box.Children.Add(DockPair(hdrRight, Dock.Right, Lbl("Index My Life", Fg, 15, true)));
                var exRow = new WrapPanel { Margin = new(0, 6, 0, 8) };
                exRow.Children.Add(Lbl("Exclude:", Faint, 12, m: new(0, 4, 8, 0)));
                foreach (var (exId, exTitle) in LearnExclusions) {
                    var off = _learnExclude.Contains(exId);
                    var tb = new TextBlock { Text = exTitle, Foreground = off ? Alert : Muted, FontSize = 12, FontWeight = off ? FontWeights.SemiBold : FontWeights.Normal, TextDecorations = off ? TextDecorations.Strikethrough : null };
                    var eb = Plain(tb, () => { if (!_learnExclude.Add(exId)) _learnExclude.Remove(exId); RenderPage(); return Task.CompletedTask; }, () => off, new(9, 4, 9, 4), 12);
                    eb.Margin = new(0, 0, 6, 4); exRow.Children.Add(eb);
                }
                box.Children.Add(exRow);
                var focusBox = Edit(13); focusBox.Text = _learnFocus;
                focusBox.TextChanged += (_, _) => _learnFocus = focusBox.Text;
                var focusWrap = Field(focusBox, "Focus or extra exclusions…", 34); focusWrap.Margin = new(0, 0, 0, 6);
                box.Children.Add(focusWrap);
                var readyP = _providers.Where(p => p.SignedIn).ToList();
                var pList = readyP.Count > 0 ? readyP : _providers;
                if (pList.Count > 0) {
                    var pRow = new WrapPanel { Margin = new(0, 0, 0, 8) };
                    pRow.Children.Add(Lbl("AI:", Faint, 12, m: new(0, 4, 8, 0)));
                    var curP = ActiveLearnProvider;
                    foreach (var p in pList) {
                        var on = p.Id == curP;
                        var pb = Plain(Lbl(p.Label, on ? Fg : Muted, 12, on), () => { _learnProvider = p.Id; RenderPage(); return Task.CompletedTask; }, () => on, new(9, 4, 9, 4), 12);
                        pb.Margin = new(0, 0, 6, 4); pRow.Children.Add(pb);
                    }
                    box.Children.Add(pRow);
                }
                box.Children.Add(new TextBlock { Text = "Read-only. Account numbers, card numbers, and secrets are never stored.", Foreground = Muted, FontSize = 11.5, TextWrapping = TextWrapping.Wrap, Margin = new(0, 0, 0, 10) });
                var acts = Row(0, 0, 0, 0);
                var start = Pill("Start indexing", StartPersonalAuditAsync, primary: true); start.Margin = new(0, 0, 8, 0);
                AddChildren(acts, start, Pill("Close", () => { _showLearn = false; RenderPage(); return Task.CompletedTask; }));
                box.Children.Add(acts);
                _pageStack.Children.Add(CardBox(box));
            }
            var kbBody = new StackPanel();
            void renderKbBody() {
                kbBody.Children.Clear();
                if (_dataTab is "all" or "life_os" or "planner") {
                    var (title, btnLbl, path) = _dataTab switch {
                        "planner" => ("Life Coach", "Open interactive Life Coach", "/api/life/view?tab=plan"),
                        "life_os" => ("Life OS", "Open interactive Life OS", "/api/life/view"),
                        _ => ("Knowledge Base", "Open interactive Knowledge Base", "/api/knowledge/view"),
                    };
                    var head = new DockPanel { Margin = new(0, 8, 0, 8) };
                    AddDock(head, Dock.Right, Pill(btnLbl, () => { OpenAuthed(path); return Task.CompletedTask; }, primary: true));
                    head.Children.Add(Section(title)); kbBody.Children.Add(head);
                } else if (_dataTab == "vault") {
                    var vh = new DockPanel { Margin = new(0, 8, 0, 4) };
                    AddDock(vh, Dock.Right, Pill(_showAddLogin ? "Cancel" : "+ Add login", () => { _showAddLogin = !_showAddLogin; renderKbBody(); return Task.CompletedTask; }));
                    vh.Children.Add(Section("Saved Logins", _creds.Count));
                    kbBody.Children.Add(vh);
                    var vrows = new StackPanel();
                    if (_showAddLogin) {
                        var form = new StackPanel { Margin = new(14, 10, 14, 10) };
                        var siteBox = new TextBox { Background = Bg, Foreground = Fg, CaretBrush = Fg, BorderBrush = Line, BorderThickness = new(1), Padding = new(8, 5, 8, 5), Margin = new(0, 0, 0, 6), ToolTip = "Website (e.g. github.com)" };
                        var userBox = new TextBox { Background = Bg, Foreground = Fg, CaretBrush = Fg, BorderBrush = Line, BorderThickness = new(1), Padding = new(8, 5, 8, 5), Margin = new(0, 0, 0, 6), ToolTip = "Username or email" };
                        var pwBox = new PasswordBox { Background = Bg, Foreground = Fg, CaretBrush = Fg, BorderBrush = Line, BorderThickness = new(1), Padding = new(8, 5, 8, 5), Margin = new(0, 0, 0, 8) };
                        AddChildren(form, Lbl("Website (e.g. github.com)", Muted, 11.5), siteBox, Lbl("Username or email", Muted, 11.5), userBox, Lbl("Password (encrypted; never shown to agents)", Muted, 11.5), pwBox,
                            Pill("Save login", async () => {
                                var pw = pwBox.Password; pwBox.Clear();
                                if (string.IsNullOrWhiteSpace(siteBox.Text) || string.IsNullOrEmpty(pw)) return;
                                if (await ApiAsync("POST", "/api/credentials", new JsonObject { ["site"] = siteBox.Text.Trim(), ["username"] = userBox.Text.Trim(), ["password"] = pw }) != null) {
                                    _showAddLogin = false; await LoadCredentialsAsync(); SetStatus($"Saved login for {siteBox.Text.Trim()}"); renderKbBody();
                                }
                            }, primary: true));
                        vrows.Children.Add(form);
                    }
                    if (_creds.Count == 0 && !_showAddLogin) vrows.Children.Add(new TextBlock { Text = "No saved website logins yet.", Foreground = Faint, FontSize = 12.5, Margin = new(14, 11, 14, 11), TextWrapping = TextWrapping.Wrap });
                    else if (_creds.Count > 0) {
                        var listPanel = new StackPanel();
                        void fillCreds() {
                            listPanel.Children.Clear();
                            var cq = _credQuery.Trim();
                            var matched = cq.Length == 0 ? _creds : _creds.Where(c => c.Site.Contains(cq, StringComparison.OrdinalIgnoreCase) || c.User.Contains(cq, StringComparison.OrdinalIgnoreCase) || c.Label.Contains(cq, StringComparison.OrdinalIgnoreCase)).ToList();
                            foreach (var c in matched.Take(80)) {
                                listPanel.Children.Add(Hair());
                                if (c.Kind == "card") listPanel.Children.Add(Listing(c.Label, $"{c.Brand} •••• {c.Last4}", Row(0, 0, 0, 0), 34));
                                else {
                                    var sure = _confirmCred == c.Id;
                                    var del = Remove(sure, "Remove login", async () => {
                                        if (sure) { _confirmCred = ""; await ApiAsync("DELETE", "/api/credentials", new JsonObject { ["site"] = c.Site, ["username"] = c.User }); await LoadCredentialsAsync(); renderKbBody(); }
                                        else { _confirmCred = c.Id; fillCreds(); }
                                    });
                                    listPanel.Children.Add(Listing(c.Site, c.User.Length > 0 ? c.User : "(no username)", del, 34));
                                }
                            }
                        }
                        var fb = new TextBox { Text = _credQuery, Background = Bg, Foreground = Fg, CaretBrush = Fg, BorderBrush = Line, BorderThickness = new(1), Padding = new(8, 5, 8, 5), Margin = new(14, 9, 14, 9), ToolTip = "Filter saved logins" };
                        fb.TextChanged += (_, _) => { _credQuery = fb.Text; fillCreds(); };
                        vrows.Children.Add(fb); fillCreds(); vrows.Children.Add(listPanel);
                    }
                    kbBody.Children.Add(CardBox(vrows));
                } else {
                    _dataTab = "all"; renderKbBody(); return;
                }
            }
            renderKbBody();
            _pageStack.Children.Add(kbBody);
        } else if (_page == "apps") {
            _pageStack.Children.Add(Section("Your Apps"));
            var rows = new StackPanel();
            foreach (var a in _apps) {
                if (rows.Children.Count > 0) rows.Children.Add(Hair());
                var row = Listing(a.Title.Length > 0 ? a.Title : a.Slug, a.Description, Lbl("›", Faint, 14));
                var openBtn = Hand(new Button { Content = row, Background = Brushes.Transparent, BorderThickness = new(0), Padding = new(0), HorizontalContentAlignment = HorizontalAlignment.Stretch });
                openBtn.Click += (_, _) => OpenAuthed($"/app/{a.Slug}");
                var cm = new ContextMenu();
                var miOpen = new MenuItem { Header = "Open" }; miOpen.Click += (_, _) => OpenAuthed($"/app/{a.Slug}");
                var miDel = new MenuItem { Header = "Remove" }; miDel.Click += async (_, _) => { await ApiAsync("DELETE", $"/api/apps/{a.Slug}"); await RefreshStateAsync(); };
                cm.Items.Add(miOpen); cm.Items.Add(miDel); openBtn.ContextMenu = cm;
                rows.Children.Add(openBtn);
            }
            foreach (var r in _rules.Where(x => x.IsExtension)) {
                if (rows.Children.Count > 0) rows.Children.Add(Hair());
                var row = Listing(r.Scope.Length > 0 ? ScopeName(r.Scope) : "Site Extension", r.Text, Chip("Site Extension", Muted, HoverBg));
                var cm = new ContextMenu();
                var miDel = new MenuItem { Header = "Remove extension" }; miDel.Click += async (_, _) => { await ApiAsync("DELETE", $"/api/rules/{r.Id}"); await RefreshStateAsync(); };
                cm.Items.Add(miDel); row.ContextMenu = cm;
                rows.Children.Add(row);
            }
            if (rows.Children.Count == 0) rows.Children.Add(Lbl("No apps yet.", Faint, 13.5, m: new(14, 14, 14, 14)));
            _pageStack.Children.Add(CardBox(rows));
        } else if (_page == "devices") {
            if (_pairTicket.Length == 0) _ = LoadPairTicketAsync(false);
            _pageStack.Children.Add(Section("Connect another device"));
            var copyBtn = Pill("Copy link", () => { if (_pairTicket.Length > 0) { Clipboard.SetText(_pairTicket); SetStatus("Copied pairing link to clipboard."); } return Task.CompletedTask; });
            copyBtn.IsEnabled = _pairTicket.Length > 0;
            var newBtn = Pill("New code", () => LoadPairTicketAsync(true)); newBtn.Margin = new(8, 0, 0, 0);
            var pairBtns = Row(0, 0, 0, 0); pairBtns.Children.Add(copyBtn); pairBtns.Children.Add(newBtn);
            var pairText = new StackPanel { Margin = new(0, 10, 12, 10) };
            AddChildren(pairText, Lbl("Pairing link", Fg, 14, true), Lbl(_pairTicket.Length > 0 ? _pairTicket : "Generating pairing link…", Faint, 11.5, m: new(0, 2, 0, 0)));
            var ext = Listing("Browser extension", "Chrome, Edge or Brave — unzip and Load unpacked.", Pill("Download", () => { OpenUrl(ExtensionUrl); return Task.CompletedTask; }));
            FrameworkElement ociRow;
            if (VmConnected) {
                ociRow = Listing("24/7 Cloud VM", "Connected", Chip("Connected", Good, GoodBg));
            } else {
                var ociBtn = Pill("Deploy to Oracle", () => {
                    if (_pairTicket.Length > 0) Clipboard.SetText(_pairTicket);
                    OpenUrl("https://cloud.oracle.com/resourcemanager/stacks/create?zipUrl=https://github.com/agenticaiuw/hive/releases/download/latest/hive-oracle-stack.zip");
                    SetStatus("Pairing link copied — paste it in Oracle Resource Manager and click Create."); return Task.CompletedTask;
                }); ociBtn.IsEnabled = _pairTicket.Length > 0;
                var retryBtn = Pill("Retry script", () => {
                    Clipboard.SetText($"curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '{_pairTicket}'");
                    SetStatus("Copied — paste into Oracle Cloud Shell (>_) to auto-retry until Free ARM opens."); return Task.CompletedTask;
                }); retryBtn.IsEnabled = _pairTicket.Length > 0; retryBtn.Margin = new(8, 0, 0, 0);
                var ociBtns = Row(0, 0, 0, 0); ociBtns.Children.Add(ociBtn); ociBtns.Children.Add(retryBtn);
                ociRow = Listing("24/7 Cloud VM (Free on Oracle)", "Optional always-on server via Cloudflare Edge.", ociBtns);
            }
            var pairCard = new StackPanel(); AddChildren(pairCard, new DockPanel { Margin = new(14, 2, 14, 2), Children = { Docked(pairBtns, Dock.Right), pairText } }, Hair(), ociRow, Hair(), ext);
            _pageStack.Children.Add(CardBox(pairCard));
            _pageStack.Children.Add(Section("Hive Server"));
            var srv = new StackPanel(); srv.Children.Add(Listing("Automatic server updates", "Updates automatically when idle.", Chip("Auto", Good, GoodBg)));
            srv.Children.Add(Hair());
            srv.Children.Add(Listing("Developer / Full-Autonomy Mode", _devMode ? "On · skips takeover confirmation popups" : "Off · asks before taking over mouse/keyboard", Pill(_devMode ? "Turn Off" : "Enable", async () => { _devMode = !_devMode; await ApiAsync("POST", "/api/dev-mode", new JsonObject { ["enabled"] = _devMode }); RenderPage(); })));
            if (_buildChanges.Count > 0) {
                var notes = new StackPanel { Margin = new(14, 10, 14, 12) }; notes.Children.Add(Lbl(_buildNote, Faint, 11.5, true, new(0, 0, 0, 4)));
                foreach (var c in _buildChanges) notes.Children.Add(new TextBlock { Text = "•  " + c, Foreground = Muted, FontSize = 13, LineHeight = 19, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 0) });
                AddChildren(srv, Hair(), notes);
            }
            _pageStack.Children.Add(CardBox(srv));
            _pageStack.Children.Add(Section("Voice dictation"));
            var voiceChip = !_voiceLoaded ? Chip("Checking…", Muted, HoverBg) : _voiceVmInstalled ? Chip("Server ready", Good, GoodBg) : Chip("Not installed on server", Muted, HoverBg);
            var voiceDesc = _voiceModel.Length > 0 ? $"{_voiceModel} · Run on: {_voiceRunOn}" : "Speech-to-text";
            var runBtns = Row(0, 0, 0, 0);
            foreach (var (val, lbl) in new[] { ("auto", "Auto"), ("local", "This PC"), ("vm", "Server"), ("mobile", "Phone") }) {
                var on = _voiceRunOn == val;
                var vb = Plain(Lbl(lbl, on ? Honey : Muted, 12.5, on), () => SetVoiceRunOnAsync(val), () => on, new(10, 5, 10, 5), 14);
                vb.IsEnabled = !_voiceSaving; vb.Margin = new(4, 0, 0, 0); runBtns.Children.Add(vb);
            }
            var voiceCard = new StackPanel();
            AddChildren(voiceCard, Listing("Voice dictation", voiceDesc, voiceChip), Hair(),
                new DockPanel { Margin = new(14, 10, 14, 10), Children = { Docked(runBtns, Dock.Right), Lbl("Run on", Fg, 13.5) } });
            _pageStack.Children.Add(CardBox(voiceCard));
            _pageStack.Children.Add(Section("Life Coach"));
            var lpMode = Str(_lifePlanner, "mode") is { Length: > 0 } lm ? lm : "propose";
            var lpBtns = Row(0, 0, 0, 0);
            foreach (var (val, lbl) in new[] { ("off", "Off"), ("propose", "Propose"), ("auto", "Auto-sync") }) {
                var on = lpMode == val;
                var lb = Plain(Lbl(lbl, on ? Honey : Muted, 12.5, on), async () => { await ApiAsync("POST", "/api/life/action", new { kind = "planner_config", mode = val }); await RefreshStateAsync(); }, () => on, new(10, 5, 10, 5), 14);
                lb.Margin = new(4, 0, 0, 0); lpBtns.Children.Add(lb);
            }
            var openLp = Pill("Open Coach ›", () => { OpenAuthed("/api/life/view?tab=plan"); return Task.CompletedTask; }); openLp.Margin = new(8, 0, 0, 0); lpBtns.Children.Add(openLp);
            _pageStack.Children.Add(CardBox(new StackPanel { Children = { new DockPanel { Margin = new(14, 10, 14, 10), Children = { Docked(lpBtns, Dock.Right), Lbl("Life Coach & Schedule", Fg, 13.5) } } } }));
            if (_harnesses.Count > 0) {
                var connect = Pill("Connect all", ConnectAllHarnessesAsync); connect.Margin = new(0, 8, 0, 0);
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
                    if (p.IsDefault) right.Children.Add(Chip("Default", Honey, HoneyBg));
                    else { right.Children.Add(Pill("Set default", () => SetDefaultProviderAsync(p.Id))); var ok = Chip("Signed in", Good, GoodBg); ok.Margin = new(8, 0, 0, 0); right.Children.Add(ok); }
                } else if (p.Installed && p.Detail != "Checking…") right.Children.Add(Pill(p.Pending ? "Retry" : "Sign in", () => LoginProviderAsync(p.Id)));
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
        }
    }

    private DateTime _exeMtimeUtc;
    private readonly DispatcherTimer _updateTimer = new() { Interval = TimeSpan.FromSeconds(60) };

    internal static bool ShouldAutoRelaunch(DateTime launchedUtc, DateTime diskUtc, bool isActive) =>
        launchedUtc > DateTime.MinValue && diskUtc > launchedUtc && !isActive;

    private void StartIdleUpdateWatcher() {
        var exe = Environment.ProcessPath;
        if (string.IsNullOrEmpty(exe) || !File.Exists(exe)) return;
        _exeMtimeUtc = File.GetLastWriteTimeUtc(exe);
        Deactivated += (_, _) => TrySilentIdleRelaunch();
        _updateTimer.Tick += (_, _) => TrySilentIdleRelaunch();
        _updateTimer.Start();
    }

    private void TrySilentIdleRelaunch() {
        if (_quitting) return;
        var exe = Environment.ProcessPath;
        if (string.IsNullOrEmpty(exe) || !File.Exists(exe)) return;
        if (!ShouldAutoRelaunch(_exeMtimeUtc, File.GetLastWriteTimeUtc(exe), IsActive)) return;
        _quitting = true;
        _updateTimer.Stop();
        try {
            Process.Start(new ProcessStartInfo(exe ?? "", "--background") { UseShellExecute = false });
            _tray?.Dispose();
            Application.Current.Shutdown();
        } catch { _quitting = false; _updateTimer.Start(); }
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
