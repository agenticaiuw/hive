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
    private bool _showLearn, _showAddLogin, _showManager, _managerBusy, _usageLoading;
    private string _learnFocus = "", _learnDepth = "thorough", _learnProvider = "", _learnEffort = "xhigh", _confirmCred = "", _credQuery = "", _kbQuery = "", _kbOpenId = "", _managerSec = "", _usageKey = "";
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
        return Pill(n > 0 ? $"Manager · {n}" : "Manager", () => { _showManager = !_showManager; RenderPage(); return Task.CompletedTask; }, primary: n > 0);
    }
    private FrameworkElement ManagerPanel() {
        var box = new StackPanel { Margin = new(14, 12, 14, 12) };
        var rr = _kbHealth?["rules"]; var mm = _kbHealth?["memories"];
        var stats = $"{Num(rr, "active")} rules · {Num(mm, "active")} memories · {Num(rr, "archived") + Num(mm, "archived")} archived";
        var run = Pill(_managerBusy ? "Running…" : "Run consolidation", async () => {
            if (_managerBusy) return; _managerBusy = true; RenderPage();
            try { await ApiAsync("POST", "/api/knowledge/consolidate", new JsonObject(), 120); SetStatus("Consolidation complete"); }
            finally { _managerBusy = false; await RefreshStateAsync(); }
        }, primary: true); run.IsEnabled = !_managerBusy;
        var hdr = Row(0, 0, 0, 0); AddChildren(hdr, Lbl("Ambient Manager", Fg, 14, true), Lbl(stats, Faint, 11.5, m: new(8, 2, 0, 0)));
        box.Children.Add(DockPair(run, Dock.Right, hdr));
        if (_kbHealth?["open_decisions"] is JsonArray decs) foreach (var d in decs) {
            var did = (int)Num(d, "id"); if (did <= 0) continue; var dt = d?["data"];
            var card = new StackPanel { Margin = new(10, 8, 10, 8) };
            card.Children.Add(Lbl(Str(d, "title"), Fg, 13, true));
            if (Str(dt, "summary") is { Length: > 0 } sum) card.Children.Add(new TextBlock { Text = sum, Foreground = Muted, FontSize = 12, TextWrapping = TextWrapping.Wrap, Margin = new(0, 3, 0, 0) });
            if (Str(dt, "recommendation") is { Length: > 0 } rec) card.Children.Add(Lbl($"Suggested: {rec}", Honey, 11.5, m: new(0, 3, 0, 0)));
            var acts = Row(0, 6, 0, 0);
            foreach (var (ch, lbl, pri) in new[] { ("keep_newer", "Keep newer", true), ("keep_older", "Keep older", false), ("keep_both", "Keep both", false) }) {
                var b = Pill(lbl, async () => { await ApiAsync("POST", "/api/knowledge/resolve", new JsonObject { ["id"] = did, ["choice"] = ch }); await RefreshStateAsync(); }, primary: pri);
                b.Margin = new(0, 0, 6, 0); acts.Children.Add(b);
            }
            card.Children.Add(acts);
            box.Children.Add(new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Margin = new(0, 8, 0, 0), Child = card });
        }
        var archList = new List<(string Kind, int Id, string Title)>();
        if (_kbHealth?["archived"] is JsonObject arch) {
            if (arch["rules"] is JsonArray ar) foreach (var x in ar.Take(12)) archList.Add(("rule", (int)Num(x, "id"), $"R{Num(x, "id")}: {Str(x, "text")}"));
            if (arch["memories"] is JsonArray am) foreach (var x in am.Take(15)) archList.Add(("memory", (int)Num(x, "id"), $"{Str(x, "key").Replace('_', ' ')}: {Str(x, "value")}"));
            if (arch["objects"] is JsonArray ao) foreach (var x in ao.Take(10)) archList.Add(("object", (int)Num(x, "id"), $"{Str(x, "kind")}: {Str(x, "title")}"));
        }
        var resArr = _kbHealth?["research_backing"] as JsonArray;
        var toggles = Row(0, 8, 0, 0);
        if (archList.Count > 0) { var ab = Pill(_managerSec == "archived" ? $"Hide archived ({archList.Count})" : $"Archived & Undo ({archList.Count})", () => { _managerSec = _managerSec == "archived" ? "" : "archived"; RenderPage(); return Task.CompletedTask; }); ab.Margin = new(0, 0, 6, 0); toggles.Children.Add(ab); }
        if (resArr is { Count: > 0 }) toggles.Children.Add(Pill(_managerSec == "research" ? "Hide research backing" : $"Research backing ({resArr.Count})", () => { _managerSec = _managerSec == "research" ? "" : "research"; RenderPage(); return Task.CompletedTask; }));
        if (toggles.Children.Count > 0) box.Children.Add(toggles);
        if (_managerSec == "archived" && archList.Count > 0) {
            var list = new StackPanel { Margin = new(10, 7, 10, 7) };
            foreach (var (k, id, t) in archList.Take(15)) {
                var r = new DockPanel { Margin = new(0, 2, 0, 2) };
                AddDock(r, Dock.Left, Chip(k, Faint, HoverBg));
                AddDock(r, Dock.Right, Pill("Restore", async () => { await ApiAsync("POST", "/api/knowledge/restore", new JsonObject { ["kind"] = k, ["id"] = id }); await RefreshStateAsync(); }));
                r.Children.Add(Lbl(t, Muted, 11.5, m: new(8, 2, 8, 0))); list.Children.Add(r);
            }
            box.Children.Add(new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Margin = new(0, 8, 0, 0), Child = list });
        }
        if (_managerSec == "research" && resArr is { Count: > 0 }) {
            var list = new StackPanel { Margin = new(10, 8, 10, 8) };
            foreach (var it in resArr) {
                list.Children.Add(Lbl(Str(it, "area"), Fg, 12.5, true, new(0, 4, 0, 0)));
                list.Children.Add(new TextBlock { Text = Str(it, "summary"), Foreground = Muted, FontSize = 11.5, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 0) });
                if (it?["sources"] is JsonArray srcs && srcs.Count > 0) list.Children.Add(new TextBlock { Text = string.Join(" · ", srcs.Select(x => x?.ToString() ?? "")), Foreground = Faint, FontFamily = Mono, FontSize = 10.5, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 4) });
            }
            box.Children.Add(new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Margin = new(0, 8, 0, 0), Child = list });
        }
        var cardBox = CardBox(box); cardBox.Margin = new(0, 4, 0, 10); return cardBox;
    }
    private (string Summary, JsonNode Undo)? _lastUndo;
    private readonly HashSet<string> _learnExclude = [];
    private static readonly (string Id, string Title)[] LearnExclusions = [
        ("photos", "Photos"), ("finances", "Finances"), ("messages", "Private messages"), ("public_web", "Public web"),
    ];
    private string LearnDepthSummary => _learnDepth switch {
        "total" => "Recursive multi-hop indexing of recurring defaults, executable playbooks, habits, and 1-sentence delegation simulation across your full history.",
        "exhaustive" => "Multi-year cross-source indexing of recurring choices, workflows, contacts, and operational defaults across devices and accounts.",
        _ => "Active apps, accounts, recent work, commitments, and top recurring defaults right now.",
    };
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
        var body = new JsonObject { ["title"] = "Index My Life", ["node"] = "windows", ["personal_audit"] = new JsonObject { ["exclude"] = excl, ["depth"] = _learnDepth, ["focus"] = _learnFocus.Trim(), ["continuous"] = syncOn } };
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
            AddDock(_headLeft, Dock.Left, nav("Ideas", IcoBoard, OpenHiveAsync, OnBoard));
            AddDock(_headLeft, Dock.Left, nav("Agents", IcoPerson, () => ShowPageAsync("agents"), _page == "agents", NeedsCount));
            foreach (var (id, label, glyph) in new[] { ("rules", "Rules", IcoRules), ("knowledge", "Knowledge Base", IcoBook), ("devices", "Devices", IcoDevices) })
                AddDock(_headLeft, Dock.Left, nav(label, glyph, () => ShowPageAsync(id), _page == id));
        }
        var search = nav("Ctrl+K", IcoSearch, SearchAsync); search.ToolTip = "Search (Ctrl+K)"; AutomationProperties.SetName(search, "Search");
        if (task != null) {
            var panes = Row(2, 2, 2, 2);
            AddChildren(panes, Plain("Workspace", () => { RenderWorkspace(); return Task.CompletedTask; }, () => _dashboard, radius: 14),
                Plain("Activity", ShowActivity, () => !_dashboard, radius: 14));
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
        if (!opened && !InFolder) item("Activity", () => OpenHomeAsync(false));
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
                        var btn = Pill(o.Recommended ? $"★ {o.Label}" : o.Label, async () => {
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
        s.Children.Add(new TextBlock { Text = nt.NeedsSummary.Length == 0 ? "Needs your choice" : nt.NeedsSummary, Foreground = Muted, FontSize = 13, TextWrapping = TextWrapping.Wrap, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 42, Margin = new(0, 2, 0, 0) });
        if (nt.ProofStrip is { Line.Length: > 0 } proof) { var p = Lbl(proof.Line, proof.Warn ? Alert : Faint, 11.5, m: new(0, 4, 0, 0)); p.ToolTip = proof.Help; s.Children.Add(p); }
        var b = Hand(new Button { Content = s, Background = isErr ? AlertBg : Card, BorderBrush = isErr ? AlertLine : Honey, BorderThickness = new(1), Padding = new(14, 10, 14, 10), Margin = new(0, 0, 0, 8), Template = Tpl(16), HorizontalContentAlignment = HorizontalAlignment.Stretch });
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
            var box = new StackPanel();
            box.Children.Add(Lbl(a.Tool.Length > 0 ? $"Exact action ({a.Tool})" : "Exact action", Faint, 11, true, new(0, 0, 0, 3)));
            var raw = ReadBox(Fg, 84); raw.Text = detail; raw.FontFamily = Mono; raw.FontSize = 11.5; raw.VerticalScrollBarVisibility = ScrollBarVisibility.Auto;
            box.Children.Add(raw);
            content.Children.Add(new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Padding = new(8, 6, 8, 6), Margin = new(0, 0, 0, 4), Child = box });
        }
        var input = Edit(13);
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
            if (Str(result, "status") != "pending") { _approvals.Remove(a); Render(false); }
            await RefreshStateAsync();
        }
        var acts = Row(0, 8, 0, 0);
        if (a.Rescue && a.TargetUrl.Length > 0) acts.Children.Add(Pill("Open tab", () => { OpenUrl(a.TargetUrl); return Task.CompletedTask; }));
        acts.Children.Add(Pill(a.Rescue ? "Done" : "Approve once", () => send("approve"), true));
        if (a.CanAlwaysAllow) acts.Children.Add(Pill("Always allow", () => send("approve", true)));
        AddChildren(acts, Pill("Deny", () => send("deny")), Pill("Later", () => { _later.Add(a.Id); Render(false); return Task.CompletedTask; }));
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
    private Button DelNote(NoteItem n) => Remove(false, "Remove note", () => DeleteNoteAsync(n));

    // Notes: plain auto-saving notes list and editor with offline cache + 1-tap Reflect nudges.
    private void RenderBoard() {
        if (_home.Parent == null) { _chatStack.Children.Clear(); _chatStack.Children.Add(_home); }
        _ideaHead.Children.Clear(); _ideaList.Children.Clear();
        var open = _notes.Where(n => n.Status is "open" or "handed").OrderByDescending(n => n.Updated).ThenByDescending(n => n.Id).ToList();
        if (_selectedNoteId == null && !_creatingNote && string.IsNullOrEmpty(_ideaIn.Text) && open.Count > 0) SelectNote(open[0].Id);
        var head = new DockPanel { Margin = new(2, 6, 0, 8) };
        AddDock(head, Dock.Right, Quiet("+ New Note", NewNote));
        if (_notes.Count > 0) { var rf = Quiet("Reflect", ReflectNotesAsync); rf.ToolTip = "Suggest 1-tap actions from your notes & rhythm"; AddDock(head, Dock.Right, rf); }
        var active = open.FirstOrDefault(n => n.Id == _selectedNoteId);
        if (active != null && active.Status != "handed") AddDock(head, Dock.Right, Quiet("→ Hand to Agent", () => HandNoteAsync(active)));
        else if (active?.Status == "handed") AddDock(head, Dock.Right, Quiet(active.TaskId > 0 ? $"Agent #{active.TaskId} ›" : "Handed ›", () => active.TaskId > 0 ? OpenTaskAsync(active.TaskId) : Task.CompletedTask));
        _ideaHead.Children.Add(head);
        if (_lastUndo is { } lu && _nudges.Count == 0) {
            var ubtns = Row(8, 0, 0, 0); AddChildren(ubtns, Pill("Undo", UndoReflectAsync), Quiet("Dismiss", () => { _lastUndo = null; RenderBoard(); return Task.CompletedTask; }));
            _ideaHead.Children.Add(new Border { Background = Side, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(12), Padding = new(12, 8, 12, 8), Margin = new(0, 0, 0, 8), Child = DockPair(ubtns, Dock.Right, Lbl(lu.Summary, Fg, 13)) });
        }
        foreach (var nd in _nudges.Take(3)) {
            var copy = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            copy.Children.Add(Lbl(nd.Title, Fg, 13, true));
            var sub = string.Join(" · ", new[] { nd.ActionSummary, nd.Why }.Where(x => x.Length > 0));
            if (sub.Length > 0) copy.Children.Add(Lbl(sub, Faint, 11.5, m: new(0, 2, 0, 0)));
            var btns = Row(10, 0, 0, 0); btns.VerticalAlignment = VerticalAlignment.Center;
            var skip = Quiet("Skip", () => ActNudgeAsync(nd, true)); skip.Margin = new(6, 0, 0, 0); skip.VerticalAlignment = VerticalAlignment.Center;
            var actLbl = nd.ActionLabel.Length > 0 ? nd.ActionLabel : "Apply";
            AddChildren(btns, Pill(actLbl, () => ActNudgeAsync(nd, false), true), skip);
            _ideaHead.Children.Add(new Border { Background = Side, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(12), Padding = new(12, 8, 12, 8), Margin = new(0, 0, 0, 8), Child = DockPair(btns, Dock.Right, copy) });
        }
        foreach (var n in open) {
            var on = n.Id == _selectedNoteId;
            var first = n.Text.Split('\n').Select(l => l.Trim()).FirstOrDefault(l => l.Length > 0) ?? "Untitled";
            var b = Plain(DockPair(Lbl(Ago(_now, n.Updated), Faint, 11.5, m: new(8, 0, 0, 0)), Dock.Right, Lbl(first, Fg, 13.5)), () => { SelectNote(n.Id); return Task.CompletedTask; }, pad: new(10, 7, 10, 7));
            var row = new Border { CornerRadius = new(8), Background = on ? Sel : Brushes.Transparent, Child = DockPair(DelNote(n), Dock.Right, b) };
            _ideaList.Children.Add(row);
        }
    }
    private void SelectNote(int id) {
        var prevId = _selectedNoteId; var prevText = _ideaIn.Text;
        _noteSaveTimer.Stop(); _suppressNoteSave = true; _creatingNote = false;
        _selectedNoteId = id; _ideaIn.Text = _notes.FirstOrDefault(n => n.Id == id)?.Text ?? "";
        _suppressNoteSave = false; RenderBoard();
        if (prevId != id) _ = PersistActiveNoteAsync(prevId, prevText, false);
    }
    private Task NewNote() {
        var prevId = _selectedNoteId; var prevText = _ideaIn.Text;
        _noteSaveTimer.Stop(); _suppressNoteSave = true; _creatingNote = true;
        _selectedNoteId = null; _ideaIn.Text = ""; _suppressNoteSave = false;
        RenderBoard(); _ideaIn.Focus();
        return PersistActiveNoteAsync(prevId, prevText, false);
    }
    private static string NoteTitle(string text) {
        var t = text.Split('\n').Select(l => l.Trim()).FirstOrDefault(l => l.Length > 0) ?? "";
        return t.Length > 120 ? t[..120] : t;
    }
    private static object NoteData(NoteItem? ex, string text) =>
        ex != null && (ex.RequestId > 0 || ex.TaskId > 0) ? new { text, request_id = ex.RequestId, task_id = ex.TaskId } : new { text };
    private async Task PersistActiveNoteAsync(int? id, string text, bool selectIfCreated) {
        var title = NoteTitle(text); var nowMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        if (id is { } nid) {
            var ex = _notes.FirstOrDefault(n => n.Id == nid);
            if (ex?.Text == text) return;
            var data = NoteData(ex, text);
            if (nid > 0 && await ApiAsync("PATCH", $"/api/objects/{nid}", new { title, data }) != null) { await RefreshStateAsync(); return; }
            var scope = ex?.Scope ?? "";
            var updated = ex != null ? ex with { Text = text, Updated = nowMs } : new NoteItem(nid, scope, "open", text, 0, 0, nowMs);
            if (_notes.FindIndex(n => n.Id == nid) is >= 0 and var idx) _notes[idx] = updated; else _notes.Insert(0, updated);
            SaveNotesCache(); UpsertNoteQueue(new(nid < 0 ? "create" : "patch", nid, text, scope, nowMs));
            if (OnBoard) RenderBoard();
        } else if (!string.IsNullOrWhiteSpace(text)) {
            var scope = _selectedProject.Length > 0 ? "project:" + _selectedProject : "";
            var created = await ApiAsync("POST", "/api/objects", new { kind = "note", scope, status = "open", title, data = new { text } });
            var cid = (int)Num(created, "id");
            if (cid > 0) {
                _creatingNote = false; if (selectIfCreated && _selectedNoteId == null) _selectedNoteId = cid;
                await RefreshStateAsync(); return;
            }
            var lid = Math.Min(-1, (_notes.Count > 0 ? _notes.Min(x => x.Id) : 0) - 1);
            _notes.Insert(0, new(lid, scope, "open", text, 0, 0, nowMs));
            _creatingNote = false; if (selectIfCreated && _selectedNoteId == null) _selectedNoteId = lid;
            SaveNotesCache(); UpsertNoteQueue(new("create", lid, text, scope, nowMs));
            if (OnBoard) RenderBoard();
        }
    }
    private async Task DeleteNoteAsync(NoteItem n) {
        if (_selectedNoteId == n.Id) {
            _noteSaveTimer.Stop(); _suppressNoteSave = true;
            var next = _notes.FirstOrDefault(x => x.Id != n.Id && x.Status is "open" or "handed");
            _selectedNoteId = next?.Id; _creatingNote = next == null; _ideaIn.Text = next?.Text ?? "";
            _suppressNoteSave = false;
        }
        _notes.RemoveAll(x => x.Id == n.Id); SaveNotesCache(); if (OnBoard) RenderBoard();
        if (n.Id < 0) { RemoveNoteQueue(n.Id); return; }
        if (await ApiAsync("DELETE", $"/api/objects/{n.Id}") != null) await RefreshStateAsync();
        else UpsertNoteQueue(new("delete", n.Id, "", n.Scope, DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()));
    }
    private static string NotesCachePath => Path.Combine(HomeDir, ".config", "hive", "notes-cache.json");
    private static string NotesQueuePath => Path.Combine(HomeDir, ".config", "hive", "notes-queue.json");
    private static void WriteAtomic(string path, string text) {
        try {
            var dir = Path.GetDirectoryName(path)!; Directory.CreateDirectory(dir);
            var tmp = path + ".tmp"; File.WriteAllText(tmp, text); File.Move(tmp, path, true);
        } catch { }
    }
    private void LoadNotesCache() {
        try {
            if (_notes.Count > 0 || !File.Exists(NotesCachePath)) return;
            if (JsonNode.Parse(File.ReadAllText(NotesCachePath)) is not JsonArray arr) return;
            foreach (var n in arr) {
                var d = n?["data"]; var txt = Str(d, "text");
                _notes.Add(new((int)Num(n, "id"), Str(n, "scope"), Str(n, "status") is { Length: > 0 } st ? st : "open",
                    txt.Length > 0 ? txt : Str(n, "title"), (int)Num(d, "task_id"), Num(d, "request_id"), Num(n, "updated")));
            }
        } catch { }
    }
    private void SaveNotesCache() {
        var arr = new JsonArray(_notes.Take(200).Select(n => (JsonNode?)new JsonObject {
            ["id"] = n.Id, ["kind"] = "note", ["scope"] = n.Scope, ["status"] = n.Status, ["title"] = NoteTitle(n.Text), ["updated"] = n.Updated,
            ["data"] = new JsonObject { ["text"] = n.Text, ["task_id"] = n.TaskId, ["request_id"] = n.RequestId }
        }).ToArray());
        WriteAtomic(NotesCachePath, arr.ToJsonString());
    }
    private static List<NoteQueueOp> LoadNoteQueue() {
        try {
            if (!File.Exists(NotesQueuePath)) return [];
            if (JsonNode.Parse(File.ReadAllText(NotesQueuePath)) is not JsonArray arr) return [];
            return arr.Select(x => new NoteQueueOp(Str(x, "op"), (int)Num(x, "id"), Str(x, "text"), Str(x, "scope"), Num(x, "updated"))).ToList();
        } catch { return []; }
    }
    private static void SaveNoteQueue(List<NoteQueueOp> q) {
        if (q.Count == 0) { try { File.Delete(NotesQueuePath); } catch { } return; }
        var arr = new JsonArray(q.Select(op => (JsonNode?)new JsonObject { ["op"] = op.Op, ["id"] = op.Id, ["text"] = op.Text, ["scope"] = op.Scope, ["updated"] = op.Updated }).ToArray());
        WriteAtomic(NotesQueuePath, arr.ToJsonString());
    }
    private static void UpsertNoteQueue(NoteQueueOp op) { var q = LoadNoteQueue(); q.RemoveAll(x => x.Id == op.Id); q.Add(op); SaveNoteQueue(q); }
    private static void RemoveNoteQueue(int id) { var q = LoadNoteQueue(); if (q.RemoveAll(x => x.Id == id) > 0) SaveNoteQueue(q); }
    private static List<NoteItem> MergeOfflineNotes(List<NoteItem> server) {
        var q = LoadNoteQueue(); if (q.Count == 0) return server;
        var map = server.ToDictionary(n => n.Id);
        foreach (var op in q) {
            if (op.Op == "delete") map.Remove(op.Id);
            else map[op.Id] = map.TryGetValue(op.Id, out var prev) ? prev with { Text = op.Text, Updated = op.Updated } : new(op.Id, op.Scope, "open", op.Text, 0, 0, op.Updated);
        }
        return map.Values.OrderByDescending(n => n.Updated).ThenByDescending(n => n.Id).ToList();
    }
    private async Task FlushOfflineNotesAsync() {
        if (_flushingNotes) return;
        var q = LoadNoteQueue(); if (q.Count == 0) return;
        _flushingNotes = true;
        try {
            var rest = new List<NoteQueueOp>();
            foreach (var op in q) {
                var title = NoteTitle(op.Text); bool ok = false;
                if (op.Op == "create") {
                    var res = await ApiAsync("POST", "/api/objects", new { kind = "note", scope = op.Scope, status = "open", title, data = new { text = op.Text } });
                    if (Num(res, "id") is > 0 and var cid) { if (_selectedNoteId == op.Id) _selectedNoteId = (int)cid; ok = true; }
                } else if (op.Op == "patch" && op.Id > 0) {
                    var ex = _notes.FirstOrDefault(n => n.Id == op.Id);
                    ok = await ApiAsync("PATCH", $"/api/objects/{op.Id}", new { title, data = NoteData(ex, op.Text) }) != null;
                } else if (op.Op == "delete" && op.Id > 0) {
                    ok = await ApiAsync("DELETE", $"/api/objects/{op.Id}") != null;
                } else ok = true;
                if (!ok) rest.Add(op);
            }
            SaveNoteQueue(rest);
        } finally { _flushingNotes = false; }
    }

    // Agents: + New Agent, what needs you (why and what it needs), what is running, and one quiet Digest line.
    private void RenderAgents() {
        var sessions = GroupedSessions();
        Button taskRow(TaskItem t, string trail) {
            var meta = Row(8, 0, 0, 0);
            meta.Children.Add(Chip(t.Badge, Fg, HoverBg));
            if (t.Device.Length > 0) { var d = Chip(t.Device, Fg, HoverBg); d.Margin = new(6, 0, 0, 0); meta.Children.Add(d); }
            if (t.Project.Length > 0) { var p = Chip(t.Project, Muted, HoverBg); p.Margin = new(6, 0, 0, 0); p.MaxWidth = 140; meta.Children.Add(p); }
            meta.Children.Add(Lbl(trail, Faint, 11.5, m: new(8, 2, 0, 0)));
            var col = new StackPanel();
            col.Children.Add(DockPair(meta, Dock.Right, Lbl(t.DisplayTitle, Fg, 13.5)));
            var prev = t.Outcome.Length > 0 ? t.Outcome : (t.Status != "done" ? (t.Need.Length > 0 ? t.Need : t.Progress) : "");
            if (prev.Length > 0) col.Children.Add(new TextBlock { Text = prev, Foreground = Muted, FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 2, 0, 0) });
            return Plain(col, () => OpenTaskAsync(t.Id), pad: new(10, 7, 10, 7));
        }
        var add = Row(0, 18, 0, 0);
        AddChildren(add, Quiet("+ New Agent", async () => { await OpenHomeAsync(false, direct: true); _composer.Focus(); }));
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
                var info = new StackPanel { Margin = new(8, 0, 0, 0) }; info.Children.Add(Lbl(t.DisplayTitle, Fg, 13.5, true));
                var badges = Row(0, 4, 0, 0); badges.Children.Add(Chip(t.Badge, Fg, HoverBg));
                if (t.Device.Length > 0) { var d = Chip(t.Device, Fg, HoverBg); d.Margin = new(6, 0, 0, 0); badges.Children.Add(d); }
                if (t.Project.Length > 0) { var p = Chip(t.Project, Muted, HoverBg); p.Margin = new(6, 0, 0, 0); p.MaxWidth = 150; badges.Children.Add(p); }
                info.Children.Add(badges);
                var sub = t.Title != t.DisplayTitle ? t.Title : "";
                var outcome = new[] { sub, t.Progress, t.LastLog, t.Outcome, t.Quote }.FirstOrDefault(x => x.Length > 0);
                if (outcome != null) info.Children.Add(Lbl(Regex.Replace(outcome, @"\s+", " "), Muted, 12, m: new(0, 4, 0, 0)));
                if (t.ProofStrip is { Line.Length: > 0 } proof) { var pl = Lbl(proof.Line, proof.Warn ? Alert : Faint, 11.5, m: new(0, 3, 0, 0)); pl.ToolTip = proof.Help; info.Children.Add(pl); }
                var spin = Spinner(); spin.VerticalAlignment = VerticalAlignment.Top; spin.Margin = new(0, 3, 0, 0);
                var b = Plain(DockPair(spin, Dock.Left, info), () => OpenTaskAsync(t.Id), pad: new(10, 8, 10, 8), radius: 12);
                b.ToolTip = t.DisplayTitle; AutomationProperties.SetName(b, t.DisplayTitle); _pageStack.Children.Add(b);
            }
            foreach (var l in running) _pageStack.Children.Add(Plain(DockPair(Spinner(), Dock.Left, Lbl(l.Title, Fg, 13.5, true, new(8, 0, 0, 0))), () => OpenLocal(l), pad: new(10, 8, 10, 8), radius: 12));
        }
        if (_pageStack.Children.Count == 1) _pageStack.Children.Add(Lbl("No active agents", Faint, 12.5, m: new(10, 14, 0, 0)));
        var paused = sessions[2].ToList(); var finished = sessions[3].ToList();
        if (paused.Count + finished.Count == 0) return;
        var line = Row(0, 0, 0, 0); AddChildren(line, Lbl($"{paused.Count} paused · {finished.Count} finished", Faint, 12.5), Lbl(_digestOpen ? "Digest ▴" : "Digest ▾", Muted, 12.5, true, new(10, 0, 0, 0)));
        var toggle = Plain(line, () => { _digestOpen = !_digestOpen; RenderPage(); return Task.CompletedTask; }, pad: new(8, 5, 8, 5));
        toggle.HorizontalAlignment = HorizontalAlignment.Left; toggle.Margin = new(4, 24, 0, 6); _pageStack.Children.Add(toggle);
        if (!_digestOpen) return;
        var rows = new StackPanel { Margin = new(4) };
        foreach (var t in paused) { var done = Pill("Done", () => SettleTaskAsync(t.Id)); done.Margin = new(6, 0, 4, 0); rows.Children.Add(DockPair(done, Dock.Right, taskRow(t, t.Status + (t.Updated > 0 ? " · " + Ago(_now, t.Updated) : "")))); }
        foreach (var t in finished) rows.Children.Add(taskRow(t, Ago(_now, t.Updated)));
        _pageStack.Children.Add(CardBox(rows));
    }

    // Notes are plain Data objects (kind "note"); each change is followed by a fresh state read, so Home redraws at once.
    private async Task<bool> NoteAsync(string method, string path, object? body = null) {
        var ok = await ApiAsync(method, path, body) != null; if (!ok) SetStatus(_lastFailure);
        while (_pollingState) await Task.Delay(50);
        await RefreshStateAsync(); return ok;
    }
    private async Task<long> AskHiveAsync(string text) => Num(await ApiAsync("POST", "/api/requests", new { text, node = "windows", context = new { project = _selectedProject } }, 30), "id");
    private async Task HandNoteAsync(NoteItem n) {
        if (n.Id <= 0) { await FlushOfflineNotesAsync(); await RefreshStateAsync(); SetStatus("Synced note — try Hand to Agent again."); return; }
        var rid = await AskHiveAsync(n.Text);
        if (rid <= 0) { SetStatus(_lastFailure); return; }
        await NoteAsync("PATCH", $"/api/objects/{n.Id}", new { status = "handed", data = new { text = n.Text, request_id = rid } });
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
            var btn = Pill($"{_subagents.Count}", () => { _subRailOpen = true; RenderSubRail(); return Task.CompletedTask; }, true);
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
            var live = new[] { sub.Activity, sub.Summary, sub.Prompt }.FirstOrDefault(x => !IsGen(x)) ?? (sub.Status == "done" ? "Finished — click for history" : "Working…");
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
    private async Task ReflectNotesAsync() {
        var recent = string.Join("\n", _notes.Where(n => n.Status != "done").Take(20).Select(n => $"- #{n.Id}: {(n.Text.Length > 400 ? n.Text[..400] : n.Text)}"));
        _ = ApiAsync("POST", "/api/life/sync", new { kind = "life_pulse", @event = "reflect", at = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() });
        SetStatus("Reviewing your notes & rhythm…");
        if (await AskHiveAsync($"Reflect on my recent notes/diary, passive sleep/wake life_pulse, and Calendar/Reminders overlay (calendar_sync). Local timezone: {TimeZoneInfo.Local.Id}. Using Hive's Human Biology & Psychology Kernel, save at most 3 tiny actionable objects(kind=\"nudge\", status=\"open\") with <=12-word titles. Use action=\"reminder\" for single-moment cues like bedtime/wake, action=\"calendar_block\" ONLY for real duration blocks with start/end, focus_rule with sites array, task with prompt. Zero long essays.\n\n{recent}") <= 0) {
            SetStatus(_lastFailure); return;
        }
        SetStatus("Reflecting on your notes & rhythm… suggestions will appear above shortly.");
    }
    private async Task ActNudgeAsync(ObjectItem n, bool dismiss) {
        _nudges.RemoveAll(x => x.Id == n.Id); if (OnBoard) RenderBoard();
        var res = await ApiAsync("POST", "/api/life/act", new { id = n.Id, mode = dismiss ? "dismiss" : "do", node = "windows" });
        if (res == null) { _nudges.Insert(0, n); SetStatus(_lastFailure.Length > 0 ? _lastFailure : "Couldn't apply suggestion."); }
        else if (!dismiss) {
            var msg = Str(res, "summary") is { Length: > 0 } m ? m : "Applied";
            _lastUndo = res["undo"] is { } u ? (msg, u.DeepClone()) : null;
            SetStatus(msg);
        }
        await RefreshStateAsync();
    }
    private async Task UndoReflectAsync() {
        if (_lastUndo is not { } lu) return;
        _lastUndo = null; if (OnBoard) RenderBoard();
        var res = await ApiAsync("POST", "/api/life/undo", new JsonObject { ["undo"] = lu.Undo.DeepClone() });
        SetStatus(res != null && Str(res, "summary") is { Length: > 0 } m ? m : "Undone");
        await RefreshStateAsync();
    }
    private static string FactDomain(Fact f) {
        if (f.Section == "Contacts") return "contacts";
        if (f.Section == "Playbooks") return "playbooks";
        var cat = f.Category.Trim().ToLowerInvariant();
        return cat is "operating_style" or "commitments" or "environment" or "people_orgs" or "biography" or "habits_prefs" ? cat : "habits_prefs";
    }
    private FrameworkElement OriginDrawer(DataOrigin? o) {
        var box = new StackPanel { Margin = new(0, 6, 0, 0) };
        var inner = new StackPanel { Margin = new(10, 7, 10, 7) };
        if (o == null || o.IsEmpty) inner.Children.Add(Lbl("Origin recorded locally in Hive Knowledge Base.", Faint, 11.5));
        else {
            if (o.Source.Length > 0) inner.Children.Add(new TextBlock { Text = $"Source: {o.Source}", Foreground = Fg, FontSize = 11.5, TextWrapping = TextWrapping.Wrap });
            if (o.SessionTitle.Length > 0) inner.Children.Add(new TextBlock { Text = $"Session: {o.SessionTitle}", Foreground = Muted, FontSize = 11.5, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 0) });
            if (o.Context.Length > 0) inner.Children.Add(new TextBlock { Text = $"Context: {o.Context}", Foreground = Faint, FontSize = 11.5, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 0) });
            if (o.TaskId > 0) { var j = Pill("Open source session ›", () => OpenTaskAsync(o.TaskId)); j.Margin = new(0, 6, 0, 0); j.HorizontalAlignment = HorizontalAlignment.Left; inner.Children.Add(j); }
        }
        box.Children.Add(new Border { Background = Bg, BorderBrush = Line, BorderThickness = new(1), CornerRadius = new(8), Child = inner });
        return box;
    }

    private void RenderPage() {
        _pageStack.Children.Clear();
        if (_page == "agents") RenderAgents();
        else if (_page == "rules") {
            var agentRules = _rules.Where(x => !x.IsExtension).ToList();
            var siteTweaks = _rules.Where(x => x.IsExtension).ToList();
            _ruleAdd.Visibility = _rulesTab == 0 ? Visibility.Visible : Visibility.Collapsed;
            var rBar = new DockPanel { Margin = new(0, 10, 0, 4) };
            AddDock(rBar, Dock.Right, ManagerButton());
            var tabs = Row(0, 0, 0, 0);
            Button tabBtn(string title, int count, int idx) {
                var active = _rulesTab == idx;
                var b = Plain(Lbl(count > 0 ? $"{title} ({count})" : title, active ? Fg : Muted, 13, active), () => { _rulesTab = idx; _confirmRule = 0; RenderPage(); return Task.CompletedTask; }, () => active, new(12, 6, 12, 6), 14);
                b.Margin = new(0, 0, 6, 0); return b;
            }
            AddChildren(tabs, tabBtn("Agent rules", agentRules.Count, 0), tabBtn("Meta-extension", siteTweaks.Count, 1));
            rBar.Children.Add(tabs); _pageStack.Children.Add(rBar);
            if (_showManager) _pageStack.Children.Add(ManagerPanel());
            var activeList = _rulesTab == 0 ? agentRules : siteTweaks;
            if (activeList.Count == 0) _pageStack.Children.Add(Lbl(_rulesTab == 0 ? "No agent rules yet." : "No browser Meta-extensions yet.", Faint, 13.5, m: new(2, 16, 0, 0)));
            foreach (var g in activeList.GroupBy(x => x.Scope).OrderBy(x => x.Key, StringComparer.Ordinal)) {
                _pageStack.Children.Add(Section(ScopeName(g.Key)));
                var rows = new StackPanel();
                foreach (var r in g) {
                    if (rows.Children.Count > 0) rows.Children.Add(Hair());
                    var sure = _confirmRule == r.Id;
                    var del = Remove(sure, "Remove rule", async () => { if (sure) { _confirmRule = 0; await ApiAsync("DELETE", $"/api/rules/{r.Id}"); await RefreshStateAsync(); } else { _confirmRule = r.Id; RenderPage(); } });
                    var notUseful = Quiet("Not useful", () => OverrideRuleAsync(r.Id));
                    notUseful.ToolTip = "Flag rule as noisy or not useful"; notUseful.Margin = new(6, 1, 2, 0); notUseful.VerticalAlignment = VerticalAlignment.Top;
                    var id = Lbl($"R{r.Id}", Faint, 11.5, m: new(10, 3, 4, 0)); id.VerticalAlignment = VerticalAlignment.Top;
                    var row = new DockPanel { Margin = new(14, 11, 8, 11) }; AddDock(row, Dock.Right, del); AddDock(row, Dock.Right, notUseful); AddDock(row, Dock.Right, id);
                    var body = new StackPanel(); body.Children.Add(new TextBlock { Text = r.Text, FontSize = 14, TextWrapping = TextWrapping.Wrap, LineHeight = 21 });
                    if (r.CheckCmd.Length > 0) {   // an executable rule: its check command proves it was followed
                        var exe = Chip("Executable", Good, GoodBg); exe.Margin = new(10, 2, 0, 0); exe.VerticalAlignment = VerticalAlignment.Top; AddDock(row, Dock.Right, exe);
                        body.Children.Add(new TextBlock { Text = r.CheckCmd, FontFamily = Mono, FontSize = 11.5, Foreground = Faint, TextTrimming = TextTrimming.CharacterEllipsis, Margin = new(0, 4, 0, 0) });
                    }
                    if (r.WhenJson.Length > 0) {
                        var tr = Chip("Triggered", Muted, HoverBg); tr.Margin = new(6, 2, 0, 0); tr.VerticalAlignment = VerticalAlignment.Top; AddDock(row, Dock.Right, tr);
                    }
                    var meta = new WrapPanel { Margin = new(0, 6, 0, 0) };
                    var refsOpen = _openRefs.Contains(r.Id);
                    if (r.CodeRefs is { Count: > 0 } refs) {
                        var refBtn = Plain(Lbl($"{refs.Count} file{(refs.Count == 1 ? "" : "s")} {(refsOpen ? "▴" : "▾")}", refsOpen ? Fg : Muted, 11.5, true),
                            () => { if (!_openRefs.Add(r.Id)) _openRefs.Remove(r.Id); RenderPage(); return Task.CompletedTask; }, () => refsOpen, new(8, 2, 8, 2), 9);
                        refBtn.ToolTip = refsOpen ? "Hide linked files" : "Show linked files"; refBtn.Margin = new(0, 0, 6, 4); meta.Children.Add(refBtn);
                    }
                    void addChip(string txt, Brush fg, Brush bg, string? tip = null) { var c = Chip(txt, fg, bg); c.Margin = new(0, 0, 6, 4); if (tip != null) c.ToolTip = tip; meta.Children.Add(c); }
                    var exp = Math.Max(r.Exposures, r.Hits);
                    if (r.Noisy) addChip(r.Overrides > 0 ? $"noisy · {r.Overrides} override{(r.Overrides == 1 ? "" : "s")}" : "noisy", Honey, HoneyBg, $"Flagged as not useful {r.Overrides} time{(r.Overrides == 1 ? "" : "s")}");
                    if (r.EnforcementMode == "negative_guardrail") addChip("guardrail", Muted, HoverBg, "Negative guardrail — protected from zero-ack pruning due to Silent-Compliance Bias");
                    var uKey = $"rule:{r.Id}"; var uOpen = _usageKey == uKey;
                    if (r.Acks > 0 || exp > 0) {
                        var lbl = r.Acks > 0 ? $"{r.Acks} ack{(r.Acks == 1 ? "" : "s")} · {exp} shown" : $"0 acks · {exp} shown";
                        var ub = Plain(Lbl(lbl + (uOpen ? " ▴" : " ▾"), uOpen ? Fg : (r.Acks > 0 ? Muted : (r.UnusedNoise ? Honey : Faint)), 11.5, uOpen), () => ToggleUsageAsync("rule", r.Id), () => uOpen, new(8, 2, 8, 2), 9);
                        ub.ToolTip = "Inspect sessions where this rule was shown or acknowledged"; ub.Margin = new(0, 0, 6, 4); meta.Children.Add(ub);
                    } else if (!r.IsExtension && r.CheckCmd.Length == 0 && r.Fails == 0) addChip("unused", Faint, HoverBg, "No recorded rule exposures or acknowledgments yet");
                    if (r.Fails > 0) addChip($"{r.Fails} fail{(r.Fails == 1 ? "" : "s")}", Alert, AlertBg);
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
                    if (uOpen) body.Children.Add(UsageDrawer(uKey));
                    row.Children.Add(body); rows.Children.Add(row);
                }
                _pageStack.Children.Add(CardBox(rows));
            }
        } else if (_page == "knowledge") {
            var domains = new[] {
                ("operating_style", "Working Style & Guardrails"),
                ("commitments", "Commitments & Schedules"),
                ("environment", "Projects, Tools & Environment"),
                ("people_orgs", "People & Organizations"),
                ("biography", "Background & Life History"),
                ("habits_prefs", "Habits, Places & Preferences"),
                ("contacts", "People & Contacts"),
                ("playbooks", "Site Playbooks"),
                ("vault", "Saved Logins"),
            };
            var bar = new DockPanel { Margin = new(0, 10, 0, 6) };
            AddDock(bar, Dock.Right, Pill("Index My Life", () => { _showLearn = !_showLearn; RenderPage(); return Task.CompletedTask; }, primary: true));
            var mb = ManagerButton(); mb.Margin = new(0, 0, 8, 0); AddDock(bar, Dock.Right, mb);
            var lob = Pill("Life OS", () => { _dataTab = _dataTab == "life_os" ? "all" : "life_os"; RenderPage(); return Task.CompletedTask; }, primary: _dataTab == "life_os"); lob.Margin = new(0, 0, 8, 0); AddDock(bar, Dock.Right, lob);
            if (_dataTab != "all") { var back = Pill("← Knowledge Base", () => { _dataTab = "all"; _kbOpenId = ""; RenderPage(); return Task.CompletedTask; }); back.Margin = new(0, 0, 8, 0); AddDock(bar, Dock.Left, back); }
            var kbSearch = new TextBox { Text = _kbQuery, Background = Card, Foreground = Fg, CaretBrush = Fg, BorderBrush = Line, BorderThickness = new(1), Padding = new(10, 6, 10, 6), Margin = new(0, 0, 10, 0), ToolTip = "Search Knowledge Base" };
            bar.Children.Add(kbSearch);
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
                var drow = Row(0, 6, 0, 8);
                foreach (var (did, dlbl) in new[] { ("thorough", "Broad (~20 min)"), ("exhaustive", "Thorough (~1–2 hr)"), ("total", "Deep (~3–6 hr)") }) {
                    var on = _learnDepth == did;
                    var db = Plain(Lbl(dlbl, on ? Fg : Muted, 12, on), () => { _learnDepth = did; RenderPage(); return Task.CompletedTask; }, () => on, new(10, 5, 10, 5), 14);
                    db.Margin = new(0, 0, 6, 0); drow.Children.Add(db);
                }
                box.Children.Add(drow);
                box.Children.Add(new TextBlock { Text = LearnDepthSummary, Foreground = Fg, FontSize = 12.5, TextWrapping = TextWrapping.Wrap, Margin = new(0, 0, 0, 8) });
                var exRow = new WrapPanel { Margin = new(0, 0, 0, 8) };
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
                var goLbl = _learnDepth == "total" ? "Start (~3–6 hr)" : _learnDepth == "exhaustive" ? "Start (~1–2 hr)" : "Start (~20 min)";
                var start = Pill(goLbl, StartPersonalAuditAsync, primary: true); start.Margin = new(0, 0, 8, 0);
                AddChildren(acts, start, Pill("Close", () => { _showLearn = false; RenderPage(); return Task.CompletedTask; }));
                box.Children.Add(acts);
                _pageStack.Children.Add(CardBox(box));
            }
            var kbBody = new StackPanel();
            void renderKbBody() {
                kbBody.Children.Clear();
                void addFactRows(List<Fact> facts) {
                    var rows = new StackPanel();
                    foreach (var f in facts) {
                        if (rows.Children.Count > 0) rows.Children.Add(Hair());
                        var fid = $"f:{f.Section}:{f.Key}"; var open = _kbOpenId == fid;
                        var col = new StackPanel { Margin = new(14, 10, 14, 10) };
                        var key = new TextBlock { Text = f.Key, Width = 170, FontSize = 14, FontWeight = FontWeights.Medium, TextWrapping = TextWrapping.Wrap, Margin = new(0, 0, 14, 0) };
                        var row = new DockPanel(); row.Children.Add(Docked(key, Dock.Left));
                        var uKey = f.MemId > 0 ? $"memory:{f.MemId}" : ""; var uOpen = uKey.Length > 0 && _usageKey == uKey;
                        if (f.Acks > 0 || f.Exposures > 0) {
                            var lbl = f.Acks > 0 ? $"{f.Acks} ack{(f.Acks == 1 ? "" : "s")} · {f.Exposures} shown" : $"{f.Exposures} shown";
                            var ub = Plain(Lbl(lbl + (uOpen ? " ▴" : " ▾"), uOpen ? Fg : (f.Acks > 0 ? Muted : Faint), 11.5, uOpen), () => ToggleUsageAsync("memory", f.MemId), () => uOpen, new(8, 2, 8, 2), 9);
                            ub.Margin = new(10, 0, 0, 0); ub.VerticalAlignment = VerticalAlignment.Top; ub.ToolTip = "Inspect sessions where this knowledge entry was shown or acknowledged";
                            row.Children.Add(Docked(ub, Dock.Right));
                        }
                        row.Children.Add(new TextBlock { Text = f.Value, FontSize = 14, Foreground = Muted, TextWrapping = TextWrapping.Wrap, LineHeight = 21 });
                        col.Children.Add(row);
                        if (f.Origin is { IsEmpty: false } o && o.Label.Length > 0) col.Children.Add(Lbl($"From: {o.Label}", Faint, 11.5, m: new(0, 4, 0, 0)));
                        if (uOpen) col.Children.Add(UsageDrawer(uKey));
                        if (open) col.Children.Add(OriginDrawer(f.Origin));
                        var btn = Hand(new Button { Content = col, Background = Brushes.Transparent, BorderThickness = new(0), Padding = new(0), HorizontalContentAlignment = HorizontalAlignment.Stretch, Template = Tpl(0) });
                        btn.Click += (_, _) => { _kbOpenId = open ? "" : fid; renderKbBody(); };
                        rows.Children.Add(btn);
                    }
                    kbBody.Children.Add(CardBox(rows));
                }
                var q = _kbQuery.Trim();
                if (q.Length > 0) {
                    var mf = _facts.Where(f => f.Key.Contains(q, StringComparison.OrdinalIgnoreCase) || f.Value.Contains(q, StringComparison.OrdinalIgnoreCase) || (f.Origin?.Source.Contains(q, StringComparison.OrdinalIgnoreCase) ?? false)).ToList();
                    var mo = _objects.Where(o => o.Title.Contains(q, StringComparison.OrdinalIgnoreCase) || o.Summary.Contains(q, StringComparison.OrdinalIgnoreCase) || o.Text.Contains(q, StringComparison.OrdinalIgnoreCase)).ToList();
                    if (mf.Count > 0) { kbBody.Children.Add(Section("Memory matches", mf.Count)); addFactRows(mf); }
                    if (mo.Count > 0) {
                        kbBody.Children.Add(Section("Captured data matches", mo.Count));
                        var orows = new StackPanel();
                        foreach (var o in mo) {
                            if (orows.Children.Count > 0) orows.Children.Add(Hair());
                            var oid = $"o:{o.Id}"; var open = _kbOpenId == oid;
                            var col = new StackPanel { Margin = new(14, 10, 14, 10) };
                            col.Children.Add(Lbl(o.Title.Length > 0 ? o.Title : $"#{o.Id}", Fg, 13.5, true));
                            if (o.Summary.Length > 0) col.Children.Add(Lbl(o.Summary, Muted, 12.5, m: new(0, 2, 0, 0)));
                            if (open) col.Children.Add(OriginDrawer(o.Origin));
                            var btn = Hand(new Button { Content = col, Background = Brushes.Transparent, BorderThickness = new(0), Padding = new(0), HorizontalContentAlignment = HorizontalAlignment.Stretch, Template = Tpl(0) });
                            btn.Click += (_, _) => { _kbOpenId = open ? "" : oid; renderKbBody(); };
                            orows.Children.Add(btn);
                        }
                        kbBody.Children.Add(CardBox(orows));
                    }
                    if (mf.Count == 0 && mo.Count == 0) kbBody.Children.Add(Lbl("No matching entries in your Knowledge Base.", Faint, 13.5, m: new(4, 16, 0, 0)));
                } else if (_dataTab == "all") {
                    kbBody.Children.Add(Section("Personal Knowledge"));
                    var grid = new WrapPanel { Margin = new(0, 4, 0, 8) };
                    foreach (var (did, title) in domains) {
                        var cnt = did == "vault" ? _creds.Count : _facts.Count(f => FactDomain(f) == did);
                        var inner = new StackPanel { Margin = new(14, 11, 14, 11), Width = 290 };
                        inner.Children.Add(DockPair(Chip(cnt.ToString(), Muted, HoverBg), Dock.Right, Lbl(title, Fg, 14, true)));
                        var b = Hand(new Button { Content = inner, Background = Card, BorderBrush = Line, BorderThickness = new(1), Margin = new(0, 0, 10, 10), Template = Tpl(12), HorizontalContentAlignment = HorizontalAlignment.Stretch });
                        b.Click += (_, _) => { _dataTab = did; _kbOpenId = ""; RenderPage(); };
                        grid.Children.Add(b);
                    }
                    kbBody.Children.Add(grid);
                    if (_objectKinds.Count > 0) {
                        kbBody.Children.Add(Section("Captured Data"));
                        var kgrid = new WrapPanel { Margin = new(0, 4, 0, 8) };
                        foreach (var kc in _objectKinds) {
                            var inner = new StackPanel { Margin = new(14, 10, 14, 10), Width = 290 };
                            inner.Children.Add(DockPair(Chip(kc.Count.ToString(), Muted, HoverBg), Dock.Right, Lbl(kc.Kind == "action_default" ? "Action Defaults" : kc.Kind.Replace('_', ' '), Fg, 13.5, true)));
                            var first = _objects.FirstOrDefault(o => o.Kind == kc.Kind);
                            var prev = first == null ? "" : (first.Kind == "transcript" ? first.Text : (first.Title.Length > 0 ? first.Title : first.Summary)).Trim();
                            if (prev.Length > 0) inner.Children.Add(new TextBlock { Text = prev.Length > 90 ? prev[..90] + "…" : prev, Foreground = Muted, FontSize = 12, TextWrapping = TextWrapping.Wrap, Margin = new(0, 4, 0, 0) });
                            var b = Hand(new Button { Content = inner, Background = Card, BorderBrush = Line, BorderThickness = new(1), Margin = new(0, 0, 10, 10), Template = Tpl(12), HorizontalContentAlignment = HorizontalAlignment.Stretch });
                            b.Click += (_, _) => { _dataTab = $"obj:{kc.Kind}"; _kbOpenId = ""; RenderPage(); };
                            kgrid.Children.Add(b);
                        }
                        kbBody.Children.Add(kgrid);
                    }
                } else if (_dataTab == "life_os") {
                    var loHead = new DockPanel { Margin = new(0, 8, 0, 8) };
                    AddDock(loHead, Dock.Right, Pill("Open interactive Life OS", () => { OpenAuthed("/api/life/view"); return Task.CompletedTask; }, primary: true));
                    loHead.Children.Add(Section("Life OS")); kbBody.Children.Add(loHead);
                    foreach (var (lk, lbl) in new[] { ("life_goal", "Goals"), ("life_signal", "Signal Lenses"), ("knowledge_node", "Knowledge Tree"), ("opportunity", "Action Queue") }) {
                        var items = _objects.Where(o => o.Kind == lk).Take(12).ToList();
                        kbBody.Children.Add(Section(lbl, items.Count));
                        if (items.Count == 0) { kbBody.Children.Add(Lbl("Run Index My Life to populate this section.", Faint, 12.5, m: new(4, 2, 0, 8))); continue; }
                        var lrows = new StackPanel();
                        foreach (var o in items) { if (lrows.Children.Count > 0) lrows.Children.Add(Hair()); var col = new StackPanel { Margin = new(14, 9, 14, 9) }; col.Children.Add(Lbl(o.Title.Length > 0 ? o.Title : $"#{o.Id}", Fg, 13.5, true)); if (o.Summary.Length > 0) col.Children.Add(Lbl(o.Summary, Muted, 12, m: new(0, 2, 0, 0))); lrows.Children.Add(col); }
                        kbBody.Children.Add(CardBox(lrows));
                    }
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
                    if (_creds.Count == 0 && !_showAddLogin) vrows.Children.Add(new TextBlock { Text = "No saved website logins yet. Add a login so agents can sign in blindly without seeing your password.", Foreground = Faint, FontSize = 12.5, Margin = new(14, 11, 14, 11), TextWrapping = TextWrapping.Wrap });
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
                } else if (_dataTab.StartsWith("obj:", StringComparison.Ordinal)) {
                    var kind = _dataTab[4..];
                    var list = _objects.Where(o => o.Kind == kind).ToList();
                    kbBody.Children.Add(Section(kind.Replace('_', ' '), list.Count));
                    var rows = new StackPanel();
                    foreach (var o in list) {
                        if (rows.Children.Count > 0) rows.Children.Add(Hair());
                        var sure = _confirmObj == o.Id; var oid = $"o:{o.Id}"; var open = _kbOpenId == oid;
                        var acts = Row(0, 0, 0, 0);
                        var isTranscript = o.Kind == "transcript";
                        var body = isTranscript && o.Text.Length > 0 ? o.Text : o.Summary;
                        if (isTranscript && body.Length > 0) { var copy = Pill("Copy", () => { Clipboard.SetText(body); SetStatus("Copied"); return Task.CompletedTask; }); copy.Margin = new(0, 0, 8, 0); acts.Children.Add(copy); }
                        if (o.HasView) acts.Children.Add(Pill("Open view", () => { OpenAuthed($"/api/objects/{o.Id}/view"); return Task.CompletedTask; }));
                        var del = Remove(sure, "Delete object", async () => { if (sure) { _confirmObj = 0; await ApiAsync("DELETE", $"/api/objects/{o.Id}"); await RefreshStateAsync(); } else { _confirmObj = o.Id; renderKbBody(); } });
                        del.Margin = new(8, 0, 0, 0); acts.Children.Add(del);
                        var wrap = new StackPanel();
                        wrap.Children.Add(isTranscript ? Listing(body.Length > 0 ? body : o.Title, o.Updated > 0 ? Ago(_now, o.Updated) : "", acts, 76) : Listing(o.Title.Length > 0 ? o.Title : $"#{o.Id}", o.Summary, acts, 34));
                        if (o.Origin is { IsEmpty: false } og && og.Label.Length > 0) wrap.Children.Add(Lbl($"From: {og.Label}", Faint, 11.5, m: new(14, 0, 14, 6)));
                        if (open) { var dr = OriginDrawer(o.Origin); dr.Margin = new(14, 0, 14, 10); wrap.Children.Add(dr); }
                        var btn = Hand(new Button { Content = wrap, Background = Brushes.Transparent, BorderThickness = new(0), Padding = new(0), HorizontalContentAlignment = HorizontalAlignment.Stretch, Template = Tpl(0) });
                        btn.Click += (_, _) => { _kbOpenId = open ? "" : oid; renderKbBody(); };
                        rows.Children.Add(btn);
                    }
                    kbBody.Children.Add(CardBox(rows));
                } else {
                    var dom = domains.FirstOrDefault(d => d.Item1 == _dataTab);
                    var facts = _facts.Where(f => FactDomain(f) == _dataTab).ToList();
                    kbBody.Children.Add(Section(dom.Item2 ?? _dataTab, facts.Count));
                    if (facts.Count == 0) kbBody.Children.Add(Lbl("No entries in this category yet. Click Index My Life to populate it.", Faint, 13, m: new(4, 12, 0, 0)));
                    else addFactRows(facts);
                }
            }
            kbSearch.TextChanged += (_, _) => { _kbQuery = kbSearch.Text; renderKbBody(); };
            renderKbBody();
            _pageStack.Children.Add(kbBody);
        } else if (_page == "apps") {
            _pageStack.Children.Add(Section("Installed apps & add-ons"));
            _pageStack.Children.Add(new TextBlock { Text = "Agents automatically discover and install add-ons when a request needs them.", Foreground = Faint, FontSize = 12.5, Margin = new(4, 0, 4, 8) });
            var rows = new StackPanel();
            foreach (var a in _apps) {
                if (rows.Children.Count > 0) rows.Children.Add(Hair());
                var sure = _confirmApp == a.Slug;
                var acts = Row(0, 0, 0, 0);
                acts.Children.Add(Pill("Open", () => { OpenAuthed($"/app/{a.Slug}"); return Task.CompletedTask; }, true));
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
            FrameworkElement ociRow;
            if (VmConnected) {
                ociRow = Listing("24/7 Cloud VM", "Agents run on your connected cloud server even when this PC is asleep.", Chip("Connected", Good, GoodBg));
            } else {
                var ociBtn = Pill("Deploy to Oracle", () => {
                    if (_pairTicket.Length > 0) Clipboard.SetText(_pairTicket);
                    OpenUrl("https://cloud.oracle.com/resourcemanager/stacks/create?zipUrl=https://github.com/agenticaiuw/hive/releases/download/latest/hive-oracle-stack.zip");
                    SetStatus("Pairing link copied — paste it in Oracle Resource Manager and click Create."); return Task.CompletedTask;
                }, primary: true); ociBtn.IsEnabled = _pairTicket.Length > 0;
                var retryBtn = Pill("Copy retry script", () => {
                    Clipboard.SetText($"curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '{_pairTicket}'");
                    SetStatus("Copied — paste into Oracle Cloud Shell (>_) to auto-retry until Free ARM opens."); return Task.CompletedTask;
                }); retryBtn.IsEnabled = _pairTicket.Length > 0; retryBtn.Margin = new(8, 0, 0, 0);
                var ociBtns = Row(0, 0, 0, 0); ociBtns.Children.Add(ociBtn); ociBtns.Children.Add(retryBtn);
                ociRow = Listing("24/7 Cloud VM (Free on Oracle)", "Zero SSH or firewall setup — auto-pairs over P2P. Use retry script in Oracle Cloud Shell if Free ARM is full.", ociBtns);
            }
            var pairCard = new StackPanel(); AddChildren(pairCard, new DockPanel { Margin = new(14, 2, 14, 2), Children = { Docked(pairBtns, Dock.Right), pairText } }, Hair(), ociRow, Hair(), ext);
            _pageStack.Children.Add(CardBox(pairCard));
            if (!VmConnected) _pageStack.Children.Add(new TextBlock { Text = "Tip: an old laptop left plugged in with Hive running keeps your agents working 24/7.", Foreground = Faint, FontSize = 12.5, TextWrapping = TextWrapping.Wrap, Margin = new(10, 8, 10, 0) });
            _pageStack.Children.Add(Section("Hive Server"));
            var srv = new StackPanel(); srv.Children.Add(Listing("Automatic server updates", "Hive Server updates itself automatically when idle.", Chip("Auto", Good, GoodBg)));
            srv.Children.Add(Hair());
            srv.Children.Add(Listing("Developer / Full-Autonomy Mode", "Optional power-user mode: lets agents control apps & local tools automatically without confirmation popups.", Pill(_devMode ? "On" : "Enable", async () => { _devMode = !_devMode; await ApiAsync("POST", "/api/dev-mode", new JsonObject { ["enabled"] = _devMode }); RenderPage(); }, primary: _devMode)));
            if (_buildChanges.Count > 0) {
                var notes = new StackPanel { Margin = new(14, 10, 14, 12) }; notes.Children.Add(Lbl(_buildNote, Faint, 11.5, true, new(0, 0, 0, 4)));
                foreach (var c in _buildChanges) notes.Children.Add(new TextBlock { Text = "•  " + c, Foreground = Muted, FontSize = 13, LineHeight = 19, TextWrapping = TextWrapping.Wrap, Margin = new(0, 2, 0, 0) });
                AddChildren(srv, Hair(), notes);
            }
            _pageStack.Children.Add(CardBox(srv));
            _pageStack.Children.Add(Section("Voice dictation"));
            var voiceChip = !_voiceLoaded ? Chip("Checking…", Muted, HoverBg) : _voiceVmInstalled ? Chip("Server ready", Good, GoodBg) : Chip("Not installed on server", Muted, HoverBg);
            var voiceDesc = _voiceModel.Length > 0 ? $"{_voiceModel} · Run on: {_voiceRunOn}" : "Speech-to-text across your devices";
            var runBtns = Row(0, 0, 0, 0);
            foreach (var (val, lbl) in new[] { ("auto", "Auto"), ("local", "This PC"), ("vm", "Server"), ("mobile", "Phone") }) {
                var on = _voiceRunOn == val;
                var vb = Plain(Lbl(lbl, on ? Honey : Muted, 12.5, on), () => SetVoiceRunOnAsync(val), () => on, new(10, 5, 10, 5), 14);
                vb.IsEnabled = !_voiceSaving; vb.Margin = new(4, 0, 0, 0); runBtns.Children.Add(vb);
            }
            var voiceCard = new StackPanel();
            AddChildren(voiceCard, Listing("NVIDIA Parakeet voice", voiceDesc, voiceChip), Hair(),
                new DockPanel { Margin = new(14, 10, 14, 10), Children = { Docked(runBtns, Dock.Right), Lbl("Run on", Fg, 13.5) } });
            _pageStack.Children.Add(CardBox(voiceCard));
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
            var share = CardBox(new DockPanel { Height = 52, Margin = new(14, 0, 14, 0), Children = { Docked(Pill("Connect", ConnectAllHarnessesAsync), Dock.Right), Lbl("Share Hive’s rules and Knowledge Base with local CLIs", Fg, 14) } });
            share.Margin = new(0, 12, 0, 0); _pageStack.Children.Add(share);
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
}
