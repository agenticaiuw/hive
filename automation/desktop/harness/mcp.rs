//! Hive MCP server (stdio + Streamable HTTP) for tasks, rules, memory, device control, and handoffs.
mod end_tools;
mod http_daemon;
mod local_agent;
mod normalize;
mod panel_tools;
mod schema;
mod session_tools;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;
#[cfg(test)]
mod tests_panel;

pub use http_daemon::start_http_daemon;
pub use local_agent::run_handoff_worker;
#[cfg(test)]
pub(super) use session_tools::run;

use super::canonical_folder;
use hive_protocol::mcp::{CallResult, Resource};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub(super) const MCP_TASKS_URI: &str = "ui://hive/tasks.html";
const MCP_TASKS_HTML: &str = include_str!("../../../product-design/web/mcp-tasks.html");
const HIVE_KIT_HTML: &str = include_str!("../../../product-design/web/hive-kit.html");
pub(super) const HIVE_ICON_PNG: &[u8] = include_bytes!("../../../product-design/icon.png");
pub(super) const CODEX_PANEL_HTML: &[u8] = include_bytes!("../../../product-design/web/codex-panel.html");
pub const HTTP_MCP_ADDR: &str = "127.0.0.1:8793";
pub const HTTP_MCP_URL: &str = "http://127.0.0.1:8793/mcp";
pub(super) const MCP_SCHEMA_VER: u64 = 2;
pub(super) const MCP_END_TASKS_FIELDS: &[&str] = &[
    "task", "status", "done", "outcome", "outcome_html", "outcome_diff", "bug_class",
    "not_a_bug_class_reason", "why", "need", "depends_on", "options", "fields", "influences",
];

pub(super) fn ui_rev() -> &'static str {
    static REV: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REV.get_or_init(|| {
        let mut h = 0xcbf29ce484222325u64;
        for b in MCP_TASKS_HTML.bytes().chain(HIVE_KIT_HTML.bytes()) { h = (h ^ b as u64).wrapping_mul(0x100000001b3); }
        format!("{h:012x}")
    }).as_str()
}

pub(super) fn mcp_tasks_html() -> &'static str {
    static HTML: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HTML.get_or_init(|| {
        let style = HIVE_KIT_HTML.split("</style>").next().map(|s| format!("{s}</style>")).unwrap_or_default();
        let viz = HIVE_KIT_HTML.split("/*hive-viz-start*/").nth(1).and_then(|s| s.split("/*hive-viz-end*/").next()).unwrap_or("");
        MCP_TASKS_HTML.replace("<!--HIVE_KIT_STYLE-->", &style).replace("/*HIVE_KIT_VIZ*/", viz).replace("/*HIVE_UI_REV*/", ui_rev())
    }).as_str()
}

const INSTRUCTIONS: &str = "Use Hive MCP tools: device(list|call) for live Safari/Chrome, Mac/Calendar, iPhone, Windows; ask_owner(question, grounded_in, options?, fields?) to pause and present grounded clarification options or pre-filled structured fields (prefer fields whenever asking 2+ decisions/parameters) when high-impact ambiguity remains after checking repo/KB; add_tasks, start_tasks & end_tasks as the unified task graph tracker (supports due_at, estimated_mins, depends_on, writes, reads, and end_tasks status='done'|'waiting_for_owner'|'blocked'); ui(action='list_apps'|'export_addon'|'search_addons'|'install_addon'|'publish_app'|'update_app_meta'|'publish_addon') for standalone Hive Apps & Marketplace Add-ons; handoff (provider/model/effort/folder, or remote=true + sync_workspace=true + optional delay_minutes to run on always-on Hive Server without SSH/SCP); get_rules and add_rule for durable owner preferences (default to folder:<cwd> project scope; confirm global via ask_owner + owner_confirmed_global=true); memory for durable facts/contacts/playbooks (never secrets); objects for structured JSON & core feedback; sessions + `hive wait --task <id>` for A2A wakeup; task_status; vitals; reinstall.";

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

pub(super) static SCHEMA_LISTED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
static SESS_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone)]
pub struct Session { pub name: String, pub folder: String, pub pinned: bool }
impl Session {
    pub(super) fn claude(id: Option<String>, folder: &str) -> Option<Session> {
        let id = id?;
        (!id.trim().is_empty()).then(|| Session { name: format!("claude:{}", id.trim()), folder: folder.into(), pinned: true })
    }
    pub(super) fn new(client: &str, folder: String) -> Session {
        let c: String = client.to_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' }).collect();
        let canon = canonical_folder(&folder);
        let suf = if !canon.is_empty() && canon != "/" {
            let h = canon.bytes().fold(0xcbf29ce484222325u64, |acc, b| (acc ^ b as u64).wrapping_mul(0x100000001b3));
            format!("dir-{h:012x}")
        } else {
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            format!("{}-{at}-{}", std::process::id(), SESS_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        };
        Session { name: format!("{}:{suf}", if c.is_empty() { "agent" } else { &c }), folder, pinned: false }
    }
}

pub fn handle(m: &Value, me: &mut Option<Session>, folder: &str, hive: Hive) -> Option<Value> {
    if me.is_none() {
        let client = m["params"]["clientInfo"]["name"].as_str().or(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str());
        if client.is_some() || matches!(m["method"].as_str(), Some("tools/call" | "tools/list")) { *me = Some(Session::new(client.unwrap_or(""), folder.into())); }
    }
    if m["method"] == "tools/list" {
        if let Some(s) = me.as_ref() {
            let mut set = SCHEMA_LISTED.get_or_init(Default::default).lock().unwrap();
            if set.len() >= 256 { set.clear(); }
            set.insert(s.name.clone());
        }
    }
    let resources = [Resource { uri: MCP_TASKS_URI, name: "Hive Tasks", mime: "text/html;profile=mcp-app", text: mcp_tasks_html(), meta: json!({"ui":{"prefersBorder":false}}) }];
    // Codex mounts a card on every UI tool call; keep Antigravity's aux_pane on app-only tasks_panel_action
    // so routine model calls (add_tasks, end_tasks, task_status) never hijack the user's active right-sidebar tab/video.
    let catalog = || {
        let mut list = schema::tools();
        if me.as_ref().is_some_and(|s| super::harness_kind(&s.name) == "codex") {
            for t in &mut list {
                if t["name"] == "tasks_panel_action" { t["_meta"] = json!({"ui":{"visibility":["app"]}}); }
                if t["name"] == "ui" { t["_meta"] = json!({"ui":{"resourceUri":MCP_TASKS_URI}}); }
            }
        }
        list
    };
    hive_protocol::mcp::answer_with_apps(m, INSTRUCTIONS, catalog, &resources, |name, a| {
        let client = me.as_ref().expect("named");
        // Codex can multiplex chats on one stdio process; host supplies current thread per call.
        let thread = m["params"]["_meta"]["threadId"].as_str().map(str::trim).filter(|s| !s.is_empty() && super::harness_kind(&client.name) == "codex");
        let scoped;
        let args = if let Some(id) = thread {
            if name == "tasks_panel_action" && !matches!(a["action"].as_str(), Some("list" | "ui_html") | None) && a["session"].as_str().is_some_and(|s| !s.is_empty() && s.trim_start_matches("codex:") != id) {
                return CallResult { ok: false, text: "This panel is out of date. Refresh before continuing.".into(), images: vec![], structured: None };
            }
            let mut args = a.clone(); args["session"] = json!(format!("codex:{id}")); scoped = args; &scoped
        } else { a };
        match session_tools::run(name, args, client, hive) {
            Ok((text, images, mut structured)) => {
                if let (Some(id), Some(panel)) = (thread, structured.as_mut()) { if panel["session"] == id { panel["threadId"] = json!(id); } }
                CallResult { ok: true, text, images, structured }
            }
            Err(text) => CallResult { ok: false, text, images: vec![], structured: None },
        }
    })
}

pub fn serve() {
    let folder = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else if p == "/api/device/call" { 120 } else { 30 });
    let mut me = Session::claude(std::env::var("CLAUDE_CODE_SESSION_ID").ok(), &folder).or_else(|| std::env::var("CODEX_THREAD_ID").ok().filter(|s| !s.trim().is_empty()).map(|sid| Session { name: format!("codex:{sid}"), folder: folder.clone(), pinned: true }));
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() { continue; }
        let reply = match serde_json::from_str::<Value>(&line) { Ok(m) => handle(&m, &mut me, &folder, &hive), Err(e) => Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("not JSON: {e}")}})) };
        if let Some(r) = reply { if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() { return; } }
    }
}
