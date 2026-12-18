//! Hive's one database: requests, projects, tasks, agents, messages, rules, generalized structured objects, FTS5 memory, nodes, calls, files, log.
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{params_from_iter, Connection};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const SCHEMA: &str = "
create table if not exists requests(id integer primary key, at integer, node text, agent text, text text, context text, status text default 'new', reply text);
create table if not exists projects(slug text primary key, title text default '', summary text default '', default_nodes text default '[]', path text default '', node text default '', status text default 'active', updated integer default 0);
create table if not exists tasks(id integer primary key, request_id integer, project text default '', title text, quote text, nodes text default '[]', level text default 'normal', status text default 'open', agent_id integer, outcome text, why text, need text, at integer, updated integer, reviewed_at integer default 0, checked_at integer default 0, checked_log_id integer default 0, every integer default 0, depends_on integer default 0, continue_agent integer default 0, external_ref text default '', progress text default '', provider text default '', model text default '', effort text default '', mode text default 'worker', view_html text default '', view_state text default '{}', view_rev integer default 0);
create table if not exists rules(id integer primary key, text text, quote text, scope text default '', code text, check_cmd text default '', when_json text default '', hits integer default 0, fails integer default 0, last_hit integer default 0, overrides integer default 0, at integer, active integer default 1);
create table if not exists approvals(id text primary key, at integer, task_id integer default 0, agent_id integer default 0, tool text not null, action text default '', summary text not null, detail text default '', payload_hash text not null, target_app text default '', target_url text default '', status text default 'pending', decided_at integer default 0);
create table if not exists apps(slug text primary key, title text default '', description text default '', html text default '', state_json text default '{}', version integer default 1, updated integer default 0, meta text default '{}');
create table if not exists agents(id integer primary key, task_id integer, kind text default 'codex', role text default 'worker', name text, thread text, status text default 'working', at integer, updated integer, tools text default '', model text default '', effort text default '', usage text default '{}');
create table if not exists messages(id integer primary key, at integer, from_agent integer default 0, from_task integer default 0, to_agent integer default 0, to_task integer default 0, kind text default 'fact', hops integer default 1, text text, seen integer default 0);
create table if not exists log(id integer primary key, at integer, agent_id integer, task_id integer, request_id integer, who text, text text);
create table if not exists nodes(id text primary key, kind text, name text, display_name text, notes text default '', tools text default '[]', seen integer, version text);
create table if not exists calls(id integer primary key, node text, tool text, args text, status text default 'queued', result text, agent_id integer, at integer);
create table if not exists tokens(hash text primary key, node text, node_id text default '', at integer);
create table if not exists memory(id integer primary key, tier text not null, key text default '', title text default '', value text default '', meta text default '{}', uses integer default 0, fails integer default 0, verified_at integer default 0, updated integer default 0);
create virtual table if not exists memory_fts using fts5(tier unindexed, ref_id unindexed, key_or_host, body, tokenize='porter unicode61');
create table if not exists objects(id integer primary key, kind text not null, scope text not null default '', status text not null default 'open', title text not null default '', when_json text not null default '', check_cmd text not null default '', data_json text not null default '{}', view_html text not null default '', created integer not null, updated integer not null);
create virtual table if not exists objects_fts using fts5(kind unindexed, ref_id unindexed, scope, title, body, tokenize='porter unicode61');
create table if not exists files(id integer primary key, name text, size integer, node text, at integer);
create index if not exists log_agent on log(agent_id, id);
create index if not exists log_task on log(task_id, id);
create index if not exists log_task_who on log(task_id, who, id);
create index if not exists log_who_id on log(who, id desc);
create index if not exists log_owner on log(request_id, task_id, id) where who='owner';
create index if not exists tasks_request on tasks(request_id, id);
create index if not exists tasks_status on tasks(status);
create index if not exists tasks_status_upd on tasks(status, updated desc, id desc);
create index if not exists tasks_agent_status on tasks(agent_id, status);
create index if not exists tasks_every_status on tasks(every, status);
create index if not exists tasks_project on tasks(project);
create index if not exists rules_active_scope on rules(active, scope);
create index if not exists requests_status_node on requests(status, node, id);
create index if not exists agents_kind_name on agents(kind, name);
create index if not exists agents_status on agents(status);
create index if not exists nodes_kind_seen on nodes(kind, seen desc);
create index if not exists messages_pair on messages(from_task, to_task, id);
create index if not exists messages_inbox on messages(to_agent, kind, seen);
create index if not exists memory_tier_key on memory(tier, key);
create index if not exists approvals_status on approvals(status, at);
create index if not exists calls_agent_status on calls(agent_id, status);
create index if not exists calls_node_status on calls(node, status, id);
create index if not exists objects_kind_scope on objects(kind, scope, status, updated desc);
create index if not exists objects_status_kind_upd on objects(status, kind, updated desc);
";

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Db {
    write: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    rr: AtomicU64,
    tokens_rev: AtomicU64,
}

fn to_sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(*b as i64),
        Value::Number(n) => n.as_i64().map(Sql::Integer).unwrap_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

fn from_sql(v: ValueRef) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => json!(format!("<{} bytes>", b.len())),
    }
}

#[macro_export]
macro_rules! args { ($($x:expr),* $(,)?) => { &[$(serde_json::json!($x)),*][..] }; }

impl Db {
    pub fn open(path: &str) -> Db {
        if let Some(p) = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p).ok();
        }
        let c = Connection::open(path).expect("open database");
        c.execute_batch("pragma journal_mode=wal; pragma busy_timeout=5000;").ok();
        c.execute_batch(SCHEMA).expect("schema");
        for sql in [
            "alter table approvals add column detail text default ''",
            "alter table tasks add column external_ref text default ''",
            "alter table tasks add column progress text default ''",
            "alter table tasks add column provider text default ''",
            "alter table tasks add column model text default ''",
            "alter table tasks add column effort text default ''",
            "alter table tasks add column mode text default 'worker'",
            "alter table tasks add column view_html text default ''",
            "alter table tasks add column view_state text default '{}'",
            "alter table tasks add column view_rev integer default 0",
            "alter table apps add column meta text default '{}'",
            "alter table projects add column path text default ''",
            "alter table projects add column node text default ''",
            "alter table nodes add column display_name text",
            "alter table tokens add column node_id text default ''",
            "alter table rules add column check_cmd text default ''",
            "alter table rules add column when_json text default ''",
            "alter table rules add column hits integer default 0",
            "alter table rules add column fails integer default 0",
            "alter table rules add column last_hit integer default 0",
            "alter table rules add column overrides integer default 0",
            "alter table rules add column exposures integer default 0",
            "alter table rules add column acks integer default 0",
            "alter table rules add column last_ack integer default 0",
            "alter table rules add column enforcement_mode text default ''",
            "alter table rules add column archived_at integer default 0",
            "alter table rules add column superseded_by integer default 0",
            "alter table memory add column exposures integer default 0",
            "alter table memory add column acks integer default 0",
            "alter table memory add column last_exposed integer default 0",
            "alter table memory add column last_ack integer default 0",
            "alter table memory add column archived_at integer default 0",
            "alter table memory add column superseded_by integer default 0",
            "alter table tasks add column depends_on_json text default ''",
            "alter table tasks add column needs_is_error integer default 0",
            "alter table tasks add column resume_at integer default 0",
            "alter table tasks add column checked_at integer default 0",
            "alter table tasks add column checked_log_id integer default 0",
            "alter table nodes add column meta text default '{}'",
        ] {
            c.execute_batch(sql).ok();
        }
        if c.execute_batch("alter table tasks add column reviewed_at integer default 0").is_ok() {
            let cut = now() - 6 * 3_600_000;
            c.execute("update tasks set reviewed_at=updated where status='done' and updated<?1", [cut]).ok();
        }
        // Migrate legacy passive injection counts from rules.hits into rules.exposures
        // so historical auto-injections never masquerade as active agent acknowledgments.
        c.execute_batch(
            "update rules set exposures=hits where coalesce(exposures,0)=0 and coalesce(hits,0)>0;",
        )
        .ok();
        // Only planner-dispatched worker messages carried a request ID. Direct owner
        // replies use request_id=0. Repair their historical attribution as well.
        c.execute_batch(
            "update log set who='orchestrator' where who='owner' and agent_id>0 and task_id>0 and request_id>0",
        )
        .expect("repair message authors");
        let needs_fts_mig = c.query_row("select sql from sqlite_master where type='table' and name='memory_fts'", [], |r| r.get::<_, String>(0)).ok().is_some_and(|s| !s.to_ascii_lowercase().contains("tier unindexed"));
        if needs_fts_mig {
            c.execute_batch("drop table if exists memory_fts; drop table if exists objects_fts; create virtual table memory_fts using fts5(tier unindexed, ref_id unindexed, key_or_host, body, tokenize='porter unicode61'); create virtual table objects_fts using fts5(kind unindexed, ref_id unindexed, scope, title, body, tokenize='porter unicode61');").ok();
        }
        let mut readers = Vec::new();
        if path != ":memory:" && !path.is_empty() {
            let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
            for _ in 0..4 {
                if let Ok(rc) = Connection::open_with_flags(path, flags) {
                    rc.execute_batch("pragma busy_timeout=5000; pragma query_only=on; pragma temp_store=memory;").ok();
                    readers.push(Mutex::new(rc));
                }
            }
        }
        let db = Db { write: Mutex::new(c), readers, rr: AtomicU64::new(0), tokens_rev: AtomicU64::new(0) };
        crate::memory::sync_fts(&db);
        if needs_fts_mig {
            for r in db.all("select id, kind, scope, title, data_json from objects where status not in ('deleted','archived')", &[]) {
                db.run("insert into objects_fts(kind, ref_id, scope, title, body) values(?,?,?,?,?)", args!(r["kind"].clone(), r["id"].to_string(), r["scope"].clone(), r["title"].clone(), r["data_json"].clone()));
            }
        }
        let _ = crate::memory::backfill_origins(&db);
        db
    }

    pub fn save_usage(&self, thread: &str, agent: i64, usage: &Value) {
        if !usage["totalTokens"].is_number() || thread.is_empty() {
            return;
        }
        if agent == 0 {
            self.run("insert or ignore into agents(id,kind,role,name,status,at,updated) values(0,'orchestrator','orchestrator','orchestrator','system',?,?)", args!(now(), now()));
        }
        let mut map = self
            .get("select usage from agents where id=?", args!(agent))
            .and_then(|r| r["usage"].as_str().and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok()))
            .unwrap_or_default();
        map.insert(
            thread.into(),
            json!({
                "total": usage["totalTokens"].as_i64().unwrap_or(0),
                "input": usage["inputTokens"].as_i64().unwrap_or(0),
                "output": usage["outputTokens"].as_i64().unwrap_or(0),
                "cached": usage["cachedInputTokens"].as_i64().unwrap_or(0)
            }),
        );
        self.run("update agents set usage=? where id=?", args!(Value::Object(map).to_string(), agent));
    }

    pub fn usage_for(&self, agent: i64) -> Option<Value> {
        let raw = self.get("select usage from agents where id=?", args!(agent))?.get("usage")?.as_str()?.to_string();
        let map = serde_json::from_str::<Map<String, Value>>(&raw).ok()?;
        if map.is_empty() {
            return None;
        }
        let sum = |k: &str| map.values().map(|v| v[k].as_i64().unwrap_or(0)).sum::<i64>();
        Some(json!({ "total": sum("total"), "input": sum("input"), "output": sum("output"), "cached": sum("cached") }))
    }

    pub fn tokens_rev(&self) -> u64 {
        self.tokens_rev.load(Ordering::Acquire)
    }

    pub fn all(&self, sql: &str, args: &[Value]) -> Vec<Value> {
        let is_read = sql.trim_start().len() >= 6 && sql.trim_start()[..6].eq_ignore_ascii_case("select");
        let guard = if is_read && !self.readers.is_empty() {
            let idx = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % self.readers.len();
            self.readers[idx].lock().unwrap()
        } else {
            self.write.lock().unwrap()
        };
        let Ok(mut st) = guard.prepare_cached(sql).map_err(|e| eprintln!("sql {sql}: {e}")) else { return vec![] };
        let names: Vec<String> = st.column_names().map(String::from).collect();
        let out = match st.query_map(params_from_iter(args.iter().map(to_sql)), |r| {
            let mut m = Map::new();
            for (i, n) in names.iter().enumerate() {
                m.insert(n.clone(), from_sql(r.get_ref(i)?));
            }
            Ok(Value::Object(m))
        }) {
            Ok(rows) => rows.flatten().collect(),
            Err(e) => {
                eprintln!("sql {sql}: {e}");
                vec![]
            }
        };
        out
    }

    pub fn get(&self, sql: &str, args: &[Value]) -> Option<Value> {
        self.all(sql, args).into_iter().next()
    }

    pub fn run(&self, sql: &str, args: &[Value]) -> i64 {
        let c = self.write.lock().unwrap();
        let Ok(mut st) = c.prepare_cached(sql).map_err(|e| eprintln!("sql {sql}: {e}")) else { return 0 };
        match st.execute(params_from_iter(args.iter().map(to_sql))) {
            Ok(_) => {
                if sql.as_bytes().windows(6).any(|w| w.eq_ignore_ascii_case(b"tokens")) {
                    self.tokens_rev.fetch_add(1, Ordering::Release);
                }
                c.last_insert_rowid()
            }
            Err(e) => {
                eprintln!("sql {sql}: {e}");
                0
            }
        }
    }

    pub fn vacuum_into(&self, path: &std::path::Path) -> Result<(), String> {
        self.write
            .lock()
            .unwrap()
            .execute_batch(&format!("VACUUM INTO '{}'", path.to_string_lossy().replace('\'', "''")))
            .map_err(|e| e.to_string())
    }
}

pub use hive_protocol::{canonical_folder, folder_matches, infer_project as infer_project_from_folder};

pub fn scope_applies(scope: &str, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> bool {
    let Some((kind, val)) = scope.split_once(':') else { return scope.is_empty() };
    let val = val.trim();
    match kind {
        "project" => !project.is_empty() && project.eq_ignore_ascii_case(val),
        "node" => nodes.iter().any(|n| n == val),
        "site" => {
            let (s, v) = (site.trim_start_matches("www."), val.trim_start_matches("www."));
            !s.is_empty() && (s == v || s.ends_with(&format!(".{v}")) || s.starts_with(v))
        }
        "app" => !app.is_empty() && app.eq_ignore_ascii_case(val),
        "folder" => folder_matches(folder, val),
        _ => false,
    }
}

pub fn project_paths(db: &Db) -> Vec<(String, String)> {
    db.all("select slug, path from projects where trim(coalesce(path,''))!=''", &[])
        .into_iter()
        .map(|r| (hive_protocol::str_val(&r["slug"]), hive_protocol::str_val(&r["path"])))
        .collect()
}

pub fn consolidate_rules(hive: &crate::hive::Hive, b: &Value) -> Value {
    use hive_protocol::{rules::canonical_scope_with_projects, str_val as s};
    let mut projects_cleaned = 0usize;
    if let Some(map) = b["project_paths"].as_object() {
        for (slug, path_v) in map {
            let p = canonical_folder(&s(path_v));
            if !slug.trim().is_empty() && !p.is_empty() {
                hive.db.run(
                    "insert into projects(slug,title,summary,default_nodes,status,path,updated) values(?,?,'','[]','active',?,?) on conflict(slug) do update set path=excluded.path, updated=excluded.updated",
                    args!(slug.trim(), slug.trim(), p, now()),
                );
            }
        }
    }
    for row in hive.db.all("select slug, coalesce(path,'') as path from projects", &[]) {
        let (sl, p) = (s(&row["slug"]), s(&row["path"]));
        let is_junk = sl.starts_with('/') || sl.contains("scratch") || sl.contains("/tmp/") || sl.contains("/.");
        if is_junk {
            hive.db.run("delete from projects where slug=?", args!(sl));
            projects_cleaned += 1;
        } else if p.trim().is_empty() {
            let key: String = sl.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
            let has_named = project_paths(&hive.db).iter().any(|(os, _)| os != &sl && os.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect::<String>() == key);
            if has_named {
                hive.db.run("delete from projects where slug=?", args!(sl));
                projects_cleaned += 1;
            }
        }
    }
    let projs = project_paths(&hive.db);
    let aliases: Vec<(String, String)> = b["aliases"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), s(v))).collect();
    let mut rescoped = 0usize;
    for r in hive.db.all("select id, scope from rules where active=1 order by id", &[]) {
        let (id, old) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]));
        if let Ok(new_sc) = canonical_scope_with_projects(&old, &projs, &aliases) {
            if new_sc != old {
                hive.db.run("update rules set scope=? where id=?", args!(new_sc, id));
                rescoped += 1;
            }
        }
    }
    let mut deduped = 0usize;
    let mut kept: Vec<Value> = Vec::new();
    for r in hive.db.all("select id, text, scope, coalesce(code,'') as code, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, coalesce(hits,0) as hits from rules where active=1 order by id", &[]) {
        if !s(&r["code"]).trim().is_empty() { continue; }
        let (sc, txt) = (s(&r["scope"]), s(&r["text"]));
        if let Some(ex) = kept.iter_mut().find(|k| s(&k["scope"]).eq_ignore_ascii_case(&sc) && ops::is_duplicate_rule(&s(&k["text"]), &txt)) {
            let score = |x: &Value| -> (i64, i64, usize) {
                ((!s(&x["check_cmd"]).trim().is_empty() as i64) * 4 + (!s(&x["when_json"]).trim().is_empty() as i64) * 2, x["hits"].as_i64().unwrap_or(0), s(&x["text"]).len())
            };
            let win_is_new = score(&r) > score(ex);
            let (win, lose) = if win_is_new { (&r, &*ex) } else { (&*ex, &r) };
            let (wid, lid) = (win["id"].as_i64().unwrap_or(0), lose["id"].as_i64().unwrap_or(0));
            let hits = win["hits"].as_i64().unwrap_or(0) + lose["hits"].as_i64().unwrap_or(0);
            let chk = if s(&win["check_cmd"]).trim().is_empty() { s(&lose["check_cmd"]) } else { s(&win["check_cmd"]) };
            let wj = if s(&win["when_json"]).trim().is_empty() { s(&lose["when_json"]) } else { s(&win["when_json"]) };
            hive.db.run("update rules set hits=?, check_cmd=?, when_json=? where id=?", args!(hits, chk, wj, wid));
            hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(now(), wid, lid));
            if win_is_new { *ex = r; }
            ex["hits"] = json!(hits);
            ex["check_cmd"] = json!(chk);
            ex["when_json"] = json!(wj);
            deduped += 1;
        } else {
            kept.push(r);
        }
    }
    if rescoped + deduped + projects_cleaned > 0 { hive.bump(); }
    json!({"ok": true, "rescoped": rescoped, "deduped": deduped, "projects_cleaned": projects_cleaned})
}

pub mod brief;
pub mod catchup_view;
pub mod kb_view;
pub mod life_os;
pub mod manager;
pub mod memory;
pub mod ops;
pub mod planner_view;
pub mod view_guard;
