//! Hive's brain: task scheduling, worker sessions (Codex & Claude Code), completion gating, and MCP server for workers.
use crate::{
    args,
    claude::{Claude, Out},
    codex::{Codex, Event},
    db::{now, Db},
    ops, tools,
};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{atomic::Ordering::SeqCst, mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug)]
struct TurnEvidence {
    last_failed: Option<String>,
    edited: bool,
    done_checks: u8,
}

pub struct Hive {
    pub db: Db,
    pub state: PathBuf,
    pub repo: Option<PathBuf>,
    pub engine: Engine,
    pub version: String,
    pub local: String,
    codex: Mutex<Option<Arc<Codex>>>,
    events: Mutex<Option<mpsc::Sender<Event>>>,
    loaded: Mutex<HashSet<String>>,
    turns: Mutex<HashMap<String, String>>,
    pub(crate) watchers: Mutex<HashMap<String, mpsc::Sender<(String, Value)>>>,
    nudges: Mutex<HashMap<i64, u32>>,
    rechecked: Mutex<HashSet<i64>>,
    evidence: Mutex<HashMap<i64, TurnEvidence>>,
    last: Mutex<HashMap<i64, String>>,
    pub(crate) locks: Mutex<HashMap<String, (i64, i64)>>,
    assignments: Mutex<()>,
    changed: (Mutex<u64>, Condvar),
    claudes: Mutex<HashMap<i64, Arc<Claude>>>,
    pub(crate) mcp: Mutex<HashMap<String, i64>>,
    pub moved_to: Mutex<Option<String>>,
}

pub enum Engine {
    Codex {
        cmd: String,
        env: Vec<(String, String)>,
    },
    Claude {
        cmd: String,
        env: Vec<(String, String)>,
    },
}

pub const LEVELS: [(&str, &str, &str); 4] = [
    ("easy", "gpt-6-luna", "low"),
    ("normal", "gpt-6.1-terra", "low"),
    ("hard", "gpt-6.1-sol", "medium"),
    ("hardest", "gpt-6-astra", "high"),
];
pub(crate) const PLANNER_MODEL: (&str, &str) = ("gpt-6.1-terra", "low");
pub const CLAUDE_LEVELS: [(&str, &str, &str); 4] = [
    ("easy", "claude-haiku-5-5", "low"),
    ("normal", "claude-sonnet-5-5", "medium"),
    ("hard", "claude-opus-5-5", "high"),
    ("hardest", "claude-opus-5-5", "xhigh"),
];
pub(crate) const CLAUDE_PLANNER: (&str, &str) = ("claude-sonnet-5-5", "low");
const CLAUDE_AGENT: &str = "claude-agent";
pub(crate) const PHONE_ID: &str = "phone-iphone";

pub(crate) fn node_online(n: &Value) -> bool {
    n["seen"].as_i64().unwrap_or(0) > now() - 90_000
        && (n["id"] != PHONE_ID || hive_phone::connected())
}
fn names(tools: &[Value]) -> String {
    let mut n: Vec<String> = tools.iter().map(|t| s(&t["name"])).collect();
    n.sort();
    n.join(",")
}
pub(crate) fn list_values(v: &Value) -> Vec<Value> {
    match v {
        Value::String(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        o => o.clone(),
    }
    .as_array()
    .cloned()
    .unwrap_or_default()
}
pub fn list(v: &Value) -> Vec<String> {
    list_values(v)
        .iter()
        .filter_map(|x| x.as_str().map(String::from))
        .collect()
}

impl Hive {
    pub fn new(
        db: Db,
        state: PathBuf,
        repo: Option<PathBuf>,
        engine: Engine,
        version: String,
        local: String,
    ) -> Arc<Hive> {
        Arc::new(Hive {
            db,
            state,
            repo,
            engine,
            version,
            local,
            assignments: Mutex::new(()),
            codex: Mutex::new(None),
            events: Mutex::new(None),
            loaded: Mutex::new(HashSet::new()),
            turns: Mutex::new(HashMap::new()),
            watchers: Mutex::new(HashMap::new()),
            nudges: Mutex::new(HashMap::new()),
            rechecked: Mutex::new(HashSet::new()),
            evidence: Mutex::new(HashMap::new()),
            last: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
            changed: (Mutex::new(0), Condvar::new()),
            claudes: Mutex::new(HashMap::new()),
            mcp: Mutex::new(HashMap::new()),
            moved_to: Mutex::new(None),
        })
    }

    pub fn engine_name(&self) -> &'static str {
        if matches!(self.engine, Engine::Claude { .. }) {
            "claude"
        } else {
            "codex"
        }
    }
    pub fn model_for(&self, level: &str) -> (&'static str, &'static str) {
        let t = if matches!(self.engine, Engine::Claude { .. }) {
            &CLAUDE_LEVELS
        } else {
            &LEVELS
        };
        let (_, m, e) = t.iter().find(|l| l.0 == level).copied().unwrap_or(t[1]);
        (m, e)
    }

    pub fn start_phone(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let token = crate::api::random(24);
            self.db
                .run("delete from tokens where node='phone:iPhone'", &[]);
            self.db.run(
                "insert into tokens(hash, node, at) values(?,?,?)",
                args!(crate::api::hash(&token), "phone:iPhone", now()),
            );
            hive_phone::start(
                self.state.clone(),
                hive_protocol::Conf {
                    server: self.local.clone(),
                    token,
                    id: PHONE_ID.into(),
                },
            )
        });
    }

    pub fn bump(&self) {
        *self.changed.0.lock().unwrap() += 1;
        self.changed.1.notify_all();
    }

    pub fn wait_until<T>(&self, ms: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            let seen = *self.changed.0.lock().unwrap();
            if let Some(v) = f() {
                return Some(v);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let g = self.changed.0.lock().unwrap();
            if *g != seen {
                continue;
            }
            let _ = self
                .changed
                .1
                .wait_timeout(g, left.min(Duration::from_secs(5)))
                .unwrap();
        }
    }

    pub fn log(&self, agent: i64, task: i64, request: i64, who: &str, text: &str) {
        self.db.run(
            "insert into log(at, agent_id, task_id, request_id, who, text) values(?,?,?,?,?,?)",
            args!(
                now(),
                agent,
                task,
                request,
                who,
                if matches!(who, "tool-item" | "orchestrator input") {
                    text.to_string()
                } else {
                    short(text, 20000)
                }
            ),
        );
        self.bump();
    }

    pub(crate) fn codex(self: &Arc<Self>) -> Result<Arc<Codex>, String> {
        let mut slot = self.codex.lock().unwrap();
        if let Some(c) = slot.as_ref().filter(|c| c.alive.load(SeqCst)) {
            return Ok(c.clone());
        }
        let Engine::Codex { cmd, env } = &self.engine else {
            return Err("this Hive runs on Claude Code, not Codex".into());
        };
        let tx = self
            .events
            .lock()
            .unwrap()
            .clone()
            .ok_or("Hive isn't running yet")?;
        let c = Codex::spawn(cmd, env, tx)?;
        self.loaded.lock().unwrap().clear();
        *slot = Some(c.clone());
        Ok(c)
    }

    pub fn run(self: &Arc<Self>) {
        let (tx, rx) = mpsc::channel();
        *self.events.lock().unwrap() = Some(tx);
        self.db.run(
            "update requests set status='new' where status='planning'",
            &[],
        );
        {
            let me = self.clone();
            std::thread::spawn(move || me.resume_working());
        }
        {
            let me = self.clone();
            std::thread::spawn(move || loop {
                me.tick();
                let seen = *me.changed.0.lock().unwrap();
                std::thread::sleep(Duration::from_millis(200));
                me.wait_until(3000, || {
                    (*me.changed.0.lock().unwrap() != seen).then_some(())
                });
            });
        }
        for ev in rx {
            match ev {
                Event::Tool(id, params) => {
                    let me = self.clone();
                    std::thread::spawn(move || {
                        let r = me.tool(&params);
                        if let Ok(c) = me.codex() {
                            c.respond(id, r);
                        }
                    });
                }
                Event::Note(m, p) => self.note(&m, p),
                Event::Stopped => {
                    eprintln!("Codex stopped; resuming when back");
                    self.turns.lock().unwrap().clear();
                    let me = self.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(3));
                        me.resume_working();
                    });
                }
            }
        }
    }

    fn expire_external_sessions(&self) {
        self.db.run("update tasks set status='idle', updated=? where status='working' and coalesce(updated,at,0)<? and agent_id in (select id from agents where kind='claude')", args!(now(), now() - 120_000));
        self.db.run("update agents set status='idle' where kind='claude' and status='working' and coalesce(updated,at,0)<?", args!(now() - 120_000));
        self.db.run("update tasks set status='dropped', updated=? where status='idle' and coalesce(updated,at,0)<?", args!(now(), now() - 7 * 86_400_000));
    }

    pub fn external_check_in(&self, agent: i64) {
        self.db.run(
            "update agents set status='working', updated=? where id=? and kind='claude'",
            args!(now(), agent),
        );
        self.db.run("update tasks set status='working', updated=? where agent_id=? and id=(select task_id from agents where id=?) and status in ('idle','working')", args!(now(), agent, agent));
    }

    fn tick(self: &Arc<Self>) {
        self.expire_external_sessions();
        for r in self.db.all(
            "select id from requests where status='new' order by id",
            &[],
        ) {
            let id = r["id"].as_i64().unwrap_or(0);
            self.db.run(
                "update requests set status='planning' where id=?",
                args!(id),
            );
            let me = self.clone();
            std::thread::spawn(move || me.plan(id));
        }
        for t in self.db.all(
            "select id, depends_on from tasks where status='open' and agent_id is null order by id",
            &[],
        ) {
            let (id, dep) = (
                t["id"].as_i64().unwrap_or(0),
                t["depends_on"].as_i64().unwrap_or(0),
            );
            if dep > 0 {
                let st = self
                    .db
                    .get("select status from tasks where id=?", args!(dep))
                    .map(|r| s(&r["status"]))
                    .unwrap_or_default();
                if st == "dropped" {
                    self.db.run(
                        "update tasks set status='needs', why=?, need=?, updated=? where id=?",
                        args!(
                            format!("Prerequisite task #{dep} was dropped."),
                            "Drop this task or tell Hive how to proceed.",
                            now(),
                            id
                        ),
                    );
                    self.bump();
                    continue;
                }
                if st != "done" {
                    continue;
                }
            }
            self.db.run(
                "update tasks set status='working', updated=? where id=?",
                args!(now(), id),
            );
            let me = self.clone();
            std::thread::spawn(move || me.start_agent(id));
        }
        for a in self.db.all("select id from agents where kind!='claude' and status in ('idle','done') and exists (select 1 from tasks where id=agents.task_id and status='done') and exists (select 1 from tasks where agent_id=agents.id and status='queued')", &[]) {
            if let Some(t) = self.db.get("select id from tasks where agent_id=? and status='queued' order by id limit 1", args!(a["id"].as_i64().unwrap_or(0))) { self.start_agent(t["id"].as_i64().unwrap_or(0)); }
        }
        for t in self.db.all("select id, every from tasks where every>0 and status='done' and updated<=?-every*3600000", args!(now())) {
            let (id, every) = (t["id"].as_i64().unwrap_or(0), t["every"].as_i64().unwrap_or(0));
            if let Err(e) = self.message_task(id, 0, &format!("Time for this task's next run (repeats every {every}h): do it again."), "hive") {
                eprintln!("couldn't repeat task {id}: {e}"); self.db.run("update tasks set updated=? where id=?", args!(now(), id));
            }
        }
    }

    fn resume_working(self: &Arc<Self>) {
        let kind = if matches!(self.engine, Engine::Claude { .. }) {
            CLAUDE_AGENT
        } else {
            "codex"
        };
        for a in self.db.all(
            "select id from agents where kind=? and status='working' and thread is not null",
            args!(kind),
        ) {
            if let Err(e) = self.start_turn(
                a["id"].as_i64().unwrap_or(0),
                "Hive restarted while you were working. Carry on with your task.",
            ) {
                eprintln!("couldn't resume agent: {e}");
            }
        }
    }

    pub fn add_task(self: &Arc<Self>, request: i64, t: &Value) -> i64 {
        let level = {
            let l = s(&t["level"]);
            if LEVELS.iter().any(|x| x.0 == l) {
                l
            } else {
                "normal".into()
            }
        };
        let nodes = if t["nodes"].is_array() {
            t["nodes"].clone()
        } else {
            json!(["vm"])
        };
        let (every, dep, cont, proj) = (
            t["every"].as_i64().unwrap_or(0).max(0),
            t["depends_on"].as_i64().unwrap_or(0).max(0),
            t["continue_worker"]
                .as_i64()
                .or_else(|| t["continue_agent"].as_i64())
                .unwrap_or(0)
                .max(0),
            s(&t["project"]).trim().to_string(),
        );
        ops::touch_project(self, &proj, &nodes);
        let tid = self.db.run("insert into tasks(request_id,project,title,quote,nodes,level,every,depends_on,continue_agent,at,updated) values(?,?,?,?,?,?,?,?,?,?,?)",
            args!(request, proj, s(&t["title"]), s(&t["quote"]), nodes, level, every, dep, cont, now(), now()));
        if let Some(req) = self
            .db
            .get("select agent from requests where id=?", args!(request))
            .map(|r| s(&r["agent"]))
            .filter(|x| !x.is_empty())
        {
            let aid = self.agent_for_session(&req, tid);
            self.db.run(
                "update tasks set agent_id=?, status='working' where id=?",
                args!(aid, tid),
            );
        }
        self.log(
            0,
            tid,
            request,
            "hive",
            &format!("New task #{tid}: {}", s(&t["title"])),
        );
        self.bump();
        tid
    }

    fn agent_for_session(&self, name: &str, task: i64) -> i64 {
        if let Some(a) = self.db.get(
            "select id from agents where kind='claude' and name=?",
            args!(name),
        ) {
            let id = a["id"].as_i64().unwrap_or(0);
            self.db.run("update agents set task_id=?, role='external', status='working', updated=? where id=?", args!(task, now(), id));
            return id;
        }
        self.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'claude','external',?,'working',?,?)", args!(task, name, now(), now()))
    }

    fn instructions(&self, task: &Value) -> String {
        let nodes = self.task_kinds(task);
        let req = self
            .db
            .get(
                "select * from requests where id=?",
                args!(task["request_id"].clone()),
            )
            .unwrap_or(json!({}));
        let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
        let (proj, site, app, folder) = (
            s(&task["project"]).trim().to_string(),
            s(&ctx["site"]),
            s(&ctx["app"]),
            s(&ctx["folder"]),
        );
        let mut t = format!(
            "{}\n\nYour task: #{} {}\nThe owner's words: \"{}\"\nThe whole request (from {}): {}\n",
            self.prompt("worker").unwrap_or_default(),
            task["id"],
            s(&task["title"]),
            s(&task["quote"]),
            s(&req["node"]),
            s(&req["text"])
        );
        if !proj.is_empty() {
            t += &format!("Project: {proj}\n");
        }
        for e in self.db.all(
            "select text from log where task_id=? and who='owner' order by id",
            args!(task["id"].clone()),
        ) {
            t += &format!("\nOwner follow-up: {}\n", s(&e["text"]));
        }
        for m in self.db.all("select from_task, kind, text from messages where to_task=? and kind!='inbox' order by id limit 10", args!(task["id"].clone())) { t += &format!("\nHandoff [{}] from task #{}: {}\n", s(&m["kind"]), m["from_task"], s(&m["text"])); }
        if !ctx.as_object().map(|o| o.is_empty()).unwrap_or(true) {
            t += &format!("Its context: {ctx}\n");
        }
        if !proj.is_empty() {
            if let Some(sum) = self
                .db
                .get(
                    "select summary from projects where lower(slug)=lower(?)",
                    args!(proj.clone()),
                )
                .map(|r| s(&r["summary"]))
                .filter(|x| !x.is_empty())
            {
                t += &format!("\nProject summary: {sum}\n");
            }
            let done = self.db.all("select id, title, outcome from tasks where lower(project)=lower(?) and status='done' and id!=? order by id desc limit 2", args!(proj.clone(), task["id"].clone()));
            if !done.is_empty() {
                t += "\nRecent completed tasks in this project:\n";
                for r in done.iter().rev() {
                    t += &format!(
                        "- #{} {}: {}\n",
                        r["id"],
                        s(&r["title"]),
                        short(&s(&r["outcome"]), 240)
                    );
                }
            }
            let fups = self.db.all("select l.task_id, l.text from log l join tasks t on t.id=l.task_id where lower(t.project)=lower(?) and t.id!=? and l.who='owner' order by l.id desc limit 3", args!(proj.clone(), task["id"].clone()));
            if !fups.is_empty() {
                t += "Recent owner follow-ups in this project:\n";
                for f in fups.iter().rev() {
                    t += &format!("- (on #{}) {}\n", f["task_id"], short(&s(&f["text"]), 240));
                }
            }
        }
        t += "\nUse `memory` and `history` on demand; `handoff` for same-project workers; `request_help` for extra nodes or orchestrator help.\n\nThe owner's rules (scoped, most-specific first):\n";
        let rules =
            ops::format_rules_organized(&ops::rules_for(self, &nodes, &site, &app, &folder, &proj));
        if !rules.is_empty() {
            t += &rules;
            t.push('\n');
        }
        if nodes.iter().any(|n| n == "browser") {
            let mut hosts = if !site.is_empty() {
                vec![crate::memory::normalize_host(&site)]
            } else {
                vec![]
            };
            for h in crate::memory::extract_hosts(&format!(
                "{} {} {}",
                s(&task["title"]),
                s(&task["quote"]),
                s(&req["text"])
            )) {
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            let mut pbs = Vec::new();
            for h in hosts {
                for p in crate::memory::playbooks_for_host(&self.db, &h) {
                    if !pbs.iter().any(|m: &Value| m["id"] == p["id"]) {
                        pbs.push(p);
                    }
                }
            }
            let hint = crate::memory::format_playbooks_hint(&pbs);
            if !hint.is_empty() {
                t += &format!("\nVerified site playbook(s) (Tier 2 — report_playbook ok=false if outdated):\n{hint}\n");
            }
        }
        t += "\nWhere you work:\n";
        let (has_vm, has_hive) = (
            nodes.iter().any(|n| n == "vm" || n == "hive"),
            nodes.iter().any(|n| n == "hive"),
        );
        if has_vm {
            t += &match &self.repo {
                Some(_) => VM_NOTES.into(),
                None => format!(
                    "- Owner's computer shell. Shared files: {}.",
                    self.state.join("files").display()
                ),
            };
        }
        if has_hive {
            if let Some(repo) = &self.repo {
                t += &format!("\n- Hive repo at {}; lock files before editing, commit only yours, then call reinstall. Never push directly to club `main` from automated edits: push a feature branch `hive/<slug>` and open a draft PR (`gh pr create --draft`).", repo.display());
            }
        }
        for n in self
            .db
            .all("select kind, notes from nodes order by seen desc", &[])
        {
            if nodes.contains(&s(&n["kind"])) && !s(&n["notes"]).is_empty() {
                t += &format!("\n- {}", s(&n["notes"]));
            }
        }
        t
    }

    fn ready_for_task(&self, agent: i64) -> bool {
        let Some(a) = self.db.get("select a.thread from agents a join tasks t on t.id=a.task_id where a.id=? and a.status in ('idle','done') and t.status='done'", args!(agent)) else { return false; };
        !self.turns.lock().unwrap().contains_key(&s(&a["thread"]))
            && !self
                .claudes
                .lock()
                .unwrap()
                .get(&agent)
                .is_some_and(|c| c.busy.load(SeqCst))
    }

    pub fn start_agent(self: &Arc<Self>, task_id: i64) {
        let _lock = self.assignments.lock().unwrap();
        let Some(task) = self
            .db
            .get("select * from tasks where id=?", args!(task_id))
        else {
            return;
        };
        if !matches!(s(&task["status"]).as_str(), "open" | "working" | "queued") {
            return;
        }
        let ((model, effort), on_claude) = (
            self.model_for(&s(&task["level"])),
            matches!(self.engine, Engine::Claude { .. }),
        );
        let kind = if on_claude { CLAUDE_AGENT } else { "codex" };
        let owner = task["agent_id"].as_i64().or_else(|| {
            let cont = task["continue_agent"].as_i64().unwrap_or(0);
            (cont > 0
                && self
                    .db
                    .get(
                        "select 1 from agents where id=? and kind=?",
                        args!(cont, kind),
                    )
                    .is_some()
                && self.ready_for_task(cont))
            .then_some(cont)
        });
        let agent = if let Some(aid) = owner {
            self.db.run(
                "update tasks set agent_id=?, status='queued' where id=?",
                args!(aid, task_id),
            );
            if !self.ready_for_task(aid) {
                self.bump();
                return;
            }
            if let Some(c) = self.claudes.lock().unwrap().remove(&aid) {
                c.close();
            }
            self.db.run("update agents set task_id=?, thread=null, tools='', status='working', updated=?, model=?, effort=? where id=?", args!(task_id, now(), model, effort, aid));
            aid
        } else {
            self.db.run("insert into agents(task_id,kind,role,name,status,at,updated,model,effort) values(?,?,'worker',?,'working',?,?,?,?)", args!(task_id, kind, short(&s(&task["title"]), 60), now(), now(), model, effort))
        };
        self.db.run(
            "update tasks set agent_id=?, status='working', updated=? where id=?",
            args!(agent, now(), task_id),
        );
        let res = if on_claude {
            self.claude_turn(agent, "Start on your task now.")
        } else {
            self.new_thread(agent, &task)
                .and_then(|_| self.start_turn_with(agent, "Start on your task now.", effort))
        };
        if let Err(e) = res {
            self.db.run(
                "update tasks set status='needs', why=?, need=?, updated=? where id=?",
                args!(
                    format!("Hive couldn't start a worker: {e}"),
                    format!(
                        "Send a message to retry {}.",
                        if on_claude { "Claude Code" } else { "Codex" }
                    ),
                    now(),
                    task_id
                ),
            );
            self.db
                .run("update agents set status='idle' where id=?", args!(agent));
            self.log(
                agent,
                task_id,
                0,
                "hive",
                &format!("Couldn't start the worker: {e}"),
            );
        }
        self.bump();
    }

    fn cwd(&self, task: &Value) -> PathBuf {
        let cwd = match &self.repo {
            Some(r) if list(&task["nodes"]).iter().any(|n| n == "hive") => r.clone(),
            _ => self.state.join("work").join(s(&task["id"])),
        };
        std::fs::create_dir_all(&cwd).ok();
        cwd
    }

    pub fn session_context(self: &Arc<Self>, task_id: i64) -> Result<Value, String> {
        let a = self.db.get("select a.* from agents a join tasks t on t.agent_id=a.id where t.id=? and a.task_id=t.id", args!(task_id)).ok_or("This task's live session has ended; its recorded inputs remain in the chat.")?;
        if s(&a["kind"]) != "codex" {
            return Err(
                "Provider transcript inspection is available for Codex sessions only.".into(),
            );
        }
        let thread = s(&a["thread"]);
        if thread.is_empty() {
            return Err("The session has not started.".into());
        }
        let transcript = self.codex()?.request(
            "thread/read",
            json!({"threadId":thread,"includeTurns":true}),
            30,
        )?;
        Ok(
            json!({"thread":thread,"providerTranscript":transcript,"hiveConfiguration":self.db.get("select text from log where task_id=? and who='session configuration' order by id desc limit 1", args!(task_id)),"hiveInstructions":self.db.get("select text from log where task_id=? and who='session input' order by id desc limit 1", args!(task_id))}),
        )
    }

    fn start_turn(self: &Arc<Self>, agent: i64, text: &str) -> Result<(), String> {
        if self
            .db
            .get(
                "select 1 from agents where id=? and kind=?",
                args!(agent, CLAUDE_AGENT),
            )
            .is_some()
        {
            return self.claude_turn(agent, text);
        }
        let lvl = self
            .db
            .get(
                "select t.level from agents a join tasks t on t.id=a.task_id where a.id=?",
                args!(agent),
            )
            .map(|r| s(&r["level"]))
            .unwrap_or_default();
        self.start_turn_with(agent, text, self.model_for(&lvl).1)
    }

    fn new_thread(self: &Arc<Self>, agent: i64, task: &Value) -> Result<String, String> {
        let ((model, _), tools, instr) = (
            self.model_for(&s(&task["level"])),
            self.tools_for(&self.task_kinds(task)),
            self.instructions(task),
        );
        let r = self.codex()?.request("thread/start", json!({"model":model,"cwd":self.cwd(task).to_string_lossy(),"approvalPolicy":"never","sandbox":"danger-full-access","developerInstructions":instr,"dynamicTools":tools.iter().map(tools::for_codex).collect::<Vec<_>>()}), 60)?;
        let thread = s(&r["thread"]["id"]);
        if thread.is_empty() {
            return Err("Codex gave no thread".into());
        }
        self.db.run(
            "update agents set thread=?, tools=? where id=?",
            args!(thread, names(&tools), agent),
        );
        self.loaded.lock().unwrap().insert(thread.clone());
        let tid = task["id"].as_i64().unwrap_or(0);
        self.log(agent, tid, 0, "session input", &instr);
        self.log(
            agent,
            tid,
            0,
            "session configuration",
            &json!({"threadId":thread,"model":model,"tools":tools,"cwd":self.cwd(task)})
                .to_string(),
        );
        Ok(thread)
    }

    fn start_turn_with(
        self: &Arc<Self>,
        agent: i64,
        text: &str,
        effort: &str,
    ) -> Result<(), String> {
        let a = self
            .db
            .get("select * from agents where id=?", args!(agent))
            .ok_or("no such agent")?;
        let task = self
            .db
            .get(
                "select * from tasks where id=?",
                args!(a["task_id"].clone()),
            )
            .ok_or("no such task")?;
        let (mut thread, mut text, codex) = (s(&a["thread"]), text.to_string(), self.codex()?);
        if s(&a["tools"]) != names(&self.tools_for(&self.task_kinds(&task))) {
            let mut story: Vec<String> = self
                .db
                .all(
                    "select who, text from log where agent_id=? order by id desc limit 80",
                    args!(agent),
                )
                .iter()
                .map(|e| format!("{}: {}", s(&e["who"]), short(&s(&e["text"]), 400)))
                .collect();
            story.reverse();
            thread = self.new_thread(agent, &task)?;
            text = format!(
                "Tools updated; continuing in new session. Story so far:\n{}\n\n{text}",
                story.join("\n")
            );
        } else if !self.loaded.lock().unwrap().contains(&thread) {
            codex.request("thread/resume", json!({ "threadId": thread }), 60)?;
            self.loaded.lock().unwrap().insert(thread.clone());
        }
        let r = codex.request("turn/start", json!({"threadId":thread,"effort":effort,"input":[{"type":"text","text":text}],"outputSchema":end_schema()}), 60)?;
        self.log(
            agent,
            task["id"].as_i64().unwrap_or(0),
            0,
            "model input",
            &text,
        );
        if !s(&r["turn"]["id"]).is_empty() {
            self.turns
                .lock()
                .unwrap()
                .insert(thread, s(&r["turn"]["id"]));
        }
        self.db.run(
            "update agents set status='working', updated=? where id=?",
            args!(now(), agent),
        );
        Ok(())
    }

    pub fn message_task(
        self: &Arc<Self>,
        task_id: i64,
        request: i64,
        text: &str,
        from: &str,
    ) -> Result<(), String> {
        let task = self
            .db
            .get("select * from tasks where id=?", args!(task_id))
            .ok_or(format!("there's no task #{task_id}"))?;
        let agent = task["agent_id"]
            .as_i64()
            .ok_or("that task has no agent yet")?;
        self.log(agent, task_id, request, from, text);
        let a = self
            .db
            .get("select * from agents where id=?", args!(agent))
            .ok_or("no such agent")?;
        if s(&a["kind"]) == "claude" {
            self.db.run("update tasks set status='idle', why=null, need=null, updated=? where id=? and status in ('needs','done','dropped')", args!(now(), task_id));
            self.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,0,0,?,?,'inbox',1,?,0)", args!(now(), agent, task_id, format!("From {from} about task #{task_id}: {text}")));
            self.bump();
            return Ok(());
        }
        if matches!(s(&task["status"]).as_str(), "needs" | "done" | "dropped") {
            self.db.run(
                "update tasks set status='working', why=null, need=null, updated=? where id=?",
                args!(now(), task_id),
            );
        }
        if a["task_id"] != task["id"] {
            self.db.run(
                "update tasks set status='queued', updated=? where id=?",
                args!(now(), task_id),
            );
            self.bump();
            return Ok(());
        }
        let (text, want) = (
            format!("Message from {from}: {text}"),
            names(&self.tools_for(&self.task_kinds(&task))),
        );
        let changed = s(&a["tools"]) != want;
        if s(&a["kind"]) == CLAUDE_AGENT {
            if changed {
                if let Some(c) = self.claudes.lock().unwrap().remove(&agent) {
                    c.close();
                }
                self.db
                    .run("update agents set tools=? where id=?", args!(want, agent));
            }
            if !self
                .claudes
                .lock()
                .unwrap()
                .get(&agent)
                .is_some_and(|c| c.busy.load(SeqCst))
            {
                self.nudges.lock().unwrap().remove(&agent);
            }
            return self.claude_turn(agent, &text);
        }
        let (thread, turn) = (
            s(&a["thread"]),
            self.turns.lock().unwrap().get(&s(&a["thread"])).cloned(),
        );
        if changed {
            if let Some(turn) = turn {
                if let Ok(c) = self.codex() {
                    c.request(
                        "turn/interrupt",
                        json!({"threadId":thread,"turnId":turn}),
                        30,
                    )
                    .ok();
                }
                self.turns.lock().unwrap().remove(&thread);
            }
            self.nudges.lock().unwrap().remove(&agent);
            return self.start_turn(agent, &text);
        }
        if let Some(turn) = turn {
            if self.codex()?.request("turn/steer", json!({"threadId":thread,"expectedTurnId":turn,"input":[{"type":"text","text":text}]}), 30).is_ok() { self.log(agent, task_id, request, "model input", &text); return Ok(()); }
        }
        self.nudges.lock().unwrap().remove(&agent);
        self.start_turn(agent, &text)
    }

    pub fn start_now(&self, task_id: i64) -> Result<(), String> {
        let _lock = self.assignments.lock().unwrap();
        let t = self
            .db
            .get("select status from tasks where id=?", args!(task_id))
            .ok_or("there's no such task")?;
        if s(&t["status"]) != "queued" {
            return Err(format!("it's {}, not waiting", s(&t["status"])));
        }
        self.db.run(
            "update tasks set agent_id=null, status='open', updated=? where id=?",
            args!(now(), task_id),
        );
        self.bump();
        Ok(())
    }

    pub fn drop_task(self: &Arc<Self>, task_id: i64) {
        let Some(task) = self
            .db
            .get("select status from tasks where id=?", args!(task_id))
        else {
            return;
        };
        if !matches!(
            s(&task["status"]).as_str(),
            "open" | "queued" | "working" | "needs" | "idle"
        ) {
            return;
        }
        self.db.run(
            "update tasks set status='dropped', updated=? where id=?",
            args!(now(), task_id),
        );
        if let Some(a) = self.db.get("select a.* from agents a join tasks t on t.agent_id=a.id where t.id=? and a.task_id=t.id", args!(task_id)) {
            let thread = s(&a["thread"]);
            if let Some(c) = a["id"].as_i64().and_then(|id| self.claudes.lock().unwrap().get(&id).cloned()) { if c.busy.load(SeqCst) { c.interrupt() } else { c.close() } }
            if let Some(turn) = self.turns.lock().unwrap().get(&thread).cloned() { if let Ok(c) = self.codex() { c.request("turn/interrupt", json!({"threadId":thread,"turnId":turn}), 30).ok(); } }
            self.db.run("update agents set status='idle', updated=? where id=?", args!(now(), a["id"].clone()));
        }
        self.bump();
    }

    pub(crate) fn record_evidence(&self, agent: i64, edited: bool, failed: Option<String>) {
        if agent <= 0 {
            return;
        }
        let mut map = self.evidence.lock().unwrap();
        let ev = map.entry(agent).or_default();
        if edited {
            ev.edited = true;
        } else if let Some(e) = failed {
            ev.last_failed = Some(e);
        } else {
            ev.last_failed = None;
            ev.edited = false;
        }
    }

    fn note(self: &Arc<Self>, method: &str, params: Value) {
        let thread = s(&params["threadId"]);
        if let Some(tx) = self.watchers.lock().unwrap().get(&thread) {
            tx.send((method.into(), params)).ok();
            return;
        }
        let Some(a) = self
            .db
            .get("select * from agents where thread=?", args!(thread))
        else {
            return;
        };
        let (agent, task) = (
            a["id"].as_i64().unwrap_or(0),
            a["task_id"].as_i64().unwrap_or(0),
        );
        match method {
            "thread/tokenUsage/updated" => {
                self.db
                    .save_usage(&thread, agent, &params["tokenUsage"]["total"])
            }
            "turn/started" => {
                self.turns
                    .lock()
                    .unwrap()
                    .insert(thread, s(&params["turn"]["id"]));
            }
            "item/started" | "item/completed" => {
                let (item, kind) = (&params["item"], s(&params["item"]["type"]));
                if method == "item/completed" {
                    if kind == "commandExecution" {
                        let failed = item["exitCode"].as_i64().is_some_and(|c| c != 0)
                            || s(&item["status"]) == "failed";
                        self.record_evidence(
                            agent,
                            false,
                            failed.then(|| {
                                short(
                                    &format!(
                                        "$ {} {}",
                                        s(&item["command"]),
                                        s(&item["aggregatedOutput"])
                                    ),
                                    200,
                                )
                            }),
                        );
                    } else if kind == "fileChange" {
                        self.record_evidence(agent, true, None);
                    }
                }
                let line = match kind.as_str() {
                    "agentMessage" if method == "item/completed" => {
                        let t = s(&item["text"]);
                        if ended(&t).is_some() {
                            self.last.lock().unwrap().insert(agent, t);
                            None
                        } else {
                            Some(("agent", t))
                        }
                    }
                    "commandExecution" | "fileChange" | "webSearch" | "imageView"
                    | "mcpToolCall" => Some(("tool-item", item.to_string())),
                    _ => None,
                };
                if let Some((who, text)) = line {
                    if !text.is_empty() {
                        self.log(agent, task, 0, who, &text);
                    }
                }
                if method == "item/completed" && kind == "imageView" {
                    let path = s(&item["path"]);
                    if let Ok(bytes) = std::fs::read(&path) {
                        let saved = self.save_file(
                            std::path::Path::new(&path)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("image.png"),
                            &bytes,
                            "agent",
                        );
                        if let Some(id) = saved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .and_then(|n| n.split('-').next())
                        {
                            self.log(
                                agent,
                                task,
                                0,
                                "image",
                                &json!({"url":format!("api/files/{id}"),"tool":"view_image"})
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            "turn/completed" => {
                self.turns.lock().unwrap().remove(&thread);
                self.release_all(agent);
                if let Some(e) = params["turn"]["error"].as_object() {
                    self.log(
                        agent,
                        task,
                        0,
                        "hive",
                        &format!("Turn failed: {}", s(&e["message"].clone())),
                    );
                }
                self.after_turn(agent, task, s(&params["turn"]["status"]));
            }
            _ => {}
        }
    }

    fn after_turn(self: &Arc<Self>, agent: i64, task: i64, status: String) {
        let t = self
            .db
            .get("select status from tasks where id=?", args!(task))
            .map(|r| s(&r["status"]))
            .unwrap_or_default();
        let end = self
            .last
            .lock()
            .unwrap()
            .remove(&agent)
            .and_then(|m| ended(&m));
        if t != "working" || status == "interrupted" {
            self.db.run(
                "update agents set status=?, updated=? where id=?",
                args!(if t == "done" { "done" } else { "idle" }, now(), agent),
            );
            self.bump();
            return;
        }
        let gate = end.as_ref().and_then(|e| {
            let mut m = self.evidence.lock().unwrap();
            let ev = m.entry(agent).or_default();
            let hit = gate_completion(e, ev);
            if hit.is_some() {
                ev.done_checks += 1;
            }
            hit
        });
        match (end, gate) {
            (Some(_), Some((tag, msg))) => {
                self.log(agent, task, 0, "gate", tag);
                let me = self.clone();
                std::thread::spawn(move || {
                    me.start_turn(agent, &msg).ok();
                });
            }
            (Some(e), None)
                if e["done"] != true && self.rechecked.lock().unwrap().insert(agent) =>
            {
                self.log(agent, task, 0, "gate", "done:false recheck");
                let me = self.clone();
                std::thread::spawn(move || {
                    me.start_turn(agent, RECHECK).ok();
                });
            }
            (Some(e), None) if self.finish(agent, task, &e) => {}
            _ => {
                let n = {
                    let mut m = self.nudges.lock().unwrap();
                    let e = m.entry(agent).or_insert(0);
                    *e += 1;
                    *e
                };
                if n <= 2 {
                    self.log(agent, task, 0, "gate", "missing structured end_turn");
                    let me = self.clone();
                    std::thread::spawn(move || {
                        me.start_turn(agent, "The task isn't finished and you didn't say why you stopped and what you need. Keep going.").ok();
                    });
                } else {
                    let words = self.db.get("select text from log where agent_id=? and who='agent' order by id desc limit 1", args!(agent)).map(|r| s(&r["text"])).unwrap_or_default();
                    self.db.run(
                        "update tasks set status='needs', why=?, need=?, updated=? where id=?",
                        args!(
                            format!(
                                "The agent stopped three times without finishing. Last words: {}",
                                short(&words, 1500)
                            ),
                            "Reply to the task with what to do.",
                            now(),
                            task
                        ),
                    );
                    self.db.run(
                        "update agents set status='idle', updated=? where id=?",
                        args!(now(), agent),
                    );
                }
            }
        }
        self.bump();
    }

    fn finish(&self, agent: i64, task: i64, e: &Value) -> bool {
        let info = self
            .db
            .get("select project, title from tasks where id=?", args!(task))
            .unwrap_or(json!({}));
        let (proj, title) = (s(&info["project"]), s(&info["title"]));
        if e["done"] == true {
            let out = s(&e["outcome"]);
            self.db.run(
                "update tasks set status='done', outcome=?, updated=? where id=?",
                args!(out, now(), task),
            );
            self.db.run(
                "update agents set status='done', updated=? where id=?",
                args!(now(), agent),
            );
            self.log(agent, task, 0, "done", &out);
            ops::record_project_outcome(self, &proj, task, &title, &out);
            self.log(
                0,
                task,
                0,
                "worker",
                &format!("Task #{task} ({title}) done: {}", short(&out, 240)),
            );
        } else if !s(&e["why"]).trim().is_empty() && !s(&e["need"]).trim().is_empty() {
            let (why, need) = (s(&e["why"]), s(&e["need"]));
            self.db.run(
                "update tasks set status='needs', why=?, need=?, updated=? where id=?",
                args!(why, need, now(), task),
            );
            self.db.run(
                "update agents set status='idle', updated=? where id=?",
                args!(now(), agent),
            );
            self.log(agent, task, 0, "needs you", &format!("{why} Needs: {need}"));
            self.log(
                0,
                task,
                0,
                "worker",
                &format!("Task #{task} ({title}) needs owner: {}", short(&need, 200)),
            );
        } else {
            return false;
        }
        self.nudges.lock().unwrap().remove(&agent);
        self.rechecked.lock().unwrap().remove(&agent);
        self.evidence.lock().unwrap().remove(&agent);
        self.bump();
        true
    }

    pub fn end_task(&self, task: i64, e: &Value) -> Result<(), String> {
        let agent = self
            .db
            .get("select agent_id from tasks where id=?", args!(task))
            .and_then(|r| r["agent_id"].as_i64())
            .ok_or(format!("there's no task #{task} with an agent"))?;
        if self.finish(agent, task, e) {
            Ok(())
        } else {
            Err("Say done with outcome, or needs with why and need.".into())
        }
    }

    fn claude_turn(self: &Arc<Self>, agent: i64, text: &str) -> Result<(), String> {
        let running = self.claudes.lock().unwrap().get(&agent).cloned();
        if running.map(|c| c.say(text)).is_none_or(|r| r.is_err()) {
            self.spawn_claude(agent)?.say(text)?;
        }
        let tid = self
            .db
            .get("select task_id from agents where id=?", args!(agent))
            .and_then(|r| r["task_id"].as_i64())
            .unwrap_or(0);
        self.log(agent, tid, 0, "model input", text);
        self.db.run(
            "update agents set status='working', updated=? where id=?",
            args!(now(), agent),
        );
        Ok(())
    }

    fn spawn_claude(self: &Arc<Self>, agent: i64) -> Result<Arc<Claude>, String> {
        let Engine::Claude { cmd, env } = &self.engine else {
            return Err("this Hive runs on Codex, not Claude Code".into());
        };
        let a = self
            .db
            .get("select * from agents where id=?", args!(agent))
            .ok_or("no such agent")?;
        let task = self
            .db
            .get(
                "select * from tasks where id=?",
                args!(a["task_id"].clone()),
            )
            .ok_or("the worker has no task")?;
        let ((model, effort), token) = (self.model_for(&s(&task["level"])), crate::api::random(24));
        let mcp = json!({"mcpServers":{"hive":{"type":"http","url":format!("{}/mcp/{token}", self.local)}}});
        let sys = format!("{}\n\n{CLAUDE_NOTES}", self.instructions(&task));
        let mut args: Vec<String> = [
            "--model",
            model,
            "--effort",
            effort,
            "--append-system-prompt",
            &sys,
            "--mcp-config",
            &mcp.to_string(),
        ]
        .map(String::from)
        .into();
        let thread = s(&a["thread"]);
        if thread.is_empty() {
            self.log(
                agent,
                task["id"].as_i64().unwrap_or(0),
                0,
                "session input",
                &sys,
            );
        } else {
            args.extend(["--resume".into(), thread]);
        }
        self.db.run(
            "update agents set tools=? where id=?",
            args!(names(&self.tools_for(&self.task_kinds(&task))), agent),
        );
        self.mcp.lock().unwrap().insert(token.clone(), agent);
        let me = self.clone();
        let c = Claude::spawn(
            cmd,
            &args,
            env,
            &self.cwd(&task),
            token.clone(),
            move |c, out| me.claude_out(agent, c, out),
        )
        .inspect_err(|_| {
            self.mcp.lock().unwrap().remove(&token);
        })?;
        self.claudes.lock().unwrap().insert(agent, c.clone());
        Ok(c)
    }

    fn claude_out(self: &Arc<Self>, agent: i64, c: &Claude, out: Option<Out>) {
        let task = self
            .db
            .get("select task_id from agents where id=?", args!(agent))
            .and_then(|r| r["task_id"].as_i64())
            .unwrap_or(0);
        match out {
            Some(Out::Session(id)) => {
                self.db
                    .run("update agents set thread=? where id=?", args!(id, agent));
            }
            Some(Out::Command { text, failed }) => {
                self.record_evidence(agent, false, failed.then(|| short(&text, 200)));
                if !text.is_empty() {
                    self.log(agent, task, 0, "command", &text);
                }
            }
            Some(Out::Log(who, text)) => {
                if who == "files" {
                    self.record_evidence(agent, true, None);
                }
                if !text.is_empty() {
                    self.log(agent, task, 0, who, &text);
                }
            }
            Some(Out::Ended { queued, .. }) if queued > 0 => {}
            Some(Out::Ended { error, .. }) => {
                c.busy.store(false, SeqCst);
                self.release_all(agent);
                if let Some(e) = error {
                    self.log(agent, task, 0, "hive", &format!("Turn failed: {e}"));
                }
                self.after_turn(
                    agent,
                    task,
                    if c.interrupted.swap(false, SeqCst) {
                        "interrupted"
                    } else {
                        "completed"
                    }
                    .into(),
                );
                if self
                    .db
                    .get(
                        "select 1 from agents where id=? and status='working'",
                        args!(agent),
                    )
                    .is_none()
                {
                    c.close();
                }
            }
            None => {
                self.mcp.lock().unwrap().remove(&c.token);
                {
                    let mut r = self.claudes.lock().unwrap();
                    if r.get(&agent).is_some_and(|x| x.token == c.token) {
                        r.remove(&agent);
                    }
                }
                if c.busy.swap(false, SeqCst) {
                    self.release_all(agent);
                    self.log(agent, task, 0, "hive", "Claude Code stopped mid-turn.");
                    self.after_turn(agent, task, "failed".into());
                }
            }
        }
    }

    pub fn mcp(self: &Arc<Self>, token: &str, m: &Value) -> Result<Option<Value>, String> {
        let agent = self
            .mcp
            .lock()
            .unwrap()
            .get(token)
            .copied()
            .ok_or("no such agent")?;
        if agent == 0 {
            return Ok(hive_protocol::mcp::answer(
                m,
                "",
                || tools::orchestrator().iter().map(tools::for_mcp).collect(),
                |n, a| self.run_orchestrator_tool(n, a),
            ));
        }
        let task = self
            .db
            .get(
                "select t.* from agents a join tasks t on t.id=a.task_id where a.id=?",
                args!(agent),
            )
            .unwrap_or(json!({}));
        let tid = task["id"].as_i64().unwrap_or(0);
        let tools = || {
            let mut t: Vec<Value> = self
                .tools_for(&self.task_kinds(&task))
                .iter()
                .map(tools::for_mcp)
                .collect();
            t.push(json!({"name":"end_turn","description":"Say how your turn ended; call as your last action.","inputSchema":end_schema()}));
            t
        };
        Ok(hive_protocol::mcp::answer(m, "", tools, |name, a| {
            if name != "end_turn" {
                return self.run_tool(name, a, agent, tid);
            }
            if !a["done"].is_boolean() {
                return (
                    false,
                    "Give done (true/false), with outcome or why+need.".into(),
                    vec![],
                );
            }
            self.last.lock().unwrap().insert(agent, json!({"done":a["done"],"outcome":s(&a["outcome"]),"why":s(&a["why"]),"need":s(&a["need"])}).to_string());
            (true, "Recorded. End your turn now.".into(), vec![])
        }))
    }
}

fn end_schema() -> Value {
    let st = |d: &str| json!({ "type": "string", "description": d });
    json!({"type":"object","additionalProperties":false,"required":["done","outcome","why","need"],
        "properties":{"done":{"type":"boolean","description":"Every part asked for is done."},"outcome":st("What was done."),"why":st("Why you stopped."),"need":st("What you need from owner.")}})
}
fn ended(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text)
        .ok()
        .filter(|v| v["done"].is_boolean())
}

const RECHECK: &str = "Before stopping for the owner: is this truly only theirs (a decision, one-way door, or biometric)? If you need another device node, call request_help(kind=\"capability\", ...). Otherwise keep going; if truly theirs, end the same way again.";
const CLAUDE_NOTES: &str = "Hive tools are MCP tools named mcp__hive__<name>. End every turn by calling mcp__hive__end_turn with done=true+outcome or done=false+why+need.";
const VM_NOTES: &str = "- VM shell (Ubuntu, root). Screen Xvfb :99 (`DISPLAY=:99 XAUTHORITY=/home/ubuntu/.Xauthority-99`; `vm-chrome`, `vm-shot`, xdotool). Tier 0 vault: `hive-cred list`, `type_password`. Shared files: /var/lib/hive/files.";

fn gate_completion(end: &Value, ev: &TurnEvidence) -> Option<(&'static str, String)> {
    if end["done"] != true || ev.done_checks > 0 {
        return None;
    }
    if let Some(err) = &ev.last_failed {
        return Some(("done:true unrecovered failure", format!("Last action failed ({err}) with no verifying step afterward. Verify recovery, then end again.")));
    }
    if ev.edited {
        return Some(("done:true unverified edit", "Files were edited without a verifying command/check afterward. Verify it, then end again.".into()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(repo: Option<PathBuf>) -> Arc<Hive> {
        Hive::new(
            Db::open(":memory:"),
            std::env::temp_dir(),
            repo,
            Engine::Codex {
                cmd: String::new(),
                env: vec![],
            },
            String::new(),
            String::new(),
        )
    }

    #[test]
    fn device_lock_waits_for_release_and_hands_mac_back() {
        let hive = mk(None);
        hive.db.run(
            "insert into nodes(id,kind,name,tools,seen) values('mac-t','mac','Mac','[]',?)",
            args!(now()),
        );
        hive.locks
            .lock()
            .unwrap()
            .insert("mac-t input".into(), (1, now() - 1000));
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| hive.take_lock("mac-t input", 2));
            std::thread::sleep(Duration::from_millis(80));
            assert_eq!(hive.locks()[0]["agent"], 1);
            hive.release_all(1);
            let call = hive.wait_until(5000, || {
                hive.db.get("select id from calls where tool='mac_hand_back' and node='mac-t' and agent_id=1", &[])
            }).unwrap();
            hive.db.run(
                "update calls set status='done', result='{}' where id=?",
                args!(call["id"].clone()),
            );
            hive.bump();
            waiter.join().unwrap().unwrap();
        });
        assert_eq!(hive.locks()[0]["agent"], 2);
    }

    #[test]
    fn browser_selection_never_falls_back_to_another_device() {
        let hive = mk(None);
        let decl = json!([{"name":"browser_tabs","inputSchema":{"type":"object","properties":{}},"timeout":0}]);
        for (id, name) in [
            ("mac-browser", "Safari"),
            ("phone-browser", "Safari on iPhone"),
        ] {
            hive.db.run(
                "insert into nodes(id,kind,name,tools,seen) values(?,'browser',?,?,?)",
                args!(id, name, decl.to_string(), now()),
            );
        }
        assert!(hive
            .tool_inner("browser_tabs", &json!({}), 1, 0)
            .unwrap_err()
            .contains("Choose"));
        assert!(hive
            .tool_inner("browser_tabs", &json!({"browser":"missing"}), 1, 0)
            .is_err());
        assert_eq!(
            hive.db.get("select count(*) as n from calls", &[]).unwrap()["n"],
            0
        );
        hive.tool_inner("browser_tabs", &json!({"browser":"phone-browser"}), 1, 0)
            .unwrap_err();
        assert_eq!(
            hive.db.get("select node from calls", &[]).unwrap()["node"],
            "phone-browser"
        );
    }

    #[test]
    fn scoped_rules_projects_and_role_boundaries_are_enforced() {
        let hive = mk(None);
        ops::add_rule(&hive, "Global tone rule", "be concise", "").unwrap();
        ops::add_rule(
            &hive,
            "Alpha-only rule",
            "use bun in alpha",
            "project:alpha",
        )
        .unwrap();
        ops::add_rule(
            &hive,
            "Mac-only rule",
            "ask before closing tabs",
            "node:mac",
        )
        .unwrap();
        let req = json!({"id": 1, "node": "dashboard", "text": "hello", "context": "{}"});
        let p_in = hive.planner_input(&req);
        assert!(
            p_in.contains("Global tone rule")
                && !p_in.contains("Alpha-only rule")
                && p_in.contains("+2 scoped rules")
        );
        let instr = hive.instructions(&json!({"id": 1, "request_id": 0, "project": "alpha", "title": "Build", "quote": "build", "nodes": "[\"vm\"]"}));
        assert!(
            instr.contains("Global tone rule")
                && instr.contains("Alpha-only rule")
                && !instr.contains("Mac-only rule")
        );
        assert!(hive
            .tool_inner("mac_screenshot", &json!({}), 0, 0)
            .unwrap_err()
            .contains("Orchestrator agent cannot invoke"));
        let tid = hive.add_task(
            0,
            &json!({"title":"VM only", "project":"alpha", "nodes":["vm"]}),
        );
        assert!(hive
            .tool_inner("inspect", &json!({"kind":"rules"}), 1, tid)
            .unwrap_err()
            .contains("Only the orchestrator"));
        assert!(hive
            .tool_inner("browser_devices", &json!({}), 1, tid)
            .unwrap_err()
            .contains("not granted node 'browser'"));
    }

    #[test]
    fn completion_gate_checks_execution_evidence_without_deadlocking() {
        let done = json!({ "done": true, "outcome": "fixed", "why": "", "need": "" });
        assert!(gate_completion(&done, &TurnEvidence::default()).is_none());
        let mut ev = TurnEvidence {
            last_failed: Some("cargo test failed".into()),
            edited: false,
            done_checks: 0,
        };
        assert_eq!(
            gate_completion(&done, &ev).unwrap().0,
            "done:true unrecovered failure"
        );
        ev.done_checks += 1;
        assert!(gate_completion(&done, &ev).is_none());
        assert_eq!(
            gate_completion(
                &done,
                &TurnEvidence {
                    last_failed: None,
                    edited: true,
                    done_checks: 0
                }
            )
            .unwrap()
            .0,
            "done:true unverified edit"
        );
    }

    #[test]
    fn three_tier_memory_and_card_confirmation_gate() {
        let hive = mk(Some(std::env::temp_dir()));
        hive.tool_inner(
            "memory",
            &json!({"action":"save_profile","key":"school","value":"UW Madison"}),
            1,
            0,
        )
        .unwrap();
        hive.tool_inner("memory", &json!({"action":"save_playbook","host":"canvas.wisc.edu","title":"Grades","steps":"Open /grades","selectors":"table.grades"}), 1, 0).unwrap();
        assert!(hive
            .tool_inner(
                "memory",
                &json!({"action":"save_profile","key":"visa","value":"4111 1111 1111 1111"}),
                1,
                0
            )
            .is_err());
        assert!(hive
            .tool_inner(
                "memory",
                &json!({"action":"search","query":"Madison"}),
                1,
                0
            )
            .unwrap()
            .as_str()
            .unwrap()
            .contains("UW Madison"));
        assert!(hive.tool_inner("type_password", &json!({"kind":"card","site":"personal","field":"number","username":"","tool":"","args":""}), 1, 0).unwrap_err().contains("one-way door"));
        let rid = hive.db.run("insert into requests(at, node, agent, text, context) values(?, 'dashboard', '', 'check canvas.wisc.edu grades', '{\"site\":\"canvas.wisc.edu\"}')", args!(now()));
        let tid = hive.db.run("insert into tasks(request_id, title, quote, nodes, status, at, updated) values(?, 'Check grades', 'check canvas.wisc.edu', '[\"browser\",\"hive\"]', 'open', ?, ?)", args!(rid, now(), now()));
        let prompt = hive.instructions(
            &hive
                .db
                .get("select * from tasks where id=?", args!(tid))
                .unwrap(),
        );
        assert!(
            prompt.contains("Verified site playbook(s)")
                && prompt.contains("Open /grades")
                && prompt.contains("gh pr create --draft")
        );
    }
}

pub mod codex {
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    pub enum Event {
        Note(String, Value),
        Tool(Value, Value),
        Stopped,
    }
    type Reply = mpsc::Sender<Result<Value, String>>;

    pub struct Codex {
        stdin: Mutex<ChildStdin>,
        child: Mutex<Child>,
        pending: Mutex<HashMap<i64, Reply>>,
        serial: AtomicI64,
        pub alive: AtomicBool,
    }

    impl Codex {
        pub fn spawn(
            cmd: &str,
            env: &[(String, String)],
            events: mpsc::Sender<Event>,
        ) -> Result<Arc<Codex>, String> {
            let mut c = Command::new(cmd);
            c.arg("app-server")
                .envs(env.iter().cloned())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.creation_flags(0x0800_0000);
            }
            let mut child = c
                .spawn()
                .map_err(|e| format!("couldn't start Codex ({cmd}): {e}"))?;
            let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
            let codex = Arc::new(Codex {
                stdin: Mutex::new(stdin),
                child: Mutex::new(child),
                pending: Mutex::new(HashMap::new()),
                serial: AtomicI64::new(0),
                alive: AtomicBool::new(true),
            });
            let me = codex.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let Ok(m) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    match (m.get("id").cloned(), m.get("method").and_then(Value::as_str).map(String::from)) {
                    (Some(id), None) => if let Some(tx) = id.as_i64().and_then(|n| me.pending.lock().unwrap().remove(&n)) {
                        tx.send(match m.get("error") { Some(e) => Err(e["message"].as_str().unwrap_or("Codex error").into()), None => Ok(m["result"].clone()) }).ok();
                    },
                    (Some(id), Some(meth)) if meth == "item/tool/call" => { events.send(Event::Tool(id, m["params"].clone())).ok(); }
                    (Some(id), Some(_)) => me.send(&json!({"id":id,"error":{"code":-32601,"message":"Hive answers no interactive requests."}})),
                    (None, Some(meth)) => { events.send(Event::Note(meth, m["params"].clone())).ok(); }
                    _ => {}
                }
                }
                me.alive.store(false, Ordering::SeqCst);
                for (_, tx) in me.pending.lock().unwrap().drain() {
                    tx.send(Err("Codex stopped.".into())).ok();
                }
                me.child.lock().unwrap().wait().ok();
                events.send(Event::Stopped).ok();
            });
            codex.request("initialize", json!({"clientInfo":{"name":"hive","version":"1"},"capabilities":{"experimentalApi":true}}), 60)?;
            Ok(codex)
        }
        fn send(&self, m: &Value) {
            let mut s = self.stdin.lock().unwrap();
            writeln!(s, "{m}").ok();
            s.flush().ok();
        }
        pub fn request(&self, method: &str, params: Value, secs: u64) -> Result<Value, String> {
            if !self.alive.load(Ordering::SeqCst) {
                return Err("Codex stopped.".into());
            }
            let id = self.serial.fetch_add(1, Ordering::SeqCst) + 1;
            let (tx, rx) = mpsc::channel();
            self.pending.lock().unwrap().insert(id, tx);
            self.send(&json!({"id":id,"method":method,"params":params}));
            rx.recv_timeout(Duration::from_secs(secs))
                .unwrap_or_else(|_| {
                    self.pending.lock().unwrap().remove(&id);
                    Err(format!("Codex didn't answer {method} in {secs}s"))
                })
        }
        pub fn respond(&self, id: Value, result: Value) {
            self.send(&json!({"id":id,"result":result}));
        }
    }

    pub fn tool_result(ok: bool, text: &str, images: &[String]) -> Value {
        let mut items = vec![json!({"type":"inputText","text":text})];
        for url in images {
            items.push(json!({"type":"inputImage","imageUrl":url}));
        }
        json!({"success":ok,"contentItems":items})
    }
}

pub mod claude {
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::Path;
    use std::process::{ChildStdin, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    const NO_HOOKS: &str = r#"{"disableAllHooks": true}"#;

    #[derive(Debug, PartialEq)]
    pub enum Out {
        Session(String),
        Log(&'static str, String),
        Command { text: String, failed: bool },
        Ended { error: Option<String>, queued: u64 },
    }

    pub struct Claude {
        stdin: Mutex<Option<ChildStdin>>,
        pub token: String,
        pub busy: AtomicBool,
        pub interrupted: AtomicBool,
    }

    fn command(cmd: &str, env: &[(String, String)], cwd: &Path) -> Command {
        let mut c = Command::new(cmd);
        c.envs(env.iter().cloned())
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c
    }

    impl Claude {
        pub fn spawn(
            cmd: &str,
            args: &[String],
            env: &[(String, String)],
            cwd: &Path,
            token: String,
            on: impl Fn(&Claude, Option<Out>) + Send + 'static,
        ) -> Result<Arc<Claude>, String> {
            let mut child = command(cmd, env, cwd)
                .args([
                    "-p",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--permission-mode",
                    "bypassPermissions",
                    "--dangerously-skip-permissions",
                    "--strict-mcp-config",
                    "--settings",
                    NO_HOOKS,
                ])
                .args(args)
                .spawn()
                .map_err(|e| format!("couldn't start Claude Code ({cmd}): {e}"))?;
            let stdout = child.stdout.take().unwrap();
            let c = Arc::new(Claude {
                stdin: Mutex::new(child.stdin.take()),
                token,
                busy: AtomicBool::new(false),
                interrupted: AtomicBool::new(false),
            });
            let me = c.clone();
            std::thread::spawn(move || {
                let mut p = Parser::default();
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(m) = serde_json::from_str::<Value>(&line) {
                        for out in p.read(&m) {
                            on(&me, Some(out));
                        }
                    }
                }
                child.wait().ok();
                on(&me, None);
            });
            Ok(c)
        }
        fn send(&self, m: &Value) -> Result<(), String> {
            let mut g = self.stdin.lock().unwrap();
            let s = g.as_mut().ok_or("Claude Code was stopped")?;
            writeln!(s, "{m}")
                .and_then(|_| s.flush())
                .map_err(|e| format!("Claude Code stopped ({e})"))
        }
        pub fn say(&self, text: &str) -> Result<(), String> {
            self.send(&json!({"type":"user","message":{"role":"user","content":text}}))?;
            self.busy.store(true, Ordering::SeqCst);
            Ok(())
        }
        pub fn interrupt(&self) {
            self.interrupted.store(true, Ordering::SeqCst);
            self.send(&json!({"type":"control_request","request_id":crate::api::random(8),"request":{"subtype":"interrupt"}})).ok();
        }
        pub fn close(&self) {
            self.stdin.lock().unwrap().take();
        }
    }

    #[derive(Default)]
    pub struct Parser {
        bash: HashMap<String, String>,
    }

    fn text_of(v: &Value) -> String {
        match v {
            Value::String(t) => t.clone(),
            Value::Array(a) => a
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }

    impl Parser {
        pub fn read(&mut self, m: &Value) -> Vec<Out> {
            if !m["parent_tool_use_id"].is_null() {
                return vec![];
            }
            let mut out = vec![];
            match (
                m["type"].as_str().unwrap_or(""),
                m["subtype"].as_str().unwrap_or(""),
            ) {
                ("system", "init") => {
                    if let Some(id) = m["session_id"].as_str() {
                        out.push(Out::Session(id.into()));
                    }
                }
                ("assistant", _) => {
                    for b in m["message"]["content"].as_array().into_iter().flatten() {
                        let i = &b["input"];
                        match (
                            b["type"].as_str().unwrap_or(""),
                            b["name"].as_str().unwrap_or(""),
                        ) {
                            ("text", _) => {
                                let t = text_of(&b["text"]);
                                if !t.trim().is_empty() {
                                    out.push(Out::Log("agent", t));
                                }
                            }
                            ("tool_use", "Bash") => {
                                self.bash.insert(text_of(&b["id"]), text_of(&i["command"]));
                            }
                            ("tool_use", "Edit" | "Write" | "MultiEdit") => {
                                out.push(Out::Log("files", text_of(&i["file_path"])))
                            }
                            ("tool_use", "NotebookEdit") => {
                                out.push(Out::Log("files", text_of(&i["notebook_path"])))
                            }
                            ("tool_use", "WebSearch") => {
                                out.push(Out::Log("search", text_of(&i["query"])))
                            }
                            _ => {}
                        }
                    }
                }
                ("user", _) => {
                    for b in m["message"]["content"].as_array().into_iter().flatten() {
                        if b["type"] != "tool_result" {
                            continue;
                        }
                        if let Some(cmd) = self.bash.remove(&text_of(&b["tool_use_id"])) {
                            let o = text_of(&b["content"]);
                            let text = format!(
                                "$ {cmd}\n{}",
                                if o.chars().count() > 3000 {
                                    o.chars().take(3000).collect::<String>() + "…"
                                } else {
                                    o
                                }
                            );
                            out.push(Out::Command {
                                text,
                                failed: b["is_error"] == true,
                            });
                        }
                    }
                }
                ("result", sub) => {
                    let error = (m["is_error"] == true || sub.starts_with("error")).then(|| {
                        let r = text_of(&m["result"]);
                        if r.is_empty() {
                            sub.into()
                        } else {
                            r
                        }
                    });
                    out.push(Out::Ended {
                        error,
                        queued: m["queued_turn_count"].as_u64().unwrap_or(0),
                    });
                }
                _ => {}
            }
            out
        }
    }

    pub fn plan(
        cmd: &str,
        env: &[(String, String)],
        cwd: &Path,
        model: (&str, &str),
        prompt: &str,
        schema: &Value,
        input: &str,
        mcp: Option<&str>,
    ) -> Result<(Value, Option<Value>), String> {
        let mut c = command(cmd, env, cwd);
        c.args([
            "-p",
            "--output-format",
            "json",
            "--json-schema",
            &schema.to_string(),
            "--model",
            model.0,
            "--effort",
            model.1,
            "--append-system-prompt",
            prompt,
            "--strict-mcp-config",
            "--permission-mode",
            "plan",
            "--no-session-persistence",
            "--settings",
            NO_HOOKS,
        ])
        .stderr(Stdio::piped());
        if let Some(cfg) = mcp {
            c.args(["--mcp-config", cfg]);
        }
        let mut child = c
            .spawn()
            .map_err(|e| format!("couldn't start Claude Code ({cmd}): {e}"))?;
        let (mut stdin, mut stdout, mut stderr) = (
            child.stdin.take().unwrap(),
            child.stdout.take().unwrap(),
            child.stderr.take().unwrap(),
        );
        let input = input.to_string();
        std::thread::spawn(move || {
            stdin.write_all(input.as_bytes()).ok();
        });
        let ((tx, rx), (etx, erx)) = (mpsc::channel(), mpsc::channel());
        std::thread::spawn(move || {
            let mut s = String::new();
            stdout.read_to_string(&mut s).ok();
            tx.send(s).ok();
        });
        std::thread::spawn(move || {
            let mut s = String::new();
            stderr.read_to_string(&mut s).ok();
            etx.send(s).ok();
        });
        let got = rx.recv_timeout(Duration::from_secs(240));
        child.kill().ok();
        child.wait().ok();
        let out = got.map_err(|_| "the planner took too long".to_string())?;
        let err = erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
        planned(&out).map_err(|e| {
            if out.trim().is_empty() && !err.trim().is_empty() {
                format!("Claude Code failed: {}", err.trim())
            } else {
                e
            }
        })
    }

    pub(crate) fn parse_json_text(raw: &str) -> Result<Value, String> {
        let t = raw.trim();
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            return Ok(v);
        }
        if let Some(rest) = t.strip_prefix("```") {
            let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
            if let Ok(v) = serde_json::from_str::<Value>(
                body.rsplit_once("```")
                    .map(|(b, _)| b)
                    .unwrap_or(body)
                    .trim(),
            ) {
                return Ok(v);
            }
        }
        serde_json::from_str::<Value>(t).map_err(|e| {
            if t.is_empty() {
                "the planner returned an empty answer".into()
            } else {
                format!("the planner's answer wasn't JSON ({e})")
            }
        })
    }

    fn claude_usage(r: &Value) -> Option<Value> {
        let u = r.get("usage")?.as_object()?;
        let g = |k: &str| u.get(k).and_then(Value::as_i64).unwrap_or(0);
        let (i, o, c) = (
            g("input_tokens"),
            g("output_tokens"),
            g("cache_read_input_tokens") + g("cache_creation_input_tokens"),
        );
        (i + o + c > 0).then(|| json!({ "totalTokens": i + o + c, "inputTokens": i, "outputTokens": o, "cachedInputTokens": c }))
    }

    fn planned(out: &str) -> Result<(Value, Option<Value>), String> {
        let t = out.trim();
        let parsed: Value = serde_json::from_str(t).or_else(|_| {
            t.lines()
                .rev()
                .find_map(|l| {
                    serde_json::from_str::<Value>(l.trim())
                        .ok()
                        .filter(|v| v["type"] == "result")
                })
                .ok_or_else(|| format!("Claude Code said: {t}"))
        })?;
        let r = match &parsed {
            Value::Array(items) => items
                .iter()
                .rev()
                .find(|v| v["type"] == "result")
                .or_else(|| items.last())
                .ok_or("Claude Code returned an empty event list")?,
            other => other,
        };
        let sub = r["subtype"].as_str().unwrap_or("");
        if r["is_error"] == true || sub.starts_with("error") {
            let msg = text_of(&r["result"]);
            return Err(format!(
                "planner error: {}",
                if msg.is_empty() { sub } else { &msg }
            ));
        }
        let usage = claude_usage(r);
        if r["structured_output"].is_object() {
            return Ok((r["structured_output"].clone(), usage));
        }
        parse_json_text(&text_of(&r["result"])).map(|v| (v, usage))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn reads_stream_json() {
            let mut p = Parser::default();
            let lines = [
                json!({ "type": "system", "subtype": "init", "session_id": "s1", "tools": ["Bash"], "mcp_servers": [{ "name": "hive", "status": "connected" }] }),
                json!({ "type": "assistant", "parent_tool_use_id": null, "session_id": "s1", "message": { "role": "assistant", "content": [
                { "type": "text", "text": "I'll look." },
                { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "ls", "description": "list" } },
                { "type": "tool_use", "id": "t2", "name": "Write", "input": { "file_path": "/w/a.txt", "content": "x" } },
                { "type": "tool_use", "id": "t3", "name": "WebSearch", "input": { "query": "rust mcp" } },
                { "type": "tool_use", "id": "t4", "name": "mcp__hive__info", "input": { "key": "", "value": "" } }] } }),
                json!({ "type": "user", "parent_tool_use_id": null, "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "a.txt\nb.txt", "is_error": false },
                { "type": "tool_result", "tool_use_id": "t4", "content": [{ "type": "text", "text": "home: x" }] }] } }),
                json!({ "type": "assistant", "parent_tool_use_id": "t9", "message": { "content": [{ "type": "text", "text": "subagent" }] } }),
                json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "session_id": "s1", "queued_turn_count": 0 }),
            ];
            let out: Vec<Out> = lines.iter().flat_map(|l| p.read(l)).collect();
            assert_eq!(
                out,
                vec![
                    Out::Session("s1".into()),
                    Out::Log("agent", "I'll look.".into()),
                    Out::Log("files", "/w/a.txt".into()),
                    Out::Log("search", "rust mcp".into()),
                    Out::Command {
                        text: "$ ls\na.txt\nb.txt".into(),
                        failed: false
                    },
                    Out::Ended {
                        error: None,
                        queued: 0
                    },
                ]
            );
            let err_cmd = [
                json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_use", "id": "t5", "name": "Bash", "input": { "command": "false" } }] } }),
                json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [{ "type": "tool_result", "tool_use_id": "t5", "content": "exit 1", "is_error": true }] } }),
            ];
            let err_out: Vec<Out> = err_cmd.iter().flat_map(|l| p.read(l)).collect();
            assert_eq!(
                err_out,
                vec![Out::Command {
                    text: "$ false\nexit 1".into(),
                    failed: true
                }]
            );
            let failed = json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Not logged in · Please run /login", "queued_turn_count": 0 });
            assert_eq!(
                p.read(&failed),
                vec![Out::Ended {
                    error: Some("Not logged in · Please run /login".into()),
                    queued: 0
                }]
            );
            assert_eq!(p.read(&json!({ "type": "result", "subtype": "error_max_turns", "queued_turn_count": 1 })),
            vec![Out::Ended { error: Some("error_max_turns".into()), queued: 1 }]);
        }
        #[test]
        fn reads_the_planners_answer() {
            assert_eq!(planned(r#"{"type":"result","is_error":false,"result":"","structured_output":{"reply":"ok"}}"#).unwrap().0, json!({ "reply": "ok" }));
            assert_eq!(
                planned(r#"{"type":"result","is_error":false,"result":"{\"reply\":\"ok\"}"}"#)
                    .unwrap()
                    .0,
                json!({ "reply": "ok" })
            );
            let arr = r#"[{"type":"system","subtype":"init"},{"type":"assistant"},{"type":"result","subtype":"success","is_error":false,"result":"","structured_output":{"reply":"hi"},"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100}}]"#;
            let (plan, usage) = planned(arr).unwrap();
            assert_eq!(plan, json!({ "reply": "hi" }));
            assert_eq!(usage.unwrap()["totalTokens"], 115);
            let fenced = r#"[{"type":"result","subtype":"success","is_error":false,"result":"```json\n{\"reply\":\"fenced\"}\n```"}]"#;
            assert_eq!(planned(fenced).unwrap().0, json!({ "reply": "fenced" }));
            assert!(
                planned(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#)
                    .unwrap_err()
                    .contains("Not logged in")
            );
            assert!(planned(r#"[{"type":"result","subtype":"error_max_structured_output_retries","is_error":false,"result":""}]"#).unwrap_err().contains("error_max_structured_output_retries"));
        }
    }
}

mod dispatch {
    use crate::args;
    use crate::codex::tool_result;
    use crate::db::now;
    use crate::hive::{list, list_values, Hive, PHONE_ID};
    use crate::ops::{self, Actor, Role};
    use crate::tools;
    use hive_protocol::{b64, short, str_val as s};
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    impl Hive {
        pub(crate) fn take_lock(&self, name: &str, agent: i64) -> Result<(), String> {
            let got = self.wait_until(120_000, || {
                let mut l = self.locks.lock().unwrap();
                match l.get(name) {
                    Some((h, _)) if *h != agent => None,
                    _ => {
                        l.insert(name.into(), (agent, now()));
                        Some(())
                    }
                }
            });
            got.ok_or_else(|| {
                let h = self
                    .locks
                    .lock()
                    .unwrap()
                    .get(name)
                    .map(|x| x.0)
                    .unwrap_or(0);
                format!(
                    "The {name} is in use by task {}; try again or handoff to that task.",
                    self.holder(h)
                )
            })
        }

        fn holder(&self, agent: i64) -> String {
            self.db.get("select t.id, t.title from agents a join tasks t on t.id=a.task_id where a.id=?", args!(agent))
            .map(|r| format!("#{} {}", r["id"], s(&r["title"]))).unwrap_or_default()
        }

        fn lock_files(&self, files: &[String], agent: i64) -> Result<Value, String> {
            let root = self
                .repo
                .as_ref()
                .map(|r| format!("{}/", r.display()))
                .unwrap_or_default();
            let files: Vec<String> = files
                .iter()
                .map(|f| {
                    f.trim()
                        .strip_prefix(root.as_str())
                        .unwrap_or(f.trim())
                        .trim_start_matches("./")
                        .into()
                })
                .filter(|f: &String| !f.is_empty())
                .collect();
            if files.is_empty() {
                return Err("Name the files to lock.".into());
            }
            let mut locks = self.locks.lock().unwrap();
            if let Some((f, h)) = files.iter().find_map(|f| {
                locks
                    .get(&format!("file {f}"))
                    .filter(|h| h.0 != agent)
                    .map(|h| (f.clone(), h.0))
            }) {
                drop(locks);
                return Err(format!(
                    "{f} is locked by task {}; wait and lock again, or handoff to that task.",
                    self.holder(h)
                ));
            }
            for f in &files {
                locks.insert(format!("file {f}"), (agent, now()));
            }
            drop(locks);
            self.bump();
            Ok(json!(format!(
                "Locked {}. No other worker can lock them until your turn ends.",
                files.join(", ")
            )))
        }

        pub(crate) fn release_all(self: &Arc<Self>, agent: i64) {
            let (t0, mut macs) = (now(), vec![]);
            self.locks.lock().unwrap().retain(|lock, v| {
                if v.0 != agent {
                    return true;
                }
                lock.strip_suffix(" input")
                    .and_then(|id| {
                        self.db
                            .get("select * from nodes where id=? and kind='mac'", args!(id))
                    })
                    .map(|node| macs.push((lock.clone(), node)))
                    .is_some()
            });
            for (lock, node) in macs {
                let me = self.clone();
                std::thread::spawn(move || {
                    me.call_node(&node, "mac_hand_back", &json!({}), agent, 30)
                        .ok();
                    me.locks
                        .lock()
                        .unwrap()
                        .retain(|l, v| !(*l == lock && v.0 == agent && v.1 <= t0));
                    me.bump();
                });
            }
            self.bump();
        }

        pub fn locks(&self) -> Value {
            json!(self
                .locks
                .lock()
                .unwrap()
                .iter()
                .map(|(k, v)| json!({ "lock": k, "agent": v.0, "since": v.1 }))
                .collect::<Vec<_>>())
        }

        pub(crate) fn kinds(&self) -> Vec<String> {
            let mut k = vec!["vm".to_string()];
            if self.repo.is_some() {
                k.push("hive".into());
            }
            k.extend(
                self.db
                    .all("select distinct kind from nodes order by kind", &[])
                    .iter()
                    .map(|r| s(&r["kind"])),
            );
            k
        }

        pub(crate) fn task_kinds(&self, task: &Value) -> Vec<String> {
            let k = list(&task["nodes"]);
            if k.is_empty() {
                vec!["vm".into()]
            } else {
                k
            }
        }

        pub(crate) fn tools_for(&self, kinds: &[String]) -> Vec<Value> {
            const HIDDEN: &[&str] = &[
                "browser_type_password",
                "mac_type_password",
                "windows_type_password",
                "mac_hand_back",
                "mac_restore_phone_passcode",
            ];
            let mut out = tools::worker(kinds);
            let mut names: HashSet<String> = out.iter().map(|t| s(&t["name"])).collect();
            for n in self
                .db
                .all("select kind, tools from nodes order by seen desc", &[])
            {
                if !kinds.contains(&s(&n["kind"])) {
                    continue;
                }
                for mut t in list_values(&n["tools"]) {
                    let name = s(&t["name"]);
                    if HIDDEN.contains(&name.as_str()) {
                        continue;
                    }
                    if n["kind"] == "browser" {
                        t["inputSchema"]["properties"]["browser"] = json!({"type":"string","description":"Browser device ID from browser_devices."});
                    }
                    if names.insert(name) {
                        out.push(t);
                    }
                }
            }
            out
        }

        fn device_for(&self, tool: &str) -> Option<(Value, Value)> {
            self.db.all("select id, kind, coalesce(display_name,name) as name, seen, tools from nodes order by seen desc", &[]).into_iter()
            .find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == tool).map(|t| (n.clone(), t)))
        }

        pub fn call_node(
            &self,
            node: &Value,
            tool: &str,
            args: &Value,
            agent: i64,
            secs: u64,
        ) -> Result<Value, String> {
            let (id, kind) = (s(&node["id"]), s(&node["kind"]));
            if id == PHONE_ID && !hive_phone::connected() {
                return Err("The iPhone is offline. Open Hive Phone first.".into());
            }
            let seen = || {
                self.db
                    .get("select seen from nodes where id=?", args!(id))
                    .and_then(|n| n["seen"].as_i64())
                    .unwrap_or(0)
            };
            let here = || {
                let t = seen();
                (t >= now() - 90_000).then_some(t)
            };
            if here().is_none() {
                let wait = if seen() >= now() - 300_000 { 30_000 } else { 0 };
                if wait == 0 || self.wait_until(wait, here).is_none() {
                    return Err(format!(
                        "The owner's {kind} ({}) is offline, so {tool} can't run right now.",
                        s(&node["name"])
                    ));
                }
            }
            let call = self.db.run(
                "insert into calls(node,tool,args,agent_id,at) values(?,?,?,?,?)",
                args!(id, tool, args.clone(), agent, now()),
            );
            self.bump();
            let done = self.wait_until(secs * 1000, || {
                self.db
                    .get(
                        "select result from calls where id=? and status='done'",
                        args!(call),
                    )
                    .map(|r| s(&r["result"]))
            });
            self.db
                .run("update calls set args='{}' where id=?", args!(call));
            match done {
                Some(r) => Ok(serde_json::from_str(&r).unwrap_or(json!({ "text": r }))),
                None => {
                    self.db
                        .run("update calls set status='timeout' where id=?", args!(call));
                    Err(if here().is_none() {
                        format!("The {kind} went offline during {tool}: check, then try again.")
                    } else {
                        format!("The {kind} didn't answer {tool} within {secs}s.")
                    })
                }
            }
        }

        pub(crate) fn run_orchestrator_tool(
            &self,
            name: &str,
            a: &Value,
        ) -> (bool, String, Vec<String>) {
            let res = match name {
            "inspect" => ops::inspect(self, &s(&a["kind"]), a["id"].as_i64().unwrap_or(0), &s(&a["name"])).map(|v| v.to_string()),
            "history" => Ok(serde_json::to_string(&self.history(&s(&a["query"]), &s(&a["project"]), a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX), 10)).unwrap_or_default()),
            "info" => ops::info(self, &s(&a["key"]), &s(&a["value"])),
            "memory" => ops::memory(self, a).map(|v| v.to_string()),
            _ => Err(format!("Orchestrator agent is read-only for tool '{name}'; delegate execution to a worker.")),
        };
            match res {
                Ok(t) => (true, t, vec![]),
                Err(e) => (false, e, vec![]),
            }
        }

        pub(crate) fn tool(self: &Arc<Self>, params: &Value) -> Value {
            let (name, a, tid) = (
                s(&params["tool"]),
                &params["arguments"],
                s(&params["threadId"]),
            );
            if self.watchers.lock().unwrap().contains_key(&tid) {
                let (ok, t, img) = self.run_orchestrator_tool(&name, a);
                return tool_result(ok, &t, &img);
            }
            let row = self
                .db
                .get("select * from agents where thread=?", args!(tid))
                .unwrap_or(json!({}));
            let (ok, t, img) = self.run_tool(
                &name,
                a,
                row["id"].as_i64().unwrap_or(0),
                row["task_id"].as_i64().unwrap_or(0),
            );
            tool_result(ok, &t, &img)
        }

        pub(crate) fn cap_tool_output(&self, name: &str, text: String) -> String {
            let chars = text.chars().count();
            if chars <= 6_000 {
                return text;
            }
            let path = self.save_file(&format!("{name}-output.txt"), text.as_bytes(), "tool");
            format!(
                "{}\n\n[Output truncated: full {chars} chars saved at {}.]",
                text.chars().take(5_000).collect::<String>(),
                path.display()
            )
        }

        pub(crate) fn run_tool(
            self: &Arc<Self>,
            name: &str,
            a: &Value,
            agent: i64,
            task: i64,
        ) -> (bool, String, Vec<String>) {
            let (id, arguments) = (
                crate::api::random(12),
                if name.contains("password") {
                    json!({})
                } else {
                    a.clone()
                },
            );
            let rec = |st: &str, out: &str| {
                self.log(agent, task, 0, "tool-item", &json!({"id":id,"type":"mcpToolCall","tool":name,"arguments":arguments,"status":st,"output":out}).to_string())
            };
            rec("inProgress", "");
            match self.tool_inner(name, a, agent, task).and_then(|v| {
                if v["error"].is_null() {
                    Ok(v)
                } else {
                    Err(s(&v["error"]))
                }
            }) {
                Ok(v) => {
                    if name != "sim" {
                        self.record_evidence(agent, false, None);
                    }
                    let images: Vec<String> = v["images"]
                        .as_array()
                        .map(|i| {
                            i.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    for img in &images {
                        if let Some((hdr, enc)) = img.split_once(',') {
                            let ext = match hdr {
                                "data:image/png;base64" => "png",
                                "data:image/jpeg;base64" => "jpg",
                                "data:image/webp;base64" => "webp",
                                _ => continue,
                            };
                            if let Some(bytes) = b64::decode(enc) {
                                let p = self.save_file(&format!("{name}.{ext}"), &bytes, "agent");
                                if let Some(fid) = p
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .and_then(|n| n.split('-').next())
                                {
                                    self.log(
                                        agent,
                                        task,
                                        0,
                                        "image",
                                        &json!({"url": format!("api/files/{fid}"), "tool": name})
                                            .to_string(),
                                    );
                                }
                            }
                        }
                    }
                    let text = self
                        .cap_tool_output(name, if v.is_string() { s(&v) } else { s(&v["text"]) });
                    rec("completed", &text);
                    (true, text, images)
                }
                Err(e) => {
                    if name != "sim" {
                        self.record_evidence(
                            agent,
                            false,
                            Some(format!("{name}: {}", short(&e, 200))),
                        );
                    }
                    rec("failed", &e);
                    (false, e, vec![])
                }
            }
        }

        fn require_node(&self, task: i64, node: &str) -> Result<(), String> {
            if task <= 0 {
                return Ok(());
            }
            let Some(trow) = self
                .db
                .get("select nodes from tasks where id=?", args!(task))
            else {
                return Ok(());
            };
            if self.task_kinds(&trow).iter().any(|k| k == node) {
                return Ok(());
            }
            Err(format!("Task #{task} is not granted node '{node}'. Call request_help(kind=\"capability\", node=\"{node}\", ...) to ask the orchestrator."))
        }

        pub(crate) fn tool_inner(
            self: &Arc<Self>,
            name: &str,
            a: &Value,
            agent: i64,
            task: i64,
        ) -> Result<Value, String> {
            let actor = if agent == 0 && task == 0 {
                Actor::orchestrator()
            } else {
                Actor::worker(agent, task)
            };
            match name {
                "inspect" => {
                    if !actor.is_control_plane() {
                        return Err("Only the orchestrator agent can call inspect; workers use history or request_help.".into());
                    }
                    return ops::inspect(
                        self,
                        &s(&a["kind"]),
                        a["id"].as_i64().unwrap_or(0),
                        &s(&a["name"]),
                    )
                    .map(|v| json!(v.to_string()));
                }
                "browser_devices" => {
                    self.require_node(task, "browser")?;
                    return Ok(json!(serde_json::to_string(&self.db.all("select id, coalesce(display_name,name) as name, seen from nodes where kind='browser' order by seen desc", &[])).unwrap()));
                }
                "handoff" => {
                    return ops::handoff(
                        self,
                        actor,
                        a["task"].as_i64().ok_or("give the task id")?,
                        &s(&a["kind"]),
                        &s(&a["text"]),
                    )
                    .map(|m| json!(m))
                }
                "request_help" => {
                    return ops::request_help(
                        self,
                        actor,
                        &s(&a["kind"]),
                        &s(&a["text"]),
                        &s(&a["node"]),
                    )
                    .map(|m| json!(m))
                }
                "history" => {
                    return Ok(json!(serde_json::to_string(&self.history(
                        &s(&a["query"]),
                        &s(&a["project"]),
                        a["before"].as_i64().filter(|n| *n > 0).unwrap_or(i64::MAX),
                        10
                    ))
                    .unwrap()))
                }
                "info" => return ops::info(self, &s(&a["key"]), &s(&a["value"])).map(|m| json!(m)),
                "memory" => return ops::memory(self, a).map(|v| json!(v.to_string())),
                "type_password" => {
                    let kind = match s(&a["kind"]).trim().to_ascii_lowercase().as_str() {
                        "" | "login" => "login",
                        "card" => "card",
                        o => return Err(format!("kind must be 'login' or 'card', got '{o}'")),
                    };
                    let (site, user, tool, field) = (
                        s(&a["site"]),
                        s(&a["username"]),
                        s(&a["tool"]),
                        s(&a["field"]),
                    );
                    if kind == "card" {
                        if a["confirmed"] != true {
                            return Err("Payment card entry is a one-way door: confirm with the owner first, then retry with confirmed=true.".into());
                        }
                        if field.trim().is_empty() {
                            return Err("Give field (number | exp | cvv | zip | cardholder) when kind='card'.".into());
                        }
                    }
                    if tool.is_empty() {
                        return (if kind == "card" {
                            crate::vm::type_card_field(&site, &field)
                        } else {
                            crate::vm::type_password(&site, &user)
                        })
                        .map(|m| json!(m));
                    }
                    let target = match tool.as_str() { "browser_type" => "browser_type_password", "mac_type" | "mac_input" => "mac_type_password", "windows_type" | "windows_input" => "windows_type_password", _ => return Err("tool must be browser_type, mac_type/mac_input, or windows_type/windows_input".into()) };
                    let mut args = serde_json::from_str::<Value>(&s(&a["args"]))
                        .ok()
                        .filter(Value::is_object)
                        .unwrap_or(json!({}));
                    args["kind"] = json!(kind);
                    args["site"] = json!(site);
                    args["username"] = json!(user);
                    args["field"] = json!(field);
                    let r = self.tool_inner(target, &args, agent, task)?;
                    return Ok(if r["error"].is_null() {
                        if kind == "card" {
                            json!(format!(
                                "Typed saved card '{}' field '{field}' with {tool}.",
                                if site.is_empty() { "default" } else { &site }
                            ))
                        } else {
                            json!(format!("Typed the saved password for {site} with {tool}."))
                        }
                    } else {
                        r
                    });
                }
                "lock" => return self.lock_files(&list(&a["files"]), agent),
                "reinstall" => {
                    self.require_node(task, "hive")?;
                    return ops::reinstall(self, actor).map(|r| json!(r.message));
                }
                "rule" => {
                    return ops::add_rule(self, &s(&a["text"]), &s(&a["quote"]), &s(&a["scope"]))
                        .map(|r| json!(format!("Saved as R{r}.")))
                }
                "page_code" => {
                    self.require_node(task, "browser")?;
                    return ops::set_page_code(
                        self,
                        a["rule"].as_i64().unwrap_or(0),
                        &s(&a["css"]),
                        &s(&a["js"]),
                    )
                    .map(|m| json!(m));
                }
                _ => {}
            }
            if actor.role == Role::Orchestrator {
                return Err(format!("Orchestrator agent cannot invoke execution tool '{name}'; dispatch a worker instead."));
            }
            let selected = a["browser"].as_str().filter(|id| !id.is_empty());
            let internal_kind = match name {
                "browser_type_password" => Some("browser"),
                "mac_type_password" | "mac_hand_back" => Some("mac"),
                "windows_type_password" => Some("windows"),
                _ => None,
            };
            let (node, decl) = if name.starts_with("browser_") {
            let devices = self.db.all("select id, kind, name, seen, tools from nodes where kind='browser' order by seen desc", &[]);
            let online: Vec<Value> = devices.iter().filter(|n| n["seen"].as_i64().unwrap_or(0) > now() - 90_000).cloned().collect();
            if selected.is_none() && online.len() > 1 { return Err("Choose a browser device ID with browser_devices and pass browser on every call.".into()); }
            let pool = if selected.is_some() || online.is_empty() { devices } else { online };
            pool.into_iter().filter(|n| selected.is_none_or(|id| n["id"] == id))
                .find_map(|n| list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).or_else(|| internal_kind.map(|_| json!({}))).map(|t| (n, t)))
        } else if let Some(kind) = internal_kind {
            self.db.get("select id, kind, name, seen, tools from nodes where kind=? order by seen desc limit 1", args!(kind))
                .map(|n| { let d = list_values(&n["tools"]).into_iter().find(|t| t["name"] == name).unwrap_or(json!({})); (n, d) })
        } else { self.device_for(name) }.ok_or(format!("Hive has no tool called {name}"))?;
            self.require_node(task, &s(&node["kind"]))?;
            if node["name"] == "Safari on iPhone" {
                self.take_lock(&format!("{PHONE_ID} touch"), agent)?;
            }
            let mac_input = node["kind"] == "mac"
                && matches!(
                    name,
                    "mac_screenshot"
                        | "mac_take_over"
                        | "mac_input"
                        | "mac_click"
                        | "mac_drag"
                        | "mac_scroll"
                        | "mac_key"
                        | "mac_type"
                        | "mac_type_password"
                        | "mac_authenticate"
                );
            if let Some(lock) = if mac_input {
                Some("input")
            } else {
                decl["lock"].as_str()
            } {
                self.take_lock(&format!("{} {lock}", s(&node["id"])), agent)?;
            }
            let mut args = if matches!(
                name,
                "browser_type_password" | "mac_type_password" | "windows_type_password"
            ) {
                let mut safe = json!({ "kind": s(&a["kind"]), "site": s(&a["site"]), "username": s(&a["username"]), "field": s(&a["field"]) });
                if name == "browser_type_password" {
                    safe["tab"] = a["tab"].clone();
                    safe["i"] = a["i"].clone();
                }
                safe
            } else {
                a.clone()
            };
            if let Some(p) = a["vm_path"].as_str() {
                args["data"] = json!(b64::encode(
                    &std::fs::read(p).map_err(|e| format!("couldn't read {p}: {e}"))?
                ));
            }
            let secs = a["timeout"]
                .as_u64()
                .map(|t| t.clamp(1, 1800) + 15)
                .or(decl["timeout"].as_u64())
                .unwrap_or(120);
            let mut r = self.call_node(&node, name, &args, agent, secs)?;
            if name == "browser_open" && r["error"].is_null() {
                let pbs = crate::memory::playbooks_for_host(&self.db, &s(&a["url"]));
                let hint = crate::memory::format_playbooks_hint(&pbs);
                if !hint.is_empty() {
                    for p in &pbs {
                        if let Some(pid) = p["id"].as_i64() {
                            self.db.run(
                                "update memory set uses=uses+1 where id=? and tier='playbook'",
                                args!(pid),
                            );
                        }
                    }
                    r["text"] = json!(format!(
                        "{}\n\n{hint}",
                        r["text"]
                            .as_str()
                            .map(String::from)
                            .unwrap_or_else(|| r.to_string())
                    ));
                }
            }
            if name == "mac_apple" && r["error"].is_null() {
                let act = s(&a["action"]);
                if matches!(act.as_str(), "delete_reminder" | "delete_event") {
                    if !s(&a["external_id"]).is_empty() {
                        self.db.run(
                            "update tasks set external_ref='' where external_ref like ?",
                            args!(format!("%:{}", s(&a["external_id"]))),
                        );
                    }
                } else if task > 0 {
                    if let Some(ext) = r["external_id"].as_str().filter(|v| !v.is_empty()) {
                        self.db.run(
                            "update tasks set external_ref=? where id=?",
                            args!(
                                format!("{}:{ext}", r["apple_kind"].as_str().unwrap_or("reminder")),
                                task
                            ),
                        );
                    }
                }
            }
            if name == "mac_hand_back" || (name == "mac_input" && a["action"] == "hand_back") {
                let lock = format!("{} input", s(&node["id"]));
                self.locks
                    .lock()
                    .unwrap()
                    .retain(|l, v| !(*l == lock && v.0 == agent));
                self.bump();
            }
            if let (Some(data), Some(fname)) = (r["data"].as_str(), r["name"].as_str()) {
                let path = self.save_file(
                    fname,
                    &b64::decode(data).ok_or("the device sent a broken file")?,
                    &s(&node["kind"]),
                );
                r = json!({ "text": format!("{}Saved at {}", r["text"].as_str().map(|t| format!("{t}\n")).unwrap_or_default(), path.display()) });
            }
            Ok(r)
        }

        pub fn save_file(&self, name: &str, data: &[u8], node: &str) -> PathBuf {
            let clean: String = name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || ".-_ ".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let id = self.db.run(
                "insert into files(name,size,node,at) values(?,?,?,?)",
                args!(clean, data.len(), node, now()),
            );
            let dir = self.state.join("files");
            std::fs::create_dir_all(&dir).ok();
            let path = dir.join(format!("{id}-{clean}"));
            std::fs::write(&path, data).ok();
            self.bump();
            path
        }
    }
}

pub mod planner {
    use crate::args;
    use crate::hive::{list, node_online, Engine, Hive, CLAUDE_PLANNER, PLANNER_MODEL};
    use crate::ops::{self, Actor};
    use hive_protocol::{short, str_val as s};
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    pub const PLANNER: &str = include_str!("../../research/orchestrator.md");
    pub const WORKER: &str = include_str!("../../research/worker.md");
    pub const PROMPTS: [(&str, &str); 2] = [("orchestrator", PLANNER), ("worker", WORKER)];

    impl Hive {
        pub fn plan(self: &Arc<Self>, id: i64) {
            let Some(req) = self.db.get("select * from requests where id=?", args!(id)) else {
                return;
            };
            self.log(0, 0, id, "orchestrator input", &self.planner_input(&req));
            match self.plan_inner(&req) {
                Ok(reply) => {
                    self.db.run(
                        "update requests set status='planned', reply=? where id=?",
                        args!(reply, id),
                    );
                    self.log(0, 0, id, "hive", &reply);
                }
                Err(e) => {
                    self.db.run(
                        "update requests set status='failed', reply=? where id=?",
                        args!(format!("Hive couldn't plan this: {e}"), id),
                    );
                    self.log(
                        0,
                        0,
                        id,
                        "hive",
                        &format!("Couldn't plan this request: {e}"),
                    );
                }
            }
            self.bump();
        }

        pub fn history(&self, query: &str, project: &str, before: i64, limit: i64) -> Vec<Value> {
            self.db.all("select r.id,r.at,r.node,r.text,(select json_group_array(json_object('id',t.id,'title',t.title,'project',t.project,'status',t.status,'outcome',t.outcome)) from tasks t where t.request_id=r.id) as tasks \
            from requests r where r.id<? and (instr(lower(r.text),lower(?))>0 or exists (select 1 from log l where (l.request_id=r.id or l.task_id in (select id from tasks where request_id=r.id)) and l.who='owner' and instr(lower(l.text),lower(?))>0)) \
            and (?='' or exists (select 1 from tasks t where t.request_id=r.id and t.project=?)) order by r.id desc limit ?", args!(before, query, query, project, project, limit.clamp(1, 20))).into_iter().map(|mut r| {
            r["tasks"] = serde_json::from_str(&s(&r["tasks"])).unwrap_or(json!([]));
            r["followups"] = json!(self.db.all("select id,task_id,at,text from log where (request_id=? or task_id in (select id from tasks where request_id=?)) and who='owner' order by id desc limit 20", args!(r["id"].clone(), r["id"].clone())));
            r
        }).collect()
        }

        pub(crate) fn planner_input(&self, req: &Value) -> String {
            let ctx: Value = serde_json::from_str(&s(&req["context"])).unwrap_or(json!({}));
            let rn = s(&req["node"]);
            let rns = if rn.is_empty() {
                vec![]
            } else {
                vec![rn.clone()]
            };
            let total = self
                .db
                .get(
                    "select count(*) as n from rules where active=1 and (code is null or code='')",
                    &[],
                )
                .and_then(|r| r["n"].as_i64())
                .unwrap_or(0) as usize;
            let matching = ops::rules_for(
                self,
                &rns,
                &s(&ctx["site"]),
                &s(&ctx["app"]),
                &s(&ctx["folder"]),
                &s(&ctx["project"]),
            );
            let fmt = ops::format_rules_organized(&matching);
            let hidden = total.saturating_sub(
                matching
                    .iter()
                    .filter(|r| r["code"].is_null() || s(&r["code"]).trim().is_empty())
                    .count(),
            );
            let mut t = String::from("The owner's rules:\n");
            if !fmt.is_empty() {
                t += &fmt;
                t.push('\n');
            }
            if hidden > 0 {
                t += &format!("(+{hidden} scoped rules loaded per worker; call inspect(kind=\"rules\") if needed)\n");
            }
            t += if self.repo.is_some() {
                "\nNodes: vm, hive"
            } else {
                "\nNodes: vm"
            };
            for n in self.db.all(
                "select id,kind,coalesce(display_name,name) as name,seen from nodes order by kind",
                &[],
            ) {
                t += &format!(
                    ", {} ({}, {})",
                    s(&n["kind"]),
                    s(&n["name"]),
                    if node_online(&n) { "online" } else { "offline" }
                );
            }
            let projects = ops::list_projects(self);
            if !projects.is_empty() {
                t += "\n\nProjects:\n";
                for p in projects.iter().take(12) {
                    let sum = s(&p["summary"]);
                    t += &if sum.is_empty() {
                        format!("- {}\n", s(&p["slug"]))
                    } else {
                        format!("- {}: {}\n", s(&p["slug"]), short(&sum, 220))
                    };
                }
            }
            t += "\n\nOpen tasks:\n";
            for task in self.db.all("select t.id,t.title,t.status,t.nodes,t.project,t.agent_id,t.depends_on,t.need,a.task_id as on_task from tasks t left join agents a on a.id=t.agent_id where t.status in ('open','queued','working','needs','idle') order by t.id", &[]) {
            let who = match (task["agent_id"].as_i64(), task["on_task"].as_i64()) {
                (Some(a), Some(on)) if on != task["id"].as_i64().unwrap_or(0) => format!(", worker {a}, which is on #{on} now"),
                (Some(a), _) => format!(", worker {a}"), _ => String::new(),
            };
            let dep = task["depends_on"].as_i64().filter(|&d| d > 0).map(|d| format!(", depends_on #{d}")).unwrap_or_default();
            let need = if s(&task["status"]) == "needs" && !s(&task["need"]).is_empty() { format!(", needs: {}", short(&s(&task["need"]), 120)) } else { String::new() };
            t += &format!("#{} [{}] {} (nodes {}, project {}{who}{dep}{need})\n", task["id"], s(&task["status"]), s(&task["title"]), s(&task["nodes"]), s(&task["project"]));
        }
            let recent = self.db.all(
                "select id,node,text from requests where id<? order by id desc limit 5",
                args!(req["id"].as_i64().unwrap_or(i64::MAX)),
            );
            if !recent.is_empty() {
                t += "\nRecent requests (use inspect or history for details):\n";
                for r in recent.iter().rev() {
                    t += &format!(
                        "- #{} [{}]: {}\n",
                        r["id"],
                        s(&r["node"]),
                        short(&s(&r["text"]), 140)
                    );
                }
            }
            t += &format!(
                "\nRequest #{} from {} ({}):\n{}\n",
                req["id"],
                rn,
                s(&req["agent"]),
                s(&req["text"])
            );
            let raw = s(&req["context"]);
            if !raw.is_empty() && raw != "null" && raw != "{}" {
                t += &format!("Context: {raw}\n");
            }
            t
        }

        fn planner_cwd(&self) -> &std::path::Path {
            self.repo.as_deref().unwrap_or(&self.state)
        }
        fn prompt_key(name: &str) -> &str {
            if name == "agent" {
                "worker"
            } else {
                name
            }
        }

        pub fn prompt(&self, name: &str) -> Option<String> {
            let key = Self::prompt_key(name);
            let own = PROMPTS.iter().find(|p| p.0 == key)?.1;
            let custom = std::fs::read_to_string(self.state.join(format!("{key}.md")))
                .ok()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    (key == "worker")
                        .then(|| {
                            std::fs::read_to_string(self.state.join("agent.md"))
                                .ok()
                                .filter(|t| !t.trim().is_empty())
                        })
                        .flatten()
                });
            Some(custom.unwrap_or_else(|| own.into()))
        }

        pub fn set_prompt(&self, name: &str, text: &str) -> Result<(), String> {
            let key = Self::prompt_key(name);
            let own = PROMPTS
                .iter()
                .find(|p| p.0 == key)
                .ok_or("There are no such instructions.")?
                .1;
            let path = self.state.join(format!("{key}.md"));
            if key == "worker" {
                std::fs::remove_file(self.state.join("agent.md")).ok();
            }
            if text.trim().is_empty() || text.trim() == own.trim() {
                std::fs::remove_file(&path).ok();
                return Ok(());
            }
            std::fs::write(&path, text).map_err(|e| format!("Couldn't save them: {e}"))
        }

        fn plan_inner(self: &Arc<Self>, req: &Value) -> Result<String, String> {
            let id = req["id"].as_i64().unwrap_or(0);
            if let Engine::Claude { cmd, env } = &self.engine {
                let tok = crate::api::random(24);
                let mcp = (!self.local.is_empty()).then(|| { self.mcp.lock().unwrap().insert(tok.clone(), 0); json!({"mcpServers":{"hive":{"type":"http","url":format!("{}/mcp/{tok}", self.local)}}}).to_string() });
                let res = crate::claude::plan(
                    cmd,
                    env,
                    self.planner_cwd(),
                    CLAUDE_PLANNER,
                    &self.prompt("orchestrator").unwrap_or_default(),
                    &plan_schema(&self.kinds()),
                    &self.planner_input(req),
                    mcp.as_deref(),
                );
                self.mcp.lock().unwrap().remove(&tok);
                let (plan, usage) = res?;
                if let Some(u) = usage {
                    self.db.save_usage(&format!("claude-plan-{id}"), 0, &u);
                }
                return Ok(self.apply_plan(id, req, &plan));
            }
            let codex = self.codex()?;
            let tools: Vec<Value> = crate::tools::orchestrator()
                .iter()
                .map(crate::tools::for_codex)
                .collect();
            let started = codex.request("thread/start", json!({"model":PLANNER_MODEL.0,"ephemeral":true,"approvalPolicy":"never","sandbox":"read-only","cwd":self.planner_cwd().to_string_lossy(),"developerInstructions":self.prompt("orchestrator").unwrap_or_default(),"dynamicTools":tools}), 60)?;
            let thread = s(&started["thread"]["id"]);
            let (tx, rx) = mpsc::channel();
            self.watchers.lock().unwrap().insert(thread.clone(), tx);
            let res = (|| {
                codex.request("turn/start", json!({"threadId":thread,"effort":PLANNER_MODEL.1,"input":[{"type":"text","text":self.planner_input(req)}],"outputSchema":plan_schema(&self.kinds())}), 60)?;
                let mut last = String::new();
                loop {
                    let (m, p) = rx
                        .recv_timeout(Duration::from_secs(240))
                        .map_err(|_| "the planner took too long".to_string())?;
                    if m == "thread/tokenUsage/updated" {
                        self.db.save_usage(&thread, 0, &p["tokenUsage"]["total"]);
                    }
                    if m == "item/completed" && p["item"]["type"] == "agentMessage" {
                        last = s(&p["item"]["text"]);
                    }
                    if m == "turn/completed" {
                        if let Some(e) = p["turn"]["error"].as_object() {
                            return Err(format!("planner error: {}", s(&e["message"].clone())));
                        }
                        break;
                    }
                }
                crate::claude::parse_json_text(&last)
            })();
            self.watchers.lock().unwrap().remove(&thread);
            Ok(self.apply_plan(id, req, &res?))
        }

        pub fn apply_plan(self: &Arc<Self>, id: i64, req: &Value, plan: &Value) -> String {
            if !s(&req["agent"]).is_empty() {
                self.bump();
                return s(&plan["reply"]);
            }
            for p in plan["projects"].as_array().into_iter().flatten() {
                if let Err(e) = ops::upsert_project(
                    self,
                    Actor::orchestrator(),
                    &s(&p["slug"]),
                    &s(&p["title"]),
                    &s(&p["summary"]),
                    None,
                ) {
                    self.log(0, 0, id, "hive", &format!("Couldn't update project: {e}"));
                }
            }
            for r in plan["rules"].as_array().into_iter().flatten() {
                if let Err(e) =
                    ops::add_rule(self, &s(&r["text"]), &s(&r["quote"]), &s(&r["scope"]))
                {
                    self.log(0, 0, id, "hive", &format!("Couldn't save rule: {e}"));
                }
            }
            let messaged: HashSet<i64> = plan["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["task"].as_i64())
                .collect();
            let mut granted = Vec::new();
            for g in plan["grant"].as_array().into_iter().flatten() {
                let tid = g["task"].as_i64().unwrap_or(0);
                match ops::grant_nodes(self, Actor::orchestrator(), tid, &list(&g["nodes"])) {
                    Ok(_) if tid > 0 => granted.push(tid),
                    Ok(_) => {}
                    Err(e) => self.log(
                        0,
                        tid,
                        id,
                        "hive",
                        &format!("Couldn't grant nodes to task #{tid}: {e}"),
                    ),
                }
            }
            for t in plan["tasks"].as_array().into_iter().flatten() {
                self.add_task(id, t);
            }
            for t in plan["start"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
            {
                if let Err(e) = self.start_now(t) {
                    self.log(0, t, id, "hive", &format!("Couldn't start task #{t}: {e}"));
                }
            }
            for t in plan["drop"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
            {
                self.drop_task(t);
            }
            for m in plan["messages"].as_array().into_iter().flatten() {
                let tid = m["task"].as_i64().unwrap_or(0);
                if let Err(e) = self.message_task(tid, id, &s(&m["text"]), "owner") {
                    self.log(
                        0,
                        tid,
                        id,
                        "hive",
                        &format!("Couldn't pass the message to task #{tid}: {e}"),
                    );
                }
            }
            for tid in granted {
                if !messaged.contains(&tid)
                    && self
                        .db
                        .get(
                            "select agent_id from tasks where id=? and agent_id is not null",
                            args!(tid),
                        )
                        .is_some()
                {
                    self.message_task(tid, id, "Additional device nodes were granted to your task; your updated tools are now active.", "hive").ok();
                }
            }
            self.bump();
            s(&plan["reply"])
        }
    }

    pub(crate) fn plan_schema(kinds: &[String]) -> Value {
        let (st, int) = (json!({ "type": "string" }), json!({ "type": "integer" }));
        json!({
            "type": "object", "additionalProperties": false,
            "required": ["reply", "tasks", "messages", "grant", "rules", "projects", "start", "drop"],
            "properties": {
                "reply": st,
                "tasks": { "type": "array", "items": { "type": "object", "additionalProperties": false,
                    "required": ["title", "quote", "nodes", "level", "project", "depends_on", "continue_worker", "every"],
                    "properties": { "title": st, "quote": st, "project": st, "nodes": { "type": "array", "items": { "type": "string", "enum": kinds } },
                        "level": { "type": "string", "enum": ["easy", "normal", "hard", "hardest"] }, "depends_on": int, "continue_worker": int, "every": int } } },
                "messages": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["task", "text"], "properties": { "task": int, "text": st } } },
                "grant": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["task", "nodes"], "properties": { "task": int, "nodes": { "type": "array", "items": { "type": "string", "enum": kinds } } } } },
                "rules": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["text", "quote", "scope"], "properties": { "text": st, "quote": st, "scope": st } } },
                "projects": { "type": "array", "items": { "type": "object", "additionalProperties": false, "required": ["slug", "title", "summary"], "properties": { "slug": st, "title": st, "summary": st } } },
                "start": { "type": "array", "items": int }, "drop": { "type": "array", "items": int },
            }
        })
    }
}
