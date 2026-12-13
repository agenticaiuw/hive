//! Hive's one database: requests, projects, tasks, agents, messages, rules, generalized structured objects, FTS5 memory, nodes, calls, files, log.
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{params_from_iter, Connection};
use serde_json::{json, Map, Value};
use std::sync::Mutex;

pub const SCHEMA: &str = "
create table if not exists requests(id integer primary key, at integer, node text, agent text, text text, context text, status text default 'new', reply text);
create table if not exists projects(slug text primary key, title text default '', summary text default '', default_nodes text default '[]', path text default '', node text default '', status text default 'active', updated integer default 0);
create table if not exists tasks(id integer primary key, request_id integer, project text default '', title text, quote text, nodes text default '[]', level text default 'normal', status text default 'open', agent_id integer, outcome text, why text, need text, at integer, updated integer, every integer default 0, depends_on integer default 0, continue_agent integer default 0, external_ref text default '', progress text default '', provider text default '', model text default '', effort text default '', mode text default 'worker', view_html text default '', view_state text default '{}', view_rev integer default 0);
create table if not exists rules(id integer primary key, text text, quote text, scope text default '', code text, check_cmd text default '', when_json text default '', hits integer default 0, fails integer default 0, last_hit integer default 0, at integer, active integer default 1);
create table if not exists approvals(id text primary key, at integer, task_id integer default 0, agent_id integer default 0, tool text not null, action text default '', summary text not null, detail text default '', payload_hash text not null, target_app text default '', target_url text default '', status text default 'pending', decided_at integer default 0);
create table if not exists instructions(id integer primary key, at integer, updated integer, project text default '', folder text default '', session text default '', harness text default '', text text not null, status text default 'open', note text default '');
create table if not exists apps(slug text primary key, title text default '', description text default '', html text default '', state_json text default '{}', version integer default 1, updated integer default 0, meta text default '{}');
create table if not exists agents(id integer primary key, task_id integer, kind text default 'codex', role text default 'worker', name text, thread text, status text default 'working', at integer, updated integer, tools text default '', model text default '', effort text default '', usage text default '{}');
create table if not exists messages(id integer primary key, at integer, from_agent integer default 0, from_task integer default 0, to_agent integer default 0, to_task integer default 0, kind text default 'fact', hops integer default 1, text text, seen integer default 0);
create table if not exists log(id integer primary key, at integer, agent_id integer, task_id integer, request_id integer, who text, text text);
create table if not exists nodes(id text primary key, kind text, name text, display_name text, notes text default '', tools text default '[]', seen integer, version text);
create table if not exists calls(id integer primary key, node text, tool text, args text, status text default 'queued', result text, agent_id integer, at integer);
create table if not exists tokens(hash text primary key, node text, node_id text default '', at integer);
create table if not exists memory(id integer primary key, tier text not null, key text default '', title text default '', value text default '', meta text default '{}', uses integer default 0, fails integer default 0, verified_at integer default 0, updated integer default 0);
create virtual table if not exists memory_fts using fts5(tier, ref_id unindexed, key_or_host, body, tokenize='porter unicode61');
create table if not exists objects(id integer primary key, kind text not null, scope text not null default '', status text not null default 'open', title text not null default '', when_json text not null default '', check_cmd text not null default '', data_json text not null default '{}', view_html text not null default '', created integer not null, updated integer not null);
create virtual table if not exists objects_fts using fts5(kind, ref_id unindexed, scope, title, body, tokenize='porter unicode61');
create table if not exists files(id integer primary key, name text, size integer, node text, at integer);
create index if not exists log_agent on log(agent_id, id);
create index if not exists log_task on log(task_id, id);
create index if not exists log_owner on log(request_id, task_id, id) where who='owner';
create index if not exists tasks_request on tasks(request_id, id);
create index if not exists tasks_status on tasks(status);
create index if not exists messages_pair on messages(from_task, to_task, id);
create index if not exists messages_inbox on messages(to_agent, kind, seen);
create index if not exists memory_tier_key on memory(tier, key);
create index if not exists instructions_scope on instructions(status, folder, project, id);
create index if not exists approvals_status on approvals(status, at);
create index if not exists calls_agent_status on calls(agent_id, status);
create index if not exists calls_node_status on calls(node, status, id);
create index if not exists objects_kind_scope on objects(kind, scope, status, updated desc);
";

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Db(Mutex<Connection>);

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
        ] {
            c.execute_batch(sql).ok();
        }
        // Only planner-dispatched worker messages carried a request ID. Direct owner
        // replies use request_id=0. Repair their historical attribution as well.
        c.execute_batch(
            "update log set who='orchestrator' where who='owner' and agent_id>0 and task_id>0 and request_id>0",
        )
        .expect("repair message authors");
        let db = Db(Mutex::new(c));
        crate::memory::sync_fts(&db);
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

    pub fn all(&self, sql: &str, args: &[Value]) -> Vec<Value> {
        let c = self.0.lock().unwrap();
        let Ok(mut st) = c.prepare(sql).map_err(|e| eprintln!("sql {sql}: {e}")) else { return vec![] };
        let names: Vec<String> = st.column_names().into_iter().map(String::from).collect();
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
        let c = self.0.lock().unwrap();
        match c.execute(sql, params_from_iter(args.iter().map(to_sql))) {
            Ok(_) => c.last_insert_rowid(),
            Err(e) => {
                eprintln!("sql {sql}: {e}");
                0
            }
        }
    }

    pub fn vacuum_into(&self, path: &std::path::Path) -> Result<(), String> {
        self.0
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

pub mod memory {
    use crate::db::{now, Db};
    use hive_protocol::{short, str_val as s};
    use serde_json::{json, Value};

    pub const STALE_FAILS: i64 = 2;

    pub fn normalize_host(raw: &str) -> String {
        let t = raw.trim().to_ascii_lowercase();
        let h = t.split_once("://").map(|(_, r)| r).unwrap_or(&t).split(['/', '?', '#']).next().unwrap_or("");
        h.rsplit('@')
            .next()
            .unwrap_or(h)
            .split(':')
            .next()
            .unwrap_or("")
            .trim_start_matches("www.")
            .trim_matches('.')
            .into()
    }

    pub fn extract_hosts(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for tok in text.split_whitespace() {
            let c = tok.trim_matches(|ch: char| {
                matches!(ch, '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"' | '\'' | '.')
            });
            let cand = if c.contains("://") {
                normalize_host(c)
            } else if c.contains('.') && !c.contains('@') && !c.starts_with('/') {
                let h = normalize_host(c);
                let ps: Vec<&str> = h.split('.').collect();
                if ps.len() >= 2
                    && ps
                        .last()
                        .is_some_and(|t| (2..=8).contains(&t.len()) && t.chars().all(|x| x.is_ascii_alphabetic()))
                    && ps.iter().all(|p| !p.is_empty() && p.chars().all(|x| x.is_ascii_alphanumeric() || x == '-'))
                {
                    h
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            if !cand.is_empty() && !out.contains(&cand) {
                out.push(cand);
            }
        }
        out
    }

    pub fn looks_like_secret(key: &str, value: &str) -> bool {
        let k = key.trim().to_ascii_lowercase();
        const KEYS: &[&str] = &[
            "password",
            "passwd",
            "passcode",
            "cvv",
            "cvc",
            "pin",
            "secret",
            "api_key",
            "apikey",
            "access_token",
            "refresh_token",
            "auth_token",
            "ssn",
            "card_number",
            "credit_card",
        ];
        const PRES: &[&str] =
            &["sk-", "sk_live_", "sk_test_", "ghp_", "gho_", "ghu_", "ghs_", "xoxb-", "xoxp-", "AIza", "AKIA"];
        if KEYS.iter().any(|sk| k == *sk || k.ends_with(&format!("_{sk}"))) || value.contains("PRIVATE KEY-----") {
            return true;
        }
        if value.split_whitespace().any(|tok| {
            let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
            PRES.iter().any(|p| t.starts_with(p) && t.len() >= p.len() + 12)
        }) {
            return true;
        }
        let luhn = |r: &str| {
            let d: Vec<u32> = r.chars().filter_map(|c| c.to_digit(10)).collect();
            (13..=19).contains(&d.len())
                && d.iter()
                    .rev()
                    .enumerate()
                    .map(|(i, &x)| {
                        if i % 2 == 1 {
                            let y = x * 2;
                            if y > 9 {
                                y - 9
                            } else {
                                y
                            }
                        } else {
                            x
                        }
                    })
                    .sum::<u32>()
                    % 10
                    == 0
        };
        let mut run = String::new();
        for c in value.chars() {
            if c.is_ascii_digit() || matches!(c, ' ' | '-') {
                run.push(c);
            } else {
                if luhn(&run) {
                    return true;
                }
                run.clear();
            }
        }
        luhn(&run)
    }

    fn fts_query(raw: &str) -> String {
        raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .take(12)
            .map(|t| format!("\"{}\"*", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ")
    }

    fn index_row(db: &Db, tier: &str, ref_id: &str, key_or_host: &str, body: &str) {
        db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, ref_id));
        db.run(
            "insert into memory_fts(tier, ref_id, key_or_host, body) values(?,?,?,?)",
            args!(tier, ref_id, key_or_host, body),
        );
    }

    fn meta_obj(r: &Value) -> Value {
        serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}))
    }
    fn contact_json(r: &Value) -> Value {
        let m = meta_obj(r);
        json!({"id":r["id"],"name":r["key"],"relation":r["title"],"email":m["email"].as_str().unwrap_or(""),"phone":m["phone"].as_str().unwrap_or(""),"org":m["org"].as_str().unwrap_or(""),"notes":r["value"],"updated":r["updated"]})
    }
    fn playbook_json(r: &Value) -> Value {
        let m = meta_obj(r);
        json!({"id":r["id"],"host":r["key"],"title":r["title"],"steps":r["value"],"selectors":m["selectors"].as_str().unwrap_or(""),"uses":r["uses"],"fails":r["fails"],"verified_at":r["verified_at"],"updated":r["updated"]})
    }
    fn fts_body(r: &Value) -> String {
        let m = meta_obj(r);
        match s(&r["tier"]).as_str() {
            "contact" => {
                format!("{} {} {} {} {}", s(&r["title"]), s(&m["email"]), s(&m["phone"]), s(&m["org"]), s(&r["value"]))
                    .trim()
                    .into()
            }
            "playbook" => format!("{} {} {}", s(&r["title"]), s(&r["value"]), s(&m["selectors"])).trim().into(),
            _ => s(&r["value"]),
        }
    }

    pub fn sync_fts(db: &Db) {
        let mut want: Vec<(String, String, String, String)> = db
            .all("select * from memory", &[])
            .into_iter()
            .map(|r| {
                let t = s(&r["tier"]);
                let rid = if t == "profile" { s(&r["key"]) } else { r["id"].as_i64().unwrap_or(0).to_string() };
                (t, rid, s(&r["key"]), fts_body(&r))
            })
            .collect();
        let mut have: Vec<(String, String, String, String)> = db
            .all("select tier, ref_id, key_or_host, body from memory_fts", &[])
            .into_iter()
            .map(|r| (s(&r["tier"]), s(&r["ref_id"]), s(&r["key_or_host"]), s(&r["body"])))
            .collect();
        want.sort();
        have.sort();
        if want == have {
            return;
        }
        db.run("delete from memory_fts", &[]);
        for (t, rid, k, b) in want {
            db.run("insert into memory_fts(tier, ref_id, key_or_host, body) values(?,?,?,?)", args!(t, rid, k, b));
        }
    }

    pub fn save_profile(db: &Db, key: &str, value: &str) -> Result<String, String> {
        let (k, v) = (key.trim(), value.trim());
        if k.is_empty() || v.is_empty() {
            return Err("Give both key and value.".into());
        }
        if looks_like_secret(k, v) {
            return Err("Refused to store a secret or card in plain memory; use the encrypted credential vault (hive-cred).".into());
        }
        if let Some(id) =
            db.get("select id from memory where tier='profile' and key=?", args!(k)).and_then(|r| r["id"].as_i64())
        {
            db.run("update memory set value=?, updated=? where id=?", args!(v, now(), id));
        } else {
            db.run("insert into memory(tier, key, value, updated) values('profile',?,?,?)", args!(k, v, now()));
        }
        index_row(db, "profile", k, k, v);
        Ok("Saved.".into())
    }

    pub fn save_contact(db: &Db, a: &Value) -> Result<Value, String> {
        let name = s(&a["name"]).trim().to_string();
        if name.is_empty() {
            return Err("Give the contact's name.".into());
        }
        let (rel, email, phone, org, notes) = (
            s(&a["relation"]).trim().into(),
            s(&a["email"]).trim().into(),
            s(&a["phone"]).trim().into(),
            s(&a["org"]).trim().into(),
            short(s(&a["notes"]).trim(), 400),
        );
        for (k, v) in [
            ("name", &name),
            ("relation", &rel),
            ("email", &email),
            ("phone", &phone),
            ("org", &org),
            ("notes", &notes),
        ] {
            if looks_like_secret(k, v) {
                return Err("Refused to store a secret or card in contacts.".into());
            }
        }
        let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
            db.get("select id from memory where tier='contact' and lower(key)=lower(?)", args!(name))
                .and_then(|r| r["id"].as_i64())
        });
        let id = if let Some(id) = existing {
            let cur = db
                .get("select * from memory where id=? and tier='contact'", args!(id))
                .map(|r| contact_json(&r))
                .unwrap_or(json!({}));
            let pick = |new: &str, old: &Value| if new.is_empty() { s(old) } else { new.to_string() };
            let meta = json!({"email":pick(&email,&cur["email"]),"phone":pick(&phone,&cur["phone"]),"org":pick(&org,&cur["org"])}).to_string();
            db.run(
                "update memory set key=?, title=?, value=?, meta=?, updated=? where id=?",
                args!(name, pick(&rel, &cur["relation"]), pick(&notes, &cur["notes"]), meta, now(), id),
            );
            id
        } else {
            db.run(
                "insert into memory(tier, key, title, value, meta, updated) values('contact',?,?,?,?,?)",
                args!(name, rel, notes, json!({"email":email,"phone":phone,"org":org}).to_string(), now()),
            )
        };
        let raw = db.get("select * from memory where id=?", args!(id)).unwrap_or(json!({"id":id}));
        index_row(db, "contact", &id.to_string(), &s(&raw["key"]), &fts_body(&raw));
        Ok(contact_json(&raw))
    }

    pub fn save_playbook(db: &Db, a: &Value) -> Result<Value, String> {
        let host = normalize_host(&s(&a["host"]));
        if host.is_empty() {
            return Err("Give the playbook's site host.".into());
        }
        let (title, steps, selectors) = (
            short(s(&a["title"]).trim(), 120),
            short(s(&a["steps"]).trim(), 1200),
            short(s(&a["selectors"]).trim(), 600),
        );
        if steps.is_empty() && selectors.is_empty() {
            return Err("Give verified steps or stable selectors.".into());
        }
        if selectors.to_ascii_lowercase().contains("data-hive") || steps.to_ascii_lowercase().contains("data-hive") {
            return Err("Store stable CSS/ARIA/URL patterns, never transient data-hive indices.".into());
        }
        if looks_like_secret("steps", &steps) || looks_like_secret("selectors", &selectors) {
            return Err("Refused to store a secret in a playbook.".into());
        }
        let (ts, meta) = (now(), json!({"selectors":selectors}).to_string());
        let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
            db.get(
                "select id from memory where tier='playbook' and key=? and lower(title)=lower(?)",
                args!(host, title),
            )
            .and_then(|r| r["id"].as_i64())
        });
        let id = if let Some(id) = existing {
            db.run(
                "update memory set key=?, title=?, value=?, meta=?, fails=0, verified_at=?, updated=? where id=?",
                args!(host, title, steps, meta, ts, ts, id),
            );
            id
        } else {
            db.run("insert into memory(tier, key, title, value, meta, uses, fails, verified_at, updated) values('playbook',?,?,?,?,0,0,?,?)", args!(host, title, steps, meta, ts, ts))
        };
        let raw = db.get("select * from memory where id=?", args!(id)).unwrap_or(json!({"id":id}));
        index_row(db, "playbook", &id.to_string(), &s(&raw["key"]), &fts_body(&raw));
        Ok(playbook_json(&raw))
    }

    pub fn report_playbook(db: &Db, id: i64, ok: bool) -> Result<String, String> {
        if id <= 0 || db.get("select 1 from memory where id=? and tier='playbook'", args!(id)).is_none() {
            return Err(format!("No playbook #{id}."));
        }
        let ts = now();
        if ok {
            db.run("update memory set uses=uses+1, fails=0, verified_at=?, updated=? where id=?", args!(ts, ts, id));
            Ok(format!("Playbook #{id} verified."))
        } else {
            db.run("update memory set fails=fails+1, updated=? where id=?", args!(ts, id));
            let fails =
                db.get("select fails from memory where id=?", args!(id)).and_then(|r| r["fails"].as_i64()).unwrap_or(1);
            Ok(if fails >= STALE_FAILS {
                format!("Playbook #{id} marked stale ({fails} failures).")
            } else {
                format!("Recorded failure on playbook #{id} ({fails}/{STALE_FAILS}).")
            })
        }
    }

    pub fn playbooks_for_host(db: &Db, host_or_url: &str) -> Vec<Value> {
        let h = normalize_host(host_or_url);
        if h.is_empty() {
            return vec![];
        }
        db.all(
            "select * from memory where tier='playbook' and fails < ? order by uses desc, verified_at desc",
            args!(STALE_FAILS),
        )
        .into_iter()
        .filter(|p| {
            let ph = s(&p["key"]);
            !ph.is_empty() && (h == ph || h.ends_with(&format!(".{ph}")))
        })
        .take(3)
        .map(|r| playbook_json(&r))
        .collect()
    }

    pub fn format_playbooks_hint(rows: &[Value]) -> String {
        let mut out = String::new();
        for p in rows {
            let t = s(&p["title"]);
            out.push_str(&if t.is_empty() {
                format!("[Playbook #{} for {}]", p["id"], s(&p["host"]))
            } else {
                format!("[Playbook #{} for {}: {t}]", p["id"], s(&p["host"]))
            });
            if !s(&p["steps"]).is_empty() {
                out.push_str(&format!("\n  Steps: {}", short(&s(&p["steps"]), 320)));
            }
            if !s(&p["selectors"]).is_empty() {
                out.push_str(&format!("\n  Selectors: {}", short(&s(&p["selectors"]), 200)));
            }
            out.push('\n');
        }
        short(out.trim_end(), 1000)
    }

    pub fn search(db: &Db, query: &str, tier: &str, limit: i64) -> Vec<Value> {
        let (limit, tier, fq) = (limit.clamp(1, 25), tier.trim().to_ascii_lowercase(), fts_query(query));
        if fq.is_empty() {
            return vec![];
        }
        let scan = (limit * 3).min(100);
        let hits = if tier.is_empty() {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? order by score limit ?", args!(fq, scan))
        } else {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? and tier=? order by score limit ?", args!(fq, tier, scan))
        };
        hits.into_iter()
            .filter_map(|h| {
                let rid = s(&h["ref_id"]);
                match s(&h["tier"]).as_str() {
                    "profile" => Some(json!({"tier":"profile","key":h["key_or_host"],"value":h["body"]})),
                    "contact" => db
                        .get("select * from memory where id=? and tier='contact'", args!(rid.parse::<i64>().unwrap_or(0)))
                        .map(|r| {
                            let mut c = contact_json(&r);
                            c["tier"] = json!("contact");
                            c
                        }),
                    "playbook" => db
                        .get(
                            "select * from memory where id=? and tier='playbook' and fails < ?",
                            args!(rid.parse::<i64>().unwrap_or(0), STALE_FAILS),
                        )
                        .map(|r| {
                            let mut p = playbook_json(&r);
                            p["tier"] = json!("playbook");
                            p
                        }),
                    _ => Some(h),
                }
            })
            .take(limit as usize)
            .collect()
    }

    pub fn exec(db: &Db, a: &Value) -> Result<Value, String> {
        match s(&a["action"]).trim().to_ascii_lowercase().as_str() {
            "" | "search" if !s(&a["query"]).trim().is_empty() => {
                Ok(json!({"results": search(db, &s(&a["query"]), &s(&a["tier"]), a["limit"].as_i64().unwrap_or(10))}))
            }
            "" | "search" | "get" | "list" => {
                get(db, &s(&a["tier"]), &s(&a["key"]), &s(&a["host"]), a["id"].as_i64().unwrap_or(0))
            }
            "save_profile" => save_profile(db, &s(&a["key"]), &s(&a["value"])).map(|m| json!({"ok":true,"message":m})),
            "save_contact" => save_contact(db, a).map(|row| json!({"ok":true,"contact":row})),
            "save_playbook" => save_playbook(db, a).map(|row| json!({"ok":true,"playbook":row})),
            "report_playbook" => report_playbook(db, a["id"].as_i64().unwrap_or(0), a["ok"].as_bool().unwrap_or(true))
                .map(|m| json!({"ok":true,"message":m})),
            "delete" => {
                let tier = s(&a["tier"]).trim().to_ascii_lowercase();
                match tier.as_str() {
                    "profile" => {
                        let k = s(&a["key"]).trim().to_string();
                        if k.is_empty() {
                            return Err("Give key.".into());
                        }
                        db.run("delete from memory where tier='profile' and key=?", args!(k));
                        db.run("delete from memory_fts where tier='profile' and ref_id=?", args!(k));
                        Ok(json!({"ok":true,"deleted":k}))
                    }
                    "contact" | "playbook" => {
                        let id = a["id"]
                            .as_i64()
                            .filter(|i| *i > 0)
                            .or_else(|| {
                                (tier == "contact")
                                    .then(|| {
                                        db.get(
                                            "select id from memory where tier='contact' and lower(key)=lower(?)",
                                            args!(s(&a["name"]).trim()),
                                        )
                                        .and_then(|r| r["id"].as_i64())
                                    })
                                    .flatten()
                            })
                            .ok_or("Give id or name.")?;
                        db.run("delete from memory where id=? and tier=?", args!(id, tier));
                        db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, id.to_string()));
                        Ok(json!({"ok":true,"deleted":id}))
                    }
                    other => Err(format!("Unknown memory tier '{other}'.")),
                }
            }
            other => Err(format!("Unknown memory action '{other}'.")),
        }
    }

    fn get(db: &Db, tier: &str, key: &str, host: &str, id: i64) -> Result<Value, String> {
        let (k, h) = (key.trim(), host.trim());
        match tier.trim().to_ascii_lowercase().as_str() {
            "profile" => Ok(
                json!({"profile": if k.is_empty() { db.all("select key, value, updated from memory where tier='profile' order by key", &[]) } else { db.all("select key, value, updated from memory where tier='profile' and key=?", args!(k)) }}),
            ),
            "contact" => {
                let rows = if id > 0 {
                    db.all("select * from memory where id=? and tier='contact'", args!(id))
                } else if !k.is_empty() {
                    db.all(
                        "select * from memory where tier='contact' and lower(key) like lower(?) order by key",
                        args!(format!("%{k}%")),
                    )
                } else {
                    db.all("select * from memory where tier='contact' order by key limit 50", &[])
                };
                Ok(json!({"contacts": rows.iter().map(contact_json).collect::<Vec<_>>()}))
            }
            "playbook" => {
                if !h.is_empty() && id <= 0 {
                    return Ok(json!({"playbooks": playbooks_for_host(db, h)}));
                }
                let rows = if id > 0 {
                    db.all("select * from memory where id=? and tier='playbook'", args!(id))
                } else {
                    db.all("select * from memory where tier='playbook' order by fails asc, uses desc, updated desc limit 50", &[])
                };
                Ok(json!({"playbooks": rows.iter().map(playbook_json).collect::<Vec<_>>()}))
            }
            "" if !k.is_empty() => {
                Ok(json!({"profile": db.all("select key, value from memory where tier='profile' and key=?", args!(k))}))
            }
            "" if !h.is_empty() => Ok(json!({"playbooks": playbooks_for_host(db, h)})),
            "" => Ok(json!({
                "profile": db.all("select key, value from memory where tier='profile' order by key", &[]),
                "contacts": db.all("select * from memory where tier='contact' order by key limit 30", &[]).iter().map(contact_json).collect::<Vec<_>>(),
                "playbooks": db.all("select * from memory where tier='playbook' order by fails asc, uses desc limit 30", &[]).iter().map(playbook_json).collect::<Vec<_>>()
            })),
            other => Err(format!("Unknown memory tier '{other}'.")),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn blocks_secrets_and_payment_cards() {
            assert!(
                looks_like_secret("password", "x")
                    && looks_like_secret("wifi_passcode", "1234")
                    && looks_like_secret("token", "sk-abcdefghijklmnopqrstuvwxyz1234")
                    && looks_like_secret("note", "my card is 4111 1111 1111 1111")
            );
            assert!(
                !looks_like_secret("phone", "608-555-0199")
                    && !looks_like_secret("home_address", "123 Main St, Madison WI 53703")
            );
        }
        #[test]
        fn fts_search_across_all_tiers_and_stale_playbook_suppression() {
            let db = Db::open(":memory:");
            save_profile(&db, "home_address", "123 State St, Madison WI").unwrap();
            assert!(save_profile(&db, "api_key", "sk-abcdefghijklmnopqrstuvwxyz1234").is_err());
            assert_eq!(
                save_contact(
                    &db,
                    &json!({"name":"Alex Chen","relation":"advisor","email":"alex@example.edu","org":"UW Madison"})
                )
                .unwrap()["relation"],
                "advisor"
            );
            assert!(save_playbook(
                &db,
                &json!({"host":"canvas.wisc.edu","title":"Submit","steps":"click [data-hive=4]"})
            )
            .is_err());
            let p = save_playbook(&db, &json!({"host":"https://www.canvas.wisc.edu/courses","title":"Check assignments","steps":"Open /courses then Upcoming","selectors":"a[href*='/assignments']"})).unwrap();
            let pid = p["id"].as_i64().unwrap();
            assert_eq!(p["host"], "canvas.wisc.edu");
            let hits = search(&db, "Madison", "", 10);
            assert!(
                hits.iter().any(|h| h["tier"] == "profile" && h["key"] == "home_address")
                    && hits.iter().any(|h| h["tier"] == "contact" && h["name"] == "Alex Chen")
            );
            assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 1);
            assert_eq!(playbooks_for_host(&db, "https://sub.canvas.wisc.edu/x").len(), 1);
            report_playbook(&db, pid, false).unwrap();
            assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 1);
            report_playbook(&db, pid, false).unwrap();
            assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 0);
            assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 0);
            report_playbook(&db, pid, true).unwrap();
            assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 1);
            assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 1);
            // Count-preserving drift in memory_fts must be detected and repaired by sync_fts.
            db.run("update memory set value='999 Oak Rd, Madison WI' where tier='profile' and key='home_address'", &[]);
            sync_fts(&db);
            assert!(search(&db, "999 Oak", "profile", 5).iter().any(|h| h["key"] == "home_address"));
        }
    }
}

pub mod ops {
    use crate::{
        db::{now, scope_applies},
        hive::{list, Hive},
    };
    use hive_protocol::{short, str_val as s};
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::sync::Arc;

    pub const MAX_HANDOFF_HOPS: i64 = 2;
    pub const MAX_HELP_PER_TASK: i64 = 2;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Role {
        Owner,
        Orchestrator,
        Worker,
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Actor {
        pub role: Role,
        pub agent_id: i64,
        pub task_id: i64,
    }

    impl Actor {
        pub fn owner() -> Self {
            Self { role: Role::Owner, agent_id: 0, task_id: 0 }
        }
        pub fn orchestrator() -> Self {
            Self { role: Role::Orchestrator, agent_id: 0, task_id: 0 }
        }
        pub fn worker(agent_id: i64, task_id: i64) -> Self {
            Self { role: Role::Worker, agent_id, task_id }
        }
        pub fn is_control_plane(self) -> bool {
            matches!(self.role, Role::Owner | Role::Orchestrator)
        }
    }

    pub fn list_projects(hive: &Hive) -> Vec<Value> {
        let mut rows = hive.db.all("select * from projects order by updated desc, slug asc limit 50", &[]);
        let known: HashSet<String> = rows.iter().map(|r| s(&r["slug"]).to_ascii_lowercase()).collect();
        for r in hive.db.all("select project, max(updated) as updated from tasks where trim(project)!='' group by project order by updated desc limit 30", &[]) {
            let slug = s(&r["project"]).trim().to_string();
            if !slug.is_empty() && !known.contains(&slug.to_ascii_lowercase()) {
                rows.push(json!({"slug":slug,"title":slug,"summary":"","default_nodes":"[]","status":"active","updated":r["updated"]}));
            }
        }
        rows
    }

    pub fn upsert_project(
        hive: &Hive,
        actor: Actor,
        slug: &str,
        title: &str,
        summary: &str,
        default_nodes: Option<&Value>,
    ) -> Result<Value, String> {
        upsert_project_full(hive, actor, slug, title, summary, default_nodes, None, None)
    }

    pub fn upsert_project_full(
        hive: &Hive,
        actor: Actor,
        slug: &str,
        title: &str,
        summary: &str,
        default_nodes: Option<&Value>,
        path: Option<&str>,
        node: Option<&str>,
    ) -> Result<Value, String> {
        if !actor.is_control_plane() {
            return Err("Only the owner or orchestrator can manage projects.".into());
        }
        let slug = slug.trim();
        if slug.is_empty() {
            return Err("Give a project slug.".into());
        }
        let ex = hive.db.get("select * from projects where slug=?", args!(slug));
        let get = |k: &str| ex.as_ref().map(|r| s(&r[k])).unwrap_or_default();
        let title = if !title.trim().is_empty() {
            title.trim().to_string()
        } else {
            let t = get("title");
            if t.is_empty() {
                slug.into()
            } else {
                t
            }
        };
        let summary = if !summary.trim().is_empty() { short(summary.trim(), 500) } else { get("summary") };
        let nodes = default_nodes
            .filter(|v| v.is_array())
            .cloned()
            .unwrap_or_else(|| serde_json::from_str(&get("default_nodes")).unwrap_or(json!([])));
        let (path, node) = (
            path.map(|p| p.trim().to_string()).unwrap_or_else(|| get("path")),
            node.map(|n| n.trim().to_string()).unwrap_or_else(|| get("node")),
        );
        hive.db.run("insert into projects(slug,title,summary,default_nodes,path,node,status,updated) values(?,?,?,?,?,?,'active',?) on conflict(slug) do update set title=excluded.title,summary=excluded.summary,default_nodes=excluded.default_nodes,path=excluded.path,node=excluded.node,updated=excluded.updated",
            args!(slug, title, summary, nodes.to_string(), path.clone(), node, now()));
        if !path.is_empty() && std::path::Path::new(&path).join(".git").exists() {
            ensure_project_sweep(hive, slug, false);
        }
        hive.bump();
        Ok(hive.db.get("select * from projects where slug=?", args!(slug)).unwrap_or(json!({"slug":slug})))
    }

    pub fn ensure_project_sweep(hive: &Hive, slug: &str, run_now: bool) -> i64 {
        if let Some(ex) = hive.db.get("select id from tasks where lower(project)=lower(?) and every>0 and status!='dropped' and title like 'Weekly tech-debt%'", args!(slug)) {
            return ex["id"].as_i64().unwrap_or(0);
        }
        let title = format!("Weekly tech-debt & dead-code sweep ({slug})");
        let quote = format!("Run a weekly Garbage Collection & /no-prose sweep on canonical origin/main for project '{slug}': (1) delete dead/unreferenced code, routes, CSS, and obsolete migration shims; (2) consolidate duplicated helpers; (3) audit unstructured .md prose (AGENTS.md/docs/rules) and active Hive rules with hits=0 for /no-prose deletion, delete text restating code, and promote repeated gate/call_loops/denied/session_state failures into deterministic check_cmd / when_json rules (or types/lints/tests); (4) never weaken tests or edit SPECS.md; (5) verify 100% passing tests and net negative LOC.");
        let t = now();
        let st = if run_now { "open" } else { "done" };
        hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,every,at,updated,mode) values(0,?,?,?,'[\"vm\"]','normal',?,168,?,?,'worker')",
            args!(slug, title, quote, st, t, t),
        )
    }

    pub fn touch_project(hive: &Hive, slug: &str, nodes: &Value) {
        let slug = slug.trim();
        if slug.is_empty() {
            return;
        }
        let ns = if nodes.is_array() { nodes.to_string() } else { "[]".into() };
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,'',?,'active',?) on conflict(slug) do update set updated=excluded.updated", args!(slug, slug, ns, now()));
    }

    pub fn record_project_outcome(hive: &Hive, project: &str, task_id: i64, title: &str, outcome: &str) {
        let slug = project.trim();
        if slug.is_empty() {
            return;
        }
        let existing = hive
            .db
            .get("select summary from projects where slug=?", args!(slug))
            .map(|r| s(&r["summary"]))
            .unwrap_or_default();
        let mut parts: Vec<String> =
            existing.split(" | ").map(str::trim).filter(|p| !p.is_empty()).map(String::from).collect();
        parts.push(format!("#{task_id} {}: {}", short(title.trim(), 60), short(outcome.trim(), 160)));
        if parts.len() > 3 {
            parts = parts.split_off(parts.len() - 3);
        }
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,?,'[]','active',?) on conflict(slug) do update set summary=excluded.summary,updated=excluded.updated",
            args!(slug, slug, short(&parts.join(" | "), 480), now()));
    }

    fn scope_rank(scope: &str) -> u8 {
        ["site:", "app:", "folder:", "project:", "node:"].iter().position(|p| scope.trim().starts_with(p)).unwrap_or(5)
            as u8
    }

    pub fn is_duplicate_rule(a: &str, b: &str) -> bool {
        const STOP: &[&str] = &[
            "the", "a", "an", "to", "for", "of", "in", "on", "is", "are", "be", "and", "or", "with", "that", "this",
            "it",
        ];
        let norm = |t: &str| {
            t.to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { ' ' })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let (na, nb) = (norm(a), norm(b));
        if na.is_empty() || nb.is_empty() {
            return false;
        }
        if na == nb {
            return true;
        }
        let toks = |t: &str| -> HashSet<String> {
            t.split_whitespace().filter(|w| w.len() > 1 && !STOP.contains(w)).map(String::from).collect()
        };
        let (ta, tb) = (toks(&na), toks(&nb));
        ta.len() >= 4 && tb.len() >= 4 && (ta.intersection(&tb).count() as f64 / ta.union(&tb).count() as f64) >= 0.78
    }

    pub fn resolve_project(hive: &Hive, folder: &str, project: &str) -> String {
        let p = project.trim();
        if !p.is_empty() {
            return p.to_string();
        }
        if !folder.trim().is_empty() {
            for row in hive.db.all("select slug, path from projects where path!=''", &[]) {
                if crate::db::folder_matches(folder, &s(&row["path"])) {
                    return s(&row["slug"]);
                }
            }
            return crate::db::infer_project_from_folder(folder);
        }
        String::new()
    }

    pub fn rules_for(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> Vec<Value> {
        let eff_proj = resolve_project(hive, folder, project);
        let mut rows: Vec<Value> = hive
            .db
            .all("select id, text, scope, code, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, coalesce(hits,0) as hits, coalesce(fails,0) as fails, coalesce(last_hit,0) as last_hit from rules where active=1 order by id", &[])
            .into_iter()
            .filter(|r| scope_applies(r["scope"].as_str().unwrap_or(""), nodes, site, app, folder, &eff_proj))
            .collect();
        rows.sort_by_key(|r| {
            (
                scope_rank(r["scope"].as_str().unwrap_or("")),
                r["scope"].as_str().unwrap_or("").to_string(),
                r["id"].as_i64().unwrap_or(0),
            )
        });
        rows
    }

    pub fn format_rules_organized(rows: &[Value]) -> String {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for r in rows {
            if !r["code"].is_null() && !s(&r["code"]).trim().is_empty() {
                continue;
            }
            let label = match s(&r["scope"]).trim() {
                "" => "global".into(),
                sc => sc.into(),
            };
            let line = format!("- R{} {}", r["id"], s(&r["text"]));
            if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &label) {
                list.push(line);
            } else {
                groups.push((label, vec![line]));
            }
        }
        groups.into_iter().map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n"))).collect::<Vec<_>>().join("\n")
    }

    fn validate_scope(scope: &str) -> Result<String, String> {
        let sc = scope.trim();
        if !(sc.is_empty() || ["project:", "node:", "site:", "app:", "folder:"].iter().any(|p| sc.starts_with(p))) {
            return Err("scope is project:<slug>, node:<kind>, site:<host>, app:<name>, folder:<path>, or empty".into());
        }
        Ok(sc
            .strip_prefix("folder:")
            .map(|f| format!("folder:{}", f.trim().trim_end_matches(&['/', '\\'][..])))
            .unwrap_or_else(|| sc.into()))
    }

    pub fn add_rule(hive: &Hive, text: &str, quote: &str, scope: &str) -> Result<i64, String> {
        add_rule_replacing(hive, text, quote, scope, 0)
    }

    pub fn add_rule_replacing(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64) -> Result<i64, String> {
        let (text, quote) = (text.trim(), quote.trim());
        if text.is_empty() || quote.is_empty() {
            return Err("give the rule and the owner's exact words".into());
        }
        let scope = validate_scope(scope)?;
        if replaces > 0 {
            hive.db.run("update rules set active=0 where id=?", args!(replaces));
        }
        for row in
            hive.db.all("select id, text from rules where active=1 and lower(scope)=lower(?) order by id", args!(scope))
        {
            if is_duplicate_rule(&s(&row["text"]), text) {
                let id = row["id"].as_i64().unwrap_or(0);
                hive.db.run("update rules set text=?, quote=?, at=? where id=?", args!(text, quote, now(), id));
                hive.bump();
                return Ok(id);
            }
        }
        let rid =
            hive.db.run("insert into rules(text, quote, scope, at) values(?,?,?,?)", args!(text, quote, scope, now()));
        hive.log(0, 0, 0, "hive", &format!("New rule R{rid} [{scope}]: {text}"));
        hive.bump();
        Ok(rid)
    }

    pub fn update_rule(
        hive: &Hive,
        actor: Actor,
        id: i64,
        text: Option<&str>,
        scope: Option<&str>,
    ) -> Result<Value, String> {
        if !actor.is_control_plane() {
            return Err("Only the owner or orchestrator can edit rules.".into());
        }
        let ex = hive
            .db
            .get("select * from rules where id=? and active=1", args!(id))
            .ok_or_else(|| format!("no active rule R{id}"))?;
        let next_text =
            text.map(str::trim).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| s(&ex["text"]));
        let next_scope = match scope {
            Some(sc) => validate_scope(sc)?,
            None => s(&ex["scope"]),
        };
        hive.db.run("update rules set text=?, scope=?, at=? where id=?", args!(next_text, next_scope, now(), id));
        hive.bump();
        Ok(hive.db.get("select * from rules where id=?", args!(id)).unwrap_or(ex))
    }

    pub fn set_rule_meta(hive: &Hive, id: i64, check_cmd: &str, when: &Value) {
        if id <= 0 {
            return;
        }
        let cmd = check_cmd.trim();
        let wj = match when {
            Value::Null => String::new(),
            Value::String(s) => s.trim().to_string(),
            other if other.is_object() && !other.as_object().unwrap().is_empty() => other.to_string(),
            _ => String::new(),
        };
        if !cmd.is_empty() || !wj.is_empty() {
            hive.db.run(
                "update rules set check_cmd=case when ?!='' then ? else check_cmd end, when_json=case when ?!='' then ? else when_json end where id=?",
                args!(cmd, cmd, wj, wj, id),
            );
            hive.bump();
        }
    }

    pub fn list_approvals(hive: &Hive, status: &str) -> Vec<Value> {
        hive.db.all(
            "select a.*, coalesce(t.title,'') as task_title from approvals a left join tasks t on t.id=a.task_id
             where ?1 in ('','all') or a.status=?1 order by a.status='pending' desc, a.at desc limit 50",
            args!(status.trim()),
        )
    }

    pub fn create_approval(
        hive: &Hive,
        task_id: i64,
        agent_id: i64,
        tool: &str,
        action: &str,
        summary: &str,
        detail: &str,
        payload_hash: &str,
        target_app: &str,
        target_url: &str,
    ) -> Value {
        if let Some(mut ex) = hive.db.get(
            "select * from approvals where status='pending' and task_id=? and tool=? and payload_hash=? order by at desc limit 1",
            args!(task_id, tool, payload_hash),
        ) {
            // A pending approval from an older server can recover its details on an identical retry.
            if s(&ex["detail"]).is_empty() && !detail.is_empty() {
                ex["detail"] = json!(detail);
                ex["summary"] = json!(summary);
                hive.db.run("update approvals set detail=?, summary=? where id=?", args!(detail, summary, ex["id"]));
                hive.bump();
            }
            return ex;
        }
        let id = format!("apr-{}", crate::api::random(8));
        hive.db.run(
            "insert into approvals(id,at,task_id,agent_id,tool,action,summary,detail,payload_hash,target_app,target_url,status) values(?,?,?,?,?,?,?,?,?,?,?,'pending')",
            args!(id.clone(), now(), task_id, agent_id, tool, action, summary, detail, payload_hash, target_app.trim(), target_url.trim()),
        );
        hive.log(agent_id, task_id, 0, "needs you", &format!("Approval {id}: {}", short(summary, 220)));
        hive.bump();
        hive.db.get("select * from approvals where id=?", args!(id)).unwrap_or(json!({}))
    }

    pub fn decide_approval(hive: &Arc<Hive>, id: &str, body: &Value) -> Result<Value, String> {
        let id = id.trim();
        let ex = hive.db.get("select * from approvals where id=?", args!(id)).ok_or("No such approval request.")?;
        if s(&ex["status"]) != "pending" {
            return Ok(ex);
        }
        let comment = match body.get("comment") {
            Some(v) => v.as_str().ok_or("Expected a text comment.")?.trim(),
            None => "",
        };
        let approved = match body.get("action") {
            Some(v) if v == "approve" => Some(true),
            Some(v) if v == "deny" => Some(false),
            Some(v) if v == "comment" && !comment.is_empty() => None,
            None if body["approved"].is_boolean() => body["approved"].as_bool(),
            None if !comment.is_empty() && body.get("approved").is_none() => None,
            _ => return Err("Approve, deny, or send a non-empty comment.".into()),
        };
        let tid = ex["task_id"].as_i64().unwrap_or(0);
        if !comment.is_empty() {
            if tid > 0 {
                hive.message_task(tid, 0, comment, "owner")?;
            } else {
                hive.log(0, 0, 0, "owner", &format!("Regarding approval {id}: {comment}"));
            }
        }
        let Some(approved) = approved else { return Ok(ex) };
        let st = if approved { "approved" } else { "denied" };
        let row = hive.db.get("update approvals set status=?, decided_at=? where id=? and status='pending' returning *", args!(st, now(), id))
            .ok_or("Approval is no longer pending.")?;
        if tid > 0 {
            hive.log(0, tid, 0, "owner", &format!("{} approval {id}: {}", if approved { "Approved" } else { "Denied" }, s(&ex["summary"])));
        }
        hive.bump();
        Ok(row)
    }

    pub fn consume_approval(hive: &Hive, id: &str, task: i64, payload_hash: &str) -> bool {
        if id.trim().is_empty() { return false; }
        let used = hive.db.get(
            "update approvals set status='used', decided_at=? where id=? and task_id=? and status='approved' and payload_hash=? returning id",
            args!(now(), id.trim(), task, payload_hash),
        ).is_some();
        if used { hive.bump(); }
        used
    }

    pub fn record_rule_telemetry(hive: &Hive, ids: &[i64], passed: bool) {
        let ts = now();
        let mut changed = false;
        for &id in ids {
            if id > 0 {
                hive.db.run(
                    "update rules set hits=coalesce(hits,0)+1, fails=coalesce(fails,0)+?, last_hit=? where id=?",
                    args!(i64::from(!passed), ts, id),
                );
                changed = true;
            }
        }
        if changed {
            hive.bump();
        }
    }

    pub fn record_context_inject(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, rule_ids: &[i64], note: &str) {
        hive.log(
            agent_id,
            task_id,
            0,
            "context",
            &json!({"trigger": trigger, "rule_ids": rule_ids, "note": short(note.trim(), 400)}).to_string(),
        );
    }

    pub fn task_receipt(hive: &Hive, task_id: i64) -> Value {
        let aid = hive.db.get("select agent_id, at, updated, status from tasks where id=?", args!(task_id)).unwrap_or(json!({}));
        let agent_id = aid["agent_id"].as_i64().unwrap_or(0);
        let calls = hive.db.get("select count(*) as total, sum(case when status='failed' then 1 else 0 end) as errors from calls where agent_id=? and ?>0", args!(agent_id, agent_id)).unwrap_or(json!({}));
        let tool_logs = hive.db.get("select count(*) as total from log where task_id=? and who in ('tool-item','command')", args!(task_id)).unwrap_or(json!({}));
        let aprs = hive.db.get("select sum(case when status='used' then 1 else 0 end) as used, sum(case when status='pending' then 1 else 0 end) as pending from approvals where task_id=?", args!(task_id)).unwrap_or(json!({}));
        let checks = hive.db.get("select sum(case when lower(text) like 'pass%' then 1 else 0 end) as passed, sum(case when lower(text) like 'pass%' then 0 else 1 end) as failed from log where task_id=? and who='check'", args!(task_id)).unwrap_or(json!({}));
        let diff_stat = hive.db.get("select text from log where task_id=? and who='diff' order by id desc limit 1", args!(task_id)).map(|r| s(&r["text"])).unwrap_or_default();
        let context_inject = hive.db.get("select text from log where task_id=? and who='context' order by id desc limit 1", args!(task_id))
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).ok())
            .unwrap_or(Value::Null);
        let elapsed_s = ((aid["updated"].as_i64().unwrap_or(0) - aid["at"].as_i64().unwrap_or(0)).max(0)) / 1000;
        json!({
            "task_id": task_id,
            "status": s(&aid["status"]),
            "tool_calls": calls["total"].as_i64().unwrap_or(0) + tool_logs["total"].as_i64().unwrap_or(0),
            "tool_errors": calls["errors"].as_i64().unwrap_or(0),
            "approvals_used": aprs["used"].as_i64().unwrap_or(0),
            "approvals_pending": aprs["pending"].as_i64().unwrap_or(0),
            "checks_passed": checks["passed"].as_i64().unwrap_or(0),
            "checks_failed": checks["failed"].as_i64().unwrap_or(0),
            "diff_stat": diff_stat,
            "context_inject": context_inject,
            "elapsed_sec": elapsed_s,
        })
    }

    pub fn delete_rule(hive: &Hive, actor: Actor, id: i64) -> Result<(), String> {
        if !actor.is_control_plane() {
            return Err("Only the owner or orchestrator can delete rules.".into());
        }
        hive.db.run("update rules set active=0 where id=?", args!(id));
        hive.bump();
        Ok(())
    }

    pub fn set_page_code(hive: &Hive, rule: i64, css: &str, js: &str) -> Result<String, String> {
        hive.db
            .get("select id from rules where id=? and active=1 and scope like 'site:%'", args!(rule))
            .ok_or("give the id of an active site rule (R12 is 12)")?;
        hive.db.run("update rules set code=? where id=?", args!(json!({"css":css,"js":js}).to_string(), rule));
        hive.bump();
        Ok("Saved Meta-extension: browsers apply it on that site's next page load.".into())
    }

    pub fn memory(hive: &Hive, a: &Value) -> Result<Value, String> {
        let res = crate::memory::exec(&hive.db, a)?;
        if matches!(
            s(&a["action"]).trim(),
            "save_profile" | "save_contact" | "save_playbook" | "report_playbook" | "delete"
        ) {
            hive.bump();
        }
        Ok(res)
    }

    // Tool payloads (including truncated ones) belong in Activity, never in a task preview.
    pub fn summary_text(text: &str) -> &str {
        let text = text.trim();
        if text.split('{').skip(1).any(|rest| rest.trim_start().starts_with('"')) {
            return "";
        }
        text.strip_prefix("[working] ").unwrap_or(text)
    }

    pub fn report_progress(
        hive: &Hive,
        actor: Actor,
        phase: &str,
        summary: &str,
        blocker: &str,
    ) -> Result<String, String> {
        let (phase, summary, blocker) = (phase.trim(), summary_text(summary), summary_text(blocker));
        if summary.is_empty() && blocker.is_empty() {
            return Err("Give a progress summary or blocker.".into());
        }
        let line = format!(
            "{}{}{}",
            if phase.is_empty() { String::new() } else { format!("[{phase}] ") },
            short(summary, 300),
            if blocker.is_empty() { String::new() } else { format!(" | blocker: {}", short(blocker, 200)) }
        );
        if actor.task_id > 0 {
            hive.db.run("update tasks set progress=?, updated=? where id=?", args!(line.clone(), now(), actor.task_id));
            hive.log(actor.agent_id, actor.task_id, 0, "progress", &line);
            if !blocker.is_empty() {
                hive.log(0, actor.task_id, 0, "worker", &format!("Task #{} blocker: {line}", actor.task_id));
            }
        }
        Ok(format!("Progress recorded: {line}"))
    }

    pub fn inspect(hive: &Hive, kind: &str, id: i64, name: &str) -> Result<Value, String> {
        let t_now = now();
        match kind.trim() {
            "project" => {
                let slug = name.trim();
                if slug.is_empty() {
                    return Ok(json!({"projects": list_projects(hive)}));
                }
                Ok(json!({
                    "project": hive.db.get("select * from projects where lower(slug)=lower(?)", args!(slug)).unwrap_or(json!({"slug":slug})),
                    "tasks": hive.db.all("select id,request_id,title,status,nodes,level,agent_id,depends_on,progress,outcome,why,need,at,updated from tasks where lower(project)=lower(?) order by id desc limit 15", args!(slug)),
                    "rules": hive.db.all("select id,text,scope from rules where active=1 and lower(scope)=lower(?) order by id", args!(format!("project:{slug}"))),
                }))
            }
            "task" => {
                let task = hive.db.get("select * from tasks where id=?", args!(id)).ok_or(format!("no task #{id}"))?;
                let worker = task["agent_id"].as_i64().and_then(|aid| {
                    hive.db.get(
                        "select id,role,kind,name,status,model,effort,task_id,updated from agents where id=?",
                        args!(aid),
                    )
                });
                let log = hive.db.all("select id,at,who,substr(text,1,1200) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 20", args!(id));
                let messages = hive.db.all("select id,at,from_task,to_task,kind,hops,text from messages where from_task=? or to_task=? order by id desc limit 10", args!(id, id));
                let last_at =
                    log.first().and_then(|r| r["at"].as_i64()).or_else(|| task["updated"].as_i64()).unwrap_or(0);
                let started_at = task["at"].as_i64().unwrap_or(last_at);
                Ok(
                    json!({"task":task,"worker":worker,"elapsed_sec":(t_now-started_at).max(0)/1000,"idle_sec":(t_now-last_at).max(0)/1000,"recent_log":log,"messages":messages,"locks":hive.locks()}),
                )
            }
            "request" => Ok(json!({
                "request": hive.db.get("select * from requests where id=?", args!(id)).ok_or(format!("no request #{id}"))?,
                "tasks": hive.db.all("select id,title,project,status,nodes,progress,outcome,why,need from tasks where request_id=? order by id", args!(id)),
            })),
            "rules" => Ok(
                json!({"rules": if name.trim().is_empty() { hive.db.all("select id,text,scope,quote from rules where active=1 order by id", &[]) }
                else { hive.db.all("select id,text,scope,quote from rules where active=1 and lower(scope) like lower(?) order by id", args!(format!("{}%", name.trim()))) }}),
            ),
            "worker" if id <= 0 => {
                let mut workers = hive.db.all("select a.id,a.role,a.kind,a.name,a.status,a.task_id,a.model,a.effort,t.title,t.project,t.status as task_status,t.progress,t.why,t.need,t.updated as task_updated from agents a left join tasks t on t.id=a.task_id where a.status in ('working','idle') order by a.id desc limit 20", &[]);
                for w in &mut workers {
                    let last = hive.db.get("select at,who,substr(text,1,200) as text from log where task_id=? and who in ('progress','agent','command','tool-item','needs you','done') order by id desc limit 1", args!(w["task_id"].as_i64().unwrap_or(0)));
                    let last_at = last
                        .as_ref()
                        .and_then(|r| r["at"].as_i64())
                        .or_else(|| w["task_updated"].as_i64())
                        .unwrap_or(0);
                    w["idle_sec"] = json!((t_now - last_at).max(0) / 1000);
                    if let Some(l) = last {
                        w["last_event"] = json!(format!("[{}] {}", s(&l["who"]), short(summary_text(&s(&l["text"])), 160)));
                    }
                }
                Ok(json!({"workers": workers, "locks": hive.locks()}))
            }
            "worker" => {
                let w = hive
                    .db
                    .get(
                        "select id,role,kind,name,status,task_id,model,effort,updated from agents where id=?",
                        args!(id),
                    )
                    .ok_or(format!("no worker #{id}"))?;
                let recent = hive.db.all("select id,at,who,substr(text,1,400) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 10", args!(w["task_id"].as_i64().unwrap_or(0)));
                Ok(json!({"worker": w, "recent_log": recent, "locks": hive.locks()}))
            }
            other => Err(format!("unknown inspect kind '{other}'")),
        }
    }

    pub fn grant_nodes(hive: &Hive, actor: Actor, task_id: i64, extra: &[String]) -> Result<Vec<String>, String> {
        if !actor.is_control_plane() {
            return Err("Only the owner or orchestrator can grant nodes.".into());
        }
        let task =
            hive.db.get("select nodes from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
        let (mut nodes, allowed) = (list(&task["nodes"]), hive.kinds());
        for n in extra {
            let n = n.trim();
            if !n.is_empty() && allowed.iter().any(|k| k == n) && !nodes.iter().any(|k| k == n) {
                nodes.push(n.into());
            }
        }
        hive.db.run("update tasks set nodes=?, updated=? where id=?", args!(json!(nodes).to_string(), now(), task_id));
        hive.bump();
        Ok(nodes)
    }

    fn reset_at(hive: &Hive, a: i64, b: i64) -> i64 {
        hive.db.get("select coalesce(max(at),0) as at from log where task_id in (?,?) and (who='owner' or (who='hive' and text not like 'New task #%'))", args!(a, b))
            .and_then(|r| r["at"].as_i64()).unwrap_or(0)
    }

    pub fn handoff(hive: &Arc<Hive>, actor: Actor, to_task: i64, kind: &str, text: &str) -> Result<String, String> {
        let text = text.trim();
        if to_task <= 0 || text.is_empty() || to_task == actor.task_id {
            return Err("Give a different target task id and handoff text.".into());
        }
        let kind = match kind.trim() {
            "" | "fact" => "fact",
            "artifact" => "artifact",
            "lock_release" => "lock_release",
            "question" => "question",
            o => return Err(format!("invalid handoff kind '{o}'")),
        };
        let target = hive
            .db
            .get("select id, project, request_id, status, agent_id from tasks where id=?", args!(to_task))
            .ok_or(format!("no task #{to_task}"))?;
        if !matches!(s(&target["status"]).as_str(), "open" | "queued" | "working" | "needs" | "idle") {
            return Err(format!("task #{to_task} is not active"));
        }
        if actor.role == Role::Worker && actor.task_id > 0 {
            let hops = hive.db.get("select count(*) as n from messages where at>? and ((from_task=? and to_task=?) or (from_task=? and to_task=?))",
                args!(reset_at(hive, actor.task_id, to_task), actor.task_id, to_task, to_task, actor.task_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
            if hops >= MAX_HANDOFF_HOPS {
                return Err(format!("Handoff hop limit ({MAX_HANDOFF_HOPS}) reached; use request_help."));
            }
            let hop = hops + 1;
            hive.db.run(
                "insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,?,?,?,?)",
                args!(now(), actor.agent_id, actor.task_id, to_task, kind, hop, text),
            );
            hive.log(
                0,
                to_task,
                0,
                "handoff",
                &format!(
                    "#{} -> #{to_task} [{kind} hop {hop}/{MAX_HANDOFF_HOPS}]: {}",
                    actor.task_id,
                    short(text, 400)
                ),
            );
            if target["agent_id"].is_null() {
                hive.bump();
                return Ok(format!("Queued {kind} handoff for task #{to_task}."));
            }
            hive.message_task(
                to_task,
                0,
                &format!("[handoff:{kind} from worker #{}]: {text}", actor.task_id),
                &format!("worker #{}", actor.task_id),
            )?;
            return Ok(format!("Delivered {kind} handoff to task #{to_task}."));
        }
        hive.message_task(to_task, 0, text, "orchestrator")?;
        Ok(format!("Delivered to task #{to_task}."))
    }

    pub fn request_help(hive: &Hive, actor: Actor, kind: &str, text: &str, node: &str) -> Result<String, String> {
        let (text, node) = (text.trim(), node.trim());
        if text.is_empty() {
            return Err("Explain what you need from the orchestrator.".into());
        }
        let kind = match kind.trim() {
            "" | "orchestrator" => "orchestrator",
            "capability" => "capability",
            "propose_task" => "propose_task",
            "rescue" => "rescue",
            o => return Err(format!("invalid help kind '{o}'")),
        };
        if kind == "rescue" {
            let (app, url) = node.split_once('|').unwrap_or((node, ""));
            let ph = crate::api::hash(&format!("rescue:{}:{}:{text}", app.trim(), url.trim()));
            let row = create_approval(hive, actor.task_id, actor.agent_id, "human_rescue", "rescue", text, node, &ph, app, url);
            return Ok(format!("Human rescue popup shown [approval={}]: click it on Mac to jump straight to {} {}. Wait for owner confirmation before retrying.", s(&row["id"]), app.trim(), url.trim()));
        }
        if kind == "capability" && node.is_empty() {
            return Err("Name the needed node kind.".into());
        }
        if actor.task_id > 0 {
            let count = hive
                .db
                .get(
                    "select count(*) as n from messages where from_task=? and to_task=0 and at>?",
                    args!(actor.task_id, reset_at(hive, actor.task_id, actor.task_id)),
                )
                .and_then(|r| r["n"].as_i64())
                .unwrap_or(0);
            if count >= MAX_HELP_PER_TASK {
                return Err(format!("Orchestrator help limit ({MAX_HELP_PER_TASK}) reached."));
            }
        }
        hive.db.run(
            "insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,0,?,1,?)",
            args!(now(), actor.agent_id, actor.task_id, format!("help:{kind}"), text),
        );
        let prompt = format!(
            "Worker on task #{} ({kind}{}): {text}",
            actor.task_id,
            if node.is_empty() { String::new() } else { format!(" '{node}'") }
        );
        let rid = hive.db.run(
            "insert into requests(at,node,agent,text,context) values(?,?,?,?,?)",
            args!(
                now(),
                format!("worker:#{}", actor.task_id),
                "",
                prompt,
                json!({"from_task":actor.task_id,"help_kind":kind,"requested_node":node})
            ),
        );
        hive.log(0, actor.task_id, rid, "worker", &format!("Escalated ({kind}): {}", short(text, 400)));
        hive.bump();
        Ok(format!("Escalated to orchestrator (request #{rid})."))
    }

    pub fn reinstall(hive: &Hive, actor: Actor, pull: bool) -> Result<crate::vm::Reinstall, String> {
        let repo = hive.repo.as_ref().ok_or("Hive isn't running from a source repo here (set HIVE_REPO).")?;
        if actor.role == Role::Worker && actor.agent_id > 0 {
            hive.take_lock("repo:hive", actor.agent_id)?;
        }
        let _guard = hive.reinstall_lock.try_lock().map_err(|_| "A reinstall is already in progress.".to_string())?;
        let mut res = crate::vm::reinstall_build(repo, pull)?;
        if actor.role == Role::Orchestrator {
            hive.pending_restart.store(true, std::sync::atomic::Ordering::SeqCst);
            res.message =
                res.message.replace("Restarting Hive server.", "Server will restart right after your reply is saved.");
        } else if hive.restart_after_turn() {
            res.message = res.message.replace(
                "Restarting Hive server.",
                "Server will restart right after the orchestrator's current reply is saved.",
            );
        }
        Ok(res)
    }

    pub fn add_instruction(
        hive: &Hive,
        text: &str,
        folder: &str,
        project: &str,
        session: &str,
        harness: &str,
    ) -> Result<Value, String> {
        let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            return Err("Give the instruction text.".into());
        }
        let text: String = if cleaned.chars().count() > 320 {
            let cut: String = cleaned.chars().take(319).collect();
            format!("{}…", cut.trim_end())
        } else {
            cleaned
        };
        let text = text.as_str();
        let canon = crate::db::canonical_folder(folder);
        let proj = resolve_project(hive, &canon, project);
        let (sess, harn) = (session.trim(), harness.trim());
        if !sess.is_empty() {
            if let Some(ex) = hive.db.get(
                "select * from instructions where status='open' and session=? and lower(trim(text))=lower(trim(?)) order by id desc limit 1",
                args!(sess, text),
            ) {
                return Ok(ex);
            }
        }
        let t = now();
        let id = hive.db.run(
            "insert into instructions(at,updated,project,folder,session,harness,text,status) values(?,?,?,?,?,?,?,'open')",
            args!(t, t, proj, canon, sess, harn, text),
        );
        hive.bump();
        Ok(hive.db.get("select * from instructions where id=?", args!(id)).unwrap_or(json!({"id": id, "status": "open", "text": text})))
    }

    pub fn session_tasks(hive: &Hive, session: &str, open_only: bool) -> Vec<Value> {
        let raw = session.trim();
        if raw.is_empty() {
            return vec![];
        }
        let bare = raw.split_once(':').map(|(_, r)| r).unwrap_or(raw);
        let filter = if open_only { " and t.status in ('open','working','queued','needs','idle')" } else { "" };
        let sql = format!(
            "select t.id, t.request_id, t.project, t.title, t.quote, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status, t.progress, t.outcome, t.why, t.need, t.updated, coalesce(a.name,'') as agent_name from tasks t join agents a on a.id=t.agent_id where coalesce(t.quote,'')!='Imported session' and (a.name=?1 or a.name in (?2,'claude:'||?2,'codex:'||?2,'antigravity:'||?2,'cursor:'||?2,'gemini:'||?2)){filter} order by t.id desc limit 100"
        );
        hive.db.all(&sql, args!(raw, bare))
    }

    pub fn list_instructions(hive: &Hive, folder: &str, project: &str, session: &str, status: &str) -> Vec<Value> {
        let eff_proj = resolve_project(hive, folder, project);
        let st = status.trim();
        let rows = if st.is_empty() || st == "all" {
            hive.db.all("select * from instructions order by case when status='open' then 0 else 1 end, id desc limit 200", &[])
        } else {
            hive.db.all("select * from instructions where status=? order by id desc limit 200", args!(st))
        };
        let (f_q, s_q) = (folder.trim(), session.trim());
        rows.into_iter()
            .filter(|r| {
                if !s_q.is_empty() {
                    let rs = s(&r["session"]);
                    if !rs.is_empty() {
                        return rs == s_q;
                    }
                    if f_q.is_empty() && eff_proj.is_empty() {
                        return false;
                    }
                }
                let rf = s(&r["folder"]);
                let rp = s(&r["project"]);
                if f_q.is_empty() && eff_proj.is_empty() {
                    return true;
                }
                (!f_q.is_empty() && !rf.is_empty() && (crate::db::folder_matches(f_q, &rf) || crate::db::folder_matches(&rf, f_q)))
                    || (!eff_proj.is_empty() && !rp.is_empty() && rp.eq_ignore_ascii_case(&eff_proj))
            })
            .collect()
    }

    pub fn update_instruction(hive: &Hive, id: i64, status: &str, note: &str) -> Result<Value, String> {
        let st = match status.trim() {
            "" | "done" => "done",
            "open" => "open",
            "dropped" => "dropped",
            other => return Err(format!("invalid status '{other}' (use open|done|dropped)")),
        };
        if hive.db.get("select id from instructions where id=?", args!(id)).is_none() {
            return Err(format!("no instruction #I{id}"));
        }
        hive.db.run(
            "update instructions set status=?, note=case when ?='' then note else ? end, updated=? where id=?",
            args!(st, note.trim(), note.trim(), now(), id),
        );
        hive.bump();
        Ok(hive.db.get("select * from instructions where id=?", args!(id)).unwrap_or(json!({"id": id, "status": st})))
    }

    pub fn list_sessions(hive: &Hive) -> Vec<Value> {
        hive.db.all(
            "select t.id, t.title, t.project, coalesce(t.mode,'worker') as mode, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status, t.progress, t.provider, t.updated, a.name as agent_name, a.role as agent_role from tasks t left join agents a on a.id=t.agent_id where t.status in ('working','open','queued','needs','idle') and coalesce(t.quote,'')!='Imported session' order by t.updated desc limit 50",
            &[],
        )
    }

    /// Publish a task's live view. A given `state` replaces what the view's controls start from (e.g. this task's clips).
    pub fn set_task_view(hive: &Hive, task_id: i64, html: &str, state: &Value) -> Result<String, String> {
        if task_id <= 0 || hive.db.get("select id from tasks where id=?", args!(task_id)).is_none() {
            return Err(format!("no task #{task_id}"));
        }
        if html.len() > 512 * 1024 {
            return Err("Task dashboard HTML must be under 512 KB.".into());
        }
        if state.is_object() {
            hive.db.run("update tasks set view_state=? where id=?", args!(state.to_string(), task_id));
        }
        hive.db.run("update tasks set view_html=?, view_rev=coalesce(view_rev,0)+1, updated=? where id=?", args!(html, now(), task_id));
        hive.bump();
        Ok(format!("Updated live HTML dashboard for task #{task_id} (/api/tasks/{task_id}/view)."))
    }

    /// What the person has set in a task view's controls, after laying `patch` (if any) over it. The merge is one
    /// atomic step in SQLite (RFC 7396: null removes a key, nested objects merge), so quick successive saves never
    /// lose each other. Saving never wakes the agent.
    pub fn task_state(hive: &Hive, task_id: i64, patch: &Value) -> Result<Value, String> {
        let row = if patch.is_null() {
            hive.db.get("select view_state from tasks where id=?", args!(task_id))
        } else {
            hive.db.get("update tasks set view_state=json_patch(view_state, ?1) where id=?2 and length(json_patch(view_state, ?1)) <= 262144 returning view_state", args!(patch.to_string(), task_id))
        };
        let row = row.ok_or(format!("no task #{task_id}, or its view state would pass 256 KB"))?;
        Ok(serde_json::from_str(&s(&row["view_state"])).unwrap_or(json!({})))
    }

    /// The steer an agent gets when the owner works a live view's controls: the exact action, then the view's current state.
    pub fn action_text(view: &str, action: &Value, state: &Value) -> String {
        let mut action = action.clone();
        if let Some(a) = action.as_object_mut() { a.remove("state"); }
        let ask = s(&action["prompt"]);
        let lead = if ask.trim().is_empty() {
            format!("The owner used a control in {view}. Do exactly this with the underlying command or code, using these values, then refresh the view if anything changed.")
        } else {
            format!("The owner pointed at `{}` in {view} and said: \"{}\". Make that change (or answer it), then refresh the view.", s(&action["selector"]), ask.trim())
        };
        format!("{lead}\nAction: {action}\nView state: {}", short(&state.to_string(), 6000))
    }

    /// Put an installed interface on a task as its live view with this task's own state, instead of writing the HTML again.
    pub fn use_interface(hive: &Hive, task_id: i64, slug: &str, state: &Value) -> Result<String, String> {
        let slug = clean_slug(slug)?;
        let app = hive.db.get("select html from apps where slug=?", args!(slug.clone()))
            .ok_or(format!("Interface '{slug}' isn't installed. Find it with search_addons, then install it with install_addon."))?;
        set_task_view(hive, task_id, &s(&app["html"]), state)?;
        Ok(format!("Task #{task_id} now shows the '{slug}' interface (/api/tasks/{task_id}/view); its controls report back through window.hive.action."))
    }

    fn clean_slug(raw: &str) -> Result<String, String> {
        let slug: String = raw
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-').to_string();
        if slug.is_empty() || slug.len() > 64 {
            return Err("Give a short app slug (1-64 letters, digits, or dashes).".into());
        }
        Ok(slug)
    }

    const META: [&str; 8] = ["kind", "category", "tags", "oss_engines", "votes", "author", "repo_url", "tweakable"];

    /// Marketplace metadata of an interface or add-on: what `item` states wins over what is already `known`;
    /// anything unstated is an add-on the owner's agent may tweak.
    fn addon_meta(item: &Value, known: &Value) -> serde_json::Map<String, Value> {
        META.iter()
            .filter_map(|&k| {
                let default = match k { "kind" => Some(json!("addon")), "tweakable" => Some(json!(true)), _ => None };
                Some((k.to_string(), [&item[k], &known[k]].into_iter().find(|v| !v.is_null()).cloned().or(default)?))
            })
            .collect()
    }

    /// A stored app as clients and bundles see it: its metadata sits beside its title, like a marketplace entry's.
    fn app_row(mut row: Value) -> Value {
        let known = serde_json::from_str(&s(&row["meta"])).unwrap_or(Value::Null);
        if let Some(r) = row.as_object_mut() {
            r.remove("meta");
            r.extend(addon_meta(&Value::Null, &known));
        }
        row
    }

    /// Save a mini-app or interface from `{slug, title, description, html}` plus any marketplace metadata; a re-publish keeps the metadata it doesn't restate.
    pub fn save_app(hive: &Hive, app: &Value) -> Result<Value, String> {
        let (slug, html) = (clean_slug(&s(&app["slug"]))?, s(&app["html"]));
        if html.trim().is_empty() || html.len() > 1024 * 1024 {
            return Err("Give non-empty app HTML under 1 MB.".into());
        }
        let title = Some(s(&app["title"])).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| slug.clone());
        let known = hive.db.get("select meta from apps where slug=?", args!(slug.clone())).and_then(|r| serde_json::from_str(&s(&r["meta"])).ok()).unwrap_or(Value::Null);
        hive.db.run(
            "insert into apps(slug,title,description,html,meta,updated) values(?,?,?,?,?,?) on conflict(slug) do update set title=excluded.title,description=excluded.description,html=excluded.html,meta=excluded.meta,updated=excluded.updated",
            args!(slug.clone(), title.trim(), s(&app["description"]).trim(), html, Value::Object(addon_meta(app, &known)).to_string(), now()),
        );
        hive.bump();
        Ok(list_apps(hive).into_iter().find(|a| a["slug"] == slug.as_str()).unwrap_or(json!({})))
    }

    pub fn list_apps(hive: &Hive) -> Vec<Value> {
        hive.db.all("select slug,title,description,version,updated,meta from apps where slug!='parakeet-voice' order by updated desc limit 100", &[]).into_iter().map(app_row).collect()
    }

    pub fn update_app_state(hive: &Hive, slug: &str, patch: &Value) -> Result<Value, String> {
        let slug = clean_slug(slug)?;
        let row = if patch.is_null() {
            hive.db.get("select state_json, version from apps where slug=?", args!(slug.clone()))
        } else {
            hive.db.get("update apps set state_json=json_patch(state_json, ?), version=version+1, updated=? where slug=? returning state_json, version", args!(patch.to_string(), now(), slug.clone()))
        };
        let row = row.ok_or(format!("no app '{slug}'"))?;
        hive.bump();
        Ok(json!({"version": row["version"], "state": serde_json::from_str::<Value>(&s(&row["state_json"])).unwrap_or(json!({}))}))
    }

    pub fn export_addon(hive: &Hive, slug: &str) -> Result<Value, String> {
        let slug = clean_slug(slug)?;
        let app = hive.db.get("select slug,title,description,html,meta from apps where slug=?", args!(slug.clone())).map(app_row).ok_or(format!("no app '{slug}'"))?;
        let rules = hive.db.all("select text,scope,code,coalesce(check_cmd,'') as check_cmd from rules where active=1 and lower(scope)=lower(?)", args!(format!("project:{slug}")));
        let sha256 = crate::api::hash(&s(&app["html"]));
        Ok(json!({"format": "hive-addon-v1", "permissions": [], "sha256": sha256, "app": app, "rules": rules}))
    }

    pub fn import_addon(hive: &Hive, bundle: &Value) -> Result<Value, String> {
        let app = &bundle["app"];
        let html = s(&app["html"]);
        let want_hash = s(&bundle["sha256"]);
        if !want_hash.is_empty() && crate::api::hash(&html) != want_hash.trim().to_ascii_lowercase() {
            return Err("Add-on SHA-256 integrity check failed; refused to install.".into());
        }
        let saved = save_app(hive, app)?;
        let mut added_rules = 0;
        for r in bundle["rules"].as_array().into_iter().flatten() {
            let text = s(&r["text"]);
            if !text.trim().is_empty() {
                if let Ok(rid) = add_rule(hive, &text, "Imported Hive add-on", &s(&r["scope"])) {
                    set_rule_meta(hive, rid, &s(&r["check_cmd"]), &r["when"]);
                    added_rules += 1;
                }
            }
        }
        Ok(json!({"app": saved, "rules_added": added_rules, "permissions": bundle["permissions"]}))
    }

    pub fn marketplace_url() -> String {
        std::env::var("HIVE_MARKETPLACE_URL")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| "https://agenticaiuw.github.io/hive-addons/index.json".into())
    }

    /// Search the community marketplace of interfaces and add-ons (see `rank_addons` for the order).
    pub fn search_addons(query: &str) -> Value {
        let url = marketplace_url();
        let items: Vec<Value> = ureq::get(&url)
            .timeout(std::time::Duration::from_secs(5))
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
            .and_then(|body| serde_json::from_str::<Value>(&body).ok())
            .and_then(|v| v["addons"].as_array().cloned().or_else(|| v.as_array().cloned()))
            .unwrap_or_default();
        json!({"registry": url, "addons": rank_addons(items, query)})
    }

    /// Collective wisdom first: entries whose name, tags, category or engines match the query outrank a mention in the
    /// description, and community votes order the rest. Each entry comes back with its full metadata.
    pub fn rank_addons(items: Vec<Value>, query: &str) -> Vec<Value> {
        let terms: Vec<String> = query.to_ascii_lowercase().split_whitespace().map(String::from).collect();
        let text = |it: &Value, keys: &[&str]| keys.iter().map(|k| it[*k].to_string()).collect::<String>().to_ascii_lowercase();
        let mut ranked: Vec<(i64, i64, Value)> = items
            .into_iter()
            .filter_map(|mut it| {
                let (name, rest) = (text(&it, &["slug", "title", "tags", "category", "oss_engines"]), text(&it, &["description", "author"]));
                let hits: i64 = terms.iter().map(|t| if name.contains(t) { 3 } else { rest.contains(t) as i64 }).sum();
                let meta = addon_meta(&it, &Value::Null);
                it.as_object_mut()?.extend(meta);
                (terms.is_empty() || hits > 0).then(|| (hits, it["votes"].as_i64().unwrap_or(0), it))
            })
            .collect();
        ranked.sort_by_key(|(hits, votes, _)| std::cmp::Reverse((*hits, *votes)));
        ranked.into_iter().map(|r| r.2).collect()
    }

    const PARAKEET_DIR: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
    const PARAKEET_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";

    fn parakeet_html() -> &'static str {
        r#"<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><style>
body{margin:0;padding:24px;background:#14110f;color:#f6f1e6;font:14px/1.55 Inter,system-ui,sans-serif;max-width:680px}
h2{margin:0 0 6px;font-size:18px}p{color:#b5ada0;margin:0 0 16px}.card{background:#1c1916;border:1px solid #2d2924;border-radius:14px;padding:16px;margin-bottom:14px}
label.opt{display:flex;gap:10px;align-items:flex-start;padding:10px;border-radius:10px;cursor:pointer}label.opt:hover{background:#25211d}
label.opt b{display:block;color:#f6f1e6}label.opt small{color:#9a9285}input{accent-color:#f0b43a;margin-top:3px}
.row{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap}
button{background:#f0b43a;color:#14110f;border:0;border-radius:999px;padding:8px 16px;font:600 13px Inter,system-ui,sans-serif;cursor:pointer}
button.alt{background:#25211d;color:#f6f1e6;border:1px solid #3a342e}button:disabled{opacity:.5;cursor:default}
.badge{padding:3px 10px;border-radius:999px;font-size:12px;font-weight:600;background:#25211d;color:#b5ada0}.ok{background:#193124;color:#57d18c}
#msg{margin-top:10px;color:#f0b43a;font-size:13px;min-height:18px}
</style><h2>Voice Dictation · NVIDIA Parakeet</h2>
<p>Fast, private speech-to-text anywhere — inside Hive, in the <b>fn+Shift</b> floating bar, on your phone, or with a single <b>fn</b> tap in any Mac app. Changes save automatically across all your devices.</p>
<div class=card><b>Where should voice run?</b>
<label class=opt><input type=radio name=run_on value=auto><span><b>Automatic (Recommended)</b><small>Fast on this computer when installed, or on your Hive server from your phone and browser</small></span></label>
<label class=opt><input type=radio name=run_on value=vm><span><b>Hive Server (Shared across Desktop &amp; Phone)</b><small>One setup serves your Mac, PC, browser, and phone with zero extra space on your devices</small></span></label>
<label class=opt><input type=radio name=run_on value=local><span><b>This Computer Only</b><small>Runs completely offline right on your Mac or PC</small></span></label>
<label class=opt><input type=radio name=run_on value=mobile><span><b>Phone First</b><small>Uses on-device voice on mobile when available, otherwise falls back to your Hive server</small></span></label></div>
<div class=card><b>Dictate in any app (fn key on Mac)</b>
<label class=opt><input type=checkbox id=auto_paste><span><b>Paste automatically where your cursor is</b><small>Switch windows freely while speaking and while it finishes transcribing</small></span></label>
<label class=opt><input type=checkbox id=copy_clipboard><span><b>Keep a copy on your clipboard</b><small>Lets you paste again anytime with ⌘V</small></span></label></div>
<div class=card><div class=row><div><b>Shared Server Voice Model</b><div><small style=color:#9a9285>Powers dictation on your phone, browser, and any connected computer</small></div></div><span id=vm-badge class=badge>Checking…</span></div>
<div class=row style=margin-top:12px><button id=install-vm>Turn on Server Voice</button></div><div id=msg></div></div>
<script>
const $=s=>document.querySelector(s),msg=t=>$('#msg').textContent=t;
async function load(){const r=await fetch('/api/voice/status').then(x=>x.json());const st=r.settings||{};
const rad=$(`input[name=run_on][value="${st.run_on||'auto'}"]`);if(rad)rad.checked=true;
$('#auto_paste').checked=st.auto_paste!==false;$('#copy_clipboard').checked=st.copy_clipboard!==false;
$('#vm-badge').textContent=r.vm_installed?'Ready':'Not set up yet';$('#vm-badge').className='badge'+(r.vm_installed?' ok':'');
$('#install-vm').textContent=r.vm_installed?'Reinstall Server Voice':'Turn on Server Voice';}
async function save(){const run_on=$('input[name=run_on]:checked')?.value||'auto';
await fetch('/api/voice/settings',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({run_on,auto_paste:$('#auto_paste').checked,copy_clipboard:$('#copy_clipboard').checked,model:'parakeet-tdt-0.6b-v3-int8'})});msg('Saved across all your devices.');}
document.querySelectorAll('input').forEach(el=>el.onchange=save);
$('#install-vm').onclick=async e=>{e.target.disabled=true;msg('Setting up NVIDIA Parakeet voice on your Hive server (takes ~1 min once)…');
try{const r=await fetch('/api/voice/install',{method:'POST',headers:{'content-type':'application/json'},body:'{}'}).then(async x=>({ok:x.ok,j:await x.json().catch(()=>({}))}));
msg(r.ok?'Voice is ready on all your devices!':(r.j.error||'Setup failed.'));await load();}finally{e.target.disabled=false;}};
load();
</script>"#
    }

    fn save_parakeet(hive: &Hive) -> Result<Value, String> {
        save_app(hive, &json!({"slug": "parakeet-voice", "title": "NVIDIA Parakeet TDT 0.6B v3 (Local Voice)", "description": "On-device INT8 ONNX speech-to-text (~640 MB) for composer, fn+Shift bar, mobile & fn-key dictation.", "html": parakeet_html()}))
    }

    pub fn voice_settings(hive: &Hive) -> Value {
        let mut st = hive
            .db
            .get("select state_json from apps where slug='parakeet-voice'", &[])
            .and_then(|r| serde_json::from_str::<Value>(&s(&r["state_json"])).ok())
            .unwrap_or_else(|| json!({}));
        if !st.is_object() { st = json!({}); }
        let o = st.as_object_mut().unwrap();
        o.entry("run_on").or_insert_with(|| json!("auto"));
        o.entry("model").or_insert_with(|| json!(PARAKEET_DIR));
        o.entry("auto_paste").or_insert_with(|| json!(true));
        o.entry("copy_clipboard").or_insert_with(|| json!(true));
        st
    }

    pub fn save_voice_settings(hive: &Hive, patch: &Value) -> Result<Value, String> {
        if hive.db.get("select slug from apps where slug='parakeet-voice'", &[]).is_none() {
            save_parakeet(hive)?;
        }
        let mut cur = voice_settings(hive);
        if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
            if let Some(v) = src.get("run_on").and_then(Value::as_str).filter(|x| matches!(*x, "auto" | "local" | "vm" | "mobile")) {
                dst.insert("run_on".into(), json!(v));
            }
            if let Some(v) = src.get("model").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
                dst.insert("model".into(), json!(v.trim()));
            }
            for k in ["auto_paste", "copy_clipboard"] {
                if let Some(b) = src.get(k).and_then(Value::as_bool) { dst.insert(k.into(), json!(b)); }
            }
        }
        let _ = update_app_state(hive, "parakeet-voice", &cur)?;
        Ok(voice_status(hive))
    }

    fn vm_stt_cmd(hive: &Hive) -> Option<std::path::PathBuf> {
        let in_state = hive.state.join("addons/parakeet-voice/stt-cmd");
        if in_state.exists() { return Some(in_state); }
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from)?;
        let in_home = home.join(".config/hive/stt-cmd");
        in_home.exists().then_some(in_home)
    }

    pub fn voice_status(hive: &Hive) -> Value {
        json!({
            "slug": "parakeet-voice",
            "model": PARAKEET_DIR,
            "size_mb": 640,
            "vm_installed": vm_stt_cmd(hive).is_some(),
            "settings": voice_settings(hive),
        })
    }

    pub fn install_vm_parakeet(hive: &Hive) -> Result<Value, String> {
        let base = hive.state.join("addons/parakeet-voice");
        let venv = base.join(".venv");
        let py = if cfg!(windows) { venv.join("Scripts/python.exe") } else { venv.join("bin/python3") };
        std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        if !py.exists() {
            let ok = std::process::Command::new("uv").args(["venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success())
                || std::process::Command::new("python3").args(["-m", "venv", &venv.to_string_lossy()]).status().is_ok_and(|s| s.success());
            if !ok { return Err("Need python3 or uv on Hive Server to install Parakeet.".into()); }
        }
        let pip_ok = std::process::Command::new("uv").args(["pip", "install", "--python", &py.to_string_lossy(), "sherpa-onnx"]).status().is_ok_and(|s| s.success())
            || std::process::Command::new(&py).args(["-m", "pip", "install", "-q", "sherpa-onnx"]).status().is_ok_and(|s| s.success());
        if !pip_ok { return Err("Failed installing sherpa-onnx on Hive Server.".into()); }
        let model_dir = base.join(PARAKEET_DIR);
        if !model_dir.join("encoder.int8.onnx").exists() {
            let tar = base.join("parakeet.tar.bz2");
            let dl = std::process::Command::new("curl").args(["-fSL", "--retry", "2", "-o", &tar.to_string_lossy(), PARAKEET_URL]).status().map_err(|e| format!("curl: {e}"))?;
            if !dl.success() { return Err("Failed downloading Parakeet TDT 0.6B v3 INT8 (~465 MB).".into()); }
            let ex = std::process::Command::new("tar").args(["-xjf", &tar.to_string_lossy(), "-C", &base.to_string_lossy()]).status().map_err(|e| format!("tar: {e}"))?;
            let _ = std::fs::remove_file(&tar);
            if !ex.success() || !model_dir.join("encoder.int8.onnx").exists() { return Err("Failed extracting Parakeet archive on server.".into()); }
        }
        let cmd = base.join("stt-cmd");
        let script = format!(
            "#!/bin/sh\nexec \"{}\" - \"{}\" \"$1\" <<'PY'\nimport array, sys, wave, sherpa_onnx\nd, wav = sys.argv[1], sys.argv[2]\nr = sherpa_onnx.OfflineRecognizer.from_transducer(encoder=f\"{{d}}/encoder.int8.onnx\", decoder=f\"{{d}}/decoder.int8.onnx\", joiner=f\"{{d}}/joiner.int8.onnx\", tokens=f\"{{d}}/tokens.txt\", num_threads=4, provider=\"cpu\", decoding_method=\"greedy_search\", model_type=\"nemo_transducer\")\nwith wave.open(wav, \"rb\") as w:\n    sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())\npcm = array.array(\"h\", raw)\ns = r.create_stream()\ns.accept_waveform(sr, [pcm[i] / 32768.0 for i in range(0, len(pcm), ch)])\nr.decode_stream(s)\nprint(s.result.text.strip())\nPY\n",
            py.display(), model_dir.display()
        );
        std::fs::write(&cmd, script).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        }
        let _ = save_parakeet(hive);
        Ok(json!({"ok": true, "message": "Installed NVIDIA Parakeet TDT 0.6B v3 INT8 on Hive Server VM.", "status": voice_status(hive)}))
    }

    pub fn transcribe_voice(hive: &Hive, wav: &[u8]) -> Result<Value, String> {
        if wav.len() < 44 || wav.len() > 25 * 1024 * 1024 {
            return Err("Send a 16 kHz WAV recording under 25 MB.".into());
        }
        let cmd = vm_stt_cmd(hive).ok_or("Voice isn't set up on your Hive server yet — tap Turn on Voice to set it up automatically.")?;
        let tmp = std::env::temp_dir().join(format!("hive-voice-{}-{}.wav", std::process::id(), now()));
        std::fs::write(&tmp, wav).map_err(|e| format!("write temp wav: {e}"))?;
        let out = std::process::Command::new(&cmd).arg(&tmp).output();
        let _ = std::fs::remove_file(&tmp);
        let out = out.map_err(|e| format!("run stt-cmd: {e}"))?;
        if !out.status.success() {
            return Err(format!("Parakeet transcription failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(json!({"text": String::from_utf8_lossy(&out.stdout).trim(), "engine": PARAKEET_DIR}))
    }

    pub fn install_addon(hive: &Hive, slug_or_url: &str) -> Result<Value, String> {
        let target = slug_or_url.trim();
        if target.is_empty() {
            return Err("Give an add-on slug or https:// .hive-addon.json URL.".into());
        }
        let (entry, registry_url) = if target.starts_with("https://") {
            (json!({"url": target, "slug": target.rsplit('/').next().unwrap_or("").trim_end_matches(".html")}), marketplace_url())
        } else {
            let found = search_addons(target);
            let reg = s(&found["registry"]);
            let it = found["addons"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|it| s(&it["slug"]).eq_ignore_ascii_case(target))
                .cloned()
                .ok_or_else(|| format!("Add-on '{target}' not found in marketplace."))?;
            (it, if reg.is_empty() { marketplace_url() } else { reg })
        };
        let url = s(&entry["url"]);
        if url.is_empty() {
            if target.eq_ignore_ascii_case("parakeet-voice") {
                return Ok(json!({"app": save_parakeet(hive)?, "rules_added": 0, "permissions": ["mic"]}));
            }
            return Err(format!("Add-on '{target}' is listed in the catalog without a hosted bundle URL yet."));
        }
        // An index may name files beside it (interfaces/x.html), so a marketplace can be moved or self-hosted as one folder.
        let url = if url.starts_with("https://") { url } else { format!("{}/{url}", registry_url.rsplit_once('/').map_or("", |p| p.0)) };
        let body = ureq::get(&url)
            .timeout(std::time::Duration::from_secs(15))
            .call()
            .map_err(|e| format!("Failed downloading add-on: {e}"))?
            .into_string()
            .map_err(|e| format!("Invalid add-on response: {e}"))?;
        // What was downloaded is a whole .hive-addon.json bundle, or a plain HTML interface that its index entry describes.
        let mut bundle = serde_json::from_str::<Value>(&body).ok().filter(|b| b["app"].is_object()).unwrap_or_else(|| {
            let mut app = entry.clone();
            app["html"] = json!(body);
            json!({"app": app})
        });
        if !s(&entry["sha256"]).is_empty() {
            bundle["sha256"] = entry["sha256"].clone();
        }
        import_addon(hive, &bundle)
    }

    fn clean_kind(raw: &str) -> Result<String, String> {
        let k: String = raw
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':') { c } else { '-' })
            .collect();
        let k = k.trim_matches('-').to_string();
        if k.is_empty() || k.len() > 64 {
            return Err("Give an object kind (1-64 chars, e.g. fact, job_application, meta-extension).".into());
        }
        Ok(k)
    }

    fn objects_fts_query(raw: &str) -> String {
        raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .take(12)
            .map(|t| format!("\"{}\"*", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR ")
    }

    fn clean_object_scope(raw: &str) -> String {
        let sc = raw.trim();
        sc.strip_prefix("folder:")
            .map(|f| format!("folder:{}", crate::db::canonical_folder(f)))
            .unwrap_or_else(|| sc.into())
    }

    fn index_object_fts(db: &crate::db::Db, id: i64, kind: &str, scope: &str, title: &str, data_json: &str) {
        db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
        db.run(
            "insert into objects_fts(kind, ref_id, scope, title, body) values(?,?,?,?,?)",
            args!(kind, id.to_string(), scope, title, data_json),
        );
    }

    fn hydrate_object(mut row: Value) -> Value {
        let raw_data = s(&row["data_json"]);
        let raw_when = s(&row["when_json"]);
        row["data"] = serde_json::from_str::<Value>(&raw_data).unwrap_or_else(|_| json!({}));
        row["when"] = if raw_when.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str::<Value>(&raw_when).unwrap_or(Value::Null)
        };
        row["has_view"] = json!(!s(&row["view_html"]).trim().is_empty());
        if let Some(m) = row.as_object_mut() {
            m.remove("view_html");
        }
        row
    }

    pub fn put_object(hive: &Hive, b: &Value) -> Result<Value, String> {
        save_object(hive, b["id"].as_i64().filter(|&n| n > 0), b)
    }

    pub fn update_object(hive: &Hive, id: i64, b: &Value) -> Result<Value, String> {
        save_object(hive, Some(id), b)
    }

    fn save_object(hive: &Hive, existing_id: Option<i64>, b: &Value) -> Result<Value, String> {
        let cur = match existing_id {
            Some(id) => Some(hive.db.get("select * from objects where id=?", args!(id)).ok_or(format!("No object #{id}."))?),
            None => None,
        };
        let pick = |k: &str, def: &str| {
            if b.get(k).is_some() { s(&b[k]) } else { cur.as_ref().map(|c| s(&c[k])).unwrap_or_else(|| def.into()) }
        };
        let raw_kind = pick("kind", "");
        let kind = clean_kind(&raw_kind)?;
        if matches!(kind.as_str(), "instruction_ledger" | "instruction_ledgers" | "instructions" | "task_ledger") {
            return Err("Refused: track tasks with add_task/end_task, not Data objects.".into());
        }
        let scope = clean_object_scope(&pick("scope", ""));
        let status = {
            let st = pick("status", "open");
            if st.trim().is_empty() { "open".into() } else { st.trim().to_ascii_lowercase() }
        };
        let title = short(pick("title", "").trim(), 240);
        let when_json = if b["when"].is_object() { b["when"].to_string() } else { pick("when_json", "").trim().to_string() };
        let check_cmd = pick("check_cmd", "").trim().to_string();
        let data_json = if b["data"].is_object() || b["data"].is_array() {
            b["data"].to_string()
        } else {
            let raw = pick("data_json", "{}");
            if raw.trim().is_empty() { "{}".into() } else { raw }
        };
        if data_json.len() > 256 * 1024 {
            return Err("Object JSON data must be under 256 KB.".into());
        }
        if crate::memory::looks_like_secret(&title, &data_json) {
            return Err("Refused: looks like a secret/token/card; keep credentials in the vault, not objects.".into());
        }
        let view_html = pick("view_html", "");
        if view_html.len() > 512 * 1024 {
            return Err("Object view_html must be under 512 KB.".into());
        }
        let t = now();
        let id = match existing_id {
            Some(eid) => {
                hive.db.run(
                    "update objects set kind=?, scope=?, status=?, title=?, when_json=?, check_cmd=?, data_json=?, view_html=?, updated=? where id=?",
                    args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, eid),
                );
                eid
            }
            None => hive.db.run(
                "insert into objects(kind,scope,status,title,when_json,check_cmd,data_json,view_html,created,updated) values(?,?,?,?,?,?,?,?,?,?)",
                args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, t),
            ),
        };
        index_object_fts(&hive.db, id, &kind, &scope, &title, &data_json);
        hive.bump();
        Ok(hydrate_object(hive.db.get("select * from objects where id=?", args!(id)).unwrap_or(json!({"id": id}))))
    }

    pub fn delete_object(hive: &Hive, id: i64) -> Result<(), String> {
        if hive.db.get("select id from objects where id=?", args!(id)).is_none() {
            return Err(format!("No object #{id}."));
        }
        hive.db.run("delete from objects where id=?", args!(id));
        hive.db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
        hive.bump();
        Ok(())
    }

    pub fn list_objects(hive: &Hive, kind: &str, scope: &str, status: &str, query: &str, limit: i64) -> Vec<Value> {
        let lim = limit.clamp(1, 200);
        let (k, sc, st, q) = (kind.trim(), clean_object_scope(scope), status.trim(), query.trim());
        let rows = if !q.is_empty() {
            let fts = objects_fts_query(q);
            if fts.is_empty() {
                vec![]
            } else {
                hive.db.all(
                    "select o.* from objects_fts f join objects o on o.id=cast(f.ref_id as integer) \
                     where objects_fts match ?1 and (?2='' or lower(o.kind)=lower(?2)) and (?3='' or lower(o.scope)=lower(?3)) and (?4='' or lower(o.status)=lower(?4)) \
                     order by bm25(objects_fts), o.updated desc limit ?5",
                    args!(fts, k, sc, st, lim),
                )
            }
        } else {
            hive.db.all(
                "select * from objects where (?1='' or lower(kind)=lower(?1)) and (?2='' or lower(scope)=lower(?2)) and (?3='' or lower(status)=lower(?3)) order by updated desc, id desc limit ?4",
                args!(k, sc, st, lim),
            )
        };
        rows.into_iter().map(hydrate_object).collect()
    }

    pub fn object_kinds_summary(hive: &Hive) -> Vec<Value> {
        hive.db.all(
            "select kind, count(*) as count, max(updated) as updated from objects where status!='deleted' group by kind order by updated desc limit 50",
            &[],
        )
    }

    pub fn scrub_privacy(raw: &str) -> String {
        let mut tokens: Vec<String> = Vec::new();
        for tok in raw.split_whitespace() {
            let low = tok.to_ascii_lowercase();
            if tok.contains('@') && tok.contains('.') && !tok.starts_with("http") {
                tokens.push("[redacted-email]".into());
            } else if ["sk-", "sk_live_", "sk_test_", "ghp_", "gho_", "ghu_", "ghs_", "xoxb-", "xoxp-", "aiza", "akia"]
                .iter()
                .any(|p| low.starts_with(p))
            {
                tokens.push("[redacted-token]".into());
            } else if tok.starts_with("/Users/") || tok.starts_with("/home/") {
                let mut parts = tok.splitn(4, '/');
                let _ = (parts.next(), parts.next(), parts.next());
                tokens.push(format!("~/{}", parts.next().unwrap_or("")));
            } else {
                tokens.push(tok.into());
            }
        }
        tokens.join(" ")
    }

    pub fn report_feedback(hive: &Hive, category: &str, summary: &str, detail: &str, component: &str) -> Result<Value, String> {
        let summary = scrub_privacy(summary.trim());
        if summary.is_empty() {
            return Err("Give a short summary of the bug or gap.".into());
        }
        let cat = match category.trim().to_ascii_lowercase().as_str() {
            "" | "bug" => "bug",
            "ux" | "gap" | "perf" | "harness" => category.trim(),
            _ => "bug",
        };
        let detail = scrub_privacy(detail.trim());
        let comp = scrub_privacy(component.trim());
        put_object(
            hive,
            &json!({
                "kind": "feedback",
                "scope": if comp.is_empty() { String::new() } else { format!("component:{comp}") },
                "status": "open",
                "title": short(&summary, 180),
                "data": {"category": cat, "component": comp, "detail": short(&detail, 2000), "version": hive.version},
            }),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::{db::Db, hive::Engine};
        #[test]
        fn dedups_replaces_rescopes_and_organizes_rules() {
            let hive = Hive::new(
                Db::open(":memory:"),
                std::env::temp_dir(),
                None,
                Engine::Codex { cmd: "true".into(), env: vec![] },
                "t".into(),
                String::new(),
            );
            let r1 = add_rule(&hive, "Keep Hive harness lean and clean", "keep it lean", "folder:/repo/hive/").unwrap();
            assert_eq!(
                r1,
                add_rule(&hive, "Keep Hive harness lean and clean!", "keep it lean", "folder:/repo/hive").unwrap()
            );
            let r2 = add_rule(&hive, "Always answer questions right away", "answer right away", "").unwrap();
            let r3 =
                add_rule_replacing(&hive, "Always answer the owner's questions first", "answer first", "", r2).unwrap();
            assert_ne!(r2, r3);
            assert_eq!(hive.db.get("select active from rules where id=?", args!(r2)).unwrap()["active"], 0);
            assert_eq!(
                update_rule(&hive, Actor::owner(), r1, None, Some("project:hive")).unwrap()["scope"],
                "project:hive"
            );
            let text = format_rules_organized(&rules_for(&hive, &[], "", "", "", "hive"));
            assert!(text.find("[project:hive]").unwrap() < text.find("[global]").unwrap());
        }
    }
}
