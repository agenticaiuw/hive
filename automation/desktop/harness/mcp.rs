use super::{canonical_folder, hook_state, infer_project, urlencode, DONE_INVARIANT};
use hive_protocol::{mcp::{CallResult, Resource}, n, s, tool, tool_with_meta};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const MCP_TASKS_URI: &str = "ui://hive/tasks.html";
const MCP_TASKS_HTML: &str = include_str!("../../../product-design/web/mcp-tasks.html");
const HIVE_KIT_HTML: &str = include_str!("../../../product-design/web/hive-kit.html");
const HIVE_ICON_PNG: &[u8] = include_bytes!("../../../product-design/icon.png");
pub const HTTP_MCP_ADDR: &str = "127.0.0.1:8793";
pub const HTTP_MCP_URL: &str = "http://127.0.0.1:8793/mcp";

fn ui_rev() -> &'static str {
    static REV: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REV.get_or_init(|| {
        let mut h = 0xcbf29ce484222325u64;
        for b in MCP_TASKS_HTML.bytes().chain(HIVE_KIT_HTML.bytes()) { h = (h ^ b as u64).wrapping_mul(0x100000001b3); }
        format!("{h:012x}")
    }).as_str()
}

fn mcp_tasks_uri() -> &'static str { MCP_TASKS_URI }

fn mcp_tasks_html() -> &'static str {
    static HTML: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HTML.get_or_init(|| {
        let style = HIVE_KIT_HTML.split("</style>").next().map(|s| format!("{s}</style>")).unwrap_or_default();
        let viz = HIVE_KIT_HTML.split("/*hive-viz-start*/").nth(1).and_then(|s| s.split("/*hive-viz-end*/").next()).unwrap_or("");
        MCP_TASKS_HTML.replace("<!--HIVE_KIT_STYLE-->", &style).replace("/*HIVE_KIT_VIZ*/", viz).replace("/*HIVE_UI_REV*/", ui_rev())
    }).as_str()
}

const INSTRUCTIONS: &str = "Use Hive MCP tools: device(list|call) for live Safari/Chrome, Mac/Calendar, iPhone, Windows; add_task & end_task as the unified session task tracker; ui(action='task_view') to build a project-native interactive visual Workspace (graph/timeline/chart/matrix/studio via hive.viz.* or inline SVG/Canvas + hive.action controls — live in Hive Desktop and the right sidebar; call ui(action='kit_guide') for primitives); hand_off (provider/model/effort/folder, or remote=true + sync_workspace=true + optional delay_minutes to run on always-on Hive Server without SSH/SCP); add_rule/get_rules for narrow personal/project rules; memory for durable facts/contacts/playbooks (never secrets); objects for structured JSON & core feedback; sessions + `hive wait --task <id>` for A2A wakeup; task_status; reinstall.";

pub type Hive<'a> = &'a dyn Fn(&str, &str, Option<&Value>) -> Result<Value, String>;

pub fn call(method: &str, path: &str, body: Option<&Value>, secs: u64) -> Result<Value, String> {
    let c = crate::p2p::load().ok_or("This computer hasn't joined a Hive yet: open the Hive app.")?;
    match hive_protocol::call(&c, method, path, body, secs).map_err(|e| format!("Couldn't reach Hive: {e}"))? {
        (200, v) => Ok(v),
        (_, v) => Err(v["error"].as_str().unwrap_or("Hive refused").to_string()),
    }
}

pub fn rules(rows: &Value) -> String {
    hive_protocol::rules::format_rules_organized(rows.as_array().map(Vec::as_slice).unwrap_or(&[]))
}

fn tools() -> Vec<Value> {
    let tasks_ui = json!({"ui":{"resourceUri":mcp_tasks_uri()},"com.google.antigravity/ui":{"entrypoints":[{"type":"aux_pane","title":"Hive Tasks"}]}});
    let app_only = json!({ "ui": { "visibility": ["app"] } });
    vec![
        tool("device", "Control the owner's live connected devices & apps directly from this session — browser tabs/pages (browser_tabs, browser_open, browser_read, browser_screenshot, browser_click, browser_type, browser_js, browser_devices), desktop apps & Calendar/Reminders (mac_input/windows_input action='list_apps'|'open'|'read'|'press'|'set_value'|'click'|'scroll'|'type'|'key' with any app discovered via list_apps, mac_screenshot, mac_apple, mac_shell, mac_take_over), phone (phone_*), and blind vault type_password. Call action='list' first to see online devices & exact tool schemas, then action='call' with tool and args. Screenshots are returned inline as images.", json!({"action":s("list|call"),"tool":s("Device tool name when action='call', e.g. browser_tabs, browser_screenshot, mac_input, mac_screenshot, mac_apple, phone_open_app"),"args":{"type":"object","description":"Tool arguments object when action='call'"}}), &["action"]),
        tool("add_task", "Save one or more context-aware Tasks for this session (pass {title, quote} for one task, or tasks: [{title, quote}, ...] for multi-task prompts; ALWAYS pass session and folder from your Hive hook context so parallel conversations stay isolated; pass optional replaces=<task_id> to supersede an outdated task, and optional depends_on=[task_id, ...] so Hive auto-triggers this task into your context/inbox the moment all prerequisites complete).", json!({"title":s("Task title (for single task)"),"quote":s("Owner's words (for single task)"),"replaces":n("Optional task id superseded by this new task"),"depends_on":{"type":"array","description":"Optional prerequisite task IDs that must finish before this task auto-triggers","items":{"type":"integer"}},"tasks":{"type":"array","description":"Batch list of {title, quote} objects when a prompt contains multiple tasks","items":{"type":"object","properties":{"title":s("Task title"),"quote":s("Owner's words"),"replaces":n("Optional task id superseded by this task"),"depends_on":{"type":"array","items":{"type":"integer"}}},"required":["title"]}},"request":n("Request id"),"folder":s("Workspace folder path (always pass from hook context)"),"project":s("Optional project slug"),"session":s("Conversation/session id (always pass from hook context to keep parallel sessions separate)")}), &[]),
        tool("hand_off", "Hand work to another AI agent (set optional provider/model/effort/folder to spawn a live agent visible on Hive's Board; when a VM is connected, runs on the VM and edits the owner's local device directly by default unless sync_workspace=true explicitly transfers the workspace to the VM; optional run_at/delay_minutes/repeat_every_mins/approved_draft schedules write-only or recurring execution on the always-on server so it survives laptop sleep — never hunt for SSH/SCP) or omit provider to route through Hive's orchestrator.", json!({"request":s("What to do"),"title":s("Optional concise title for Hive's Board"),"provider":s("Optional target provider id (omit for server default)"),"model":s("Optional model id (omit for provider default)"),"effort":s("Optional reasoning effort supported by the provider"),"folder":s("Optional local workspace folder for direct execution or device editing"),"project":s("Optional project slug"),"remote":{"type":"boolean","description":"Run on your always-on Hive Server (default true when a VM is connected; edits the owner's device directly unless sync_workspace=true)"},"sync_workspace":{"type":"boolean","description":"When remote=true and folder is set, transfer the entire workspace onto the VM instead of editing the owner's device directly (default false)"},"delay_minutes":n("Optional delay in minutes before starting on the always-on Hive Server"),"run_at":s("Optional schedule time: ISO-8601 (e.g. 2026-12-17T09:00-06:00) or relative (+2h, +1d)"),"repeat_every_mins":n("Optional recurring interval in minutes"),"approved_draft":{"type":"boolean","description":"True when owner already reviewed & approved the exact draft/action upfront for write-only headless execution"},"task":n("Existing task id"),"goal":s("Goal"),"decisions":s("Decisions"),"done":s("Done"),"open":s("Open"),"context":s("Context (never raw transcripts)")}), &["request"]),
        tool("sessions", "Agent-to-agent bus: list live Hive sessions or send a message (wakes Hive workers, resumes idle Claude/Codex CLI sessions, and immediately wakes any agent running `hive wait --task <id>` in the background).", json!({"action":s("list|message"),"task":n("Session/task id"),"text":s("Message")}), &["action"]),
        tool("end_task", &format!("Finish one or more Hive tasks (single {{task, done, outcome, influences?}} or batch tasks:[{{task, done, outcome, why?, need?, influences?}}, ...]; cite [R<id>] or [M<id>] in outcome AND pass `influences:[{{kind:'rule'|'memory', id, default_action, changed_to}}]` whenever a rule or Knowledge Base memory actually changed what you would have done). {DONE_INVARIANT}"), json!({"task":n("Task id"),"done":{"type":"boolean"},"outcome":s("Concrete verified deliverable that already happened (rendered, built, tested, or live)"),"why":s("Why stopped"),"need":s("Owner action or clarification question needed"),"options":{"type":"array","description":"Optional 1-3 structured clarification options when done=false [{label, detail?, recommended?, preference_key?, preference_value?}]","items":{"type":"object","properties":{"label":s("Concise option label"),"detail":s("Optional trade-off or detail"),"recommended":{"type":"boolean"},"preference_key":s("Optional durable Knowledge Base key if this reveals a stable preference"),"preference_value":s("Optional durable Knowledge Base value")},"required":["label"]}},"influences":{"type":"array","description":"Optional contrastive deltas ONLY when an injected rule or memory changed what you would have done [{kind:'rule'|'memory', id, title?, default_action, changed_to}]","items":{"type":"object","properties":{"kind":s("rule|memory"),"id":n("Rule or memory id"),"title":s("Optional label"),"default_action":s("What you would have done without it"),"changed_to":s("What you did instead because of it")},"required":["id","default_action","changed_to"]}},"tasks":{"type":"array","description":"Optional batch list of {task, done, outcome, why?, need?, influences?} to close multiple completed tasks in one call","items":{"type":"object","properties":{"task":n("Task id"),"done":{"type":"boolean"},"outcome":s("Verified deliverable"),"why":s("Why stopped"),"need":s("Owner need"),"influences":{"type":"array","items":{"type":"object"}}},"required":["task","done"]}},"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[]),
        tool_with_meta("task_status", "Inspect a task, request reply, or this session's active tasks (renders live Hive Tasks & Workspace panel).", json!({"task":n("Task id"),"request":n("Request id"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[], Some(tasks_ui)),
        tool_with_meta("tasks_panel_action", "Side-panel UI actions (list, done, add, resume, clarify, view, view_action, view_state, open_app, ui_html) for this agent's Hive Tasks & live Workspace.", json!({"action":s("list|done|add|resume|clarify|view|view_action|view_state|open_app|ui_html"),"task":n("Task id"),"title":s("Task title"),"payload":{"type":"object","description":"Action or state patch payload"},"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &["action"], Some(app_only)),
        tool("ui", "Open or build a project-native interactive HTML Workspace for this session's task (shown live in both Hive Desktop and the Hive Tasks right sidebar). NEVER put task completion checklists, verification status lists, or test-count summary cards here—task completion belongs strictly in the Tasks tab (`end_task`). When owner action or confirmation is needed (especially irreversible/destructive steps like erasing a device or publishing), put a crisp 2-line callout right above the action button: (1) Your step right now (plain English, zero jargon/IDs) and (2) What clicking this does (exact consequences) — defer technical specs, paths, ECIDs, and logs into collapsed `<details>`. When the project already runs a live localhost web app/dashboard (e.g. http://127.0.0.1:8080), pass `url` to embed it directly instead of building a competing dashboard. Otherwise commit to `idiom` and `controls` before `html` for a real interactive visualizer/playground/control surface relevant to the work; call action='kit_guide' for offline primitives.", json!({"action":s("task_view|kit_guide|use_interface|list_apps|search_addons|install_addon|publish_app"),"task":n("Task id (defaults to this session's latest active task)"),"url":s("Optional live localhost project dashboard URL (http://127.0.0.1:PORT or http://localhost:PORT) to embed as the primary Workspace instead of duplicating it"),"idiom":s("Primary visual structure for task_view: graph|timeline|canvas|metrics|diff|matrix|studio"),"controls":{"type":"array","items":{"type":"string"},"description":"Interactive controls/manipulations wired in this Workspace (task_view)"},"html":s("Self-contained offline HTML (no external CDNs; include visual structure + interactive controls)"),"state":{"type":"object","description":"Initial structured view state (task_view, use_interface)"},"slug":s("Interface/app slug"),"query":s("Marketplace search query"),"title":s("App title"),"description":s("Summary"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[]),
        tool("add_rule", "Save a personal/project rule (scope: project:/folder:/node:/site:/app: or \"\" rarely; NEVER save universal Hive behaviors, one-time task specs, or facts as rules; attach deterministic `when` {event,path_glob,tool_glob,cmd_prefix,domain,keywords} or `check_cmd`).", json!({"scope":s("Scope"),"rule":s("Rule"),"quote":s("Quote"),"replaces":n("Rule id"),"check_cmd":s("Optional shell command returning 0 when satisfied"),"when":{"type":"object","description":"Deterministic trigger JSON {event, path_glob, tool_glob, cmd_prefix, domain, keywords}"}}), &["scope", "rule", "quote"]),
        tool("get_rules", "Get applicable owner rules for a folder or project.", json!({"folder":s("Folder"),"project":s("Project")}), &[]),
        tool("memory", "Proactively synthesize, upsert, search & actively acknowledge durable, high-signal facts about the owner (`save_profile` with clean topical snake_case keys and optional free-form topic `category` — NEVER spam micro-rows, secrets, or one-off trivia), people (`save_contact`), and verified site workflows (`save_playbook`). Call `ack` with `ids` ONLY when a memory genuinely shaped your decision (helpful=true|false). Always pass `source` and brief `context` when saving.", json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|ack|restore|delete"),"kind":s("profile|contact|playbook"),"category":s("Optional free-form topic tag"),"query":s("Query"),"key":s("Key"),"value":s("Value"),"id":n("Id"),"ids":{"type":"array","items":{"type":"integer"},"description":"Memory IDs actively used/acknowledged"},"helpful":{"type":"boolean","description":"Whether the acknowledged memory helped (true) or misled/was stale (false)"},"name":s("Name"),"relation":s("Relation"),"email":s("Email"),"phone":s("Phone"),"org":s("Org"),"notes":s("Notes"),"host":s("Host"),"title":s("Title"),"steps":s("Steps"),"selectors":s("Selectors"),"source":s("Where this info came from"),"context":s("Brief context of when/how observed"),"ok":{"type":"boolean"}}), &["action"]),
        tool("objects", "Generalized structured JSON collections in Hive Knowledge Base (reuse canonical kinds like person_profile/life_timeline/relationships/behavioral_model/code_audit — NEVER invent ad-hoc per-subagent kinds like atlas_* or task ledgers) and privacy-scrubbed core feedback (action='feedback').", json!({"action":s("list|search|put|update|delete|feedback"),"id":n("Id"),"kind":s("Kind slug"),"scope":s("Scope"),"status":s("Status"),"title":s("Title"),"query":s("Query"),"source":s("Where this data came from"),"context":s("Brief context"),"data":{"type":"object"},"when":{"type":"object"},"check_cmd":s("Command"),"view_html":s("HTML view"),"category":s("bug|ux|gap|perf|harness"),"component":s("Component"),"detail":s("Details")}), &["action"]),
        tool("reinstall", "Test, build, and restart Hive Server from any node.", json!({"pull":{"type":"boolean","description":"Pull origin/main before building when clean on main (default true)."}}), &[]),
    ]
}

#[derive(Clone)]
pub struct Session { pub name: String, pub folder: String, pub pinned: bool }
impl Session {
    fn claude(id: Option<String>, folder: &str) -> Option<Session> {
        let id = id?;
        (!id.trim().is_empty()).then(|| Session { name: format!("claude:{}", id.trim()), folder: folder.into(), pinned: true })
    }
    fn new(client: &str, folder: String) -> Session {
        let c: String = client.to_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
        let canon = canonical_folder(&folder);
        let suf = if !canon.is_empty() && canon != "/" {
            let h = canon.bytes().fold(0xcbf29ce484222325u64, |acc, b| (acc ^ b as u64).wrapping_mul(0x100000001b3));
            format!("dir-{h:012x}")
        } else {
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            format!("{}-{at}", std::process::id())
        };
        Session { name: format!("{}:{suf}", if c.is_empty() { "agent" } else { &c }), folder, pinned: false }
    }
}

fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> Result<(String, Vec<String>, Option<Value>), String> {
    let ok = |s: String| Ok((s, vec![], None));
    let ok_panel = |s: String, panel: Value| Ok((s, vec![], Some(panel)));
    let id = |k: &str| a[k].as_i64().ok_or(format!("give {k} as a number"));
    let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
    let scope = || {
        let f = { let c = canonical_folder(&text("folder")); if !c.is_empty() { c } else { canonical_folder(&me.folder) } };
        let p = { let p = text("project"); if !p.trim().is_empty() { p.trim().into() } else { infer_project(&f) } };
        (f, p)
    };
    let resolve_ctx = || -> (String, String, String, String) {
        let explicit_f = canonical_folder(&text("folder"));
        let me_f = canonical_folder(&me.folder);
        let mut f = if !explicit_f.is_empty() { explicit_f } else { me_f };
        let raw = text("session");
        let (bare, agent) = if !raw.trim().is_empty() {
            let s = raw.trim().to_string();
            let h = super::harness_kind(&me.name);
            let ag = if s.contains(':') || h.is_empty() { s.clone() } else { format!("{h}:{s}") };
            let b = s.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(s);
            (b, ag)
        } else if !me.pinned {
            if let Some((b, ag, lf)) = super::sessions_file().and_then(|p| super::lookup_session_at(&p, &me.name, &f)) {
                if !lf.is_empty() && canonical_folder(&text("folder")).is_empty() { f = lf; }
                (b, ag)
            } else {
                let b = me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| me.name.clone());
                (b, me.name.clone())
            }
        } else {
            let b = me.name.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| me.name.clone());
            (b, me.name.clone())
        };
        let p = { let p = text("project"); if !p.trim().is_empty() { p.trim().into() } else { infer_project(&f) } };
        (f, p, bare, agent)
    };
    let mark_recorded = |sess_id: &str, allow_prepay: bool| {
        if !sess_id.is_empty() {
            hook_state::mark_task_recorded(&hook_state::default_path(), sess_id, allow_prepay);
        }
    };
    let panel_state = |folder: &str, project: &str, sess_id: &str| -> Value {
        let eff_sess = sess_id.trim();
        let rows = if !eff_sess.is_empty() {
            hive("GET", &format!("/api/tasks?session={}", urlencode(eff_sess)), None).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
        } else { Vec::new() };
        json!({"session": eff_sess, "project": project, "folder": folder, "ui_rev": ui_rev(), "sessions": [], "tasks": rows})
    };
    match name {
        "device" => match text("action").trim() {
            "" | "list" => ok(serde_json::to_string(&hive("GET", "/api/device/tools", None)?).unwrap_or_default()),
            "call" => {
                let tname = text("tool");
                if tname.trim().is_empty() { return Err("Give tool name (call device(action=\"list\") to see available tools).".into()); }
                let (_, _, _, agent_name) = resolve_ctx();
                let args = if a["args"].is_object() { a["args"].clone() } else { json!({}) };
                let r = hive("POST", "/api/device/call", Some(&json!({"tool": tname.trim(), "args": args, "session": agent_name})))?;
                let imgs: Vec<String> = r["images"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
                Ok((r["text"].as_str().unwrap_or("OK").into(), imgs, None))
            }
            other => Err(format!("Unknown device action '{other}' (use list|call).")),
        },
        "sessions" => match text("action").trim() {
            "" | "list" => ok(serde_json::to_string(&hive("GET", "/api/sessions", None)?).unwrap_or_default()),
            "message" => {
                let tid = id("task")?;
                hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text":format!("[from {}]: {}", me.name, text("text"))})))?;
                ok(format!("Delivered message to session #{tid}."))
            }
            other => Err(format!("Unknown sessions action '{other}' (use list|message).")),
        },
        "add_task" => {
            let (folder, project, sess_id, agent_name) = resolve_ctx();
            if let Some(items) = a["tasks"].as_array().filter(|v| !v.is_empty()) {
                let summary = items.iter().filter_map(|x| x["quote"].as_str().or(x["title"].as_str())).take(4).collect::<Vec<_>>().join("; ");
                let req = match a["request"].as_i64() {
                    Some(r) => r,
                    None => hive("POST", "/api/requests", Some(&json!({"text":summary,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
                };
                let res = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","nodes":[crate::os::KIND],"tasks":items})))?;
                mark_recorded(&sess_id, true);
                let list: Vec<String> = res["tasks"].as_array().into_iter().flatten().map(|t| format!("#{} {}", t["id"], t["title"].as_str().unwrap_or(""))).collect();
                let label = if !list.is_empty() { list.join(", ") } else { format!("#{}", res["id"]) };
                let panel = panel_state(&folder, &project, &sess_id);
                let has_view = panel["tasks"].as_array().is_some_and(|a| a.iter().any(|t| t["has_view"].as_i64().unwrap_or(0) > 0 || t["has_view"] == true));
                let ws_note = if has_view { "" } else { " Publish an interactive HTML Workspace via `ui(action=\"task_view\")` only when visual/interactive state helps (skip filler boxes on tiny fixes)." };
                return ok_panel(format!("Saved {} task(s) in Hive for this session: {label}. Call end_task immediately as soon as each deliverable is completed, rendered/delivered, and verified (never wait for session end).{ws_note}", items.len()), panel);
            }
            let title = text("title");
            if title.trim().is_empty() { return Err("Give title (or tasks: [{title, quote}, ...]).".into()); }
            let quote = { let q = text("quote"); if q.trim().is_empty() { title.clone() } else { q } };
            let req = match a["request"].as_i64() {
                Some(r) => r,
                None => hive("POST", "/api/requests", Some(&json!({"text":quote,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
            };
            let mut body = json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":title,"quote":quote,"nodes":[crate::os::KIND]});
            if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
            if !a["depends_on"].is_null() { body["depends_on"] = a["depends_on"].clone(); }
            let t = hive("POST", "/api/tasks", Some(&body))?;
            mark_recorded(&sess_id, true);
            let panel = panel_state(&folder, &project, &sess_id);
            let has_view = panel["tasks"].as_array().is_some_and(|a| a.iter().any(|x| x["has_view"].as_i64().unwrap_or(0) > 0 || x["has_view"] == true));
            let ws_note = if has_view { "" } else { " Publish an interactive HTML Workspace via `ui(action=\"task_view\")` only when visual/interactive state helps (skip filler boxes on tiny fixes)." };
            let open_cnt = panel["tasks"].as_array().map(|a| a.iter().filter(|x| matches!(x["status"].as_str(), Some("working" | "open"))).count()).unwrap_or(0);
            let stale_note = if open_cnt >= 3 { format!(" ({open_cnt} tasks open in this session — close any already-completed tasks immediately via `end_task(tasks=[...])`.)") } else { String::new() };
            ok_panel(format!("Task #{} is saved in Hive, and it's yours. Call end_task immediately once its deliverable is completed, rendered/delivered, and verified.{stale_note}{ws_note}", t["id"]), panel)
        }
        "hand_off" => {
            let (folder, project, sess_id, _) = resolve_ctx();
            let ctx = text("context");
            let words = if ctx.trim().is_empty() { text("request") } else { format!("{}\n\nContext: {ctx}", text("request")) };
            if words.trim().is_empty() { return Err("Say what Hive should do.".into()); }
            let handoff: serde_json::Map<String, Value> = ["goal", "decisions", "done", "open"].iter().filter(|k| !text(k).trim().is_empty()).map(|k| ((*k).into(), json!(text(k)))).collect();
            let prov = normalize_provider(&text("provider"));
            if !prov.is_empty() && a.get("task").is_none() {
                let (model, effort) = (text("model"), text("effort"));
                let title = {
                    let t = text("title");
                    if !t.trim().is_empty() { t.trim().into() } else { hive_protocol::short(text("request").lines().next().unwrap_or(&words).trim(), 72) }
                };
                let mut full_prompt = words.clone();
                for k in ["goal", "decisions", "done", "open"] {
                    let v = text(k);
                    if !v.trim().is_empty() { full_prompt.push_str(&format!("\n{}: {}", k, v.trim())); }
                }
                let remote = a["remote"].as_bool().unwrap_or_else(|| {
                    #[cfg(not(test))]
                    if crate::p2p::is_remote_server() { return true; }
                    hive("GET", "/api/state", None).ok().and_then(|st| {
                        let now = st["now"].as_i64().unwrap_or(0);
                        st["nodes"].as_array().map(|ns| ns.iter().any(|n| n["kind"] == "vm" && (now == 0 || now - n["seen"].as_i64().unwrap_or(0) < 90_000)))
                    }).unwrap_or(false)
                });
                let local_dir = !remote && !folder.is_empty() && std::path::Path::new(&folder).is_dir();
                if local_dir {
                    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    let agent = format!("{prov}:handoff-{}-{ts}", std::process::id());
                    let req = hive("POST", "/api/requests", Some(&json!({"text":full_prompt,"node":crate::os::KIND,"agent":agent,"context":{"folder":folder,"project":project,"provider":prov,"model":model,"effort":effort,"handoff_from":me.name}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
                    let tid = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent,"project":project,"mode":"direct","provider":prov,"title":title,"quote":text("request"),"nodes":[crate::os::KIND]})))?["id"].as_i64().ok_or("Hive didn't save the task")?;
                    let spec = format!("{prov}{}{}", if model.is_empty() { String::new() } else { format!(" ({model}") }, if model.is_empty() { String::new() } else if effort.is_empty() { ")".into() } else { format!(", {effort})") });
                    let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"progress","progress":format!("Running local {spec} in {folder}…"),"text":format!("Handed off from {} to local {spec} in `{folder}`.", me.name)})));
                    #[cfg(not(test))]
                    spawn_local_agent(tid, prov.to_string(), model, effort, folder.clone(), full_prompt);
                    mark_recorded(&sess_id, true);
                    return ok(format!("Spawned local {spec} agent as Hive task #{tid} in `{folder}` — visible live on Hive's Board. Check progress/result with task_status(task={tid})."));
                }
                let mut target_folder = folder.clone();
                let mut sync_note = String::new();
                let transfer = remote && a["sync_workspace"].as_bool().unwrap_or(false) && !folder.is_empty() && !project.is_empty() && std::path::Path::new(&folder).is_dir();
                if transfer {
                    if let Ok(snap) = hive_protocol::sync::pack(std::path::Path::new(&folder)) {
                        let sr = hive("POST", &format!("/api/projects/{}/sync", urlencode(&project)), Some(&snap))?;
                        if let Some(sp) = sr["path"].as_str().filter(|s| !s.is_empty()) {
                            target_folder = sp.to_string();
                            sync_note = format!(" (workspace transferred to `{sp}` on VM)");
                        }
                    }
                }
                let on_device = remote && !transfer && !target_folder.is_empty();
                let delay_mins = a["delay_minutes"].as_i64().unwrap_or(0).max(0);
                let parent_tid = if !sess_id.is_empty() {
                    hive("GET", &format!("/api/tasks?session={}&open=1", urlencode(&sess_id)), None).ok().and_then(|v| v.as_array().and_then(|a| a.first()).and_then(|t| t["id"].as_i64())).unwrap_or(0)
                } else { 0 };
                let mut s_body = json!({"prompt":full_prompt,"title":title,"folder":target_folder,"project":project,"provider":prov,"model":model,"effort":effort,"node":crate::os::KIND,"edit_on_device":on_device,"workspace_transferred":transfer,"parent_task":parent_tid,"handoff_from":me.name,"nodes":if on_device { json!(["vm", crate::os::KIND]) } else { json!(["vm"]) }});
                if delay_mins > 0 { s_body["delay_minutes"] = json!(delay_mins); }
                if !text("run_at").trim().is_empty() { s_body["run_at"] = json!(text("run_at").trim()); }
                if let Some(rm) = a["repeat_every_mins"].as_i64().filter(|&n| n > 0) { s_body["repeat_every_mins"] = json!(rm); }
                if a["approved_draft"] == true { s_body["approved_draft"] = json!(true); }
                let s_res = hive("POST", "/api/sessions", Some(&s_body))?;
                mark_recorded(&sess_id, true);
                let tid = s_res["id"].as_i64().unwrap_or(0);
                let delay_note = if delay_mins > 0 { format!(", scheduled to start in {delay_mins}m on the always-on server") } else { String::new() };
                return ok(format!("Spawned Hive direct {prov} agent as task #{tid}{sync_note}{delay_note} — visible live on Hive's Board. Follow it with task_status(task={tid}) or message via sessions(action=\"message\", task={tid})."));
            }
            let target = match a.get("task") {
                Some(v) => format!("Message Hive task #{}: ", v.as_i64().filter(|n| *n > 0).ok_or("give task as a positive number")?),
                None => String::new(),
            };
            let r = hive("POST", "/api/requests?wait=1", Some(&json!({"text":format!("External agent {} sends on the owner's behalf: {target}{words}", me.name),"node":crate::os::KIND,"context":{"folder":folder,"external_agent":me.name,"target_task":a["task"],"handoff":handoff}})))?;
            mark_recorded(&sess_id, true);
            let tasks: Vec<String> = r["tasks"].as_array().into_iter().flatten().map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
            let mut out = format!("Hive has it as request #{}. Its orchestrator says: {}", r["id"], r["reply"].as_str().unwrap_or("(still planning)"));
            if !tasks.is_empty() { out += &format!("\nTasks:\n{}", tasks.join("\n")); }
            ok(out + &format!("\nFollow it with task_status (request {}, or a task's id).", r["id"]))
        }
        "end_task" => {
            let close_one = |item: &Value| -> Result<i64, String> {
                let tid = item["task"].as_i64().filter(|&n| n > 0).ok_or("give task as a positive number")?;
                let done = item["done"] == true;
                let outcome = item["outcome"].as_str().unwrap_or("");
                if done && outcome.trim().is_empty() {
                    return Err(format!("Cannot mark task #{tid} done without a concrete `outcome` describing what has ALREADY been delivered, rendered, or verified."));
                }
                let mut body = json!({"done":done,"outcome":outcome,"why":item["why"].as_str().unwrap_or(""),"need":item["need"].as_str().unwrap_or("")});
                if item["options"].is_array() { body["options"] = item["options"].clone(); }
                if item["influences"].is_array() { body["influences"] = item["influences"].clone(); }
                else if a["influences"].is_array() { body["influences"] = a["influences"].clone(); }
                hive("POST", &format!("/api/tasks/{tid}/end"), Some(&body))?;
                Ok(tid)
            };
            let closed = if let Some(arr) = a["tasks"].as_array().filter(|x| !x.is_empty()) {
                let mut ids = Vec::with_capacity(arr.len());
                for item in arr { ids.push(close_one(item)?); }
                ids
            } else { vec![close_one(a)?] };
            let (folder, project, sess_id, _) = resolve_ctx();
            mark_recorded(&sess_id, false);
            let msg = if closed.len() > 1 { format!("Recorded {} tasks in Hive.", closed.len()) } else { "Recorded in Hive.".into() };
            ok_panel(msg, panel_state(&folder, &project, &sess_id))
        }
        "task_status" => {
            let (folder, project, sess_id, _) = resolve_ctx();
            let line = |t: &Value| format!("#{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""));
            let Some(task) = a["task"].as_i64() else {
                let panel = panel_state(&folder, &project, &sess_id);
                if let Some(req) = a["request"].as_i64() { return ok_panel(hive("GET", &format!("/api/requests/{req}"), None)?.to_string(), panel); }
                let sess_lines: Vec<String> = panel["tasks"].as_array().into_iter().flatten().map(line).collect();
                if !sess_lines.is_empty() { return ok_panel(sess_lines.join("\n"), panel); }
                if !sess_id.is_empty() { return ok_panel("This agent has no open tasks.".into(), panel); }
                let open: Vec<String> = hive("GET", "/api/state", None)?["tasks"].as_array().into_iter().flatten().map(line).collect();
                return ok_panel(if open.is_empty() { "This agent has no open tasks.".into() } else { open.join("\n") }, panel);
            };
            let r = hive("GET", &format!("/api/tasks/{task}"), None)?;
            let t = &r["task"];
            if t.is_null() { return Err(format!("There's no task #{task}.")); }
            let task_bare = t["agent_name"].as_str().filter(|s| !s.is_empty()).map(|an| an.split_once(':').map(|(_, b)| b).unwrap_or(an)).unwrap_or("");
            let known_sess = !text("session").trim().is_empty() || me.pinned;
            let eff_sess = if known_sess { sess_id.clone() } else if !task_bare.is_empty() { task_bare.to_string() } else { sess_id.clone() };
            let eff_proj = if !text("project").trim().is_empty() { project.clone() } else {
                t["project"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| project.clone())
            };
            let is_worker = !t["agent_role"].is_null() && t["agent_role"] != "" && t["agent_role"] != "external";
            let same_sess = !is_worker && (!known_sess || task_bare.is_empty() || task_bare == sess_id);
            if same_sess { mark_recorded(&eff_sess, false); }
            let mut out = line(t);
            for (k, lbl) in [("outcome", "Outcome"), ("why", "Why it stopped"), ("need", "Needs from the owner")] {
                if let Some(v) = t[k].as_str().filter(|v| !v.is_empty()) { out += &format!("\n{lbl}: {v}"); }
            }
            let log = r["log"].as_array().cloned().unwrap_or_default();
            for l in &log[log.len().saturating_sub(10)..] { out += &format!("\n{}: {}", l["who"].as_str().unwrap_or(""), l["text"].as_str().unwrap_or("").chars().take(500).collect::<String>()); }
            if same_sess { ok_panel(out, panel_state(&folder, &eff_proj, &eff_sess)) } else { ok(out) }
        }
        "tasks_panel_action" => {
            let (folder, project, sess_id, agent_name) = resolve_ctx();
            match text("action").trim() {
                "list" | "" => ok_panel("Refreshed session tasks.".into(), panel_state(&folder, &project, &sess_id)),
                "done" => {
                    hive("POST", &format!("/api/tasks/{}/end", id("task")?), Some(&json!({"done":true,"outcome":"Completed from side panel"})))?;
                    mark_recorded(&sess_id, false);
                    ok_panel("Marked done.".into(), panel_state(&folder, &project, &sess_id))
                }
                "add" => {
                    let title = text("title");
                    if title.trim().is_empty() { return Err("Give a task title.".into()); }
                    let req = hive("POST", "/api/requests", Some(&json!({"text":title,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
                    let _ = hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":title,"quote":title,"nodes":[crate::os::KIND]})))?;
                    mark_recorded(&sess_id, true);
                    ok_panel("Added task.".into(), panel_state(&folder, &project, &sess_id))
                }
                "view" => {
                    let tid = id("task")?;
                    let mut p = panel_state(&folder, &project, &sess_id);
                    p["view"] = hive("GET", &format!("/api/tasks/{tid}/view?raw=1"), None)?;
                    ok_panel("Loaded workspace view.".into(), p)
                }
                "view_action" | "view_state" => {
                    let (tid, ep) = (id("task")?, if text("action").trim() == "view_action" { "action" } else { "state" });
                    let payload = if a["payload"].is_object() { a["payload"].clone() } else { json!({}) };
                    let r = hive("POST", &format!("/api/tasks/{tid}/{ep}"), Some(&payload))?;
                    let mut p = panel_state(&folder, &project, &sess_id);
                    p[if ep == "action" { "action_result" } else { "state_result" }] = r;
                    ok_panel(format!("Saved workspace {ep}."), p)
                }
                "resume" => {
                    let tid = id("task")?;
                    let msg = a["payload"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty())
                        .unwrap_or("Owner wants to clarify and continue this blocked task.");
                    hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text": msg})))?;
                    ok_panel("Unblocked task.".into(), panel_state(&folder, &project, &sess_id))
                }
                "clarify" => {
                    let tid = id("task")?;
                    let payload = if a["payload"].is_object() { a["payload"].clone() } else { json!({}) };
                    hive("POST", &format!("/api/tasks/{tid}/clarify"), Some(&payload))?;
                    ok_panel("Clarification recorded and task resumed.".into(), panel_state(&folder, &project, &sess_id))
                }
                "open_app" => {
                    let tid = a["task"].as_i64().unwrap_or(0);
                    let target = if tid > 0 { format!("hive://task/{tid}") } else { "hive://tasks".into() };
                    #[cfg(not(test))]
                    crate::open(&target);
                    ok_panel(format!("Opened {target} in Hive."), panel_state(&folder, &project, &sess_id))
                }
                "ui_html" => ok_panel("Loaded latest Hive Tasks UI.".into(), json!({"ui_rev": ui_rev(), "html": mcp_tasks_html()})),
                other => Err(format!("Unknown panel action '{other}' (use list|done|add|resume|clarify|view|view_action|view_state|open_app|ui_html).")),
            }
        }
        "ui" => {
            let (folder, project, sess_id, _) = resolve_ctx();
            let resolve_tid = || -> Result<i64, String> {
                if let Some(t) = a["task"].as_i64().filter(|&n| n > 0) { return Ok(t); }
                let ps = panel_state(&folder, &project, &sess_id);
                let ts = ps["tasks"].as_array().cloned().unwrap_or_default();
                ts.iter().find(|t| !matches!(t["status"].as_str(), Some("done" | "dropped"))).or_else(|| ts.first())
                    .and_then(|t| t["id"].as_i64()).ok_or_else(|| "Give `task` id (or call add_task first).".into())
            };
            match text("action").trim() {
                "" | "task_view" | "use_interface" => {
                    let act = text("action");
                    let (mut p, msg) = (panel_state(&folder, &project, &sess_id), match act.trim() {
                        "" => "Opened Hive Workspace panel.".into(),
                        "task_view" => {
                            let tid = resolve_tid()?;
                            let mut body = json!({"html": text("html"), "enforce": true});
                            if !text("url").trim().is_empty() { body["url"] = json!(text("url").trim()); }
                            if a["state"].is_object() { body["state"] = a["state"].clone(); }
                            let r = hive("POST", &format!("/api/tasks/{tid}/view"), Some(&body))?;
                            format!("{} Open: hive://task/{tid}", r["message"].as_str().unwrap_or("Updated live Workspace."))
                        }
                        _ => {
                            let tid = resolve_tid()?;
                            let mut body = json!({"slug": text("slug")});
                            if a["state"].is_object() { body["state"] = a["state"].clone(); }
                            hive("POST", &format!("/api/tasks/{tid}/use_interface"), Some(&body))?["message"].as_str().unwrap_or("Attached interface to task Workspace.").into()
                        }
                    });
                    p["defaultPane"] = json!("ws");
                    if let Ok(tid) = resolve_tid() {
                        if let Ok(v) = hive("GET", &format!("/api/tasks/{tid}/view?raw=1"), None) { p["view"] = v; }
                    }
                    ok_panel(msg, p)
                }
                "kit_guide" => ok(hive("GET", "/api/ui/kit-guide", None)?["guide"].as_str().unwrap_or("").into()),
                "list_apps" => ok(serde_json::to_string(&hive("GET", "/api/apps", None)?).unwrap_or_default()),
                "search_addons" => ok(serde_json::to_string(&hive("GET", &format!("/api/addons/marketplace?q={}", urlencode(&text("query"))), None)?).unwrap_or_default()),
                "install_addon" => ok(serde_json::to_string(&hive("POST", "/api/addons/install", Some(&json!({"slug": text("slug")})))?).unwrap_or_default()),
                "publish_app" => ok(serde_json::to_string(&hive("POST", "/api/apps", Some(a))?).unwrap_or_default()),
                other => Err(format!("Unknown ui action '{other}' (use task_view|kit_guide|use_interface|list_apps|search_addons|install_addon|publish_app).")),
            }
        }
        "add_rule" => {
            let mut body = json!({"scope":text("scope"),"text":text("rule"),"quote":text("quote")});
            if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
            let chk = text("check_cmd");
            if !chk.trim().is_empty() { body["check_cmd"] = json!(chk.trim()); }
            if a["when"].is_object() { body["when"] = a["when"].clone(); }
            let rid = hive("POST", "/api/rules", Some(&body))?["id"].clone();
            mark_recorded(&resolve_ctx().2, true);
            ok(format!("Rule R{rid} is saved; every agent follows it now."))
        }
        "get_rules" => {
            let (folder, project) = scope();
            let r = rules(&hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None)?);
            ok(if r.is_empty() { "The owner has no rules for here.".into() } else { format!("The owner's rules here (follow every one):\n{r}") })
        }
        "memory" => {
            let mut body = a.clone();
            if body.is_object() { body["_origin_session"] = json!(resolve_ctx().3); }
            ok(serde_json::to_string(&hive("POST", "/api/memory", Some(&body))?).unwrap_or_default())
        }
        "objects" => match text("action").trim() {
            "" | "list" | "search" => ok(serde_json::to_string(&hive("GET", &format!("/api/objects?kind={}&scope={}&status={}&q={}", urlencode(&text("kind")), urlencode(&text("scope")), urlencode(&text("status")), urlencode(&text("query"))), None)?).unwrap_or_default()),
            "put" => {
                let mut body = a.clone();
                if body.is_object() { body["_origin_session"] = json!(resolve_ctx().3); }
                ok(serde_json::to_string(&hive("POST", "/api/objects", Some(&body))?).unwrap_or_default())
            }
            "update" => {
                let mut body = a.clone();
                if body.is_object() { body["_origin_session"] = json!(resolve_ctx().3); }
                ok(serde_json::to_string(&hive("PATCH", &format!("/api/objects/{}", id("id")?), Some(&body))?).unwrap_or_default())
            }
            "delete" => { hive("DELETE", &format!("/api/objects/{}", id("id")?), None)?; ok("Deleted object.".into()) }
            "feedback" => ok(format!("Logged feedback #{}.", hive("POST", "/api/feedback", Some(&json!({"category":text("category"),"summary":text("title"),"detail":text("detail"),"component":text("component")})))?["id"])),
            other => Err(format!("Unknown objects action '{other}' (use list|search|put|update|delete|feedback).")),
        },
        "reinstall" => {
            let r = hive("POST", "/api/reinstall", Some(&json!({"pull": a["pull"].as_bool().unwrap_or(true)})))?;
            ok(r["text"].as_str().or(r["message"].as_str()).unwrap_or("Reinstalled Hive Server.").into())
        }
        _ => Err(format!("Hive has no tool {name}")),
    }
}

fn normalize_provider(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "codex" | "gpt" | "openai" => "codex",
        "claude" | "anthropic" | "claude-code" => "claude",
        "antigravity" | "agy" | "gemini" => "antigravity",
        _ => "",
    }
}

fn claude_settings_json() -> String {
    let dead_local = || -> bool {
        let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) else { return false };
        let p = std::path::PathBuf::from(home).join(".claude/settings.json");
        let Ok(txt) = std::fs::read_to_string(p) else { return false };
        let Ok(v) = serde_json::from_str::<Value>(&txt) else { return false };
        let Some(url) = v["env"]["ANTHROPIC_BASE_URL"].as_str() else { return false };
        let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).unwrap_or("");
        let host_port = rest.split('/').next().unwrap_or("");
        if !(host_port.starts_with("127.0.0.1:") || host_port.starts_with("localhost:")) { return false; }
        let addr = host_port.replacen("localhost:", "127.0.0.1:", 1);
        addr.parse().ok().is_some_and(|sa| std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(150)).is_err())
    };
    if dead_local() {
        r#"{"disableAllHooks":true,"env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com"}}"#.into()
    } else {
        r#"{"disableAllHooks":true}"#.into()
    }
}

pub(crate) fn build_local_agent_cmd(provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) -> (String, Vec<String>) {
    match provider {
        "codex" => {
            let mut args = vec!["exec".into(), "-c".into(), "features.hooks=false".into(), "--skip-git-repo-check".into(), "--dangerously-bypass-approvals-and-sandbox".into(), "-C".into(), folder.into()];
            if !model.trim().is_empty() { args.extend(["-m".into(), model.trim().into()]); }
            if !effort.trim().is_empty() { args.extend(["-c".into(), format!("model_reasoning_effort=\"{}\"", effort.trim())]); }
            args.extend(["--".into(), prompt.into()]);
            ("codex".into(), args)
        }
        "claude" => {
            let mut args = vec!["-p".into(), "--dangerously-skip-permissions".into(), "--settings".into(), claude_settings_json()];
            if !model.trim().is_empty() { args.extend(["--model".into(), model.trim().into()]); }
            if !effort.trim().is_empty() { args.extend(["--effort".into(), effort.trim().into()]); }
            args.push(prompt.into());
            ("claude".into(), args)
        }
        _ => {
            let mut args = vec!["--dangerously-skip-permissions".into(), "--disable-slash-commands".into()];
            if !model.trim().is_empty() { args.extend(["--model".into(), model.trim().into()]); }
            if !effort.trim().is_empty() { args.extend(["--effort".into(), effort.trim().into()]); }
            args.extend(["-p".into(), prompt.into()]);
            ("agy".into(), args)
        }
    }
}

#[cfg(not(test))]
fn maybe_update_local_cli(provider: &str) {
    let cmds: &[(&str, &[&str])] = match provider {
        "claude" => &[("claude", &["update"]), ("npm", &["install", "-g", "@anthropic-ai/claude-code@latest"])],
        "codex" => &[("npm", &["install", "-g", "@openai/codex@latest"])],
        "antigravity" => &[("agy", &["update"])],
        _ => return,
    };
    let stamp = hive_protocol::conf_path(&format!("cli-update-{provider}")).with_extension("stamp");
    if stamp.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < std::time::Duration::from_secs(12 * 3600)) { return; }
    let _ = std::fs::write(&stamp, "1");
    for (bin, args) in cmds {
        let _ = std::process::Command::new(bin).args(*args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}

#[cfg(not(test))]
fn spawn_local_agent(tid: i64, provider: String, model: String, effort: String, folder: String, prompt: String) {
    maybe_update_local_cli(&provider);
    let spec = std::env::temp_dir().join(format!("hive-handoff-{tid}-{}.json", std::process::id()));
    let payload = json!({"tid":tid,"provider":provider,"model":model,"effort":effort,"folder":folder,"prompt":prompt});
    if std::fs::write(&spec, payload.to_string()).is_ok() {
        if let Ok(exe) = std::env::current_exe() {
            if std::process::Command::new(exe)
                .args(["handoff-worker", &spec.to_string_lossy()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return;
            }
        }
        let _ = std::fs::remove_file(&spec);
    }
    std::thread::spawn(move || execute_local_agent(tid, &provider, &model, &effort, &folder, &prompt));
}

pub fn run_handoff_worker(spec_path: &str) {
    let Ok(raw) = std::fs::read_to_string(spec_path) else { return };
    let _ = std::fs::remove_file(spec_path);
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return };
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    execute_local_agent(v["tid"].as_i64().unwrap_or(0), &s("provider"), &s("model"), &s("effort"), &s("folder"), &s("prompt"));
}

fn execute_local_agent(tid: i64, provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) {
    let (bin, args) = build_local_agent_cmd(provider, model, effort, folder, prompt);
    if bin == "agy" {
        let auth_ok = std::process::Command::new(&bin)
            .arg("usage")
            .env("BROWSER", "/usr/bin/false")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .is_some_and(|o| {
                let t = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).to_ascii_lowercase();
                o.status.success() && !t.contains("sign in") && !t.contains("not logged") && !t.contains("unauthenticated")
            });
        if !auth_ok {
            let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":"Local `agy` CLI is not signed in — skipped running to avoid opening an interactive Safari OAuth popup.","need":"Sign in to local `agy` once (`agy login`) or hand off with remote=true to run on your signed-in Hive Server."})), 15);
            return;
        }
    }
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hb_done = done.clone();
    let hb_label = if model.trim().is_empty() { provider.to_string() } else { format!("{provider} ({})", model.trim()) };
    std::thread::spawn(move || {
        let mut mins = 0u64;
        while !hb_done.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(60));
            if hb_done.load(std::sync::atomic::Ordering::Relaxed) { break; }
            mins += 1;
            let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"progress":format!("Working in local {hb_label} ({mins}m)…")})), 10);
        }
    });
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(&args).current_dir(folder).env("BROWSER", "/usr/bin/false").stdin(std::process::Stdio::null());
    let res = cmd.output();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    match res {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let tail = |s: &str, n: usize| { let cs: Vec<char> = s.chars().collect(); cs[cs.len().saturating_sub(n)..].iter().collect::<String>() };
            if !stdout.is_empty() {
                let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"agent","text":tail(&stdout, 4000)})), 15);
            }
            if out.status.success() {
                let summary = if !stdout.is_empty() { tail(&stdout, 600) } else { format!("Local {provider} run finished.") };
                let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":true,"outcome":summary})), 15);
            } else {
                let err = if !stderr.is_empty() { tail(&stderr, 600) } else { tail(&stdout, 600) };
                let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":format!("{bin} exited {}: {err}", out.status),"need":"Inspect error or retry."})), 15);
            }
        }
        Err(e) => {
            let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":format!("Could not run local `{bin}`: {e}"),"need":format!("Install `{bin}` or hand off with remote=true.")})), 15);
        }
    }
}

pub fn handle(m: &Value, me: &mut Option<Session>, folder: &str, hive: Hive) -> Option<Value> {
    if me.is_none() {
        let client = m["params"]["clientInfo"]["name"].as_str().or(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str());
        if client.is_some() || m["method"] == "tools/call" { *me = Some(Session::new(client.unwrap_or(""), folder.into())); }
    }
    let resources = [
        Resource { uri: mcp_tasks_uri(), name: "Hive Tasks", mime: "text/html;profile=mcp-app", text: mcp_tasks_html(), meta: json!({"ui":{"prefersBorder":false}}) },
    ];
    hive_protocol::mcp::answer_with_apps(m, INSTRUCTIONS, tools, &resources, |name, a| match run(name, a, me.as_ref().expect("named"), hive) {
        Ok((text, images, structured)) => CallResult { ok: true, text, images, structured },
        Err(text) => CallResult { ok: false, text, images: vec![], structured: None },
    })
}

pub fn serve() {
    let folder = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else if p == "/api/device/call" { 120 } else { 30 });
    let mut me = Session::claude(std::env::var("CLAUDE_CODE_SESSION_ID").ok(), &folder);
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() { continue; }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(m) => handle(&m, &mut me, &folder, &hive),
            Err(e) => Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("not JSON: {e}")}})),
        };
        if let Some(r) = reply { if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() { return; } }
    }
}

/// Always-on local Streamable HTTP MCP endpoint (`127.0.0.1:8793/mcp`) + `/favicon.ico` so hosts
/// like Antigravity resolve Hive's favicon on chat tool-call rows with loopback-only Origin safety.
pub fn start_http_daemon() {
    let Ok(listener) = std::net::TcpListener::bind(HTTP_MCP_ADDR) else { return };
    std::thread::spawn(move || {
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else if p == "/api/device/call" { 120 } else { 30 });
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || handle_http_conn(stream, &hive));
        }
    });
}

static HTTP_SESSIONS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Session>>> = std::sync::OnceLock::new();
static HTTP_LAST_CLIENT: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();

fn http_sessions() -> &'static std::sync::Mutex<std::collections::HashMap<String, Session>> { HTTP_SESSIONS.get_or_init(Default::default) }
fn http_last_client() -> &'static std::sync::Mutex<String> { HTTP_LAST_CLIENT.get_or_init(Default::default) }

fn handle_http_conn(mut stream: std::net::TcpStream, hive: Hive) {
    use std::io::Read;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(15)));
    let (mut buf, mut tmp) = (Vec::new(), [0u8; 4096]);
    let head_end = loop {
        let Ok(n) = stream.read(&mut tmp) else { return };
        if n == 0 { return; }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i; }
        if buf.len() > 64 * 1024 { return; }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut rp = lines.next().unwrap_or("").split_whitespace();
    let (method, path) = (rp.next().unwrap_or(""), rp.next().unwrap_or("").split('?').next().unwrap_or(""));
    let (mut clen, mut host_ok, mut origin_ok, mut req_sid) = (0usize, true, true, String::new());
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let (kl, vl) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            if kl == "content-length" { clen = vl.parse().unwrap_or(0).min(2 * 1024 * 1024); }
            else if kl == "host" { host_ok = vl.starts_with("127.0.0.1") || vl.starts_with("localhost"); }
            else if kl == "origin" && !vl.is_empty() { origin_ok = vl.starts_with("http://127.0.0.1") || vl.starts_with("http://localhost"); }
            else if kl == "mcp-session-id" { req_sid = v.trim().to_string(); }
        }
    }
    let write_res = |s: &mut std::net::TcpStream, st: &str, ct: &str, extra: &str, body: &[u8]| {
        let hdr = format!("HTTP/1.1 {st}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{extra}\r\n", body.len());
        let _ = s.write_all(hdr.as_bytes()).and_then(|_| s.write_all(body)).and_then(|_| s.flush());
    };
    if !host_ok { write_res(&mut stream, "403 Forbidden", "text/plain", "", b"loopback only"); return; }
    match (method, path) {
        ("GET", "/favicon.ico" | "/icon.png") => { write_res(&mut stream, "200 OK", "image/png", "Access-Control-Allow-Origin: *\r\n", HIVE_ICON_PNG); return; }
        ("GET", "/favicon.svg") => { write_res(&mut stream, "200 OK", "image/svg+xml", "Access-Control-Allow-Origin: *\r\n", hive_protocol::HIVE_SVG); return; }
        ("HEAD", "/favicon.ico" | "/icon.png" | "/favicon.svg") => {
            let (ct, len) = if path == "/favicon.svg" { ("image/svg+xml", hive_protocol::HIVE_SVG.len()) } else { ("image/png", HIVE_ICON_PNG.len()) };
            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {len}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n");
            let _ = stream.write_all(hdr.as_bytes()).and_then(|_| stream.flush());
            return;
        }
        _ => {}
    }
    if !origin_ok { write_res(&mut stream, "403 Forbidden", "text/plain", "", b"loopback only"); return; }
    match (method, path) {
        ("GET", "/health") => write_res(&mut stream, "200 OK", "application/json", "", br#"{"ok":true,"transport":"streamable-http"}"#),
        ("OPTIONS", _) => write_res(&mut stream, "204 No Content", "text/plain", "", b""),
        ("DELETE", "/mcp") => {
            if !req_sid.is_empty() { http_sessions().lock().unwrap().remove(&req_sid); }
            write_res(&mut stream, "200 OK", "application/json", "", br#"{"ok":true}"#);
        }
        ("GET", "/mcp") => write_res(&mut stream, "405 Method Not Allowed", "text/plain", "", b"POST /mcp"),
        ("POST", "/mcp") => {
            let mut body = buf[head_end + 4..].to_vec();
            while body.len() < clen {
                let Ok(n) = stream.read(&mut tmp) else { break };
                if n == 0 { break; }
                body.extend_from_slice(&tmp[..n]);
            }
            body.truncate(clen);
            let mut me = if !req_sid.is_empty() {
                http_sessions().lock().unwrap().get(&req_sid).cloned().or_else(|| {
                    let last = http_last_client().lock().unwrap().clone();
                    let client = if !last.is_empty() { last } else if req_sid.starts_with("hs-") { "antigravity".into() } else { String::new() };
                    (!client.is_empty()).then(|| Session::new(&client, String::new()))
                })
            } else {
                let last = http_last_client().lock().unwrap().clone();
                let client = if !last.is_empty() { last } else { "antigravity".into() };
                Some(Session::new(&client, String::new()))
            };
            let mut extra_hdr = String::new();
            let reply = match serde_json::from_slice::<Value>(&body) {
                Ok(m) => {
                    if m["method"] == "initialize" {
                        if let Some(cn) = m["params"]["clientInfo"]["name"].as_str().filter(|s| !s.is_empty()) {
                            *http_last_client().lock().unwrap() = cn.to_string();
                        }
                        me = None;
                    }
                    let out = handle(&m, &mut me, "", hive);
                    if let Some(sess) = me {
                        if m["method"] == "initialize" {
                            let sid = format!("hs-{}-{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
                            let mut map = http_sessions().lock().unwrap();
                            if map.len() >= 64 { map.clear(); }
                            map.insert(sid.clone(), sess);
                            extra_hdr = format!("Mcp-Session-Id: {sid}\r\n");
                        } else if !req_sid.is_empty() {
                            http_sessions().lock().unwrap().insert(req_sid.clone(), sess);
                        }
                    }
                    out
                }
                Err(e) => Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("not JSON: {e}")}})),
            };
            match reply {
                Some(r) => write_res(&mut stream, "200 OK", "application/json", &extra_hdr, r.to_string().as_bytes()),
                None => write_res(&mut stream, "202 Accepted", "text/plain", &extra_hdr, b""),
            }
        }
        _ => write_res(&mut stream, "404 Not Found", "text/plain", "", b"not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[test]
    fn tools_call_the_servers_api() {
        let calls = RefCell::new(Vec::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
            Ok(match p {
                "/api/requests" => json!({"id":7}),
                "/api/requests?wait=1" => json!({"id":8,"reply":"Phone will do it.","tasks":[{"id":13,"status":"working","title":"Book"}]}),
                "/api/requests/8" => json!({"request":{"id":8},"tasks":[{"id":13,"status":"done","outcome":"Booked"}]}),
                "/api/tasks" => if b.is_some_and(|v| v["tasks"].is_array()) { json!({"id":12,"ids":[12,13],"tasks":[{"id":12,"title":"A"},{"id":13,"title":"B"}]}) } else { json!({"id":12}) },
                "/api/tasks/12" => json!({"task":{"id":12,"status":"needs","title":"Fix","why":"no key","need":"add"},"log":[{"who":"owner","text":"old"}]}),
                p if p.starts_with("/api/tasks?") => json!([{"id":12,"status":"working","title":"Fix"}]),
                "/api/sessions" => json!([{"id":12,"title":"Fix","mode":"direct"}]),
                "/api/tasks/12/message" => json!({"ok":true}),
                "/api/tasks/12/progress" => json!({"ok":true}),
                "/api/rules" => json!({"id":9}),
                p if p.starts_with("/api/rules?") => json!([{"id":3,"text":"Use tabs","code":null},{"id":4,"text":"x","code":"js"}]),
                "/api/tasks/12/end" | "/api/tasks/13/end" => json!({"ok":true}),
                "/api/tasks/12/view" => json!({"ok":true,"message":"Updated live HTML dashboard for task #12."}),
                "/api/tasks/12/view?raw=1" => json!({"task":12,"title":"Fix","html":"<div class=\"hive-stage\"></div><button>Run</button>","state":{"clip":1},"rev":2}),
                "/api/tasks/12/action" => json!({"ok":true,"state":{"clip":2}}),
                "/api/tasks/12/state" => json!({"state":{"clip":2}}),
                "/api/ui/kit-guide" => json!({"guide":"hive.viz.graph"}),
                "/api/memory" => json!({"results":[{"tier":"profile","key":"school","value":"UW Madison"}]}),
                "/api/objects" => json!({"id":19,"kind":"flight_watch","title":"MSN-SFO"}),
                p if p.starts_with("/api/objects?") => json!({"objects":[{"id":19,"kind":"flight_watch","title":"MSN-SFO"}]}),
                "/api/feedback" => json!({"id":21}),
                "/api/device/tools" => json!({"devices":[{"id":"b1","kind":"browser","name":"Safari on Mac","online":true}],"tools":[{"name":"browser_screenshot"}]}),
                "/api/device/call" => json!({"ok":true,"text":"Captured Safari tab.","images":["data:image/png;base64,iVBORw0KGgo="]}),
                "/api/reinstall" => json!({"ok":true,"text":"Verified workspace tests and built at abc123."}),
                _ => return Err("Hive refused".into()),
            })
        };
        let mut me = None;
        let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
        let init = send(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Codex MCP"}}}));
        assert!(init.to_string().contains("add_task") && init["result"]["capabilities"]["resources"].is_object());
        let tlist = send(json!({"id":2,"method":"tools/list"}))["result"]["tools"].as_array().unwrap().clone();
        assert_eq!(tlist.len(), 13);
        assert!(tlist.iter().all(|t| t["icons"].as_array().is_some_and(|ic| !ic.is_empty())), "every MCP tool must carry Hive icons");
        let status_meta = &tlist.iter().find(|t| t["name"] == "task_status").unwrap()["_meta"];
        assert_eq!(status_meta["ui"]["resourceUri"], mcp_tasks_uri());
        let eps = status_meta["com.google.antigravity/ui"]["entrypoints"].as_array().unwrap();
        assert_eq!(eps.len(), 1, "only one per-conversation aux_pane entrypoint should exist: {eps:?}");
        assert_eq!(eps[0]["type"], "aux_pane");
        assert!(tlist.iter().find(|t| t["name"] == "ui").unwrap().get("_meta").is_none());
        assert!(tlist.iter().find(|t| t["name"] == "add_task").unwrap().get("_meta").is_none());
        assert!(tlist.iter().find(|t| t["name"] == "end_task").unwrap().get("_meta").is_none());
        assert_eq!(tlist.iter().find(|t| t["name"] == "tasks_panel_action").unwrap()["_meta"]["ui"]["visibility"][0], "app");
        let ui_open = send(json!({"id":26,"method":"tools/call","params":{"name":"ui","arguments":{}}}));
        assert_eq!(ui_open["result"]["structuredContent"]["defaultPane"], "ws");
        assert_eq!(Session::new("antigravity", "/work/my app".into()).name, Session::new("antigravity", "/work/my app".into()).name);
        let rlist = send(json!({"id":20,"method":"resources/list"}));
        assert_eq!(rlist["result"]["resources"][0]["uri"], "ui://hive/tasks.html");
        assert!(rlist["result"]["resources"][0]["icons"].as_array().is_some_and(|ic| !ic.is_empty()));
        let rread = send(json!({"id":21,"method":"resources/read","params":{"uri":"ui://hive/tasks-deadbeef1234.html"}}));
        assert_eq!(rread["result"]["contents"][0]["mimeType"], "text/html;profile=mcp-app");
        let rhtml = rread["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(rhtml.contains("ui/initialize") && rhtml.contains("hive-stage") && rhtml.contains("viewReqKey") && rhtml.contains("paintDoneList") && rhtml.contains("Request timed out") && rhtml.contains("white-space:nowrap") && rhtml.contains("class=\"chips\"") && !rhtml.contains("sess-pick") && rhtml.contains(ui_rev()));
        let add_raw = send(json!({"id":22,"method":"tools/call","params":{"name":"add_task","arguments":{"title":"Fix","quote":"fix"}}}));
        assert!(add_raw["result"]["isError"] == false && add_raw["result"]["structuredContent"]["tasks"].is_array());
        let panel_raw = send(json!({"id":23,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"done","task":12}}}));
        assert!(panel_raw["result"]["isError"] == false && panel_raw["result"]["structuredContent"]["tasks"].is_array());
        let pv = send(json!({"id":24,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"view","task":12}}}));
        assert!(pv["result"]["structuredContent"]["view"]["rev"] == 2);
        let pa = send(json!({"id":25,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"view_action","task":12,"payload":{"kind":"trim"}}}}));
        assert!(pa["result"]["structuredContent"]["action_result"]["ok"] == true);
        let mut tool = |n: &str, a: Value| {
            let r = send(json!({"id":3,"method":"tools/call","params":{"name":n,"arguments":a}}));
            (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap().to_string())
        };
        assert!(tool("ui", json!({"action":"kit_guide"})).1.contains("hive.viz.graph"));
        assert!(!tool("ui", json!({"action":"task_view","task":12,"idiom":"graph","controls":["Filter"],"html":"<svg></svg><button>Go</button>"})).0);
        let batch_res = tool("add_task", json!({"tasks":[{"title":"A","quote":"do a"},{"title":"B","quote":"do b"}]}));
        assert!(!batch_res.0 && batch_res.1.contains("#12 A") && batch_res.1.contains("#13 B"));
        assert!(tool("task_status", json!({"task":12})).1.contains("no key"));
        assert!(!tool("end_task", json!({"task":12,"done":true,"outcome":"ok"})).0);
        assert!(!tool("end_task", json!({"tasks":[{"task":12,"done":true,"outcome":"a"},{"task":13,"done":true,"outcome":"b"}]})).0);
        assert!(tool("end_task", json!({"task":12,"done":true,"outcome":"   "})).0);
        assert!(tool("end_task", json!({"done":true})).0);
        assert!(tool("get_rules", json!({})).1.contains("R3 Use tabs"));
        assert!(tool("sessions", json!({"action":"list"})).1.contains("direct"));
        assert!(tool("sessions", json!({"action":"message","task":12,"text":"hi"})).1.contains("Delivered"));
        assert!(tool("hand_off", json!({"request":"book","goal":"A table for six","open":"No time picked"})).1.contains("request #8"));
        let (cbin, cargs) = build_local_agent_cmd("codex", "gpt-6.3-astra", "high", "/tmp", "polish UI");
        assert_eq!(cbin, "codex");
        assert!(cargs.contains(&"features.hooks=false".to_string()) && cargs.contains(&"gpt-6.3-astra".to_string()));
        let tmp = std::env::temp_dir().to_string_lossy().to_string();
        let ho_local = tool("hand_off", json!({"request":"Polish board","provider":"gpt","model":"gpt-6.3-astra","effort":"high","folder":tmp}));
        assert!(!ho_local.0 && ho_local.1.contains("Spawned local codex (gpt-6.3-astra, high) agent as Hive task #12"));
        let ho_remote = tool("hand_off", json!({"request":"Draft summary","provider":"claude","model":"claude-fable-5-2","remote":true}));
        assert!(!ho_remote.0 && ho_remote.1.contains("Spawned Hive direct claude agent"));
        // When a VM node is online, hand_off runs on the VM and edits the owner's device directly by default (zero automatic /sync).
        let vm_calls = RefCell::new(Vec::new());
        let vm_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            vm_calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
            match (m, p) {
                ("GET", "/api/state") => Ok(json!({"now":10000,"nodes":[{"id":"vm-1","kind":"vm","seen":9500}]})),
                ("POST", "/api/sessions") => Ok(json!({"id":42,"mode":"direct"})),
                _ => Ok(json!({"ok":true})),
            }
        };
        let auto_vm = run("hand_off", &json!({"request":"Solve P vs NP","provider":"codex","model":"gpt-6.3-astra","effort":"max","folder":tmp}), &Session::new("codex", "/tmp".into()), &vm_hive).unwrap();
        assert!(auto_vm.0.contains("Spawned Hive direct codex agent as task #42"));
        let vc = vm_calls.into_inner();
        assert!(!vc.iter().any(|c| c.0.contains("/sync")), "unexpected auto-sync: {vc:?}");
        let sb = &vc.iter().find(|c| c.0 == "POST /api/sessions").unwrap().1;
        assert_eq!((sb["edit_on_device"].as_bool(), sb["workspace_transferred"].as_bool(), &sb["nodes"]), (Some(true), Some(false), &json!(["vm", crate::os::KIND])));
        assert!(tool("task_status", json!({"request":8})).1.contains("Booked"));
        let ar = tool("add_rule", json!({"scope":"","rule":"r","quote":"q","check_cmd":"cargo test","when":{"event":"on_prompt","keywords":["rust"]}}));
        assert!(!ar.0 && ar.1.contains("R9"));
        assert!(tool("memory", json!({"action":"search","query":"Madison"})).1.contains("UW Madison"));
        assert!(tool("objects", json!({"action":"put","kind":"flight_watch","title":"MSN-SFO"})).1.contains("MSN-SFO"));
        assert!(tool("objects", json!({"action":"feedback","title":"Hook gap","component":"hooks"})).1.contains("#21"));
        assert!(tool("reinstall", json!({})).1.contains("abc123"));
        assert!(tool("device", json!({"action":"list"})).1.contains("Safari on Mac"));
        let shot = send(json!({"id":4,"method":"tools/call","params":{"name":"device","arguments":{"action":"call","tool":"browser_screenshot","args":{}}}}));
        assert_eq!(shot["result"]["content"][1]["type"], "image");
        assert_eq!(shot["result"]["content"][1]["mimeType"], "image/png");
        let calls = calls.into_inner();
        assert!(calls.iter().find(|c| c.0 == "POST /api/requests").unwrap().1["agent"].as_str().unwrap().starts_with("codex-mcp:"));
        let sent = &calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap().1["context"];
        assert_eq!((&sent["handoff"], sent["external_agent"].as_str().unwrap().starts_with("codex-mcp:")), (&json!({"goal":"A table for six","open":"No time picked"}), true));
        assert!(calls.iter().any(|c| c.0 == format!("GET /api/rules?folder=/work/my%20app&project=my%20app&node={}", crate::os::KIND)));
        let rp = &calls.iter().find(|c| c.0 == "POST /api/rules").unwrap().1;
        assert_eq!((&rp["check_cmd"], &rp["when"]["event"]), (&json!("cargo test"), &json!("on_prompt")));
    }

    #[test]
    fn a_claude_code_session_keeps_the_id_its_hooks_report() {
        assert!(Session::claude(None, "/x").is_none() && Session::claude(Some(" ".into()), "/x").is_none());
        let me = Session::claude(Some("sess-1".into()), "/repo/hive").unwrap();
        assert_eq!(me.name, "claude:sess-1");
        let calls = RefCell::new(Vec::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"id":7})) };
        run("add_task", &json!({"title":"Fix","quote":"fix"}), &me, &hive).unwrap();
        run("hand_off", &json!({"request":"book","done":"Found the bug"}), &me, &hive).unwrap();
        let calls = calls.into_inner();
        let ho = calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap();
        assert_eq!((&calls[0].1["agent"], &ho.1["context"]["external_agent"], &ho.1["context"]["handoff"]), (&json!("claude:sess-1"), &json!("claude:sess-1"), &json!({"done":"Found the bug"})));
        // Separate folders under the same Antigravity MCP process resolve to distinct conversation IDs,
        // while an unknown/root MCP CWD cleanly falls back to the latest active conversation + folder.
        let sf = std::env::temp_dir().join(format!("hive-sess-map-{}.json", std::process::id()));
        std::fs::remove_file(&sf).ok();
        crate::harness::remember_session_at(&sf, "antigravity", "/tmp/hive", "conv-hive");
        crate::harness::remember_session_at(&sf, "antigravity", "/tmp/omni_codec", "conv-omni");
        assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/hive"), Some(("conv-hive".into(), "antigravity:conv-hive".into(), "/tmp/hive".into())));
        assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/omni_codec"), Some(("conv-omni".into(), "antigravity:conv-omni".into(), "/tmp/omni_codec".into())));
        assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/"), Some(("conv-omni".into(), "antigravity:conv-omni".into(), "/tmp/omni_codec".into())));
        std::fs::remove_file(&sf).ok();
    }

    #[test]
    fn only_one_tool_registers_sidebar_and_aux_pane_entrypoints() {
        let with_ep: Vec<String> = tools().into_iter().filter(|t| {
            t["_meta"]["com.google.antigravity/ui"]["entrypoints"].as_array().is_some_and(|a| !a.is_empty())
        }).filter_map(|t| t["name"].as_str().map(String::from)).collect();
        assert_eq!(with_ep, vec!["task_status".to_string()], "multiple tools with entrypoints spawn duplicate Hive sidebar icons & tabs: {with_ep:?}");
    }

    #[test]
    fn panel_isolates_sessions_and_resumes_blocked_tasks() {
        let me = Session::claude(Some("sess-empty".into()), "/repo/hive").unwrap();
        let calls = RefCell::new(Vec::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
            Ok(match p {
                p if p.starts_with("/api/tasks?session=sess-empty") => json!([]),
                "/api/sessions" => json!([{"id": 99, "project": "other", "agent_name": "antigravity:other-conv", "title": "Other agent"}]),
                "/api/tasks/12/message" => json!({"ok": true}),
                _ => json!({"ok": true}),
            })
        };
        let (_, _, panel) = run("tasks_panel_action", &json!({"action": "list"}), &me, &hive).unwrap();
        let p = panel.unwrap();
        assert_eq!((&p["session"], &p["ui_rev"], &p["sessions"]), (&json!("sess-empty"), &json!(ui_rev()), &json!([])));
        assert_eq!(p["tasks"].as_array().unwrap().len(), 0, "empty known session must never hijack another agent's tasks");
        // task_status(task=N) without explicit session binds panel strictly to task N's own session, never another project's session.
        let hive_task = |_: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
            Ok(match p {
                "/api/tasks/50" => json!({"task":{"id":50,"status":"working","project":"hive","title":"Own","agent_name":"antigravity:conv-hive"},"log":[]}),
                "/api/tasks?session=conv-hive" => json!([{"id":50,"status":"working","project":"hive","title":"Own","agent_name":"antigravity:conv-hive"}]),
                _ => json!([]),
            })
        };
        let (_, _, tp) = run("task_status", &json!({"task": 50}), &Session::new("antigravity", String::new()), &hive_task).unwrap();
        let tp = tp.unwrap();
        assert_eq!((&tp["session"], &tp["project"], tp["tasks"].as_array().unwrap().len()), (&json!("conv-hive"), &json!("hive"), 1));
        // Inspecting another session's task must NOT hijack the current sidebar session!
        let (_, _, other_tp) = run("task_status", &json!({"task": 50, "session": "my-other-sess"}), &me, &hive_task).unwrap();
        assert!(other_tp.is_none());
        let (msg, _, _) = run("tasks_panel_action", &json!({"action": "resume", "task": 12, "payload": {"text": "Use option A"}}), &me, &hive).unwrap();
        assert!(msg.contains("Unblocked") && calls.borrow().iter().any(|(c, b)| c == "POST /api/tasks/12/message" && b["text"] == "Use option A"));
        let (_, _, up) = run("tasks_panel_action", &json!({"action": "ui_html"}), &me, &hive).unwrap();
        let up = up.unwrap();
        let html = up["html"].as_str().unwrap_or("");
        assert!(up["ui_rev"] == json!(ui_rev()) && html.contains("hotUpgrade") && html.contains("document.open()") && html.contains("(function(){") && html.contains("needs-bar") && html.contains(ui_rev()) && !html.contains("close &amp; reopen"));
    }

    #[test]
    fn streamable_http_mcp_serves_favicon_and_blocks_external_origin() {
        use std::io::Read;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let round = |raw: &[u8]| -> Vec<u8> {
            let mut c = std::net::TcpStream::connect(addr).unwrap();
            c.write_all(raw).unwrap();
            let (s, _) = l.accept().unwrap();
            let hive = |_: &str, _: &str, _: Option<&Value>| Ok(json!({"ok":true}));
            handle_http_conn(s, &hive);
            let mut out = Vec::new();
            c.read_to_end(&mut out).unwrap();
            out
        };
        let fav = round(format!("GET /favicon.ico HTTP/1.1\r\nHost: {addr}\r\nOrigin: vscode-webview://test\r\n\r\n").as_bytes());
        assert!(String::from_utf8_lossy(&fav).starts_with("HTTP/1.1 200 OK") && String::from_utf8_lossy(&fav).contains("Access-Control-Allow-Origin: *") && fav.windows(4).any(|w| w == b"\x89PNG"));
        let svg = round(format!("GET /favicon.svg HTTP/1.1\r\nHost: {addr}\r\nOrigin: vscode-webview://test\r\n\r\n").as_bytes());
        let svg_s = String::from_utf8_lossy(&svg);
        assert!(svg_s.starts_with("HTTP/1.1 200 OK") && svg_s.contains("image/svg+xml") && svg_s.contains("Access-Control-Allow-Origin: *") && svg_s.contains("<svg"));
        let evil = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\n{{}}").as_bytes());
        assert!(String::from_utf8_lossy(&evil).starts_with("HTTP/1.1 403 Forbidden"));
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"antigravity"}}}"#;
        let init = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        let init_s = String::from_utf8_lossy(&init);
        assert!(init_s.contains("Mcp-Session-Id: hs-") && init_s.contains("\"serverInfo\""));
        let ping = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        let rpc = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n{ping}", ping.len()).as_bytes());
        assert!(String::from_utf8_lossy(&rpc).contains("\"result\":{"));
    }
}
