use super::{canonical_folder, hook_state, preferences, infer_project, urlencode, DONE_INVARIANT};
use hive_protocol::{mcp::{CallResult, Resource}, n, s, tool, tool_with_meta};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const MCP_TASKS_URI: &str = "ui://hive/tasks.html";
const MCP_TASKS_HTML: &str = include_str!("../../../product-design/web/mcp-tasks.html");
const HIVE_KIT_HTML: &str = include_str!("../../../product-design/web/hive-kit.html");
const HIVE_ICON_PNG: &[u8] = include_bytes!("../../../product-design/icon.png");
pub const HTTP_MCP_ADDR: &str = "127.0.0.1:8793";
pub const HTTP_MCP_URL: &str = "http://127.0.0.1:8793/mcp";
const MCP_SCHEMA_VER: u64 = 2;
const MCP_END_TASKS_FIELDS: &[&str] = &["task","status","done","outcome","outcome_html","outcome_diff","bug_class","not_a_bug_class_reason","why","need","depends_on","options","fields","influences"];

fn ui_rev() -> &'static str {
    static REV: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REV.get_or_init(|| {
        let mut h = 0xcbf29ce484222325u64;
        for b in MCP_TASKS_HTML.bytes().chain(HIVE_KIT_HTML.bytes()) { h = (h ^ b as u64).wrapping_mul(0x100000001b3); }
        format!("{h:012x}")
    }).as_str()
}

fn mcp_tasks_html() -> &'static str {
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

pub(super) fn tools() -> Vec<Value> {
    let panel_meta = json!({
        "ui": { "resourceUri": MCP_TASKS_URI, "visibility": ["app"] },
        "com.google.antigravity/ui": { "entrypoints": [{ "type": "aux_pane", "title": "Hive Tasks" }] }
    });
    let preference = json!({"scope":s("Default to `folder:<cwd>` (project scope) or `project:`, `node:`, `site:`, `app:`. Use empty string ONLY for truly domain-independent principles (confirm with owner via ask_owner and pass owner_confirmed_global=true)."),"rule":s("Reusable principle, without project details for global rules"),"quote":s("Exact supporting words from the owner"),"owner_confirmed_global":{"type":"boolean","description":"Set true ONLY after owner explicitly confirms this rule applies across ALL projects"},"when":{"type":"object","description":"Optional event, path_glob, tool_glob, cmd_prefix, domain, category (ui|mac_control|comms|video), keywords. Set pin_workspace=true ONLY for universal principles."},"rationale":s("Optional why this rule exists"),"failure_mode":s("Optional failure mode prevented"),"tradeoff":s("Optional accepted tradeoff"),"synthesis_note":s("Required when reversing an active/recent rule on the same topic")});
    let mut rule = preference.clone();
    rule["session"] = s("Conversation id"); rule["folder"] = s("Optional workspace folder"); rule["replaces"] = n("Rule id to update"); rule["check_cmd"] = s("Optional check returning 0 when satisfied");
    rule["status"] = json!({"type":"string","enum":["active","proposed"],"description":"'active' (default) or 'proposed' to stage a non-blocking proposal in Settings -> Rules & Vault"});
    rule["path_glob"] = s("Optional file path glob narrowing this rule's deterministic check");
    rule["verifier_snippet"] = json!({"type":"object","description":"Optional declarative rules.json check object"});
    let clarify_fields = json!({"type":"array","description":"Optional structured multi-field review inputs — RECOMMENDED whenever asking 2+ decisions/parameters so the owner gets pre-filled interactive controls + 1-click Approve defaults instead of a bullet list: [{id, label, kind:'choice'|'text'|'toggle'|'confirm', options?:[{label, detail? (<=180 chars), recommended?}], default?, placeholder?, hint?, required?}]","items":{"type":"object","properties":{"id":s("Slug identifier (e.g. org_id, stage)"),"label":s("Short clear question/field label"),"kind":s("choice | text | toggle | confirm"),"options":{"type":"array","items":{"type":"object","properties":{"label":s("Option label"),"detail":s("Concise single-line detail (<=180 chars)"),"recommended":{"type":"boolean"}},"required":["label"]}},"default":s("Recommended pre-filled value"),"placeholder":s("Optional placeholder"),"hint":s("Optional short note"),"required":{"type":"boolean"}},"required":["id","label","kind"]}});
    let status_prop = json!({"type":"string","enum":["done","working","waiting_for_owner","blocked"],"description":"First-class task outcome status (preferred over done:bool): 'done' (completed), 'working' (publish a live non-closing answer/diagnosis immediately inside the In progress task card while work continues), 'waiting_for_owner' (needs owner decision/input), or 'blocked' (waiting on depends_on or external blocker). Backwards-compatible with done:bool."});
    let bug_class_prop = json!({"type":"object","description":"Structured reusable bug class when closing a code bug-fix task: {title, invariant, category, detection_pattern?, population_audit_cmd?, sibling_sweep?, prevention_guard, applies_globally?}"});
    let not_bc_prop = s("Concrete reason when closing a bug-fix task that truly has no generalizable bug class");
    let mut out = vec![
        tool("device", "Control the owner's live connected devices & apps directly from this session — browser tabs/pages (browser_tabs, browser_open, browser_read, browser_screenshot, browser_click, browser_type, browser_js, browser_devices), desktop apps & Calendar/Reminders (mac_input/windows_input action='list_apps'|'open'|'read'|'press'|'set_value'|'click'|'scroll'|'type'|'key' with any app discovered via list_apps, mac_screenshot, mac_apple, mac_shell, mac_take_over), phone (phone_*), and blind vault type_password. Call action='list' first to see online devices & exact tool schemas, then action='call' with tool and args. Screenshots are returned inline as images.", json!({"action":s("list|call"),"tool":s("Device tool name when action='call', e.g. browser_tabs, browser_screenshot, mac_input, mac_screenshot, mac_apple, phone_open_app"),"args":{"type":"object","description":"Tool arguments object when action='call'"},"task":{"type":"integer","description":"Optional Hive task id to attribute this device call and its browser tab/screenshot logs to"}}), &["action"]),
        tool("ask_owner", "Pause and present a grounded clarifying question with clickable `options` and/or structured `fields` to the owner when genuine high-impact ambiguity remains after checking repo/KB. Whenever asking 2+ structured decisions or parameters, prefer `fields` (pre-filled choice/text/toggle/confirm controls + 1-click Approve defaults) instead of an unstructured bullet list of questions. Never use ask_owner to hand manual web-dashboard/browser steps to the owner when `hive_hive:device` can execute them directly in Safari/Chrome, and never reference unseen drafts 'above'/'prior report' unless complete reviewable drafts are already saved in the task's `outcome` (use `end_tasks(status='waiting_for_owner', outcome=...)` to attach full drafts inline). Clears pending prompt and lets the turn stop cleanly.", json!({"question":s("Concise clarifying question or review heading"),"grounded_in":s("Concise repo/KB facts already checked"),"options":{"type":"array","minItems":1,"maxItems":4,"description":"1-4 concrete options [{label, detail? (<=180 chars, 1-2 lines), tradeoff?, recommended?}] (optional when `fields` are provided)","items":{"type":"object","properties":{"label":s("Concise option label"),"detail":s("Concise single-line detail (<=180 chars)"),"tradeoff":s("Optional key tradeoff"),"recommended":{"type":"boolean"},"preference_key":s("Optional durable KB preference key"),"preference_value":s("Optional durable KB preference value")},"required":["label"]}},"fields":clarify_fields.clone(),"task":n("Optional task id"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &["question", "grounded_in"]),
        tool("add_tasks", "Record one or more tasks and any new standing owner preferences together. Pass title, estimated_mins, and quote or tasks, plus the session and folder from the hook. Always register deferred work or future roadmap items via `add_tasks(..., depends_on=[...])` so they stay tracked in `waiting_on` instead of dead prose inside a done outcome. Use `ask_owner` or `end_tasks(status='waiting_for_owner', ...)` whenever owner input or approval is needed (never create human-owned tasks in `add_tasks`). BROAD dependencies & footprint serialization: link `depends_on` broadly for any shared file, UI component, schema/API contract, config/migration, build output, deployment, or prerequisite; ALWAYS pass accurate `writes` and `reads` footprints (paths, globs, or global compute/quota resource tags like `gpu:worker`, `quota:gemini`, `deploy:prod`, `resource:*`) so overlapping edits auto-serialize into `waiting_on` while disjoint tasks and read-only sharing run in parallel.", json!({"rules":{"type":"array","description":"New durable corrections from this prompt, even alongside a fix. Default to folder:<cwd> project scope; use scope=\"\" ONLY for truly universal cross-domain principles (ask if ambiguous). Send [] for one-offs, duplicates or no new preference. Never include secrets.","items":{"type":"object","properties":preference,"required":["scope","rule","quote"]}},"title":s("Task title (for single task)"),"quote":s("Owner's words (for single task)"),"due_at":{"description":"Optional deadline as unix ms or ISO-8601 string","oneOf":[{"type":"integer"},{"type":"string"}]},"estimated_mins":n("Required estimated duration in minutes (auto-calibrated from historical median if omitted)"),"writes":{"type":"array","description":"Files, folders, globs, UI components, or global resource tags (e.g. gpu:worker, quota:gemini, deploy:prod) this task modifies/locks (overlaps auto-wire depends_on into waiting_on)","items":{"type":"string"}},"reads":{"type":"array","description":"Files, interfaces, or resource tags this task reads/verifies (auto-serializes after overlapping writers; read-only sharing stays parallel)","items":{"type":"string"}},"replaces":n("Optional task id superseded by this new task"),"depends_on":{"type":"array","description":"Optional prerequisite task IDs (same-project or cross-project) that must finish before this task runs — link broadly for shared files/schemas/builds/deployments, avoid linking disjoint work","items":{"type":"integer"}},"tasks":{"type":"array","description":"Batch list of {title, estimated_mins, quote?, due_at?, writes?, reads?, replaces?, depends_on?} objects when a prompt contains multiple tasks","items":{"type":"object","properties":{"title":s("Task title"),"quote":s("Owner's words"),"due_at":{"oneOf":[{"type":"integer"},{"type":"string"}]},"estimated_mins":n("Required estimated duration in minutes (auto-calibrated from historical median if omitted)"),"writes":{"type":"array","items":{"type":"string"}},"reads":{"type":"array","items":{"type":"string"}},"replaces":n("Optional task id superseded by this task"),"depends_on":{"type":"array","items":{"type":"integer"}}},"required":["title","estimated_mins"]}},"request":n("Request id"),"folder":s("Workspace folder path (always pass from hook context)"),"project":s("Optional project slug"),"session":s("Conversation/session id (always pass from hook context to keep parallel sessions separate)")}), &["rules"]),
        tool("start_tasks", "Mark one or more ready Hive tasks as actively started (status='working', stamps started_at if unset, optional estimated_mins) and return elapsed/started timing info. Leave tasks with unmet `depends_on` or overlapping `writes`/`reads` in `waiting_on` until prerequisites finish.", json!({"task":n("Task id (single task)"),"estimated_mins":n("Optional estimated duration in minutes"),"tasks":{"type":"array","description":"Batch list of task IDs or {task, estimated_mins?} objects","items":{"oneOf":[{"type":"integer"},{"type":"object","properties":{"task":n("Task id"),"estimated_mins":n("Estimated minutes")},"required":["task"]}]}},"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[]),
        tool("handoff", "Hand work to another AI agent (set optional provider/model/effort/folder to spawn a live agent visible on Hive's Board; set standalone=true to spawn an independent top-level Hive Home agent instead of a nested child subagent; when a VM is connected, runs on the VM and edits the owner's local device directly by default unless sync_workspace=true explicitly transfers the workspace to the VM; optional run_at/delay_minutes/repeat_every_mins/approved_draft schedules write-only or recurring execution on the always-on server so it survives laptop sleep — never hunt for SSH/SCP) or omit provider to route through Hive's orchestrator.", json!({"request":s("What to do"),"session":s("Parent conversation ID from Hive hook context"),"title":s("Optional concise title for Hive's Board"),"provider":s("Optional target provider id (omit for server default)"),"model":s("Optional model id (omit for provider default)"),"effort":s("Optional reasoning effort supported by the provider"),"folder":s("Optional local workspace folder for direct execution or device editing"),"project":s("Optional project slug"),"estimated_mins":n("Optional estimated duration in minutes (auto-filled from historical median if omitted)"),"standalone":{"type":"boolean","description":"Set true to spawn an independent top-level Hive agent on Hive Home (parent_task=0) instead of a nested child subagent"},"remote":{"type":"boolean","description":"Run on your always-on Hive Server (default true when a VM is connected; edits the owner's device directly unless sync_workspace=true)"},"sync_workspace":{"type":"boolean","description":"When remote=true and folder is set, transfer the entire workspace onto the VM instead of editing the owner's device directly (default false)"},"delay_minutes":n("Optional delay in minutes before starting on the always-on Hive Server"),"run_at":s("Optional schedule time: ISO-8601 (e.g. 2026-12-17T09:00-06:00) or relative (+2h, +1d)"),"repeat_every_mins":n("Optional recurring interval in minutes"),"approved_draft":{"type":"boolean","description":"True when owner already reviewed & approved the exact draft/action upfront for write-only headless execution"},"task":n("Existing task id"),"goal":s("Goal"),"decisions":s("Decisions"),"done":s("Done"),"open":s("Open"),"context":s("Context (never raw transcripts)")}), &["request"]),
        tool("sessions", "Agent-to-agent bus: list live Hive sessions or send a message (wakes Hive workers, resumes idle Claude/Codex CLI sessions, and immediately wakes any agent running `hive wait --task <id>` in the background).", json!({"action":s("list|message"),"task":n("Session/task id"),"text":s("Message")}), &["action"]),
        tool("end_tasks", &format!("Finish, update live, or pause one or more Hive tasks using `status: 'done' | 'working' | 'waiting_for_owner' | 'blocked'` (backwards-compatible with `done: true|false`) — single {{task, status?, done?, outcome, outcome_html?, outcome_diff?, bug_class?, not_a_bug_class_reason?, depends_on?, options?, fields?, influences?}} or batch tasks:[...]. Pass `status='working'` with `outcome` (or `done=false, outcome=...` with no pause fields) to publish an immediate live answer/diagnosis inside an `In progress` task card while background work continues (keeps `status='working'`, never closes or pauses in `needs`). Put the COMPLETE rich deliverable directly and visibly in the task outcome — keep the full direct answer, root causes, key findings, live bugs caught, recommended fixes, next steps, and visuals visible in plain Markdown (NEVER hide explanations or fixes inside `<details>`; use `<details>` ONLY for raw command/test logs, stack traces, or huge file/SHA dumps, and omit `<details>` entirely otherwise), with links `[Label](hive://...)` and fresh task-specific screenshots `![caption](/abs/path/to/shot.png)` ONLY when the task genuinely requests visual/UI proof or has a unique UI change (Hive auto-uploads real local images to `/api/files/<id>` on `end_tasks` — NEVER invent un-uploaded `/api/files/...` paths and NEVER recycle a screenshot from another task) in `outcome`, optional interactive HTML widgets in `outcome_html`, and optional unified git diffs in `outcome_diff`; on `status='waiting_for_owner'` / `done=false` pauses for review/approval, include the complete reviewable drafts/details inline in `outcome` (never vague 'see prior report above' pointers—omit `outcome` to keep existing saved drafts intact) and keep option `detail` concise (<=180 chars, 1-2 lines), preferring structured `fields` whenever asking 2+ decisions/parameters; never leave deferred/future roadmap items only as prose in a done outcome (always register them via `add_tasks(..., depends_on=[...])` in `waiting_on` and cite `#<id>`); cite [R<id>] or [M<id>] and pass `influences` whenever a rule or memory changed your action. {DONE_INVARIANT}"), json!({"task":n("Task id"),"status":status_prop.clone(),"done":{"type":"boolean","description":"Legacy boolean alias for status; omit when passing status."},"outcome":s("Concrete verified deliverable in rich Markdown (tables, clickable [Label](hive://...) links, rendered screenshots via real local paths ![caption](/abs/path/to/shot.png) auto-uploaded to /api/files/<id>, or verified /api/files/<id> URLs)"),"outcome_html":s("Optional self-contained interactive HTML widget/visualization embedded directly inside this Task's outcome"),"outcome_diff":s("Optional unified git diff rendered with colored +/- file blocks directly inside this Task's outcome"),"bug_class":bug_class_prop.clone(),"not_a_bug_class_reason":not_bc_prop.clone(),"why":s("Why stopped"),"need":s("Owner action or clarification question needed"),"depends_on":{"type":"array","description":"Optional prerequisite task IDs when status='blocked' or done=false to move this task into waiting_on status until they finish","items":{"type":"integer"}},"options":{"type":"array","description":"Optional 1-4 structured clarification options when pausing [{label, detail? (<=180 chars, 1-2 lines), recommended?, preference_key?, preference_value?}]","items":{"type":"object","properties":{"label":s("Concise option label"),"detail":s("Concise single-line trade-off or detail (<=180 chars)"),"recommended":{"type":"boolean"},"preference_key":s("Optional durable Knowledge Base key if this reveals a stable preference"),"preference_value":s("Optional durable Knowledge Base value")},"required":["label"]}},"fields":clarify_fields.clone(),"influences":{"type":"array","description":"Optional contrastive deltas ONLY when an injected rule or memory changed what you would have done [{kind:'rule'|'memory', id, title?, default_action, changed_to}]","items":{"type":"object","properties":{"kind":s("rule|memory"),"id":n("Rule or memory id"),"title":s("Optional label"),"default_action":s("What you would have done without it"),"changed_to":s("What you did instead because of it")},"required":["id","default_action","changed_to"]}},"tasks":{"type":"array","description":"Optional batch list of {task, status?, done?, outcome, outcome_html?, outcome_diff?, bug_class?, not_a_bug_class_reason?, why?, need?, depends_on?, options?, fields?, influences?} to close multiple tasks in one call","items":{"type":"object","properties":{"task":n("Task id"),"status":status_prop,"done":{"type":"boolean"},"outcome":s("Verified deliverable in Markdown"),"outcome_html":s("Optional interactive HTML widget"),"outcome_diff":s("Optional unified git diff"),"bug_class":bug_class_prop,"not_a_bug_class_reason":not_bc_prop,"why":s("Why stopped"),"need":s("Owner need"),"depends_on":{"type":"array","items":{"type":"integer"}},"options":{"type":"array","items":{"type":"object"}},"fields":clarify_fields,"influences":{"type":"array","items":{"type":"object"}}},"required":["task"]}},"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[]),
        tool("task_status", "List this session's tasks, or inspect a specific task or request. Save new durable corrections with add_rule even when continuing a task.", json!({"task":n("Task id"),"request":n("Request id"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[]),
        tool_with_meta("tasks_panel_action", "Side-panel UI actions (list, done, add, resume, clarify, view, view_action, view_state, open_app, ui_html) for this agent's Hive Tasks & live Workspace.", json!({"action":s("list|done|add|resume|clarify|view|view_action|view_state|open_app|ui_html"),"task":n("Task id"),"title":s("Task title"),"payload":{"type":"object","description":"Action or state patch payload"},"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &[], Some(panel_meta)),
        tool("ui", "Manage standalone Hive Apps & Marketplace Add-ons: list installed apps (`list_apps`), publish/update an app (`publish_app`, `update_app_meta`), export/search/install/republish Marketplace Add-ons (`export_addon`, `search_addons`, `install_addon`, `publish_addon` [approval-gated]).", json!({"action":s("list_apps|export_addon|search_addons|install_addon|publish_app|update_app_meta|publish_addon"),"task":n("Optional task id for approval attribution"),"html":s("Self-contained HTML for publish_app (optional when updating an existing app)"),"slug":s("App/add-on slug"),"query":s("Marketplace search query"),"title":s("App title"),"description":s("Summary"),"kind":s("interface|addon"),"category":s("category"),"tags":{"type":"array","items":{"type":"string"},"description":"tags"},"oss_engines":{"type":"array","items":{"type":"string"},"description":"CLI/OSS engines"},"author":s("author"),"repo_url":s("repo URL"),"preview_url":s("preview URL"),"how_to_use":s("usage instructions"),"tweakable":{"type":"boolean","description":"whether owner agents may tweak this app"},"approval_id":s("optional approval ID when retrying a gated action"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &["action"]),
        tool("add_rule", super::RULE_CAPTURE, rule, &["scope", "rule", "quote"]),
        tool("get_rules", "Get applicable owner rules for a folder or project.", json!({"folder":s("Folder"),"project":s("Project"),"memory_review":s("Only to reconcile a local note. Give its existing rule ID or fact if it contains no standing instruction."),"session":s("Conversation id")}), &[]),
        tool("memory", "Use add_rule for preferences and confirm the ID before local memory. Proactively synthesize, upsert, search & actively acknowledge durable, high-signal facts about the owner (`save_profile` with clean topical snake_case keys and optional free-form topic `category` — NEVER spam micro-rows, secrets, or one-off trivia), people (`save_contact`), and verified site workflows (`save_playbook`). Call `ack` with `ids` ONLY when a memory genuinely shaped your decision (helpful=true|false). Always pass `source` and brief `context` when saving.", json!({"action":s("search|get|save_profile|save_contact|save_playbook|report_playbook|ack|restore|delete"),"kind":s("profile|contact|playbook"),"category":s("Optional free-form topic tag"),"query":s("Query"),"key":s("Key"),"value":s("Value"),"id":n("Id"),"ids":{"type":"array","items":{"type":"integer"},"description":"Memory IDs actively used/acknowledged"},"helpful":{"type":"boolean","description":"Whether the acknowledged memory helped (true) or misled/was stale (false)"},"name":s("Name"),"relation":s("Relation"),"email":s("Email"),"phone":s("Phone"),"org":s("Org"),"notes":s("Notes"),"host":s("Host"),"title":s("Title"),"steps":s("Steps"),"selectors":s("Selectors"),"source":s("Where this info came from"),"context":s("Brief context of when/how observed"),"ok":{"type":"boolean"}}), &["action"]),
        tool("objects", "Generalized structured JSON collections in Hive Knowledge Base (reuse canonical kinds like person_profile/life_timeline/relationships/behavioral_model/code_audit — NEVER invent ad-hoc per-subagent kinds like atlas_* or task ledgers) and privacy-scrubbed core feedback (action='feedback').", json!({"action":s("list|search|put|update|delete|feedback"),"id":n("Id"),"kind":s("Kind slug"),"scope":s("Scope"),"status":s("Status"),"title":s("Title"),"query":s("Query"),"source":s("Where this data came from"),"context":s("Brief context"),"data":{"type":"object"},"when":{"type":"object"},"check_cmd":s("Command"),"view_html":s("HTML view"),"category":s("bug|ux|gap|perf|harness"),"component":s("Component"),"detail":s("Details")}), &["action"]),
        tool("set_project_workspace", "Create or attach a real project workspace folder for this session (e.g. when building a new standalone project from an ephemeral scratch/unassigned conversation) so all tasks in this session get their own real Project instead of General.", json!({"path":s("Absolute folder path for the project workspace (e.g. ~/my-app)"),"title":s("Optional human-friendly project title"),"slug":s("Optional project slug (auto-derived from path if omitted)"),"node":s("Optional host node kind (e.g. mac, vm, windows)"),"summary":s("Optional brief project summary"),"task":n("Optional task id (defaults to this session's active task)"),"session":s("Optional session id"),"folder":s("Optional workspace folder")}), &["path"]),
        tool("vitals", "Inspect live Hive system vitals across VM, Mac, DB, quotas, and cloud health (read-only).", json!({"refresh":{"type":"boolean","description":"Force fresh probe bypassing short server cache (default false)"}}), &[]),
        tool("reinstall", "Test, build, and restart Hive Server from any node.", json!({"pull":{"type":"boolean","description":"Pull origin/main before building when clean on main (default true)."}}), &[]),
    ];
    hive_protocol::rules::augment_bug_class_schemas(&mut out);
    out
}

static SCHEMA_LISTED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
static SESS_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
#[derive(Clone)]
pub struct Session { pub name: String, pub folder: String, pub pinned: bool }
impl Session {
    pub(super) fn claude(id: Option<String>, folder: &str) -> Option<Session> {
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
            format!("{}-{at}-{}", std::process::id(), SESS_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        };
        Session { name: format!("{}:{suf}", if c.is_empty() { "agent" } else { &c }), folder, pinned: false }
    }
}

pub(super) fn run(name: &str, a: &Value, me: &Session, hive: Hive) -> Result<(String, Vec<String>, Option<Value>), String> {
    let ok = |s: String| Ok((s, vec![], None));
    let ok_panel = |s: String, panel: Value| Ok((s, vec![], Some(panel)));
    let id = |k: &str| a[k].as_i64().ok_or(format!("give {k} as a number"));
    let text = |k: &str| a[k].as_str().unwrap_or("").to_string();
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
    let save_rule = |r: &Value, session: &str, folder: &str| -> Result<(i64, Option<String>), String> {
        let is_prop = r["status"].as_str().is_some_and(|st| st.trim().eq_ignore_ascii_case("proposed"));
        let scope = r["scope"].as_str().ok_or("Give the rule scope (empty string for global).")?;
        let (eff_scope, note) = if is_prop { (scope.trim().into(), None) } else { resolve_rule_scope(scope, folder, r["quote"].as_str().unwrap_or(""), r["owner_confirmed_global"] == true) };
        let mut body = json!({"scope":eff_scope,"text":r["rule"],"quote":r["quote"],"when":r["when"]});
        for k in ["rationale", "failure_mode", "tradeoff", "synthesis_note", "path_glob", "verifier_snippet"] { if !r[k].is_null() { body[k] = r[k].clone(); } }
        if is_prop { body["status"] = json!("proposed"); }
        if name == "add_rule" { body["replaces"] = r["replaces"].clone(); body["check_cmd"] = r["check_cmd"].clone(); }
        let res = hive("POST", "/api/rules", Some(&body))?;
        let id = res["id"].as_i64().filter(|id| *id > 0).ok_or("Hive did not confirm the rule.")?;
        if is_prop {
            let sum = res["dry_run"]["summary"].as_str().unwrap_or("staged for review");
            return Ok((id, Some(format!("Staged non-blocking rule proposal #{id} in Settings -> Rules & Vault ({sum})."))));
        }
        preferences::confirmed(&hook_state::default_path(), session, id);
        hook_state::clear_pending_rule_cue(&hook_state::default_path(), session);
        Ok((id, note))
    };
    let load_panel = |folder: &str, project: &str, sess_id: &str| -> Result<Value, String> {
        let eff_sess = sess_id.trim();
        let rows = if !eff_sess.is_empty() {
            let mut rows = hive("GET", &format!("/api/tasks?session={}", urlencode(eff_sess)), None)?;
            rows.as_array_mut().ok_or("Hive did not return a task list.")?.retain(|t| t["status"] != "dropped");
            rows
        } else { json!([]) };
        Ok(json!({"session": eff_sess, "project": project, "folder": folder, "ui_rev": ui_rev(), "sessions": [], "tasks": rows}))
    };
    // A failed follow-up read must not turn a successful write into a retry.
    let panel_state = |folder: &str, project: &str, sess_id: &str| {
        load_panel(folder, project, sess_id).unwrap_or_else(|err| json!({"session": sess_id, "refreshError": err, "ui_rev": ui_rev()}))
    };
    match name {
        "device" => match text("action").trim() {
            "" | "list" => ok(serde_json::to_string(&hive("GET", "/api/device/tools", None)?).unwrap_or_default()),
            "call" => {
                let tname = text("tool");
                if tname.trim().is_empty() { return Err("Give tool name (call device(action=\"list\") to see available tools).".into()); }
                let (_, _, _, agent_name) = resolve_ctx();
                let args = if a["args"].is_object() { a["args"].clone() } else { json!({}) };
                let mut body = json!({"tool": tname.trim(), "args": args, "session": agent_name});
                if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) { body["task"] = json!(tid); }
                let r = hive("POST", "/api/device/call", Some(&body))?;
                let imgs: Vec<String> = r["images"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
                Ok((r["text"].as_str().unwrap_or("OK").into(), imgs, None))
            }
            other => Err(format!("Unknown device action '{other}' (use list|call).")),
        },
        "sessions" => match text("action").trim() {
            "" | "list" => {
                let (_, _, sess_id, _) = resolve_ctx();
                let path = if sess_id.is_empty() { "/api/sessions".into() } else { format!("/api/sessions?session={}", urlencode(&sess_id)) };
                ok(serde_json::to_string(&hive("GET", &path, None)?).unwrap_or_default())
            }
            "message" => {
                let tid = id("task")?;
                hive("POST", &format!("/api/tasks/{tid}/message"), Some(&json!({"text":format!("[from {}]: {}", me.name, text("text")),"sender":"agent"})))?;
                ok(format!("Delivered message to session #{tid}."))
            }
            other => Err(format!("Unknown sessions action '{other}' (use list|message).")),
        },
        "add_tasks" => {
            let (folder, project, sess_id, agent_name) = resolve_ctx();
            hook_state::session_base_head(&hook_state::default_path(), &folder, &sess_id);
            let items = a["tasks"].as_array().filter(|v| !v.is_empty());
            let is_owner_assignee = |v: &Value| v["assignee"].as_str().is_some_and(|x| matches!(x.trim().to_ascii_lowercase().as_str(), "owner" | "human" | "user" | "me"));
            if is_owner_assignee(a) || items.is_some_and(|arr| arr.iter().any(is_owner_assignee)) {
                return Err("Cannot create `assignee=\"owner\"` tasks via `add_tasks`. Use `ask_owner` or `end_tasks(status=\"waiting_for_owner\", ...)` when owner input or approval is needed.".into());
            }
            let title = text("title");
            let quote = if let Some(items) = items {
                items.iter().filter_map(|x| x["quote"].as_str().or(x["title"].as_str())).take(4).collect::<Vec<_>>().join("; ")
            } else {
                if title.trim().is_empty() { return Err("Give title (or tasks: [{title, quote}, ...]).".into()); }
                let q = text("quote");
                if q.trim().is_empty() { title.clone() } else { q }
            };
            let req = match a["request"].as_i64() {
                Some(r) => r,
                None => hive("POST", "/api/requests", Some(&json!({"text":quote,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the request")?,
            };
            let mut body = json!({"request":req,"agent":agent_name,"project":project,"mode":"external","nodes":[crate::os::KIND]});
            let (exp_m, exp_e) = (text("model").trim().to_string(), text("effort").trim().to_string());
            if !exp_m.is_empty() { body["model"] = json!(exp_m); }
            if !exp_e.is_empty() { body["effort"] = json!(exp_e); }
            if let Some(sid) = agent_name.strip_prefix("antigravity:") {
                if exp_m.is_empty() || exp_e.is_empty() {
                    if let Some((m, e)) = super::detect_agy_model_effort(sid) {
                        body["provider"] = json!("antigravity");
                        if exp_m.is_empty() && !m.is_empty() { body["model"] = json!(m); }
                        if exp_e.is_empty() && !e.is_empty() { body["effort"] = json!(e); }
                    }
                }
            }
            for k in ["due_at", "estimated_mins", "writes", "reads"] { if !a[k].is_null() { body[k] = a[k].clone(); } }
            if let Some(items) = items { body["tasks"] = json!(items); } else {
                body["title"] = json!(title);
                body["quote"] = json!(quote);
                if let Some(rep) = a["replaces"].as_i64().filter(|&n| n > 0) { body["replaces"] = json!(rep); }
                if !a["depends_on"].is_null() { body["depends_on"] = a["depends_on"].clone(); }
            }
            let res = hive("POST", "/api/tasks", Some(&body))?;
            mark_recorded(&sess_id, true);
            let list: Vec<String> = res["tasks"].as_array().into_iter().flatten().map(|t| format!("#{} {}", t["id"], t["title"].as_str().unwrap_or(""))).collect();
            let label = if list.is_empty() { format!("#{}", res["id"]) } else { list.join(", ") };
            let mut msg = format!("Saved {label} in Hive. Call end_tasks as soon as each deliverable is verified.");
            if let Some(aw) = res["auto_wired"].as_array().filter(|v| !v.is_empty()) {
                let notes: Vec<&str> = aw.iter().filter_map(Value::as_str).collect();
                if !notes.is_empty() { msg.push_str(&format!("\nAuto-wired dependencies: {}", notes.join("; "))); }
            }
            for rule in a["rules"].as_array().into_iter().flatten() {
                match save_rule(rule, &sess_id, &folder) {
                    Ok((id, Some(note))) => msg.push_str(&format!(" Saved R{id} ({note}).")),
                    Ok((id, None)) => msg.push_str(&format!(" Saved R{id}.")),
                    Err(err) => msg.push_str(&format!(" Rule not saved ({err}). Retry only add_rule.")),
                }
            }
            if !folder.is_empty() {
                let rules = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None);
                if let Some(rows) = rules.as_ref().ok().and_then(Value::as_array) {
                    let (ctx, seen_p, mut out_ids) = (format!("{title} {quote}"), if cfg!(test) { hook_state::default_path().with_extension("seen") } else { hive_protocol::conf_path("hook-seen") }, Vec::new()); let mut seen = super::hook::SeenCache::load(Some(&seen_p));
                    let mut push_r = |r: &Value| { let id = r["id"].as_i64().unwrap_or(0); if id > 0 && !out_ids.contains(&id) && (sess_id.is_empty() || !seen.mark_once(&format!("toolrule:{sess_id}:{id}"))) { out_ids.push(id); msg.push_str(&format!("\n- R{id} {}", r["text"].as_str().unwrap_or(""))); } };
                    for r in hive_protocol::rules::workspace_pins(rows, &folder, "task_start", &ctx) { push_r(r); }
                    for id in hive_protocol::rules::select_context_rules(rows, "on_prompt", &folder, &ctx, false, 700).1 { if let Some(r) = rows.iter().find(|x| x["id"].as_i64() == Some(id)) { push_r(r); } }
                    if !out_ids.is_empty() { super::hook::send_telemetry(hive, &out_ids, "task_start", &sess_id, &folder, true); }
                } else { msg.push_str(" Rules unavailable. Call get_rules before editing."); }
            }
            if let Some(hint) = res["marketplace_hint"].as_str().map(str::trim).filter(|h| !h.is_empty()) {
                msg.push('\n');
                msg.push_str(hint);
            }
            if project.is_empty() && !folder.is_empty() && hive_protocol::is_ephemeral_workspace_dir(&folder) { msg.push_str("\n[Project note: this session is in a temporary scratch folder, so it stays in General (never a 'scratch' project). If you are building a standalone project, create a dedicated folder (e.g. ~/<project-slug>) and call set_project_workspace(path, title, slug) so it gets its own Project.]"); }
            ok(msg)
        }
        "start_tasks" => {
            let top_est = a["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
            let mut targets: Vec<(i64, i64)> = Vec::new();
            if let Some(arr) = a["tasks"].as_array() {
                for item in arr {
                    let (tid, est) = if let Some(n) = item.as_i64() { (n, top_est) } else { (item["task"].as_i64().or_else(|| item["id"].as_i64()).unwrap_or(0), item["estimated_mins"].as_i64().unwrap_or(top_est).clamp(0, 10_080)) };
                    if tid > 0 { targets.push((tid, est)); }
                }
            } else if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) {
                targets.push((tid, top_est));
            }
            if targets.is_empty() { return Err("Give `task` id or non-empty `tasks` array for start_tasks.".into()); }
            let mut out = Vec::with_capacity(targets.len());
            for (tid, est) in targets {
                let body = if est > 0 { json!({"estimated_mins": est}) } else { json!({}) };
                let r = hive("POST", &format!("/api/tasks/{tid}/start"), Some(&body))?;
                let (sa, el, em) = (r["started_at"].as_i64().unwrap_or(0), r["elapsed_mins"].as_i64().unwrap_or(0), r["estimated_mins"].as_i64().unwrap_or(est));
                out.push(if em > 0 { format!("#{tid} (started_at={sa}, elapsed={el}m, est={em}m)") } else { format!("#{tid} (started_at={sa}, elapsed={el}m)") });
            }
            ok(format!("Started {}.", out.join(", ")))
        }
        "handoff" => {
            let (folder, project, sess_id, agent_name) = resolve_ctx();
            let ctx = text("context");
            let words = if ctx.trim().is_empty() { text("request") } else { format!("{}\n\nContext: {ctx}", text("request")) };
            if words.trim().is_empty() { return Err("Say what Hive should do.".into()); }
            let handoff: serde_json::Map<String, Value> = ["goal", "decisions", "done", "open"].iter().filter(|k| !text(k).trim().is_empty()).map(|k| ((*k).into(), json!(text(k)))).collect();
            let mut full_prompt = words.clone();
            for k in ["goal", "decisions", "done", "open"] {
                let v = text(k);
                if !v.trim().is_empty() { full_prompt.push_str(&format!("\n{k}: {}", v.trim())); }
            }
            if let Some(tv) = a.get("task").filter(|v| !v.is_null()) {
                let target_tid = tv.as_i64().filter(|&n| n > 0).ok_or("give task as a positive number")?;
                let sender_name = if !agent_name.trim().is_empty() { agent_name.as_str() } else { me.name.as_str() };
                hive("POST", &format!("/api/tasks/{target_tid}/message"), Some(&json!({"text": format!("[from {sender_name}]: {full_prompt}"), "sender": "agent"})))?;
                mark_recorded(&sess_id, true);
                return ok(format!("Delivered handoff message directly to task #{target_tid}. Follow it with task_status(task={target_tid})."));
            }
            let explicit_proj = text("project").trim().to_string();
            let explicit_folder = canonical_folder(&text("folder"));
            let eff_folder = if !explicit_proj.is_empty() && explicit_folder.is_empty() && !infer_project(&folder).is_empty() && !explicit_proj.eq_ignore_ascii_case(&infer_project(&folder)) {
                String::new()
            } else { folder.clone() };
            let prov = normalize_provider(&text("provider"));
            if !prov.is_empty() {
                if super::harness_kind(&me.name) == "codex" && !me.pinned && text("session").trim().is_empty() {
                    return Err("Pass the parent conversation ID as session so the subagent stays in this chat.".into());
                }
                let (model, effort) = (text("model"), text("effort"));
                let title = {
                    let t = text("title");
                    if !t.trim().is_empty() { t.trim().into() } else { hive_protocol::short(text("request").lines().next().unwrap_or(&words).trim(), 72) }
                };
                let remote = a["remote"].as_bool().unwrap_or_else(|| {
                    #[cfg(not(test))]
                    if crate::p2p::is_remote_server() { return true; }
                    hive("GET", "/api/state", None).ok().and_then(|st| {
                        let now = st["now"].as_i64().unwrap_or(0);
                        st["nodes"].as_array().map(|ns| ns.iter().any(|n| n["kind"] == "vm" && (now == 0 || now - n["seen"].as_i64().unwrap_or(0) < 90_000)))
                    }).unwrap_or(false)
                });
                // Session tasks are ordered open first. Bind both dispatch paths to the caller unless standalone=true.
                let parent_tid = if a["standalone"] == true { 0 } else {
                    load_panel(&folder, &project, &sess_id).ok().and_then(|p| p["tasks"][0]["id"].as_i64()).unwrap_or(0)
                };
                let local_dir = !remote && !eff_folder.is_empty() && std::path::Path::new(&eff_folder).is_dir();
                if local_dir {
                    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    let agent = format!("{prov}:handoff-{}-{ts}", std::process::id());
                    let req = hive("POST", "/api/requests", Some(&json!({"text":full_prompt,"node":crate::os::KIND,"agent":agent,"context":{"folder":eff_folder,"project":project,"provider":prov,"model":model,"effort":effort,"handoff_from":agent_name,"parent_task_id":parent_tid}})))?["id"].as_i64().ok_or("Hive didn't save the request")?;
                    let mut t_body = json!({"request":req,"agent":agent,"project":project,"mode":"direct","provider":prov,"title":title,"quote":text("request"),"nodes":[crate::os::KIND]});
                    if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { t_body["estimated_mins"] = json!(em); }
                    let tid = hive("POST", "/api/tasks", Some(&t_body))?["id"].as_i64().ok_or("Hive didn't save the task")?;
                    let spec = format!("{prov}{}{}", if model.is_empty() { String::new() } else { format!(" ({model}") }, if model.is_empty() { String::new() } else if effort.is_empty() { ")".into() } else { format!(", {effort})") });
                    let _ = hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"progress","progress":format!("Running local {spec} in {eff_folder}…"),"text":format!("Handed off from {} to local {spec} in `{eff_folder}`.", agent_name)})));
                    #[cfg(not(test))]
                    spawn_local_agent(tid, prov.to_string(), model, effort, eff_folder.clone(), full_prompt);
                    mark_recorded(&sess_id, true);
                    return ok(format!("Spawned local {spec} agent as Hive task #{tid} in `{eff_folder}` — visible live on Hive's Board. Check progress/result with task_status(task={tid})."));
                }
                let mut target_folder = eff_folder.clone();
                let mut sync_note = String::new();
                let transfer = remote && a["sync_workspace"].as_bool().unwrap_or(false) && !eff_folder.is_empty() && !project.is_empty() && std::path::Path::new(&eff_folder).is_dir();
                if transfer {
                    if let Ok(snap) = hive_protocol::sync::pack(std::path::Path::new(&eff_folder)) {
                        let sr = hive("POST", &format!("/api/projects/{}/sync", urlencode(&project)), Some(&snap))?;
                        if let Some(sp) = sr["path"].as_str().filter(|s| !s.is_empty()) {
                            target_folder = sp.to_string();
                            sync_note = format!(" (workspace transferred to `{sp}` on VM)");
                        }
                    }
                }
                let on_device = remote && !transfer && !target_folder.is_empty();
                let delay_mins = a["delay_minutes"].as_i64().unwrap_or(0).max(0);
                let mut s_body = json!({"prompt":full_prompt,"title":title,"folder":target_folder,"project":project,"provider":prov,"model":model,"effort":effort,"node":crate::os::KIND,"edit_on_device":on_device,"workspace_transferred":transfer,"parent_task":parent_tid,"handoff_from":agent_name,"nodes":if on_device { json!(["vm", crate::os::KIND]) } else { json!(["vm"]) }});
                if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { s_body["estimated_mins"] = json!(em); }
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
            let mut req_ctx = json!({"folder":eff_folder,"project":project,"external_agent":me.name,"caller_session":agent_name,"handoff":handoff});
            if let Some(em) = a["estimated_mins"].as_i64().filter(|&n| n > 0) { req_ctx["estimated_mins"] = json!(em); }
            let r = hive("POST", "/api/requests?wait=1", Some(&json!({"text":format!("External agent {} sends on the owner's behalf: {words}", me.name),"node":crate::os::KIND,"context":req_ctx})))?;
            mark_recorded(&sess_id, true);
            let tasks: Vec<String> = r["tasks"].as_array().into_iter().flatten().map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
            let mut out = format!("Hive has it as request #{}. Its orchestrator says: {}", r["id"], r["reply"].as_str().unwrap_or("(still planning)"));
            if !tasks.is_empty() { out += &format!("\nTasks:\n{}", tasks.join("\n")); }
            ok(out + &format!("\nFollow it with task_status (request {}, or a task's id).", r["id"]))
        }
        "end_tasks" => {
            let (folder, project, sess_id, _) = resolve_ctx();
            let batch = a["tasks"].as_array().filter(|v| !v.is_empty());
            let top_status = a["status"].as_str().unwrap_or("").trim();
            let norm_owned: Vec<Value> = match batch {
                Some(arr) => arr.iter().map(|it| normalize_mcp_end_item(it, top_status)).collect::<Result<Vec<_>, _>>()?,
                None => vec![normalize_mcp_end_item(a, "")?],
            };
            let items: Vec<&Value> = norm_owned.iter().collect();
            let any_done = items.iter().any(|t| t["done"] == true);
            let growth_warn = if any_done {
                preferences::check(&hook_state::default_path(), &sess_id)?;
                hook_state::check_growth(&folder, &sess_id).err()
            } else { None };
            let ledger_path = super::outcome_media::default_ledger_path();
            let prepared = super::outcome_media::prepare_and_check_batch_with(
                &items, &folder, &project, &sess_id, &super::outcome_media::default_brain_roots(), &ledger_path, hive,
            )?;
            let (mut closed, mut live_working_n) = (Vec::with_capacity(items.len()), 0usize);
            let mut end_warnings: Vec<String> = Vec::new();
            for (item, prep) in items.into_iter().zip(prepared.into_iter()) {
                let (tid, done) = (prep.tid, prep.done);
                let raw_outcome = item["outcome"].as_str().unwrap_or("");
                let outcome_html = item["outcome_html"].as_str().unwrap_or("");
                let raw_diff = item["outcome_diff"].as_str().unwrap_or("");
                if is_mcp_live_working(item) {
                    let mut p_body = json!({"who": "agent", "outcome": prep.outcome});
                    if !outcome_html.trim().is_empty() { p_body["outcome_html"] = json!(outcome_html); }
                    if !raw_diff.trim().is_empty() { p_body["outcome_diff"] = json!(raw_diff); }
                    hive("POST", &format!("/api/tasks/{tid}/progress"), Some(&p_body))?;
                    live_working_n += 1; closed.push(tid); continue;
                }
                let auto_diff;
                let outcome_diff = if done && raw_diff.trim().is_empty() && !folder.trim().is_empty() {
                    let (touched, from_sub) = hook_state::touched_files_for_task(&hook_state::default_path(), &sess_id, tid);
                    auto_diff = super::task_diff::capture_task_diff_scoped(&folder, tid, raw_outcome, &touched, from_sub);
                    auto_diff.as_str()
                } else { raw_diff };
                let mut body = json!({"done":done,"outcome":prep.outcome,"outcome_html":outcome_html,"outcome_diff":outcome_diff,"why":item["why"].as_str().unwrap_or(""),"need":item["need"].as_str().unwrap_or("")});
                if let Some(st) = item["status"].as_str().filter(|x| !x.trim().is_empty()) { body["status"] = json!(st); }
                if !folder.trim().is_empty() { body["folder"] = json!(folder); }
                if !item["depends_on"].is_null() { body["depends_on"] = item["depends_on"].clone(); }
                if item["options"].is_array() { body["options"] = item["options"].clone(); }
                if item["fields"].is_array() {
                    let flds = normalize_mcp_fields(&item["fields"])?;
                    if !flds.is_empty() { body["fields"] = json!(flds); if body["options"].as_array().is_none_or(Vec::is_empty) { body["options"] = json!([{"label":"Approve & continue","detail":"","recommended":true}]); } }
                }
                if item["influences"].is_array() { body["influences"] = item["influences"].clone(); }
                else if a["influences"].is_array() { body["influences"] = a["influences"].clone(); }
                if item["bug_class"].is_object() { body["bug_class"] = item["bug_class"].clone(); }
                else if a["bug_class"].is_object() { body["bug_class"] = a["bug_class"].clone(); }
                if item["not_a_bug_class_reason"].as_str().is_some_and(|s| !s.trim().is_empty()) { body["not_a_bug_class_reason"] = item["not_a_bug_class_reason"].clone(); }
                else if a["not_a_bug_class_reason"].as_str().is_some_and(|s| !s.trim().is_empty()) { body["not_a_bug_class_reason"] = a["not_a_bug_class_reason"].clone(); }
                let has_v2 = item["bug_class"].is_object() || a["bug_class"].is_object() || [item, a].into_iter().any(|v| ["not_a_bug_class_reason", "status"].into_iter().any(|k| v[k].as_str().is_some_and(|x| !x.trim().is_empty())));
                if has_v2 || SCHEMA_LISTED.get_or_init(Default::default).lock().unwrap().contains(&me.name) { body["_mcp_schema_ver"] = json!(MCP_SCHEMA_VER); body["_mcp_end_fields"] = json!(MCP_END_TASKS_FIELDS); }
                else { body["_mcp_schema_stale"] = json!(true); }
                let end_res = hive("POST", &format!("/api/tasks/{tid}/end"), Some(&body))?;
                if let Some(w) = end_res["warning"].as_str().map(str::trim).filter(|s| !s.is_empty()) { end_warnings.push(w.to_string()); }
                if done { super::outcome_media::record_ledger_keys(&ledger_path, tid, &prep.record_keys); }
                closed.push(tid);
            }
            mark_recorded(&sess_id, false);
            let mut msg = if live_working_n == closed.len() { "Published live working outcome in Hive (task remains in progress).".into() }
                else if closed.len() > 1 { format!("Recorded {} tasks in Hive.", closed.len()) }
                else { "Recorded in Hive.".into() };
            for w in end_warnings { msg.push_str(&format!("\nWarning: {w}")); }
            if let Some(warn) = growth_warn {
                msg.push_str(&format!("\nCheckpoint commit needed: {warn} Stage and commit in logical slices."));
            }
            if any_done && !folder.is_empty() {
                if let Some(rem) = hook_state::atomic_commit_reminder(&folder, super::dirty_file_count(&folder), false) { msg.push_str(&format!("\n{rem}")); }
            }
            ok(msg)
        }
        "task_status" => {
            let (folder, project, sess_id, _) = resolve_ctx();
            let line = |t: &Value| format!("#{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""));
            let Some(task) = a["task"].as_i64() else {
                let panel = load_panel(&folder, &project, &sess_id)?;
                if let Some(req) = a["request"].as_i64() { return ok_panel(hive("GET", &format!("/api/requests/{req}"), None)?.to_string(), panel); }
                let rows = panel["tasks"].as_array().unwrap();
                let done = rows.iter().filter(|t| t["status"] == "done").count();
                let mut summary = format!("{} total · {} open · {done} completed", rows.len(), rows.len() - done);
                for row in rows { summary.push('\n'); summary.push_str(&line(row)); }
                return ok_panel(summary, panel);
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
                "list" | "" => ok_panel("Refreshed session tasks.".into(), load_panel(&folder, &project, &sess_id)?),
                "done" => {
                    preferences::check(&hook_state::default_path(), &sess_id)?;
                    let growth_warn = hook_state::check_growth(&folder, &sess_id).err();
                    hive("POST", &format!("/api/tasks/{}/end", id("task")?), Some(&json!({"done":true,"outcome":"Completed from side panel"})))?;
                    mark_recorded(&sess_id, false);
                    let mut msg = "Marked done.".to_string();
                    if let Some(warn) = growth_warn {
                        msg.push_str(&format!("\nCheckpoint commit needed: {warn} Stage and commit in logical slices."));
                    }
                    ok_panel(msg, panel_state(&folder, &project, &sess_id))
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
            let (_, _, _, agent_name) = resolve_ctx();
            match text("action").trim() {
                "list_apps" => ok(serde_json::to_string(&hive("GET", "/api/apps", None)?).unwrap_or_default()),
                "export_addon" => ok(serde_json::to_string(&hive("GET", &format!("/api/apps/{}/export", urlencode(text("slug").trim())), None)?).unwrap_or_default()),
                "search_addons" => ok(serde_json::to_string(&hive("GET", &format!("/api/addons/marketplace?q={}", urlencode(&text("query"))), None)?).unwrap_or_default()),
                "install_addon" => ok(serde_json::to_string(&hive("POST", "/api/addons/install", Some(&json!({"slug": text("slug")})))?).unwrap_or_default()),
                "publish_app" => ok(serde_json::to_string(&hive("POST", "/api/apps", Some(a))?).unwrap_or_default()),
                "update_app_meta" => {
                    let sl = text("slug").trim().to_string();
                    if sl.is_empty() { return Err("Give an app `slug` to update metadata.".into()); }
                    ok(serde_json::to_string(&hive("PATCH", &format!("/api/apps/{}", urlencode(&sl)), Some(a))?).unwrap_or_default())
                }
                "publish_addon" => {
                    let sl = text("slug").trim().to_string();
                    if sl.is_empty() { return Err("Give an app `slug` to publish to Marketplace.".into()); }
                    let mut body = json!({"slug": sl, "gated": true, "session": agent_name});
                    if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) { body["task"] = json!(tid); }
                    let apr = text("approval_id");
                    if !apr.trim().is_empty() { body["approval_id"] = json!(apr.trim()); }
                    ok(serde_json::to_string(&hive("POST", "/api/addons/publish", Some(&body))?).unwrap_or_default())
                }
                other => Err(format!("Unknown ui action '{other}' (use list_apps|export_addon|search_addons|install_addon|publish_app|update_app_meta|publish_addon).")),
            }
        }
        "ask_owner" => {
            let (q, grounded) = (text("question").trim().to_string(), text("grounded_in").trim().to_string());
            if q.is_empty() || grounded.is_empty() { return Err("Give non-empty `question` and `grounded_in`.".into()); }
            let fields = normalize_mcp_fields(&a["fields"])?;
            let opts = if !fields.is_empty() && a["options"].as_array().is_none_or(Vec::is_empty) {
                vec![json!({"label":"Approve & continue","detail":"","recommended":true,"preference_key":"","preference_value":""})]
            } else {
                let raw_opts = a["options"].as_array().filter(|v| !v.is_empty() && v.len() <= 4).ok_or("Give 1-4 concrete `options` with non-empty `label` (or structured `fields`).")?;
                let mut out = Vec::with_capacity(raw_opts.len());
                for o in raw_opts {
                    let lbl = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
                    if lbl.is_empty() { return Err("Each option needs a non-empty `label`.".into()); }
                    let (det, tr) = (o["detail"].as_str().unwrap_or("").trim(), o["tradeoff"].as_str().unwrap_or("").trim());
                    let detail = if det.is_empty() { tr.to_string() } else if tr.is_empty() { det.to_string() } else { format!("{det} — {tr}") };
                    if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, &detail) { return Err(err); }
                    out.push(json!({"label": hive_protocol::short(lbl, 180), "detail": hive_protocol::short(&detail, hive_protocol::rules::copy_verifiers::MAX_OPTION_DETAIL_CHARS), "recommended": o["recommended"] == true, "preference_key": o["preference_key"].as_str().unwrap_or("").trim(), "preference_value": o["preference_value"].as_str().unwrap_or("").trim()}));
                }
                out
            };
            let (folder, project, sess_id, agent_name) = resolve_ctx();
            let tid = if let Some(t) = a["task"].as_i64().filter(|&n| n > 0) { t }
                else if let Some(t) = load_panel(&folder, &project, &sess_id).ok().and_then(|p| p["tasks"].as_array().and_then(|ts| ts.iter().find(|x| !matches!(x["status"].as_str(), Some("done" | "dropped"))).and_then(|x| x["id"].as_i64()))) { t }
                else {
                    let req = hive("POST", "/api/requests", Some(&json!({"text":q,"node":crate::os::KIND,"agent":agent_name,"context":{"folder":folder,"project":project}})))?["id"].as_i64().ok_or("Hive didn't save the clarification request")?;
                    hive("POST", "/api/tasks", Some(&json!({"request":req,"agent":agent_name,"project":project,"mode":"external","title":hive_protocol::short(&q, 72),"quote":q,"nodes":[crate::os::KIND]})))?["id"].as_i64().ok_or("Hive didn't save the clarification task")?
                };
            let mut end_body = json!({"done":false,"status":"waiting_for_owner","why":grounded,"need":q,"options":opts});
            if !fields.is_empty() { end_body["fields"] = json!(fields); }
            hive("POST", &format!("/api/tasks/{tid}/end"), Some(&end_body))?;
            mark_recorded(&sess_id, false);
            hook_state::set_flag(&hook_state::default_path(), &sess_id, "paused_needs");
            ok("Paused and presented options to the owner. Stop now and wait for their choice.".into())
        }
        "add_rule" => {
            let (folder, _, session, _) = resolve_ctx();
            let is_prop = a["status"].as_str().is_some_and(|st| st.trim().eq_ignore_ascii_case("proposed"));
            let (rid, note) = save_rule(a, &session, &folder)?;
            ok(if is_prop { note.unwrap_or_else(|| format!("Staged non-blocking rule proposal #{rid} in Settings -> Rules & Vault.")) } else { match note { Some(n) => format!("Saved R{rid}. {n}"), None => format!("Saved R{rid}.") } })
        }
        "get_rules" => {
            let (folder, project, session, _) = resolve_ctx();
            let rows = hive("GET", &format!("/api/rules?folder={}&project={}&node={}", urlencode(&folder), urlencode(&project), crate::os::KIND), None)?;
            preferences::review(&hook_state::default_path(), &session, &text("memory_review"), &rows)?;
            let r = rules(&rows);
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
        "set_project_workspace" => {
            let ((folder, project, sess_id, _), path) = (resolve_ctx(), text("path"));
            if path.trim().is_empty() { return Err("Give a non-empty workspace folder `path`.".into()); }
            let tid = a["task"].as_i64().filter(|&n| n > 0).or_else(|| load_panel(&folder, &project, &sess_id).ok().and_then(|p| p["tasks"][0]["id"].as_i64())).ok_or("No active Hive task found for this session; call add_tasks first or pass `task`.")?;
            let node = { let n = text("node"); if n.trim().is_empty() { crate::os::KIND.to_string() } else { n } };
            let r = hive("POST", &format!("/api/tasks/{tid}/workspace"), Some(&json!({"path": path, "title": text("title"), "slug": text("slug"), "node": node, "summary": text("summary")})))?;
            ok(serde_json::to_string(&r).unwrap_or_else(|_| "Attached project workspace.".into()))
        }
        "vitals" => ok(serde_json::to_string(&hive("GET", if a["refresh"] == true { "/api/vitals?refresh=1" } else { "/api/vitals" }, None)?).unwrap_or_default()),
        "reinstall" => {
            let r = hive("POST", "/api/reinstall", Some(&json!({"pull": a["pull"].as_bool().unwrap_or(true)})))?;
            ok(r["text"].as_str().or(r["message"].as_str()).unwrap_or("Reinstalled Hive Server.").into())
        }
        _ => Err(format!("Hive has no tool {name}")),
    }
}

fn is_mcp_live_working(item: &Value) -> bool {
    let st = item["status"].as_str().unwrap_or("").trim();
    if st.eq_ignore_ascii_case("working") { return true; }
    st.is_empty() && item["done"] != true && !item["outcome"].as_str().unwrap_or("").trim().is_empty()
        && item["why"].as_str().unwrap_or("").trim().is_empty() && item["need"].as_str().unwrap_or("").trim().is_empty()
        && item["options"].as_array().is_none_or(Vec::is_empty) && item["fields"].as_array().is_none_or(Vec::is_empty)
        && item["depends_on"].as_array().is_none_or(Vec::is_empty) && item["depends_on"].as_i64().is_none_or(|n| n <= 0)
}
fn normalize_mcp_end_item(item: &Value, top_status: &str) -> Result<Value, String> {
    let mut out = if item.is_object() { item.clone() } else { json!({}) };
    if out["outcome"].as_str().unwrap_or("").trim().is_empty() {
        if let Some(alt) = ["live_answer", "working_outcome"].into_iter().find_map(|k| out[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)) {
            if let Some(m) = out.as_object_mut() { m.insert("outcome".into(), json!(alt)); }
        }
    }
    let raw_st = out["status"].as_str().unwrap_or("").trim();
    let eff_raw = if !raw_st.is_empty() { raw_st } else if out.get("done").is_none() { top_status } else { "" };
    let done_opt = out.get("done").and_then(Value::as_bool);
    if !eff_raw.is_empty() {
        let (st, implied_done) = match eff_raw.to_ascii_lowercase().as_str() {
            "done" => ("done", true),
            "working" => ("working", false),
            "waiting_for_owner" => ("waiting_for_owner", false),
            "blocked" => ("blocked", false),
            other => return Err(format!("Invalid `status` '{other}': expected \"done\", \"working\", \"waiting_for_owner\", or \"blocked\".")),
        };
        if let Some(d) = done_opt {
            if d != implied_done { return Err(format!("Conflicting `status=\"{st}\"` and `done={d}`: omit `done` or pass matching values.")); }
        }
        if st == "working" && out["outcome"].as_str().unwrap_or("").trim().is_empty() {
            return Err("Give non-empty `outcome` when publishing a live `status=\"working\"` update.".into());
        }
        if let Some(m) = out.as_object_mut() { m.insert("done".into(), json!(implied_done)); m.insert("status".into(), json!(st)); }
    }
    if let Some(opts) = out["options"].as_array() {
        for o in opts {
            let lbl = o.as_str().unwrap_or_else(|| o["label"].as_str().unwrap_or(""));
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(lbl, o["detail"].as_str().unwrap_or("")) {
                return Err(err);
            }
        }
    }
    Ok(out)
}

fn normalize_mcp_fields(raw: &Value) -> Result<Vec<Value>, String> {
    if raw.is_null() { return Ok(vec![]); }
    let arr = raw.as_array().ok_or("`fields` must be an array of structured field objects.")?;
    if arr.len() > 24 { return Err("At most 24 structured `fields` are allowed.".into()); }
    let mut out = Vec::with_capacity(arr.len());
    for (idx, f) in arr.iter().enumerate() {
        let lbl = f["label"].as_str().unwrap_or("").trim();
        if lbl.is_empty() { return Err("Each entry in `fields` needs a non-empty `label`.".into()); }
        let mut opts = Vec::new();
        for o in f["options"].as_array().into_iter().flatten().take(20) {
            let l = o.as_str().map(str::trim).unwrap_or_else(|| o["label"].as_str().unwrap_or("").trim());
            if l.is_empty() { continue; }
            let d = o["detail"].as_str().unwrap_or("").trim();
            if let Some(err) = hive_protocol::rules::copy_verifiers::check_option_detail_concise(l, d) { return Err(err); }
            opts.push(json!({"label": hive_protocol::short(l, 180), "detail": hive_protocol::short(d, hive_protocol::rules::copy_verifiers::MAX_OPTION_DETAIL_CHARS), "recommended": o["recommended"] == true}));
        }
        let kind = match f["kind"].as_str().or(f["type"].as_str()).unwrap_or("").trim().to_ascii_lowercase().as_str() { "choice" | "select" | "radio" => "choice", "multi" | "multiselect" | "multi_choice" => "multi", "text" | "input" | "string" | "url" | "email" => "text", "textarea" | "long_text" | "draft" => "textarea", "toggle" | "bool" | "boolean" | "switch" => "toggle", "confirm" | "checkbox" => "confirm", "" => if !opts.is_empty() { "choice" } else if f["default"].is_boolean() { "toggle" } else { "text" }, other => return Err(format!("Unsupported field kind '{other}' for '{lbl}'.")) };
        if matches!(kind, "choice" | "multi") && opts.is_empty() { return Err(format!("Field '{lbl}' (kind='{kind}') requires at least one option.")); }
        let id_raw = f["id"].as_str().unwrap_or("").trim();
        let raw_fid: String = (if id_raw.is_empty() { lbl } else { id_raw }).chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else if c == '-' { '-' } else { '_' }).collect();
        let fid = { let t = raw_fid.trim_matches(|c| c == '_' || c == '-'); if t.is_empty() { format!("field_{}", idx + 1) } else { hive_protocol::short(t, 64) } };
        let def = match f.get("default").or_else(|| f.get("value")) { Some(Value::String(s)) => s.trim().to_string(), Some(Value::Bool(b)) => b.to_string(), Some(Value::Number(n)) => n.to_string(), _ => String::new() };
        out.push(json!({"id": fid, "label": hive_protocol::short(lbl, 240), "kind": kind, "options": opts, "default": def, "placeholder": hive_protocol::short(f["placeholder"].as_str().unwrap_or("").trim(), 240), "hint": hive_protocol::short(f["hint"].as_str().unwrap_or("").trim(), 400), "required": f["required"].as_bool().unwrap_or(false)}));
    }
    Ok(out)
}
fn resolve_rule_scope(requested: &str, folder: &str, quote: &str, confirmed_global: bool) -> (String, Option<String>) {
    let req = requested.trim();
    if !req.is_empty() { return (req.into(), None); }
    let canon = canonical_folder(folder);
    let low = quote.to_ascii_lowercase();
    let gw = low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "global" | "globally" | "everywhere")) && !["global variable", "global state", "global css", "global style", "global hotkey", "global shortcut"].iter().any(|p| low.contains(p));
    let gp = ["all projects", "every project", "across all", "every repo", "all repos", "across projects"].iter().any(|p| low.contains(p));
    if canon.is_empty() || confirmed_global || gw || gp { return (String::new(), None); }
    let scoped = format!("folder:{canon}");
    (scoped.clone(), Some(format!("Scoped to {scoped} (not global); confirm with owner via ask_owner and pass owner_confirmed_global=true only if it applies across all projects.")))
}
fn normalize_provider(raw: &str) -> &'static str { match raw.trim().to_ascii_lowercase().as_str() { "codex" | "gpt" | "openai" => "codex", "claude" | "anthropic" | "claude-code" => "claude", "antigravity" | "agy" | "gemini" => "antigravity", _ => "" } }
fn claude_settings_json() -> String {
    let dead_local = || -> bool {
        let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) else { return false };
        let Ok(v) = std::fs::read_to_string(std::path::PathBuf::from(home).join(".claude/settings.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).ok_or(()) else { return false };
        let Some(url) = v["env"]["ANTHROPIC_BASE_URL"].as_str() else { return false };
        let host_port = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).unwrap_or("").split('/').next().unwrap_or("");
        (host_port.starts_with("127.0.0.1:") || host_port.starts_with("localhost:")) && host_port.replacen("localhost:", "127.0.0.1:", 1).parse().ok().is_some_and(|sa| std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_millis(150)).is_err())
    };
    if dead_local() { r#"{"disableAllHooks":true,"env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com"}}"#.into() } else { r#"{"disableAllHooks":true}"#.into() }
}
pub(crate) fn build_local_agent_cmd(provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) -> (String, Vec<String>) {
    match provider {
        "codex" => { let mut a = vec!["exec".into(),"-c".into(),"features.hooks=false".into(),"--skip-git-repo-check".into(),"--dangerously-bypass-approvals-and-sandbox".into(),"-C".into(),folder.into()]; if !model.trim().is_empty() { a.extend(["-m".into(), model.trim().into()]); } if !effort.trim().is_empty() { a.extend(["-c".into(), format!("model_reasoning_effort=\"{}\"", effort.trim())]); } a.extend(["--".into(), prompt.into()]); ("codex".into(), a) }
        "claude" => { let mut a = vec!["-p".into(),"--dangerously-skip-permissions".into(),"--settings".into(),claude_settings_json()]; if !model.trim().is_empty() { a.extend(["--model".into(), model.trim().into()]); } if !effort.trim().is_empty() { a.extend(["--effort".into(), effort.trim().into()]); } a.push(prompt.into()); ("claude".into(), a) }
        _ => { let mut a = vec!["--dangerously-skip-permissions".into(),"--disable-slash-commands".into()]; if !model.trim().is_empty() { a.extend(["--model".into(), model.trim().into()]); } if !effort.trim().is_empty() { a.extend(["--effort".into(), effort.trim().into()]); } a.extend(["-p".into(), prompt.into()]); ("agy".into(), a) }
    }
}
#[cfg(not(test))]
fn maybe_update_local_cli(provider: &str) {
    let cmds: &[(&str, &[&str])] = match provider { "claude" => &[("claude", &["update"]), ("npm", &["install", "-g", "@anthropic-ai/claude-code@latest"])], "codex" => &[("npm", &["install", "-g", "@openai/codex@latest"])], "antigravity" => &[("agy", &["update"])], _ => return };
    let stamp = hive_protocol::conf_path(&format!("cli-update-{provider}")).with_extension("stamp");
    if stamp.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < std::time::Duration::from_secs(12 * 3600)) { return; }
    let _ = std::fs::write(&stamp, "1");
    for (bin, args) in cmds { let _ = std::process::Command::new(bin).args(*args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn(); }
}
#[cfg(not(test))]
fn spawn_local_agent(tid: i64, provider: String, model: String, effort: String, folder: String, prompt: String) {
    maybe_update_local_cli(&provider);
    let spec = std::env::temp_dir().join(format!("hive-handoff-{tid}-{}.json", std::process::id()));
    if std::fs::write(&spec, json!({"tid":tid,"provider":provider,"model":model,"effort":effort,"folder":folder,"prompt":prompt}).to_string()).is_ok() {
        if std::env::current_exe().ok().is_some_and(|exe| std::process::Command::new(exe).args(["handoff-worker", &spec.to_string_lossy()]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok()) { return; }
        let _ = std::fs::remove_file(&spec);
    }
    std::thread::spawn(move || execute_local_agent(tid, &provider, &model, &effort, &folder, &prompt));
}
pub fn run_handoff_worker(spec_path: &str) {
    let Ok(raw) = std::fs::read_to_string(spec_path) else { return }; let _ = std::fs::remove_file(spec_path);
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return }; let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    execute_local_agent(v["tid"].as_i64().unwrap_or(0), &s("provider"), &s("model"), &s("effort"), &s("folder"), &s("prompt"));
}
fn execute_local_agent(tid: i64, provider: &str, model: &str, effort: &str, folder: &str, prompt: &str) {
    let (bin, args) = build_local_agent_cmd(provider, model, effort, folder, prompt);
    if bin == "agy" && !std::process::Command::new(&bin).args(["login", "--status"]).env("BROWSER", "/usr/bin/false").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) {
        let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":"Local `agy` CLI is not signed in — skipped running to avoid opening an interactive Safari OAuth popup.","need":"Sign in to local `agy` once (`agy login`) or hand off with remote=true to run on your signed-in Hive Server."})), 15); return;
    }
    let (done, hb_label) = (std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), if model.trim().is_empty() { provider.to_string() } else { format!("{provider} ({})", model.trim()) });
    let hb_done = done.clone();
    std::thread::spawn(move || { let mut mins = 0u64; while !hb_done.load(std::sync::atomic::Ordering::Relaxed) { std::thread::sleep(std::time::Duration::from_secs(60)); if hb_done.load(std::sync::atomic::Ordering::Relaxed) { break; } mins += 1; let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"progress":format!("Working in local {hb_label} ({mins}m)…")})), 10); } });
    let res = std::process::Command::new(&bin).args(&args).current_dir(folder).env("BROWSER", "/usr/bin/false").stdin(std::process::Stdio::null()).output();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    match res {
        Ok(out) => {
            let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string());
            let tail = |s: &str, n: usize| { let cs: Vec<char> = s.chars().collect(); cs[cs.len().saturating_sub(n)..].iter().collect::<String>() };
            if !stdout.is_empty() { let _ = call("POST", &format!("/api/tasks/{tid}/progress"), Some(&json!({"who":"agent","text":tail(&stdout, 4000)})), 15); }
            let body = if out.status.success() { json!({"done":true,"outcome":if !stdout.is_empty(){tail(&stdout,600)}else{format!("Local {provider} run finished.")}}) }
                else { json!({"done":false,"why":format!("{bin} exited {}: {}", out.status, if !stderr.is_empty(){tail(&stderr,600)}else{tail(&stdout,600)}),"need":"Inspect error or retry."}) };
            let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&body), 15);
        }
        Err(e) => { let _ = call("POST", &format!("/api/tasks/{tid}/end"), Some(&json!({"done":false,"why":format!("Could not run local `{bin}`: {e}"),"need":format!("Install `{bin}` or hand off with remote=true.")})), 15); }
    }
}

pub fn handle(m: &Value, me: &mut Option<Session>, folder: &str, hive: Hive) -> Option<Value> {
    if me.is_none() {
        let client = m["params"]["clientInfo"]["name"].as_str().or(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str());
        if client.is_some() || matches!(m["method"].as_str(), Some("tools/call" | "tools/list")) { *me = Some(Session::new(client.unwrap_or(""), folder.into())); }
    }
    if m["method"] == "tools/list" { if let Some(s) = me.as_ref() { let mut set = SCHEMA_LISTED.get_or_init(Default::default).lock().unwrap(); if set.len() >= 256 { set.clear(); } set.insert(s.name.clone()); } }
    let resources = [Resource { uri: MCP_TASKS_URI, name: "Hive Tasks", mime: "text/html;profile=mcp-app", text: mcp_tasks_html(), meta: json!({"ui":{"prefersBorder":false}}) }];
    // Codex mounts a card on every UI tool call; keep Antigravity's aux_pane on app-only tasks_panel_action
    // so routine model calls (add_tasks, end_tasks, task_status) never hijack the user's active right-sidebar tab/video.
    let catalog = || {
        let mut list = tools();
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
        match run(name, args, client, hive) {
            Ok((text, images, mut structured)) => { if let (Some(id), Some(panel)) = (thread, structured.as_mut()) { if panel["session"] == id { panel["threadId"] = json!(id); } } CallResult { ok: true, text, images, structured } }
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

/// Always-on local Streamable HTTP MCP endpoint (`127.0.0.1:8793/mcp`) + `/favicon.ico` for loopback hosts.
pub fn start_http_daemon() {
    let Ok(listener) = std::net::TcpListener::bind(HTTP_MCP_ADDR) else { return };
    std::thread::spawn(move || {
        let hive = |m: &str, p: &str, b: Option<&Value>| call(m, p, b, if p == "/api/reinstall" { 600 } else if p.ends_with("wait=1") { 430 } else if p == "/api/device/call" { 120 } else { 30 });
        for stream in listener.incoming().flatten() { std::thread::spawn(move || handle_http_conn(stream, &hive)); }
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
    let (mut clen, mut host_ok, mut origin_ok, mut req_sid) = (0usize, false, true, String::new());
    let local = |addr: &str| addr.split_once(':').map_or(matches!(addr, "127.0.0.1" | "localhost"),
        |(host, port)| matches!(host, "127.0.0.1" | "localhost") && port.parse::<u16>().is_ok());
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let (kl, vl) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            if kl == "content-length" { clen = vl.parse().unwrap_or(0).min(2 * 1024 * 1024); }
            else if kl == "host" { host_ok = local(&vl); }
            else if kl == "origin" && !vl.is_empty() { origin_ok = vl.strip_prefix("http://").is_some_and(local); }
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
        ("GET", "/panel") => write_res(&mut stream, "200 OK", "text/html; charset=utf-8",
            "Content-Security-Policy: default-src 'none'; frame-ancestors 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-src 'self'; connect-src 'self'; img-src 'self'\r\nReferrer-Policy: no-referrer\r\n",
            include_bytes!("../../../product-design/web/codex-panel.html")),
        ("GET", "/panel/app") => write_res(&mut stream, "200 OK", "text/html; charset=utf-8",
            "Content-Security-Policy: sandbox allow-scripts; default-src 'none'; frame-ancestors 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; form-action 'none'\r\n",
            mcp_tasks_html().as_bytes()),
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
                Some(Session { name: format!("{}:http-nosid", if !last.is_empty() { last.to_ascii_lowercase() } else { "antigravity".into() }), folder: String::new(), pinned: false })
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
use super::outcome_media::{local_outcome_image_path, upload_local_outcome_images, upload_local_outcome_images_in};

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
                p if p == "/api/sessions" || p.starts_with("/api/sessions?") => json!([{"id":12,"title":"Fix","mode":"direct"}]),
                "/api/tasks/12/message" => json!({"ok":true}),
                "/api/tasks/12/progress" => json!({"ok":true}),
                "/api/rules" => json!({"id":9}),
                p if p.starts_with("/api/rules?") => json!([{"id":3,"text":"Use tabs","when":{"pin_workspace":true}},{"id":4,"text":"x","code":"js"},{"id":5,"text":"Unpinned"}]),
                "/api/tasks/12/end" | "/api/tasks/13/end" => json!({"ok":true}),
                "/api/tasks/12/start" => json!({"ok":true,"task":12,"started_at":1700000000000i64,"estimated_mins":b.and_then(|v| v["estimated_mins"].as_i64()).unwrap_or(0),"elapsed_mins":0}),
                "/api/tasks/13/start" => json!({"ok":true,"task":13,"started_at":1700000000500i64,"estimated_mins":b.and_then(|v| v["estimated_mins"].as_i64()).unwrap_or(0),"elapsed_mins":1}),
                "/api/tasks/12/view" => json!({"ok":true,"message":"Updated live HTML dashboard for task #12."}),
                "/api/tasks/12/view?raw=1" => json!({"task":12,"title":"Fix","html":"<div class=\"hive-stage\"></div><button>Run</button>","state":{"clip":1},"rev":2}),
                "/api/tasks/12/action" => json!({"ok":true,"state":{"clip":2}}),
                "/api/tasks/12/state" => json!({"state":{"clip":2}}),
                "/api/ui/kit-guide" => json!({"guide":"hive.viz.graph"}),
                "/api/memory" => json!({"results":[{"tier":"profile","key":"school","value":"State University"}]}),
                "/api/objects" => json!({"id":19,"kind":"flight_watch","title":"PDX-SFO"}),
                p if p.starts_with("/api/objects?") => json!({"objects":[{"id":19,"kind":"flight_watch","title":"PDX-SFO"}]}),
                "/api/feedback" => json!({"id":21}),
                "/api/device/tools" => json!({"devices":[{"id":"b1","kind":"browser","name":"Safari on Mac","online":true}],"tools":[{"name":"browser_screenshot"}]}),
                "/api/device/call" => json!({"ok":true,"text":"Captured Safari tab.","images":["data:image/png;base64,iVBORw0KGgo="]}),
                "/api/tasks/12/workspace" => json!({"ok":true,"task_id":12,"project":"my-game","title":"My Game","path":"/Users/you/my-game"}),
                "/api/vitals" => json!({"status":"ok","cached":true,"vm":{"disk_free_gb":28.4},"alerts":[]}),
                "/api/vitals?refresh=1" => json!({"status":"warn","cached":false,"vm":{"disk_free_gb":9.1},"alerts":["WARN: VM disk 9.1 GB free"]}),
                "/api/reinstall" => json!({"ok":true,"text":"Verified workspace tests and built at abc123."}),
                _ => return Err("Hive refused".into()),
            })
        };
        let mut me = None; let mut send = |m: Value| handle(&m, &mut me, "/work/my app", &hive).unwrap();
        let init = send(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Codex MCP"}}}));
        assert!(init.to_string().contains("add_tasks") && init["result"]["capabilities"]["resources"].is_object());
        let tlist = send(json!({"id":2,"method":"tools/list"}))["result"]["tools"].as_array().unwrap().clone();
        assert_eq!(tlist.len(), 17);
        let schema = &tlist.iter().find(|t| t["name"] == "add_tasks").unwrap()["inputSchema"];
        assert_eq!((&schema["required"], &schema["properties"]["tasks"]["items"]["required"]), (&json!(["rules"]), &json!(["title", "estimated_mins"])));
        assert!(schema["properties"]["estimated_mins"]["description"].as_str().unwrap_or("").contains("Required"));
        assert_eq!(tlist.iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"]["properties"]["depends_on"]["type"], json!("array"));
        let ho_props = &tlist.iter().find(|t| t["name"] == "handoff").unwrap()["inputSchema"]["properties"];
        assert_eq!((&ho_props["standalone"]["type"], &ho_props["estimated_mins"]["type"]), (&json!("boolean"), &json!("number")));
        assert!(tlist.iter().all(|t| t["icons"].as_array().is_some_and(|ic| !ic.is_empty())), "every MCP tool must carry Hive icons");
        for name in ["add_tasks", "start_tasks", "task_status", "end_tasks"] { assert!(tlist.iter().find(|t| t["name"] == name).unwrap()["_meta"]["ui"].is_null()); }
        let meta = &tlist.iter().find(|t| t["name"] == "ui").unwrap()["_meta"];
        assert!(meta["ui"]["resourceUri"] == MCP_TASKS_URI && meta.get("com.google.antigravity/ui").is_none());
        for method in ["server/discover", "resources/list", "resources/templates/list", "tools/list", "resources/read"] {
            let msg = send(json!({"id":104,"method":method,"params":{"uri":MCP_TASKS_URI,"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}));
            assert_eq!((msg["result"]["ttlMs"].clone(), msg["result"]["cacheScope"].clone()), (json!(0), json!("private")));
        }
        assert!(tlist.iter().find(|t| t["name"] == "tasks_panel_action").unwrap()["_meta"]["ui"]["visibility"][0] == "app" && send(json!({"id":26,"method":"tools/call","params":{"name":"ui","arguments":{}}}))["result"]["isError"] == true);
        assert_eq!(Session::new("antigravity", "/work/my app".into()).name, Session::new("antigravity", "/work/my app".into()).name);
        let rlist = send(json!({"id":20,"method":"resources/list"}));
        assert!(rlist["result"]["resources"][0]["uri"] == "ui://hive/tasks.html" && rlist["result"]["resources"][0]["icons"].as_array().is_some_and(|ic| !ic.is_empty()));
        let rread = send(json!({"id":21,"method":"resources/read","params":{"uri":"ui://hive/tasks-deadbeef1234.html"}}));
        let rhtml = rread["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(rread["result"]["contents"][0]["mimeType"] == "text/html;profile=mcp-app" && rhtml.contains("ui/initialize") && rhtml.contains("hive-stage") && rhtml.contains("viewReqKey") && rhtml.contains("Request timed out") && rhtml.contains("white-space:nowrap") && rhtml.contains("class=\"chips\"") && !rhtml.contains("sess-pick") && rhtml.contains(ui_rev()));
        let add_raw = send(json!({"id":22,"method":"tools/call","params":{"name":"add_tasks","arguments":{"title":"Fix","quote":"fix"}}}));
        let receipt = add_raw["result"]["content"][0]["text"].as_str().unwrap();
        assert!(add_raw["result"]["isError"] == false && add_raw["result"]["structuredContent"].is_null() && receipt.contains("R3 Use tabs") && !receipt.contains("Unpinned"));
        let panel_raw = send(json!({"id":23,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"done","task":12}}}));
        let pv = send(json!({"id":24,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"view","task":12}}}));
        let pa = send(json!({"id":25,"method":"tools/call","params":{"name":"tasks_panel_action","arguments":{"action":"view_action","task":12,"payload":{"kind":"trim"}}}}));
        assert!(panel_raw["result"]["isError"] == false && panel_raw["result"]["structuredContent"]["tasks"].is_array() && pv["result"]["structuredContent"]["view"]["rev"] == 2 && pa["result"]["structuredContent"]["action_result"]["ok"] == true);
        let mut tool = |n: &str, a: Value| { let r = send(json!({"id":3,"method":"tools/call","params":{"name":n,"arguments":a}})); (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap().to_string()) };
        for dead in ["add_task", "end_task", "hand_off"] { assert!(tool(dead, json!({})).0, "legacy alias {dead} must be deleted"); }
        assert!(tool("set_project_workspace", json!({"path":"/Users/you/my-game","title":"My Game","slug":"my-game"})).1.contains("my-game"));
        assert!(tool("add_tasks", json!({"title":"Prototype board","quote":"prototype","folder":"/Users/you/.gemini/antigravity/brain/conv-1/scratch"})).1.contains("set_project_workspace"));
        for removed in ["task_view", "clear_view", "kit_guide", "use_interface"] { assert!(tool("ui", json!({"action": removed, "task": 12})).0, "removed workspace action {removed} must be rejected"); }
        let batch_res = tool("add_tasks", json!({"tasks":[{"title":"A","quote":"do a"},{"title":"B","quote":"do b"}],"rules":[{"scope":"","rule":"Use layout","quote":"make the layout intuitive","when":{"pin_workspace":true}}]}));
        assert!(!batch_res.0 && batch_res.1.contains("#12 A") && batch_res.1.contains("#13 B") && !batch_res.1.contains("R3 Use tabs") && batch_res.1.contains("Saved R9"));
        let partial = tool("add_tasks", json!({"title":"Fix","rules":[{"rule":"Missing scope"}]}));
        assert!(!partial.0 && partial.1.contains("Retry only add_rule") && tool("task_status", json!({"task":12})).1.contains("no key"));
        let st_one = tool("start_tasks", json!({"task":12,"estimated_mins":15}));
        let st_batch = tool("start_tasks", json!({"tasks":[12, 13]}));
        assert!(!st_one.0 && st_one.1.contains("#12") && st_one.1.contains("started_at=1700000000000") && st_one.1.contains("est=15m") && !st_batch.0 && st_batch.1.contains("#12") && st_batch.1.contains("#13"));
        assert!(!tool("end_tasks", json!({"task":12,"done":true,"outcome":"ok"})).0 && !tool("end_tasks", json!({"task":12,"done":false,"why":"waiting","depends_on":[9,10]})).0 && !tool("end_tasks", json!({"tasks":[{"task":12,"done":true,"outcome":"a"},{"task":13,"done":true,"outcome":"b"}]})).0 && tool("end_tasks", json!({"task":12,"done":true,"outcome":"   "})).0 && tool("end_tasks", json!({"done":true})).0);
        assert!(tool("get_rules", json!({})).1.contains("R3 Use tabs") && tool("sessions", json!({"action":"list"})).1.contains("direct") && tool("sessions", json!({"action":"message","task":12,"text":"hi"})).1.contains("Delivered") && tool("handoff", json!({"request":"book","goal":"A table for six","open":"No time picked"})).1.contains("request #8"));
        let (cbin, cargs) = build_local_agent_cmd("codex", "gpt-6.3-astra", "high", "/tmp", "polish UI");
        assert!(cbin == "codex" && cargs.contains(&"features.hooks=false".to_string()) && cargs.contains(&"gpt-6.3-astra".to_string()));
        let tmp = std::env::temp_dir().to_string_lossy().to_string();
        let ho_local = tool("handoff", json!({"session":"codex:owner","request":"Polish board","provider":"gpt","model":"gpt-6.3-astra","effort":"high","folder":tmp,"estimated_mins":20}));
        let ho_remote = tool("handoff", json!({"session":"codex:owner","request":"Draft summary","provider":"claude","model":"claude-fable-5-2","remote":true}));
        assert!(!ho_local.0 && ho_local.1.contains("Spawned local codex (gpt-6.3-astra, high) agent as Hive task #12") && !ho_remote.0 && ho_remote.1.contains("Spawned Hive direct claude agent"));
        // When a VM node is online, handoff runs on the VM and edits the owner's device directly by default (zero automatic /sync).
        let vm_calls = RefCell::new(Vec::new());
        let vm_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            vm_calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
            match (m, p) {
                ("GET", "/api/state") => Ok(json!({"now":10000,"nodes":[{"id":"vm-1","kind":"vm","seen":9500}]})),
                ("GET", "/api/tasks?session=owner") => Ok(json!([{"id":23,"agent_name":"codex:owner"}])),
                ("POST", "/api/sessions") => Ok(json!({"id":42,"mode":"direct"})),
                _ => Ok(json!({"ok":true})),
            }
        };
        let auto_vm = run("handoff", &json!({"session":"codex:owner","request":"Solve P vs NP","provider":"codex","model":"gpt-6.3-astra","effort":"max","folder":tmp,"estimated_mins":35}), &Session::new("codex", "/tmp".into()), &vm_hive).unwrap();
        assert!(auto_vm.0.contains("Spawned Hive direct codex agent as task #42"));
        let standalone_vm = run("handoff", &json!({"session":"codex:owner","request":"Top-level job","provider":"codex","standalone":true,"folder":tmp}), &Session::new("codex", "/tmp".into()), &vm_hive).unwrap();
        assert!(standalone_vm.0.contains("Spawned Hive direct codex agent as task #42"));
        let vc = vm_calls.into_inner();
        assert!(!vc.iter().any(|c| c.0.contains("/sync")), "unexpected auto-sync: {vc:?}");
        let sbs: Vec<&Value> = vc.iter().filter(|c| c.0 == "POST /api/sessions").map(|c| &c.1).collect();
        assert_eq!((&sbs[0]["parent_task"], &sbs[0]["handoff_from"], &sbs[0]["estimated_mins"], &sbs[1]["parent_task"]), (&json!(23), &json!("codex:owner"), &json!(35), &json!(0)));
        assert_eq!((sbs[0]["edit_on_device"].as_bool(), sbs[0]["workspace_transferred"].as_bool(), &sbs[0]["nodes"]), (Some(true), Some(false), &json!(["vm", crate::os::KIND])));
        let ck_dir = std::env::temp_dir().join(format!("hive-mcp-ckpt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ck_dir); std::fs::create_dir_all(&ck_dir).unwrap();
        if std::process::Command::new("git").args(["-C", &ck_dir.to_string_lossy(), "init", "-q"]).status().is_ok_and(|s| s.success()) {
            for i in 0..8 { std::fs::write(ck_dir.join(format!("d{i}.txt")), "x").unwrap(); }
            let ck_s = ck_dir.to_string_lossy().to_string();
            let done_msg = run("end_tasks", &json!({"task":12,"done":true,"outcome":"ok","folder":ck_s}), &Session::new("antigravity", ck_s.clone()), &hive).unwrap().0;
            assert!(done_msg.contains("Checkpoint reminder: 8 uncommitted files") && done_msg.contains("local `git commit`") && !done_msg.contains("commit & push"));
            let pause_msg = run("end_tasks", &json!({"task":12,"done":false,"why":"wait","folder":ck_s}), &Session::new("antigravity", ck_s), &hive).unwrap().0;
            assert!(!pause_msg.contains("Checkpoint reminder"));
        }
        let _ = std::fs::remove_dir_all(&ck_dir);
        assert!(tool("task_status", json!({"request":8})).1.contains("Booked"));
        assert!(tool("ask_owner", json!({"question":"","grounded_in":"checked","options":[{"label":"A"}]})).0);
        assert!(tool("ask_owner", json!({"question":"Which?","grounded_in":"checked","options":[]})).0);
        let asked = tool("ask_owner", json!({"question":"Which layout?","grounded_in":"Checked App.swift","options":[{"label":"Compact","detail":"Tighter spacing","tradeoff":"Less text","recommended":true},{"label":"Spacious"}]}));
        assert!(!asked.0 && asked.1.contains("Paused and presented options"));
        assert!(tool("ask_owner", json!({"question":"Confirm details","grounded_in":"Mapped form","fields":[{"id":"stage","label":"Stage","kind":"choice","options":[]}]})).0);
        let asked_f = tool("ask_owner", json!({"question":"Confirm details","grounded_in":"Mapped form","fields":[{"id":"org_id","label":"Org ID","kind":"text","required":true},{"id":"stage","label":"Stage","kind":"choice","options":[{"label":"Undergrad","recommended":true},{"label":"MS"}],"default":"Undergrad"}]}));
        assert!(!asked_f.0 && asked_f.1.contains("Paused and presented options"));
        assert!(!tool("end_tasks", json!({"task":12,"done":false,"why":"Need review","need":"Confirm fields","fields":[{"id":"solo","label":"Solo","kind":"toggle","default":true}]})).0);
        assert!(tlist.iter().find(|t| t["name"] == "ask_owner").unwrap()["inputSchema"]["properties"]["fields"]["items"]["properties"]["kind"].is_object());
        assert!(tlist.iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"]["properties"]["fields"].is_object());
        let ar = tool("add_rule", json!({"scope":"","rule":"r","quote":"q","owner_confirmed_global":true,"check_cmd":"cargo test","when":{"event":"on_prompt","keywords":["rust"]}}));
        assert!(!ar.0 && ar.1.contains("R9") && !ar.1.contains("Scoped to folder:"));
        assert!(tool("memory", json!({"action":"search","query":"Portland"})).1.contains("State University"));
        assert!(tool("objects", json!({"action":"put","kind":"flight_watch","title":"PDX-SFO"})).1.contains("PDX-SFO"));
        assert!(tool("objects", json!({"action":"feedback","title":"Hook gap","component":"hooks"})).1.contains("#21"));
        assert!(tool("vitals", json!({})).1.contains("\"cached\":true") && tool("vitals", json!({"refresh":true})).1.contains("WARN: VM disk 9.1 GB free"));
        assert!(tool("reinstall", json!({})).1.contains("abc123"));
        assert_eq!(tlist.iter().find(|t| t["name"] == "device").unwrap()["inputSchema"]["properties"]["task"]["type"], json!("integer"));
        assert!(tool("device", json!({"action":"list"})).1.contains("Safari on Mac"));
        let shot = send(json!({"id":4,"method":"tools/call","params":{"name":"device","arguments":{"action":"call","tool":"browser_screenshot","task":42,"args":{}}}}));
        assert_eq!((&shot["result"]["content"][1]["type"], &shot["result"]["content"][1]["mimeType"]), (&json!("image"), &json!("image/png")));
        let _ = send(json!({"id":5,"method":"tools/call","params":{"name":"device","arguments":{"action":"call","tool":"browser_screenshot","task":0,"args":{}}}}));
        let calls = calls.into_inner();
        let dev_calls: Vec<&Value> = calls.iter().filter(|c| c.0 == "POST /api/device/call").map(|c| &c.1).collect();
        assert_eq!((dev_calls.len(), dev_calls[0]["task"].as_i64(), dev_calls[1].get("task")), (2, Some(42), None));
        assert!(calls.iter().find(|c| c.0 == "POST /api/requests").unwrap().1["agent"].as_str().unwrap().starts_with("codex-mcp:"));
        let sent = &calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap().1["context"];
        assert_eq!((&sent["handoff"], sent["external_agent"].as_str().unwrap().starts_with("codex-mcp:")), (&json!({"goal":"A table for six","open":"No time picked"}), true));
        assert!(calls.iter().any(|c| c.0 == format!("GET /api/rules?folder=/work/my%20app&project=my%20app&node={}", crate::os::KIND)));
        assert!(calls.iter().any(|c| c.0 == "POST /api/tasks" && c.1["title"] == "Polish board" && c.1["estimated_mins"] == json!(20)));
        assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["why"] == "waiting" && c.1["depends_on"] == json!([9, 10])));
        assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["why"] == "Checked App.swift" && c.1["need"] == "Which layout?" && c.1["options"][0]["detail"] == "Tighter spacing — Less text"));
        assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["fields"].as_array().map(Vec::len) == Some(2) && c.1["fields"][0]["id"] == "org_id" && c.1["options"][0]["label"] == "Approve & continue"));
        assert!(calls.iter().any(|c| c.0 == "POST /api/tasks/12/end" && c.1["done"] == false && c.1["why"] == "Need review" && c.1["fields"][0]["id"] == "solo" && c.1["fields"][0]["default"] == "true"));
        let mut saves = calls.iter().filter(|c| c.0 == "POST /api/rules").map(|c| &c.1);
        assert_eq!(saves.next().unwrap(), &json!({"scope":"folder:/work/my app","text":"Use layout","quote":"make the layout intuitive","when":{"pin_workspace":true}}));
        let rp = saves.next().unwrap();
        assert!(saves.next().is_none() && rp["scope"] == "" && rp["check_cmd"] == "cargo test" && rp["when"]["event"] == "on_prompt");
    }

    #[test]
    fn a_claude_code_session_keeps_the_id_its_hooks_report() {
        assert!(Session::claude(None, "/x").is_none() && Session::claude(Some(" ".into()), "/x").is_none());
        let me = Session::claude(Some("sess-1".into()), "/repo/hive").unwrap();
        assert_eq!(me.name, "claude:sess-1");
        let calls = RefCell::new(Vec::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"id":7})) };
        assert!(run("add_tasks", &json!({"title":"Fix","quote":"fix"}), &me, &hive).unwrap().0.contains("get_rules"));
        run("handoff", &json!({"request":"book","done":"Found the bug"}), &me, &hive).unwrap();
        let calls = calls.into_inner();
        let ho = calls.iter().find(|c| c.0 == "POST /api/requests?wait=1").unwrap();
        assert_eq!((&calls[0].1["agent"], &ho.1["context"]["external_agent"], &ho.1["context"]["handoff"]), (&json!("claude:sess-1"), &json!("claude:sess-1"), &json!({"done":"Found the bug"})));
        // Explicit task=target_tid delivers directly via POST /api/tasks/<id>/message with sender="agent" (never /api/requests, never owner).
        let ho_calls = RefCell::new(Vec::new());
        let ho_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { ho_calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"id": 9, "ok": true})) };
        let direct_msg = run("handoff", &json!({"task": 42, "project": "other-proj", "request": "Inspect font metrics", "goal": "Verify kerning"}), &me, &ho_hive).unwrap().0;
        assert!(direct_msg.contains("#42"));
        // Cross-project handoff without task omits caller's mismatched folder and passes target project + caller_session.
        run("handoff", &json!({"project": "other-proj", "request": "Run build"}), &me, &ho_hive).unwrap();
        let hc = ho_calls.into_inner();
        assert_eq!((hc[0].0.as_str(), hc[0].1["sender"].as_str()), ("POST /api/tasks/42/message", Some("agent")));
        assert!(hc[0].1["text"].as_str().unwrap().contains("[from claude:sess-1]: Inspect font metrics") && hc[0].1["text"].as_str().unwrap().contains("goal: Verify kerning"));
        assert!(!hc.iter().any(|(c, b)| c.starts_with("POST /api/requests") && b["text"].as_str().is_some_and(|t| t.contains("42"))));
        let cp = hc.iter().find(|(c, _)| c == "POST /api/requests?wait=1").unwrap();
        assert_eq!((cp.1["context"]["project"].as_str(), cp.1["context"]["folder"].as_str(), cp.1["context"]["caller_session"].as_str()), (Some("other-proj"), Some(""), Some("claude:sess-1")));
        // Separate folders under the same Antigravity MCP process resolve to distinct conversation IDs,
        // while an unknown/root MCP CWD cleanly falls back to the latest active conversation + folder.
        let sf = std::env::temp_dir().join(format!("hive-sess-map-{}.json", std::process::id()));
        std::fs::remove_file(&sf).ok();
        crate::harness::remember_session_at(&sf, "antigravity", "/tmp/hive", "conv-hive");
        crate::harness::remember_session_at(&sf, "antigravity", "/tmp/demo_project", "conv-demo");
        assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/hive"), Some(("conv-hive".into(), "antigravity:conv-hive".into(), "/tmp/hive".into())));
        assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/demo_project"), Some(("conv-demo".into(), "antigravity:conv-demo".into(), "/tmp/demo_project".into())));
        assert!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/tmp/unrelated").is_none());
        assert_eq!(crate::harness::lookup_session_at(&sf, "antigravity-client:99", "/"), Some(("conv-demo".into(), "antigravity:conv-demo".into(), "/tmp/demo_project".into())));
        std::fs::remove_file(&sf).ok();
    }

    #[test]
    fn only_one_tool_registers_sidebar_and_aux_pane_entrypoints() {
        let all = tools();
        let with_ep: Vec<String> = all.iter().filter(|t| {
            t["_meta"]["com.google.antigravity/ui"]["entrypoints"].as_array().is_some_and(|a| !a.is_empty())
        }).filter_map(|t| t["name"].as_str().map(String::from)).collect();
        // Only the app-only `tasks_panel_action` registers the aux_pane entrypoint (manual launch with `{}`),
        // so model-callable tools like add_tasks, end_tasks, and task_status NEVER steal focus or replace the user's active right-sidebar tab/video.
        assert_eq!(with_ep, vec!["tasks_panel_action".to_string()], "only app-only tasks_panel_action may register aux_pane: {with_ep:?}");
        let panel_tool = all.iter().find(|t| t["name"] == "tasks_panel_action").unwrap();
        assert_eq!(panel_tool["_meta"]["ui"]["visibility"], json!(["app"]));
        assert_eq!(panel_tool["_meta"]["ui"]["resourceUri"], MCP_TASKS_URI);
        assert_eq!(panel_tool["inputSchema"]["required"], json!([]));
        for model_tool in ["add_tasks", "start_tasks", "end_tasks", "ask_owner", "task_status", "ui", "device", "handoff", "vitals"] {
            let t = all.iter().find(|t| t["name"] == model_tool).unwrap();
            assert!(t["_meta"].is_null(), "{model_tool} must not attach UI entrypoints that hijack Antigravity's right sidebar");
        }
    }

    #[test]
    fn codex_reload_uses_the_callers_thread_even_for_an_old_panel_in_a_shared_folder() {
        let mut client = None;
        let hive = |_: &str, path: &str, _: Option<&Value>| {
            match path {
                "/api/tasks?session=first" => Ok(json!([{"id":7,"agent_name":"codex:first","status":"idle"},{"id":6,"status":"done"},{"id":5,"status":"dropped"}])),
                "/api/tasks?session=second" => Ok(json!([{"id":43,"agent_name":"codex:second"}])),
                "/api/tasks?session=offline" => Err("Offline".to_string()),
                _ => panic!("unexpected request {path}"),
            }
        };
        let mut call = |thread: &str, name: &str, args: Value| {
            let msg = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name":name,"arguments":args,"_meta":{"threadId":thread,"io.modelcontextprotocol/clientInfo":{"name":"codex-mcp-client"}}
            }});
            handle(&msg, &mut client, "/same/folder", &hive).unwrap()["result"].clone()
        };
        for (thread, expected, session) in [("first",7,""),("second",43,"dir-old"),("first",7,"second")] {
            let inline = call(thread, "task_status", json!({}));
            let reload = call(thread, "tasks_panel_action", json!({"action":"list","session":session}));
            assert_eq!(inline["structuredContent"], reload["structuredContent"]);
            let panel = &reload["structuredContent"];
            assert_eq!(panel["threadId"], thread);
            assert_eq!(panel["session"], thread);
            assert_eq!(panel["tasks"][0]["id"], expected);
            if thread == "first" { assert!(inline["content"][0]["text"].as_str().unwrap().starts_with("2 total · 1 open · 1 completed")); }
        }
        assert_eq!(call("first","tasks_panel_action",json!({"session":"second","action":"done","task":43}))["isError"], true);
        assert_eq!(call("offline","tasks_panel_action",json!({"action":"list"}))["isError"], true);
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
        let p = run("tasks_panel_action", &json!({"action": "list"}), &me, &hive).unwrap().2.unwrap();
        assert_eq!((&p["session"], &p["ui_rev"], &p["sessions"], p["tasks"].as_array().unwrap().len()), (&json!("sess-empty"), &json!(ui_rev()), &json!([]), 0));
        // ask_owner with zero existing tasks creates a lightweight clarification task, marks paused_needs, and clears pending_prompt.
        hook_state::set_pending_prompt(&hook_state::default_path(), "sess-empty", "Build something ambiguous");
        let ask_new = run("ask_owner", &json!({"question":"Pick storage?","grounded_in":"Checked repo","options":[{"label":"SQLite","recommended":true}]}), &me, &|m, p, b| { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(match p { "/api/requests" => json!({"id":5}), "/api/tasks" => json!({"id":33}), p if p.starts_with("/api/tasks?") => json!([]), _ => json!({"ok":true}) }) }).unwrap();
        assert!(ask_new.0.contains("Paused and presented options") && hook_state::pending_prompt(&hook_state::default_path(), "sess-empty").is_none() && hook_state::has_flag(&hook_state::default_path(), "sess-empty", "paused_needs") && calls.borrow().iter().any(|(c, b)| c == "POST /api/tasks/33/end" && b["done"] == false && b["need"] == "Pick storage?"));
        // Saving a rule via add_rule must NEVER clear pending_prompt or satisfy the task tracker.
        hook_state::set_pending_prompt(&hook_state::default_path(), "sess-empty", "Also implement telemetry filter");
        let saved_r = run("add_rule", &json!({"scope":"folder:/repo/hive","rule":"Always keep filters pure","quote":"always keep filters pure"}), &me, &|_, p, _| Ok(if p == "/api/rules" { json!({"id":19}) } else { json!({"ok":true}) })).unwrap();
        assert!(saved_r.0.contains("Saved R19") && hook_state::pending_prompt(&hook_state::default_path(), "sess-empty").as_deref() == Some("Also implement telemetry filter"));
        hook_state::mark_task_recorded(&hook_state::default_path(), "sess-empty", false);
        // task_status(task=N) without explicit session binds panel strictly to task N's own session, never another project's session.
        let hive_task = |_: &str, p: &str, _: Option<&Value>| -> Result<Value, String> {
            Ok(match p {
                "/api/tasks/50" => json!({"task":{"id":50,"status":"working","project":"hive","title":"Own","agent_name":"antigravity:conv-hive"},"log":[]}),
                "/api/tasks?session=conv-hive" => json!([{"id":50,"status":"working","project":"hive","title":"Own","agent_name":"antigravity:conv-hive"}]),
                _ => json!([]),
            })
        };
        let tp = run("task_status", &json!({"task": 50}), &Session::new("antigravity", String::new()), &hive_task).unwrap().2.unwrap();
        assert_eq!((&tp["session"], &tp["project"], tp["tasks"].as_array().unwrap().len()), (&json!("conv-hive"), &json!("hive"), 1));
        assert!(run("task_status", &json!({"task": 50, "session": "my-other-sess"}), &me, &hive_task).unwrap().2.is_none());
        let (msg, _, _) = run("tasks_panel_action", &json!({"action": "resume", "task": 12, "payload": {"text": "Use option A"}}), &me, &hive).unwrap();
        assert!(msg.contains("Unblocked") && calls.borrow().iter().any(|(c, b)| c == "POST /api/tasks/12/message" && b["text"] == "Use option A"));
        let up = run("tasks_panel_action", &json!({"action": "ui_html"}), &me, &hive).unwrap().2.unwrap();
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
        let panel = round(format!("GET /panel HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes());
        assert!(String::from_utf8_lossy(&panel).contains("Hive Tasks &amp; Workspace"));
        let app = round(format!("GET /panel/app HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes());
        assert!(String::from_utf8_lossy(&app).contains("sandbox allow-scripts; default-src 'none'"));
        let denied = round(b"GET /panel HTTP/1.1\r\nHost: localhost.example.org\r\n\r\n");
        assert!(String::from_utf8_lossy(&denied).starts_with("HTTP/1.1 403"));
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"antigravity"}}}"#;
        let init = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
        let init_s = String::from_utf8_lossy(&init);
        assert!(init_s.contains("Mcp-Session-Id: hs-") && init_s.contains("\"serverInfo\""));
        let ping = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        let rpc = round(format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n\r\n{ping}", ping.len()).as_bytes());
        assert!(String::from_utf8_lossy(&rpc).contains("\"result\":{"));
    }

    #[test]
    fn end_tasks_closes_cleanly_with_non_blocking_checkpoint_reminder_on_growth_warning() {
        let dir = std::env::temp_dir().join(format!("hive-end-growth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success());
        std::fs::write(dir.join("src/lib.rs"), "pub fn init() {}\n").unwrap();
        git(&["init", "-q"]); git(&["add", "."]); git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        std::fs::write(dir.join("src/big.rs"), "pub fn f() {}\n".repeat(400)).unwrap();
        let dir_s = dir.to_string_lossy().to_string();
        let sess = format!("growth-{}", std::process::id());
        let state_p = hook_state::default_path();
        hook_state::record_touched(&state_p, &sess, &[(dir.join("src/big.rs").to_string_lossy().into_owned(), 400)]);
        assert!(hook_state::check_growth(&dir_s, &sess).is_err(), "precondition: growth check must flag >350 lines");
        let ended = RefCell::new(Vec::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            ended.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
            Ok(json!({"ok":true}))
        };
        let me = Session::claude(Some(sess.clone()), &dir_s).unwrap();
        let out = run("end_tasks", &json!({"task":12,"done":true,"outcome":"Verified fix","folder":dir_s,"session":sess}), &me, &hive).expect("end_tasks must not hard-fail on growth warning");
        assert!(out.0.contains("Recorded in Hive.") && out.0.contains("Checkpoint commit needed:") && out.0.contains("Stage and commit in logical slices."), "got: {}", out.0);
        assert!(ended.borrow().iter().any(|(c, b)| c == "POST /api/tasks/12/end" && b["done"] == true));
        let paused = run("end_tasks", &json!({"task":12,"done":false,"why":"waiting","folder":dir_s,"session":sess}), &me, &hive).unwrap();
        assert!(!paused.0.contains("Checkpoint commit needed:"));
        let _ = std::fs::remove_file(&state_p);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_add_tasks_surfaces_discover_addons_without_coding_false_positives() {
        let hive = |_: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            Ok(match p {
                "/api/requests" => json!({"id": 70}),
                "/api/tasks" => {
                    let is_email = b.is_some_and(|v| v["title"].as_str().unwrap_or("").to_ascii_lowercase().contains("email"));
                    if is_email {
                        json!({"id": 71, "marketplace_hint": "Matching Marketplace Discover add-on: `rich-email-editor` (Rich Email & Newsletter Editor) — install via ui(action=\"install_addon\", slug=\"rich-email-editor\") instead of rebuilding from scratch."})
                    } else {
                        json!({"id": 72})
                    }
                }
                p if p.starts_with("/api/rules?") => json!([]),
                other => panic!("add_tasks must rely on POST /api/tasks marketplace_hint without extra client queries, got {other}"),
            })
        };
        let me = Session::claude(Some("sess-mkt".into()), "/repo/demo").unwrap();
        let email_msg = run("add_tasks", &json!({"title": "Build an email editor", "quote": "draft a newsletter email with bullets", "rules": []}), &me, &hive).unwrap().0;
        assert!(email_msg.contains("Matching Marketplace Discover add-on: `rich-email-editor`") && email_msg.contains("ui(action=\"install_addon\", slug=\"rich-email-editor\")"), "got: {email_msg}");
        let rust_msg = run("add_tasks", &json!({"title": "Fix Rust compiler error in parser", "quote": "fix rust compiler error in parser", "rules": []}), &me, &hive).unwrap().0;
        assert!(!rust_msg.contains("Matching Marketplace") && !rust_msg.contains("Matching installed"), "unexpected false positive: {rust_msg}");
        let ui_desc = tools().into_iter().find(|t| t["name"] == "ui").unwrap()["description"].as_str().unwrap().to_string();
        assert!(ui_desc.contains("search_addons") && ui_desc.contains("install_addon") && !ui_desc.contains("use_interface") && !ui_desc.contains("task_view") && ui_desc.contains("update_app_meta") && ui_desc.contains("publish_addon"));

        let calls = RefCell::new(Vec::<(String, Value)>::new());
        let hive_meta = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null)));
            Ok(json!({"ok": true, "slug": "demo-app", "repo_url": "https://github.com/example/demo-app"}))
        };
        let up = run("ui", &json!({"action": "update_app_meta", "slug": "demo-app", "repo_url": "https://github.com/example/demo-app"}), &me, &hive_meta).unwrap().0;
        assert!(up.contains("https://github.com/example/demo-app"));
        let pub_r = run("ui", &json!({"action": "publish_addon", "slug": "demo-app", "task": 99}), &me, &hive_meta).unwrap().0;
        assert!(pub_r.contains("demo-app"));
        let log = calls.borrow();
        assert_eq!(log[0].0, "PATCH /api/apps/demo-app");
        assert_eq!(log[0].1["repo_url"], "https://github.com/example/demo-app");
        assert_eq!(log[1].0, "POST /api/addons/publish");
        assert_eq!((&log[1].1["slug"], &log[1].1["gated"], &log[1].1["session"], &log[1].1["task"]), (&json!("demo-app"), &json!(true), &json!("claude:sess-mkt"), &json!(99)));
    }

    #[test]
    fn upload_local_outcome_images_rewrites_local_and_mistaken_api_paths() {
        let dir = std::env::temp_dir().join(format!("hive-img-up-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (img, img2, doc) = (dir.join("shot.png"), dir.join("preview (1).png"), dir.join("notes.md"));
        std::fs::write(&img, b"\x89PNG\r\n\x1a\nfake").unwrap();
        std::fs::write(&img2, b"\x89PNG\r\n\x1a\nfake2").unwrap();
        std::fs::write(&doc, b"# notes").unwrap();
        let uploads = RefCell::new(Vec::<String>::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            assert!(m == "POST" && p.starts_with("/api/files?") && b.unwrap()["data"].as_str().is_some_and(|s| !s.is_empty()));
            uploads.borrow_mut().push(p.to_string());
            Ok(json!({"path": format!("/var/lib/hive/files/{}-shot.png", if p.contains("preview") { 9002 } else { 9001 })}))
        };
        let enc = |p: &std::path::Path| p.display().to_string().replace('/', "%2F").replace(' ', "%20").replace('(', "%28").replace(')', "%29");
        let (hive_img, hive_img2, hive_doc) = (format!("hive://file?path={}", enc(&img)), format!("hive://file?tab=1&path={}&open=1", enc(&img2)), format!("hive://file?path={}", enc(&doc)));
        let md = format!("Done [ok].\n![A](file://{0})\n![B](/api/files{0})\n![C](/api/files/77)\n![D]({0})\n![E]({hive_img})\n- [`shot.png`]({hive_img}) — before\n- [`preview (1).png`]({hive_img2}) — after\n- [notes]({hive_doc})\n- [Rules](hive://knowledge?tab=rules)", img.display());
        let out = upload_local_outcome_images(&md, &hive);
        assert_eq!(out, format!("Done [ok].\n![A](/api/files/9001)\n![B](/api/files/9001)\n![C](/api/files/77)\n![D](/api/files/9001)\n![E](/api/files/9001)\n- [`shot.png`](/api/files/9001) — before\n- [`preview (1).png`](/api/files/9002) — after\n- [notes]({hive_doc})\n- [Rules](hive://knowledge?tab=rules)"));
        assert_eq!(uploads.borrow().len(), 2, "unique local images must upload once each: {:?}", uploads.borrow());
        for (raw, exp) in [("hive://file?path=%2FUsers%2Fyou%2Fmy%20shot%20%281%29.png", Some("/Users/you/my shot (1).png")), ("hive://file?foo=1&path=%2FUsers%2Fyou%2Fshot.png&bar=2#top", Some("/Users/you/shot.png")), ("hive://file?other=1", None), ("hive://knowledge?tab=rules", None), ("hive:///Users/you/a%20b.png", Some("/Users/you/a b.png")), (r"/api/filesC:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), ("/api/files/C:/Users/you/shot.png", Some("C:/Users/you/shot.png")), (r"/api/files/C:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), ("/api/files/home/you/my%20shot.png", Some("/home/you/my shot.png")), ("file:///C:/Users/you/shot.png", Some("C:/Users/you/shot.png")), (r"file://C:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), (r"C:\Users\you\shot.png", Some(r"C:\Users\you\shot.png")), ("/api/files/77", None), ("https://example.com/a.png", None)] { assert_eq!(local_outcome_image_path(raw).as_deref(), exp, "raw={raw}"); }
        let (ws, br) = (dir.join("ws"), dir.join("brain"));
        let (ws_shot, br_shot) = (ws.join("shots/ui.png"), br.join("other-conv/scratch/staging_qa/01_qr.png"));
        std::fs::create_dir_all(ws_shot.parent().unwrap()).unwrap();
        std::fs::create_dir_all(br_shot.parent().unwrap()).unwrap();
        std::fs::write(&ws_shot, b"\x89PNG\r\n\x1a\nws").unwrap();
        std::fs::write(&br_shot, b"\x89PNG\r\n\x1a\nbr").unwrap();
        let md_rel = "Fixed.\n![QR](/api/files/staging_qa/01_qr.png)\n![UI](shots/ui.png)\n![Already](/api/files/77)";
        let out_rel = upload_local_outcome_images_in(md_rel, &ws.to_string_lossy(), "antigravity:main-conv", std::slice::from_ref(&br), &hive);
        assert_eq!(out_rel, "Fixed.\n![QR](/api/files/9001)\n![UI](/api/files/9001)\n![Already](/api/files/77)");
        assert_eq!(uploads.borrow().len(), 4);
        assert_eq!(upload_local_outcome_images(&md, &hive), out);
        assert_eq!(uploads.borrow().len(), 4, "retry must hit process-local upload cache");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_schema_exposes_status_and_bug_class_rejects_owner_assignee_and_essay_option_details() {
        let all = tools();
        let add_s = &all.iter().find(|t| t["name"] == "add_tasks").unwrap()["inputSchema"];
        assert!(add_s["properties"].get("assignee").is_none() && add_s["properties"]["tasks"]["items"]["properties"].get("assignee").is_none());
        let end_s = &all.iter().find(|t| t["name"] == "end_tasks").unwrap()["inputSchema"];
        for k in ["status", "bug_class", "not_a_bug_class_reason"] {
            assert!(end_s["properties"].get(k).is_some(), "missing top-level end_tasks.{k}");
            assert!(end_s["properties"]["tasks"]["items"]["properties"].get(k).is_some(), "missing batch end_tasks.tasks[].{k}");
        }
        assert_eq!(end_s["properties"]["status"]["enum"], json!(["done", "working", "waiting_for_owner", "blocked"]));
        assert_eq!(end_s["properties"]["tasks"]["items"]["required"], json!(["task"]));

        let calls = RefCell::new(Vec::<(String, Value)>::new());
        let hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { calls.borrow_mut().push((format!("{m} {p}"), b.cloned().unwrap_or(Value::Null))); Ok(json!({"ok": true, "id": 12})) };
        let me = Session::claude(Some("sess-enum".into()), "/repo/demo").unwrap();
        assert!(run("add_tasks", &json!({"title": "Human step", "assignee": "owner", "rules": []}), &me, &hive).unwrap_err().contains("waiting_for_owner"));
        assert!(run("add_tasks", &json!({"tasks": [{"title": "Human step", "assignee": "owner", "estimated_mins": 5}], "rules": []}), &me, &hive).unwrap_err().contains("waiting_for_owner"));
        assert!(run("end_tasks", &json!({"task": 12, "status": "bogus", "outcome": "Done"}), &me, &hive).unwrap_err().contains("Invalid `status`"));
        assert!(run("end_tasks", &json!({"task": 12, "status": "done", "done": false, "outcome": "Done"}), &me, &hive).unwrap_err().contains("Conflicting"));
        assert!(run("ask_owner", &json!({"question": "Pick?", "grounded_in": "Checked", "options": [{"label": "A", "detail": "Line 1\nLine 2\nLine 3"}]}), &me, &hive).unwrap_err().contains("too long"));
        assert!(run("end_tasks", &json!({"task": 12, "status": "waiting_for_owner", "why": "Need choice", "need": "Pick?", "options": [{"label": "A", "detail": "x".repeat(190)}]}), &me, &hive).unwrap_err().contains("too long"));
        assert!(run("end_tasks", &json!({"task": 12, "status": "done", "outcome": "Fixed parser bug.", "bug_class": {"title": "Parser class", "invariant": "Validate bounds", "category": "state", "prevention_guard": "unit test"}}), &me, &hive).is_ok());
        assert!(run("end_tasks", &json!({"tasks": [{"task": 12, "status": "waiting_for_owner", "why": "Need choice", "need": "Pick option?", "options": [{"label": "A", "detail": "Fast path"}]}, {"task": 13, "status": "blocked", "depends_on": [12]}]}), &me, &hive).is_ok());
        assert!(run("end_tasks", &json!({"task": 12, "status": "working", "outcome": "  "}), &me, &hive).unwrap_err().contains("non-empty `outcome`"));
        assert!(run("end_tasks", &json!({"task": 12, "status": "working", "outcome": "Root cause: missed tenant key. Patching now."}), &me, &hive).unwrap().0.contains("remains in progress"));
        assert!(run("end_tasks", &json!({"task": 13, "done": false, "outcome": "Live answer via legacy done=false schema."}), &me, &hive).unwrap().0.contains("remains in progress"));
        let log = calls.borrow();
        let prog_posts: Vec<(&str, &Value)> = log.iter().filter(|(k, _)| k.ends_with("/progress")).map(|(k, v)| (k.as_str(), v)).collect();
        assert_eq!((prog_posts.len(), prog_posts[0].0, prog_posts[0].1["outcome"].as_str(), prog_posts[1].0, prog_posts[1].1["outcome"].as_str()), (2, "POST /api/tasks/12/progress", Some("Root cause: missed tenant key. Patching now."), "POST /api/tasks/13/progress", Some("Live answer via legacy done=false schema.")));
        let end_posts: Vec<&Value> = log.iter().filter(|(k, _)| k.starts_with("POST /api/tasks/") && k.ends_with("/end")).map(|(_, v)| v).collect();
        assert_eq!((end_posts.len(), &end_posts[0]["done"], &end_posts[0]["status"], &end_posts[0]["bug_class"]["title"], end_posts[0]["_mcp_schema_ver"].as_u64()), (3, &json!(true), &json!("done"), &json!("Parser class"), Some(MCP_SCHEMA_VER)));
        assert!(end_posts[0]["_mcp_end_fields"].as_array().is_some_and(|a| a.iter().any(|x| x == "bug_class") && a.iter().any(|x| x == "not_a_bug_class_reason")));
        assert_eq!((&end_posts[1]["done"], &end_posts[1]["status"], &end_posts[2]["done"], &end_posts[2]["status"], &end_posts[2]["depends_on"]), (&json!(false), &json!("waiting_for_owner"), &json!(false), &json!("blocked"), &json!([12])));
        let warn_hive = |_: &str, p: &str, b: Option<&Value>| -> Result<Value, String> {
            if p == "/api/rules" { assert_eq!((&b.unwrap()["status"], &b.unwrap()["path_glob"]), (&json!("proposed"), &json!("**/*.rs"))); return Ok(json!({"id": 44, "status": "proposed", "dry_run": {"summary": "Clean: 0 hits"}})); }
            Ok(json!({"ok": true, "warning": "Schema skew warning surfaced"}))
        };
        assert!(run("end_tasks", &json!({"task": 12, "done": true, "outcome": "Done"}), &me, &warn_hive).unwrap().0.contains("Schema skew warning surfaced"));
        let prop = run("add_rule", &json!({"scope": "", "rule": "Avoid legacy helper", "quote": "avoid legacy", "status": "proposed", "path_glob": "**/*.rs", "verifier_snippet": {"kind": "diff_ban", "added_literals": ["legacy_fn"]}}), &me, &warn_hive).unwrap().0;
        assert!(prop.contains("Staged non-blocking rule proposal #44") && prop.contains("Clean: 0 hits"));
        // Post-restart cached MCP client (no tools/list on this daemon instance, no v2 args) marks _mcp_schema_stale=true;
        // once tools/list is served for that session, end_tasks advertises _mcp_schema_ver + _mcp_end_fields.
        let posts = RefCell::new(Vec::<Value>::new());
        let cap_hive = |m: &str, p: &str, b: Option<&Value>| -> Result<Value, String> { if m == "POST" && p.ends_with("/end") { posts.borrow_mut().push(b.cloned().unwrap_or(Value::Null)); } Ok(json!({"ok": true})) };
        let mut sess = Some(Session::new("antigravity", String::new()));
        let call_end = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"end_tasks","arguments":{"task":12,"done":true,"outcome":"Fixed reconnect crash."}}});
        assert!(handle(&call_end, &mut sess, "", &cap_hive).is_some() && handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}), &mut sess, "", &cap_hive).is_some() && handle(&call_end, &mut sess, "", &cap_hive).is_some());
        let ps = posts.borrow();
        assert_eq!((ps.len(), ps[0]["_mcp_schema_stale"].as_bool(), ps[0].get("_mcp_schema_ver").is_none(), ps[1]["_mcp_schema_ver"].as_u64(), ps[1].get("_mcp_schema_stale").is_none()), (2, Some(true), true, Some(MCP_SCHEMA_VER), true));
    }
}
