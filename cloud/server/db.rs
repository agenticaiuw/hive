//! Hive's one database: requests, projects, tasks, agents, messages, rules, memory, nodes, calls, files, sim, log.
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{params_from_iter, Connection};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;

pub const SCHEMA: &str = "
create table if not exists requests(id integer primary key, at integer, node text, agent text, text text, context text, status text default 'new', reply text);
create table if not exists projects(slug text primary key, title text default '', summary text default '', default_nodes text default '[]', path text default '', node text default '', status text default 'active', updated integer default 0);
create table if not exists tasks(id integer primary key, request_id integer, project text default '', title text, quote text, nodes text default '[]', level text default 'normal', status text default 'open', agent_id integer, outcome text, why text, need text, at integer, updated integer, every integer default 0, depends_on integer default 0, continue_agent integer default 0, external_ref text default '');
create table if not exists rules(id integer primary key, text text, quote text, scope text default '', code text, at integer, active integer default 1);
create table if not exists agents(id integer primary key, task_id integer, kind text default 'codex', role text default 'worker', name text, thread text, status text default 'working', at integer, updated integer, tools text default '', model text default '', effort text default '', usage text default '{}', cursors text default '{}');
create table if not exists messages(id integer primary key, at integer, from_agent integer default 0, from_task integer default 0, to_agent integer default 0, to_task integer default 0, kind text default 'fact', hops integer default 1, text text, seen integer default 0);
create table if not exists log(id integer primary key, at integer, agent_id integer, task_id integer, request_id integer, who text, text text);
create table if not exists nodes(id text primary key, kind text, name text, notes text default '', tools text default '[]', seen integer, version text);
create table if not exists calls(id integer primary key, node text, tool text, args text, status text default 'queued', result text, agent_id integer, at integer);
create table if not exists tokens(hash text primary key, node text, node_id text default '', at integer);
create table if not exists memory(id integer primary key, tier text not null, key text default '', title text default '', value text default '', meta text default '{}', uses integer default 0, fails integer default 0, verified_at integer default 0, updated integer default 0);
create virtual table if not exists memory_fts using fts5(tier, ref_id unindexed, key_or_host, body, tokenize='porter unicode61');
create table if not exists files(id integer primary key, name text, size integer, node text, at integer);
create table if not exists sim(id integer primary key, problem text, what text, files text default '', engine text default '', model text default '', predicted text default '', fixed text default '', missed text default '', passed integer default 0, total integer default 0, net_loc integer default 0, status text default 'proposed', commit_sha text default '', at integer);
";

const INDEXES: &str = "
create index if not exists log_agent on log(agent_id, id);
create index if not exists log_task on log(task_id, id);
create index if not exists tasks_status on tasks(status);
create index if not exists messages_pair on messages(from_task, to_task, id);
create index if not exists messages_inbox on messages(to_agent, kind, seen);
create index if not exists memory_tier_key on memory(tier, key);
";

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
pub struct Db(Mutex<Connection>);

fn to_sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(*b as i64),
        Value::Number(n) => n
            .as_i64()
            .map(Sql::Integer)
            .unwrap_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.0))),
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
        let c = Connection::open(path).expect("open database");
        c.execute_batch("pragma journal_mode=wal; pragma busy_timeout=5000;")
            .ok();
        c.execute_batch(SCHEMA).expect("schema");
        for sql in [
            "alter table tasks add column every integer default 0", "alter table tasks add column depends_on integer default 0",
            "alter table tasks add column continue_agent integer default 0", "alter table tasks add column external_ref text default ''",
            "alter table projects add column path text default ''", "alter table projects add column node text default ''",
            "alter table agents add column name text", "alter table agents add column at integer", "alter table agents add column updated integer",
            "alter table agents add column tools text default ''", "alter table agents add column model text default ''",
            "alter table agents add column effort text default ''", "alter table agents add column role text default 'worker'",
            "alter table agents add column usage text default '{}'", "alter table agents add column cursors text default '{}'",
            "alter table messages add column to_agent integer default 0", "alter table messages add column seen integer default 0",
            "alter table tokens add column node_id text default ''", "alter table sim add column net_loc integer default 0",
            "alter table nodes add column display_name text",
            "update agents set role='external' where kind='claude' and coalesce(role,'worker')='worker'",
        ] { c.execute_batch(sql).ok(); }
        c.execute_batch(INDEXES).expect("indexes");
        let db = Db(Mutex::new(c));
        db.migrate_legacy();
        crate::memory::sync_fts(&db);
        db
    }

    fn has_table(&self, name: &str) -> bool {
        self.get(
            "select 1 from sqlite_master where type='table' and name=?",
            args!(name),
        )
        .is_some()
    }

    fn migrate_legacy(&self) {
        if self.has_table("node_tokens") {
            for r in self.all("select node, hash from node_tokens", &[]) {
                self.run(
                    "update tokens set node_id=? where hash=?",
                    args!(r["node"].clone(), r["hash"].clone()),
                );
            }
            self.run("drop table if exists node_tokens", &[]);
        }
        if self.has_table("inbox") {
            self.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) select coalesce(at,0),0,0,coalesce(agent_id,0),0,'inbox',1,coalesce(text,''),coalesce(seen,0) from inbox", &[]);
            self.run("drop table if exists inbox", &[]);
        }
        if self.has_table("session_events") {
            let mut by: HashMap<i64, Map<String, Value>> = HashMap::new();
            for r in self.all("select agent, source, max(offset) as off from session_events group by agent, source", &[]) {
                if let (Some(a), Some(s), Some(o)) = (r["agent"].as_i64(), r["source"].as_str(), r["off"].as_u64()) { by.entry(a).or_default().insert(s.into(), json!(o)); }
            }
            for (a, m) in by {
                self.run(
                    "update agents set cursors=? where id=?",
                    args!(Value::Object(m).to_string(), a),
                );
            }
            self.run("drop table if exists session_events", &[]);
        }
        if self.has_table("usage") {
            for r in self.all(
                "select thread,agent_id,total,input,output,cached from usage",
                &[],
            ) {
                if let Some(t) = r["thread"].as_str().filter(|s| !s.is_empty()) {
                    self.save_usage(t, r["agent_id"].as_i64().unwrap_or(0), &json!({"totalTokens":r["total"],"inputTokens":r["input"],"outputTokens":r["output"],"cachedInputTokens":r["cached"]}));
                }
            }
            self.run("drop table if exists usage", &[]);
        }
        if self.has_table("apple_links") {
            for r in self.all(
                "select external_id,kind,task_id from apple_links where task_id>0",
                &[],
            ) {
                self.run(
                    "update tasks set external_ref=? where id=? and coalesce(external_ref,'')=''",
                    args!(
                        format!(
                            "{}:{}",
                            r["kind"].as_str().unwrap_or("reminder"),
                            r["external_id"].as_str().unwrap_or("")
                        ),
                        r["task_id"].clone()
                    ),
                );
            }
            self.run("drop table if exists apple_links", &[]);
        }
        if self.has_table("info") {
            for r in self.all("select key,value,updated from info", &[]) {
                let k = r["key"].as_str().unwrap_or("");
                if !k.is_empty()
                    && self
                        .get(
                            "select 1 from memory where tier='profile' and key=?",
                            args!(k),
                        )
                        .is_none()
                {
                    self.run(
                        "insert into memory(tier,key,value,updated) values('profile',?,?,?)",
                        args!(k, r["value"].clone(), r["updated"].as_i64().unwrap_or(0)),
                    );
                }
            }
            self.run("drop table if exists info", &[]);
        }
        if self.has_table("contacts") {
            for r in self.all(
                "select name,relation,email,phone,org,notes,updated from contacts",
                &[],
            ) {
                let n = r["name"].as_str().unwrap_or("");
                if !n.is_empty()
                    && self
                        .get(
                            "select 1 from memory where tier='contact' and lower(key)=lower(?)",
                            args!(n),
                        )
                        .is_none()
                {
                    self.run("insert into memory(tier,key,title,value,meta,updated) values('contact',?,?,?,?,?)",
                        args!(n, r["relation"].clone(), r["notes"].clone(), json!({"email":r["email"],"phone":r["phone"],"org":r["org"]}).to_string(), r["updated"].as_i64().unwrap_or(0)));
                }
            }
            self.run("drop table if exists contacts", &[]);
        }
        if self.has_table("playbooks") {
            for r in self.all(
                "select host,title,steps,selectors,uses,fails,verified_at,updated from playbooks",
                &[],
            ) {
                let (h, t) = (
                    r["host"].as_str().unwrap_or(""),
                    r["title"].as_str().unwrap_or(""),
                );
                if !h.is_empty() && self.get("select 1 from memory where tier='playbook' and key=? and lower(title)=lower(?)", args!(h, t)).is_none() {
                    self.run("insert into memory(tier,key,title,value,meta,uses,fails,verified_at,updated) values('playbook',?,?,?,?,?,?,?,?)",
                        args!(h, t, r["steps"].clone(), json!({"selectors":r["selectors"]}).to_string(), r["uses"].as_i64().unwrap_or(0), r["fails"].as_i64().unwrap_or(0), r["verified_at"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0)));
                }
            }
            self.run("drop table if exists playbooks", &[]);
        }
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
            .and_then(|r| {
                r["usage"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Map<String, Value>>(s).ok())
            })
            .unwrap_or_default();
        map.insert(thread.into(), json!({"total":usage["totalTokens"].as_i64().unwrap_or(0),"input":usage["inputTokens"].as_i64().unwrap_or(0),"output":usage["outputTokens"].as_i64().unwrap_or(0),"cached":usage["cachedInputTokens"].as_i64().unwrap_or(0)}));
        self.run(
            "update agents set usage=? where id=?",
            args!(Value::Object(map).to_string(), agent),
        );
    }

    pub fn usage_for(&self, agent: i64) -> Option<Value> {
        let raw = self
            .get("select usage from agents where id=?", args!(agent))?
            .get("usage")?
            .as_str()?
            .to_string();
        let map = serde_json::from_str::<Map<String, Value>>(&raw).ok()?;
        if map.is_empty() {
            return None;
        }
        let sum = |k: &str| {
            map.values()
                .map(|v| v[k].as_i64().unwrap_or(0))
                .sum::<i64>()
        };
        Some(
            json!({ "total": sum("total"), "input": sum("input"), "output": sum("output"), "cached": sum("cached") }),
        )
    }

    pub fn all(&self, sql: &str, args: &[Value]) -> Vec<Value> {
        let c = self.0.lock().unwrap();
        let mut st = match c.prepare(sql) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("sql {sql}: {e}");
                return vec![];
            }
        };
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

    pub fn batch(&self, statements: &[(&str, Vec<Value>)]) -> Result<(), String> {
        let mut c = self.0.lock().unwrap();
        let tx = c.transaction().map_err(|e| e.to_string())?;
        for (sql, values) in statements {
            tx.execute(sql, params_from_iter(values.iter().map(to_sql)))
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn vacuum_into(&self, path: &std::path::Path) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute_batch(&format!(
                "VACUUM INTO '{}'",
                path.to_string_lossy().replace('\'', "''")
            ))
            .map_err(|e| e.to_string())
    }

    pub fn tables(&self) -> Vec<String> {
        self.all(
            "select name from sqlite_master where type='table' order by name",
            &[],
        )
        .into_iter()
        .filter_map(|r| r["name"].as_str().map(String::from))
        .filter(|n| n != "tokens" && !n.starts_with("memory_fts") && !n.starts_with("sqlite_"))
        .collect()
    }
}

pub fn scope_applies(
    scope: &str,
    nodes: &[String],
    site: &str,
    app: &str,
    folder: &str,
    project: &str,
) -> bool {
    let Some((kind, val)) = scope.split_once(':') else {
        return scope.is_empty();
    };
    let val = val.trim();
    match kind {
        "project" => !project.is_empty() && project.eq_ignore_ascii_case(val),
        "node" => nodes.iter().any(|n| n == val),
        "site" => {
            let (s, v) = (
                site.trim_start_matches("www."),
                val.trim_start_matches("www."),
            );
            !s.is_empty() && (s == v || s.ends_with(&format!(".{v}")) || s.starts_with(v))
        }
        "app" => !app.is_empty() && app.eq_ignore_ascii_case(val),
        "folder" => {
            let (f, v) = (
                folder.trim().trim_end_matches(&['/', '\\'][..]),
                val.trim_end_matches(&['/', '\\'][..]),
            );
            !f.is_empty()
                && !v.is_empty()
                && (f == v
                    || f.strip_prefix(v)
                        .is_some_and(|r| r.starts_with('/') || r.starts_with('\\')))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrates_and_drops_legacy_tables_and_hides_internals() {
        let path = std::env::temp_dir().join(format!("hive-legacy-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Connection::open(&path).unwrap().execute_batch("
            create table tasks(id integer primary key, title text, status text, updated integer);
            create table agents(id integer primary key, task_id integer, kind text, status text);
            create table messages(id integer primary key, at integer, from_agent integer, from_task integer, to_task integer, kind text, hops integer, text text);
            create table tokens(hash text primary key, node text, at integer);
            create table node_tokens(node text primary key, hash text unique);
            create table inbox(id integer primary key, agent_id integer, text text, at integer, seen integer default 0);
            create table session_events(agent integer, source text, offset integer, primary key(agent,source,offset));
            create table usage(thread text primary key, agent_id integer, total integer, input integer, output integer, cached integer);
            create table apple_links(external_id text primary key, kind text, task_id integer, project text, updated integer);
            create table info(key text primary key, value text, updated integer);
            create table contacts(id integer primary key, name text, relation text, email text, phone text, org text, notes text, updated integer);
            create table playbooks(id integer primary key, host text, title text, steps text, selectors text, uses integer, fails integer, verified_at integer, updated integer);
            insert into tasks(id, title, status, updated) values(1, 'T', 'open', 1);
            insert into agents(id, task_id, kind, status) values(2, 1, 'claude', 'idle');
            insert into tokens(hash, node, at) values('h1', 'mac:mbp', 1);
            insert into node_tokens(node, hash) values('mac-1', 'h1');
            insert into inbox(agent_id, text, at, seen) values(2, 'ping', 10, 0);
            insert into session_events(agent, source, offset) values(2, 'a.jsonl', 50), (2, 'a.jsonl', 120);
            insert into usage(thread, agent_id, total, input, output, cached) values('t0', 0, 90, 70, 20, 10), ('t2', 2, 55, 40, 15, 5);
            insert into apple_links(external_id, kind, task_id, project, updated) values('ek-9', 'reminder', 1, '', 1);
            insert into info(key, value, updated) values('city', 'Madison', 1);
            insert into contacts(name, relation, email, phone, org, notes, updated) values('Sam', 'peer', 's@x.edu', '', 'UW', 'lab', 1);
            insert into playbooks(host, title, steps, selectors, uses, fails, verified_at, updated) values('canvas.wisc.edu', 'Grades', 'Open grades', '.grade', 3, 0, 1, 1);
        ").unwrap();
        let db = Db::open(path.to_str().unwrap());
        let tables = db.tables();
        assert_eq!(
            tables,
            vec![
                "agents", "calls", "files", "log", "memory", "messages", "nodes", "projects",
                "requests", "rules", "sim", "tasks"
            ]
        );
        assert_eq!(
            db.get("select node_id from tokens where hash='h1'", &[])
                .unwrap()["node_id"],
            "mac-1"
        );
        assert_eq!(
            db.get(
                "select text, seen from messages where to_agent=2 and kind='inbox'",
                &[]
            )
            .unwrap()["text"],
            "ping"
        );
        assert_eq!(
            db.get("select cursors from agents where id=2", &[])
                .unwrap()["cursors"],
            "{\"a.jsonl\":120}"
        );
        assert_eq!(db.usage_for(0).unwrap()["total"], 90);
        assert_eq!(db.usage_for(2).unwrap()["total"], 55);
        assert_eq!(
            db.get("select external_ref from tasks where id=1", &[])
                .unwrap()["external_ref"],
            "reminder:ek-9"
        );
        assert_eq!(crate::memory::get_profile(&db, "city"), "city: Madison");
        assert_eq!(
            crate::memory::playbooks_for_host(&db, "canvas.wisc.edu").len(),
            1
        );
        assert!(crate::memory::search(&db, "Sam", "contact", 5).len() == 1);
        drop(db);
        std::fs::remove_file(&path).ok();
    }
}

pub mod memory {
    use crate::args;
    use crate::db::{now, Db};
    use hive_protocol::{short, str_val as s};
    use serde_json::{json, Value};

    pub const STALE_FAILS: i64 = 2;

    pub fn normalize_host(raw: &str) -> String {
        let t = raw.trim().to_ascii_lowercase();
        let h = t
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or(&t)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("");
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
                matches!(
                    ch,
                    '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"' | '\'' | '.'
                )
            });
            let cand = if c.contains("://") {
                normalize_host(c)
            } else if c.contains('.') && !c.contains('@') && !c.starts_with('/') {
                let h = normalize_host(c);
                let ps: Vec<&str> = h.split('.').collect();
                if ps.len() >= 2
                    && ps.last().is_some_and(|t| {
                        (2..=8).contains(&t.len()) && t.chars().all(|x| x.is_ascii_alphabetic())
                    })
                    && ps.iter().all(|p| {
                        !p.is_empty() && p.chars().all(|x| x.is_ascii_alphanumeric() || x == '-')
                    })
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
        const PRES: &[&str] = &[
            "sk-", "sk_live_", "sk_test_", "ghp_", "gho_", "ghu_", "ghs_", "xoxb-", "xoxp-",
            "AIza", "AKIA",
        ];
        if KEYS
            .iter()
            .any(|sk| k == *sk || k.ends_with(&format!("_{sk}")))
            || value.contains("PRIVATE KEY-----")
        {
            return true;
        }
        if value.split_whitespace().any(|tok| {
            let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
            PRES.iter()
                .any(|p| t.starts_with(p) && t.len() >= p.len() + 12)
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
        db.run(
            "delete from memory_fts where tier=? and ref_id=?",
            args!(tier, ref_id),
        );
        db.run(
            "insert into memory_fts(tier, ref_id, key_or_host, body) values(?,?,?,?)",
            args!(tier, ref_id, key_or_host, body),
        );
    }
    fn meta_obj(row: &Value) -> Value {
        serde_json::from_str(&s(&row["meta"])).unwrap_or_else(|_| json!({}))
    }
    fn contact_json(r: &Value) -> Value {
        let m = meta_obj(r);
        json!({ "id": r["id"], "name": r["key"], "relation": r["title"], "email": m["email"].as_str().unwrap_or(""), "phone": m["phone"].as_str().unwrap_or(""), "org": m["org"].as_str().unwrap_or(""), "notes": r["value"], "updated": r["updated"] })
    }
    fn playbook_json(r: &Value) -> Value {
        let m = meta_obj(r);
        json!({ "id": r["id"], "host": r["key"], "title": r["title"], "steps": r["value"], "selectors": m["selectors"].as_str().unwrap_or(""), "uses": r["uses"], "fails": r["fails"], "verified_at": r["verified_at"], "updated": r["updated"] })
    }
    fn fts_body(r: &Value) -> String {
        let m = meta_obj(r);
        match s(&r["tier"]).as_str() {
            "contact" => format!(
                "{} {} {} {} {}",
                s(&r["title"]),
                s(&m["email"]),
                s(&m["phone"]),
                s(&m["org"]),
                s(&r["value"])
            )
            .trim()
            .into(),
            "playbook" => format!(
                "{} {} {}",
                s(&r["title"]),
                s(&r["value"]),
                s(&m["selectors"])
            )
            .trim()
            .into(),
            _ => s(&r["value"]),
        }
    }

    pub fn sync_fts(db: &Db) {
        let n = |q| db.get(q, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if n("select count(*) as n from memory") == n("select count(*) as n from memory_fts") {
            return;
        }
        db.run("delete from memory_fts", &[]);
        for r in db.all("select * from memory", &[]) {
            let t = s(&r["tier"]);
            let rid = if t == "profile" {
                s(&r["key"])
            } else {
                r["id"].as_i64().unwrap_or(0).to_string()
            };
            index_row(db, &t, &rid, &s(&r["key"]), &fts_body(&r));
        }
    }

    pub fn save_profile(db: &Db, key: &str, value: &str) -> Result<String, String> {
        let (k, v) = (key.trim(), value.trim());
        if k.is_empty() || v.is_empty() {
            return Err("Give both key and value.".into());
        }
        if looks_like_secret(k, v) {
            return Err(
                "Refused to store a secret or card in plain memory; use Tier 0 (hive-cred).".into(),
            );
        }
        if let Some(id) = db
            .get(
                "select id from memory where tier='profile' and key=?",
                args!(k),
            )
            .and_then(|r| r["id"].as_i64())
        {
            db.run(
                "update memory set value=?, updated=? where id=?",
                args!(v, now(), id),
            );
        } else {
            db.run(
                "insert into memory(tier, key, value, updated) values('profile',?,?,?)",
                args!(k, v, now()),
            );
        }
        index_row(db, "profile", k, k, v);
        Ok("Saved.".into())
    }

    pub fn get_profile(db: &Db, key: &str) -> String {
        let rows = if key.trim().is_empty() {
            db.all(
                "select key, value from memory where tier='profile' order by key",
                &[],
            )
        } else {
            db.all(
                "select key, value from memory where tier='profile' and key=?",
                args!(key.trim()),
            )
        };
        rows.iter()
            .map(|r| format!("{}: {}", s(&r["key"]), s(&r["value"])))
            .collect::<Vec<_>>()
            .join("\n")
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
            db.get(
                "select id from memory where tier='contact' and lower(key)=lower(?)",
                args!(name),
            )
            .and_then(|r| r["id"].as_i64())
        });
        let id = if let Some(id) = existing {
            let cur = db
                .get(
                    "select * from memory where id=? and tier='contact'",
                    args!(id),
                )
                .map(|r| contact_json(&r))
                .unwrap_or(json!({}));
            let pick = |new: &str, old: &Value| {
                if new.is_empty() {
                    s(old)
                } else {
                    new.to_string()
                }
            };
            let meta = json!({ "email": pick(&email,&cur["email"]), "phone": pick(&phone,&cur["phone"]), "org": pick(&org,&cur["org"]) }).to_string();
            db.run(
                "update memory set key=?, title=?, value=?, meta=?, updated=? where id=?",
                args!(
                    name,
                    pick(&rel, &cur["relation"]),
                    pick(&notes, &cur["notes"]),
                    meta,
                    now(),
                    id
                ),
            );
            id
        } else {
            db.run("insert into memory(tier, key, title, value, meta, updated) values('contact',?,?,?,?,?)", args!(name, rel, notes, json!({"email":email,"phone":phone,"org":org}).to_string(), now()))
        };
        let raw = db
            .get("select * from memory where id=?", args!(id))
            .unwrap_or(json!({ "id": id }));
        index_row(
            db,
            "contact",
            &id.to_string(),
            &s(&raw["key"]),
            &fts_body(&raw),
        );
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
        if selectors.to_ascii_lowercase().contains("data-hive")
            || steps.to_ascii_lowercase().contains("data-hive")
        {
            return Err(
                "Store stable CSS/ARIA/URL patterns, never transient data-hive indices.".into(),
            );
        }
        if looks_like_secret("steps", &steps) || looks_like_secret("selectors", &selectors) {
            return Err("Refused to store a secret in a playbook.".into());
        }
        let (ts, meta) = (now(), json!({ "selectors": selectors }).to_string());
        let existing = a["id"].as_i64().filter(|i| *i > 0).or_else(|| {
            db.get(
                "select id from memory where tier='playbook' and key=? and lower(title)=lower(?)",
                args!(host, title),
            )
            .and_then(|r| r["id"].as_i64())
        });
        let id = if let Some(id) = existing {
            db.run("update memory set key=?, title=?, value=?, meta=?, fails=0, verified_at=?, updated=? where id=?", args!(host, title, steps, meta, ts, ts, id));
            id
        } else {
            db.run("insert into memory(tier, key, title, value, meta, uses, fails, verified_at, updated) values('playbook',?,?,?,?,0,0,?,?)", args!(host, title, steps, meta, ts, ts))
        };
        let raw = db
            .get("select * from memory where id=?", args!(id))
            .unwrap_or(json!({ "id": id }));
        index_row(
            db,
            "playbook",
            &id.to_string(),
            &s(&raw["key"]),
            &fts_body(&raw),
        );
        Ok(playbook_json(&raw))
    }

    pub fn report_playbook(db: &Db, id: i64, ok: bool) -> Result<String, String> {
        if id <= 0
            || db
                .get(
                    "select 1 from memory where id=? and tier='playbook'",
                    args!(id),
                )
                .is_none()
        {
            return Err(format!("No playbook #{id}."));
        }
        let ts = now();
        if ok {
            db.run(
                "update memory set uses=uses+1, fails=0, verified_at=?, updated=? where id=?",
                args!(ts, ts, id),
            );
            Ok(format!("Playbook #{id} verified."))
        } else {
            db.run(
                "update memory set fails=fails+1, updated=? where id=?",
                args!(ts, id),
            );
            let fails = db
                .get("select fails from memory where id=?", args!(id))
                .and_then(|r| r["fails"].as_i64())
                .unwrap_or(1);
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
        db.all("select * from memory where tier='playbook' and fails < ? order by uses desc, verified_at desc", args!(STALE_FAILS)).into_iter()
        .filter(|p| { let ph = s(&p["key"]); !ph.is_empty() && (h == ph || h.ends_with(&format!(".{ph}"))) }).take(3).map(|r| playbook_json(&r)).collect()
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
                out.push_str(&format!(
                    "\n  Selectors: {}",
                    short(&s(&p["selectors"]), 200)
                ));
            }
            out.push('\n');
        }
        short(out.trim_end(), 1000)
    }

    pub fn search(db: &Db, query: &str, tier: &str, limit: i64) -> Vec<Value> {
        let (limit, tier, fq) = (
            limit.clamp(1, 25),
            tier.trim().to_ascii_lowercase(),
            fts_query(query),
        );
        if fq.is_empty() {
            return vec![];
        }
        let hits = if tier.is_empty() {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? order by score limit ?", args!(fq, limit))
        } else {
            db.all("select tier, ref_id, key_or_host, body, bm25(memory_fts) as score from memory_fts where memory_fts match ? and tier=? order by score limit ?", args!(fq, tier, limit))
        };
        hits.into_iter()
            .map(|h| {
                let rid = s(&h["ref_id"]);
                match s(&h["tier"]).as_str() {
                    "profile" => {
                        json!({ "tier": "profile", "key": h["key_or_host"], "value": h["body"] })
                    }
                    "contact" => db
                        .get(
                            "select * from memory where id=? and tier='contact'",
                            args!(rid.parse::<i64>().unwrap_or(0)),
                        )
                        .map(|r| {
                            let mut c = contact_json(&r);
                            c["tier"] = json!("contact");
                            c
                        })
                        .unwrap_or(h),
                    "playbook" => db
                        .get(
                            "select * from memory where id=? and tier='playbook'",
                            args!(rid.parse::<i64>().unwrap_or(0)),
                        )
                        .map(|r| {
                            let mut p = playbook_json(&r);
                            p["tier"] = json!("playbook");
                            p["stale"] = json!(p["fails"].as_i64().unwrap_or(0) >= STALE_FAILS);
                            p
                        })
                        .unwrap_or(h),
                    _ => h,
                }
            })
            .collect()
    }

    pub fn exec(db: &Db, a: &Value) -> Result<Value, String> {
        match s(&a["action"]).trim().to_ascii_lowercase().as_str() {
            "" | "search" => {
                let (q, tier) = (s(&a["query"]), s(&a["tier"]));
                if q.trim().is_empty() {
                    get(
                        db,
                        &tier,
                        &s(&a["key"]),
                        &s(&a["host"]),
                        a["id"].as_i64().unwrap_or(0),
                    )
                } else {
                    Ok(
                        json!({ "results": search(db, &q, &tier, a["limit"].as_i64().unwrap_or(10)) }),
                    )
                }
            }
            "get" | "list" => get(
                db,
                &s(&a["tier"]),
                &s(&a["key"]),
                &s(&a["host"]),
                a["id"].as_i64().unwrap_or(0),
            ),
            "save_profile" => save_profile(db, &s(&a["key"]), &s(&a["value"]))
                .map(|m| json!({ "ok": true, "message": m })),
            "save_contact" => save_contact(db, a).map(|row| json!({ "ok": true, "contact": row })),
            "save_playbook" => {
                save_playbook(db, a).map(|row| json!({ "ok": true, "playbook": row }))
            }
            "report_playbook" => report_playbook(
                db,
                a["id"].as_i64().unwrap_or(0),
                a["ok"].as_bool().unwrap_or(true),
            )
            .map(|m| json!({ "ok": true, "message": m })),
            "delete" => match s(&a["tier"]).trim().to_ascii_lowercase().as_str() {
                "profile" => {
                    let k = s(&a["key"]).trim().to_string();
                    if k.is_empty() {
                        return Err("Give key.".into());
                    }
                    db.run(
                        "delete from memory where tier='profile' and key=?",
                        args!(k),
                    );
                    db.run(
                        "delete from memory_fts where tier='profile' and ref_id=?",
                        args!(k),
                    );
                    Ok(json!({ "ok": true, "deleted": k }))
                }
                "contact" => {
                    let id = a["id"].as_i64().filter(|i| *i > 0).or_else(|| db.get("select id from memory where tier='contact' and lower(key)=lower(?)", args!(s(&a["name"]).trim())).and_then(|r| r["id"].as_i64())).ok_or("Give contact id or name.")?;
                    db.run(
                        "delete from memory where id=? and tier='contact'",
                        args!(id),
                    );
                    db.run(
                        "delete from memory_fts where tier='contact' and ref_id=?",
                        args!(id.to_string()),
                    );
                    Ok(json!({ "ok": true, "deleted": id }))
                }
                "playbook" => {
                    let id = a["id"]
                        .as_i64()
                        .filter(|i| *i > 0)
                        .ok_or("Give playbook id.")?;
                    db.run(
                        "delete from memory where id=? and tier='playbook'",
                        args!(id),
                    );
                    db.run(
                        "delete from memory_fts where tier='playbook' and ref_id=?",
                        args!(id.to_string()),
                    );
                    Ok(json!({ "ok": true, "deleted": id }))
                }
                other => Err(format!("Unknown memory tier '{other}'.")),
            },
            other => Err(format!("Unknown memory action '{other}'.")),
        }
    }

    fn get(db: &Db, tier: &str, key: &str, host: &str, id: i64) -> Result<Value, String> {
        let (k, h) = (key.trim(), host.trim());
        match tier.trim().to_ascii_lowercase().as_str() {
            "profile" => Ok(
                json!({ "profile": if k.is_empty() { db.all("select key, value, updated from memory where tier='profile' order by key", &[]) } else { db.all("select key, value, updated from memory where tier='profile' and key=?", args!(k)) } }),
            ),
            "contact" => {
                let rows = if id > 0 {
                    db.all(
                        "select * from memory where id=? and tier='contact'",
                        args!(id),
                    )
                } else if !k.is_empty() {
                    db.all("select * from memory where tier='contact' and lower(key) like lower(?) order by key", args!(format!("%{k}%")))
                } else {
                    db.all(
                        "select * from memory where tier='contact' order by key limit 50",
                        &[],
                    )
                };
                Ok(json!({ "contacts": rows.iter().map(contact_json).collect::<Vec<_>>() }))
            }
            "playbook" => {
                if !h.is_empty() && id <= 0 {
                    return Ok(json!({ "playbooks": playbooks_for_host(db, h) }));
                }
                let rows = if id > 0 {
                    db.all(
                        "select * from memory where id=? and tier='playbook'",
                        args!(id),
                    )
                } else {
                    db.all("select * from memory where tier='playbook' order by fails asc, uses desc, updated desc limit 50", &[])
                };
                Ok(json!({ "playbooks": rows.iter().map(playbook_json).collect::<Vec<_>>() }))
            }
            "" => {
                if !k.is_empty() {
                    return Ok(
                        json!({ "profile": db.all("select key, value from memory where tier='profile' and key=?", args!(k)) }),
                    );
                }
                if !h.is_empty() {
                    return Ok(json!({ "playbooks": playbooks_for_host(db, h) }));
                }
                Ok(
                    json!({ "profile": db.all("select key, value from memory where tier='profile' order by key", &[]), "contacts": db.all("select * from memory where tier='contact' order by key limit 30", &[]).iter().map(contact_json).collect::<Vec<_>>(), "playbooks": db.all("select * from memory where tier='playbook' order by fails asc, uses desc limit 30", &[]).iter().map(playbook_json).collect::<Vec<_>>() }),
                )
            }
            other => Err(format!("Unknown memory tier '{other}'.")),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn blocks_secrets_and_payment_cards() {
            assert!(
                looks_like_secret("password", "anything")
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
            let c = save_contact(&db, &json!({"name":"Alex Chen","relation":"advisor","email":"alex@example.edu","org":"UW Madison"})).unwrap();
            assert_eq!(c["relation"], "advisor");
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
                hits.iter()
                    .any(|h| h["tier"] == "profile" && h["key"] == "home_address")
                    && hits
                        .iter()
                        .any(|h| h["tier"] == "contact" && h["name"] == "Alex Chen")
            );
            assert_eq!(search(&db, "assignments canvas", "playbook", 10).len(), 1);
            assert_eq!(
                playbooks_for_host(&db, "https://sub.canvas.wisc.edu/x").len(),
                1
            );
            report_playbook(&db, pid, false).unwrap();
            assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 1);
            report_playbook(&db, pid, false).unwrap();
            assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 0);
            report_playbook(&db, pid, true).unwrap();
            assert_eq!(playbooks_for_host(&db, "canvas.wisc.edu").len(), 1);
        }
    }
}

pub mod ops {
    use crate::args;
    use crate::db::{now, scope_applies};
    use crate::hive::{list, Hive};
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
            Self {
                role: Role::Owner,
                agent_id: 0,
                task_id: 0,
            }
        }
        pub fn orchestrator() -> Self {
            Self {
                role: Role::Orchestrator,
                agent_id: 0,
                task_id: 0,
            }
        }
        pub fn worker(agent_id: i64, task_id: i64) -> Self {
            Self {
                role: Role::Worker,
                agent_id,
                task_id,
            }
        }
        pub fn is_control_plane(self) -> bool {
            matches!(self.role, Role::Owner | Role::Orchestrator)
        }
    }

    pub fn list_projects(hive: &Hive) -> Vec<Value> {
        let mut rows = hive.db.all(
            "select * from projects order by updated desc, slug asc limit 50",
            &[],
        );
        let known: HashSet<String> = rows
            .iter()
            .map(|r| s(&r["slug"]).to_ascii_lowercase())
            .collect();
        for r in hive.db.all("select project, max(updated) as updated from tasks where trim(project)!='' group by project order by updated desc limit 30", &[]) {
        let slug = s(&r["project"]).trim().to_string();
        if !slug.is_empty() && !known.contains(&slug.to_ascii_lowercase()) {
            rows.push(json!({ "slug": slug, "title": slug, "summary": "", "default_nodes": "[]", "status": "active", "updated": r["updated"] }));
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
        let ex = hive
            .db
            .get("select * from projects where slug=?", args!(slug));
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
        let summary = if !summary.trim().is_empty() {
            short(summary.trim(), 500)
        } else {
            get("summary")
        };
        let nodes = default_nodes
            .filter(|v| v.is_array())
            .cloned()
            .unwrap_or_else(|| serde_json::from_str(&get("default_nodes")).unwrap_or(json!([])));
        let path = path
            .map(|p| p.trim().to_string())
            .unwrap_or_else(|| get("path"));
        let node = node
            .map(|n| n.trim().to_string())
            .unwrap_or_else(|| get("node"));
        hive.db.run("insert into projects(slug,title,summary,default_nodes,path,node,status,updated) values(?,?,?,?,?,?,'active',?) \
        on conflict(slug) do update set title=excluded.title,summary=excluded.summary,default_nodes=excluded.default_nodes,path=excluded.path,node=excluded.node,updated=excluded.updated",
        args!(slug, title, summary, nodes.to_string(), path, node, now()));
        hive.bump();
        Ok(hive
            .db
            .get("select * from projects where slug=?", args!(slug))
            .unwrap_or(json!({ "slug": slug })))
    }

    pub fn touch_project(hive: &Hive, slug: &str, nodes: &Value) {
        let slug = slug.trim();
        if slug.is_empty() {
            return;
        }
        if hive
            .db
            .get("select 1 from projects where slug=?", args!(slug))
            .is_none()
        {
            let ns = if nodes.is_array() {
                nodes.to_string()
            } else {
                "[]".into()
            };
            hive.db.run("insert or ignore into projects(slug,title,summary,default_nodes,status,updated) values(?,?,'',?,'active',?)", args!(slug, slug, ns, now()));
        } else {
            hive.db.run(
                "update projects set updated=? where slug=?",
                args!(now(), slug),
            );
        }
    }

    pub fn record_project_outcome(
        hive: &Hive,
        project: &str,
        task_id: i64,
        title: &str,
        outcome: &str,
    ) {
        let slug = project.trim();
        if slug.is_empty() {
            return;
        }
        let existing = hive
            .db
            .get("select summary from projects where slug=?", args!(slug))
            .map(|r| s(&r["summary"]))
            .unwrap_or_default();
        let mut parts: Vec<String> = existing
            .split(" | ")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect();
        parts.push(format!(
            "#{task_id} {}: {}",
            short(title.trim(), 60),
            short(outcome.trim(), 160)
        ));
        if parts.len() > 3 {
            parts = parts.split_off(parts.len() - 3);
        }
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,?,'[]','active',?) \
        on conflict(slug) do update set summary=excluded.summary,updated=excluded.updated", args!(slug, slug, short(&parts.join(" | "), 480), now()));
    }

    fn scope_rank(scope: &str) -> u8 {
        ["site:", "app:", "folder:", "project:", "node:"]
            .iter()
            .position(|p| scope.trim().starts_with(p))
            .unwrap_or(5) as u8
    }

    fn normalize_rule(text: &str) -> String {
        text.to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn is_duplicate_rule(a: &str, b: &str) -> bool {
        const STOP: &[&str] = &[
            "the", "a", "an", "to", "for", "of", "in", "on", "is", "are", "be", "and", "or",
            "with", "that", "this", "it",
        ];
        let (na, nb) = (normalize_rule(a), normalize_rule(b));
        if na.is_empty() || nb.is_empty() {
            return false;
        }
        if na == nb {
            return true;
        }
        let toks = |t: &str| -> HashSet<String> {
            t.split_whitespace()
                .filter(|w| w.len() > 1 && !STOP.contains(w))
                .map(String::from)
                .collect()
        };
        let (ta, tb) = (toks(&na), toks(&nb));
        ta.len() >= 4
            && tb.len() >= 4
            && (ta.intersection(&tb).count() as f64 / ta.union(&tb).count() as f64) >= 0.78
    }

    pub fn rules_for(
        hive: &Hive,
        nodes: &[String],
        site: &str,
        app: &str,
        folder: &str,
        project: &str,
    ) -> Vec<Value> {
        let mut rows: Vec<Value> = hive
            .db
            .all(
                "select id, text, scope, code from rules where active=1 order by id",
                &[],
            )
            .into_iter()
            .filter(|r| {
                scope_applies(
                    r["scope"].as_str().unwrap_or(""),
                    nodes,
                    site,
                    app,
                    folder,
                    project,
                )
            })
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
        groups
            .into_iter()
            .map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n")))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn validate_scope(scope: &str) -> Result<String, String> {
        let sc = scope.trim();
        if !(sc.is_empty()
            || ["project:", "node:", "site:", "app:", "folder:"]
                .iter()
                .any(|p| sc.starts_with(p)))
        {
            return Err("scope is project:<slug>, node:<kind>, site:<host>, app:<name>, folder:<path>, or empty for everywhere".into());
        }
        Ok(if let Some(f) = sc.strip_prefix("folder:") {
            format!("folder:{}", f.trim().trim_end_matches(&['/', '\\'][..]))
        } else {
            sc.into()
        })
    }

    pub fn add_rule(hive: &Hive, text: &str, quote: &str, scope: &str) -> Result<i64, String> {
        add_rule_replacing(hive, text, quote, scope, 0)
    }

    pub fn add_rule_replacing(
        hive: &Hive,
        text: &str,
        quote: &str,
        scope: &str,
        replaces: i64,
    ) -> Result<i64, String> {
        let (text, quote) = (text.trim(), quote.trim());
        if text.is_empty() || quote.is_empty() {
            return Err("give the rule and the owner's exact words".into());
        }
        let scope = validate_scope(scope)?;
        if replaces > 0 {
            hive.db
                .run("update rules set active=0 where id=?", args!(replaces));
        }
        for row in hive.db.all(
            "select id, text from rules where active=1 and lower(scope)=lower(?) order by id",
            args!(scope),
        ) {
            if is_duplicate_rule(&s(&row["text"]), text) {
                let id = row["id"].as_i64().unwrap_or(0);
                hive.db.run(
                    "update rules set text=?, quote=?, at=? where id=?",
                    args!(text, quote, now(), id),
                );
                hive.log(
                    0,
                    0,
                    0,
                    "hive",
                    &format!("Updated rule R{id} (deduped): {text}"),
                );
                hive.bump();
                return Ok(id);
            }
        }
        let rid = hive.db.run(
            "insert into rules(text, quote, scope, at) values(?,?,?,?)",
            args!(text, quote, scope, now()),
        );
        hive.log(
            0,
            0,
            0,
            "hive",
            &format!("New rule R{rid} [{scope}]: {text}"),
        );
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
        let next_text = text
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .unwrap_or_else(|| s(&ex["text"]));
        let next_scope = match scope {
            Some(sc) => validate_scope(sc)?,
            None => s(&ex["scope"]),
        };
        hive.db.run(
            "update rules set text=?, scope=?, at=? where id=?",
            args!(next_text, next_scope, now(), id),
        );
        hive.bump();
        Ok(hive
            .db
            .get("select * from rules where id=?", args!(id))
            .unwrap_or(ex))
    }

    pub fn delete_rule(hive: &Hive, actor: Actor, id: i64) -> Result<(), String> {
        if !actor.is_control_plane() {
            return Err("Only the owner or orchestrator can delete rules.".into());
        }
        hive.db
            .run("update rules set active=0 where id=?", args!(id));
        hive.bump();
        Ok(())
    }

    pub fn set_page_code(hive: &Hive, rule: i64, css: &str, js: &str) -> Result<String, String> {
        hive.db
            .get(
                "select id from rules where id=? and active=1 and scope like 'site:%'",
                args!(rule),
            )
            .ok_or("give the id of an active site rule (R12 is 12)")?;
        hive.db.run(
            "update rules set code=? where id=?",
            args!(json!({ "css": css, "js": js }).to_string(), rule),
        );
        hive.bump();
        Ok(
            "Saved: the owner's browsers apply it on that site's pages from their next load."
                .into(),
        )
    }

    pub fn info(hive: &Hive, key: &str, value: &str) -> Result<String, String> {
        let (k, v) = (key.trim(), value.trim());
        if !k.is_empty() && !v.is_empty() {
            let m = crate::memory::save_profile(&hive.db, k, v)?;
            hive.bump();
            return Ok(m);
        }
        Ok(crate::memory::get_profile(&hive.db, k))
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

    pub fn inspect(hive: &Hive, kind: &str, id: i64, name: &str) -> Result<Value, String> {
        match kind.trim() {
            "project" => {
                let slug = name.trim();
                if slug.is_empty() {
                    return Ok(json!({ "projects": list_projects(hive) }));
                }
                Ok(json!({
                    "project": hive.db.get("select * from projects where lower(slug)=lower(?)", args!(slug)).unwrap_or(json!({ "slug": slug })),
                    "tasks": hive.db.all("select id,request_id,title,status,nodes,level,agent_id,depends_on,outcome,why,need,updated from tasks where lower(project)=lower(?) order by id desc limit 12", args!(slug)),
                    "followups": hive.db.all("select l.id,l.task_id,l.at,l.text from log l join tasks t on t.id=l.task_id where lower(t.project)=lower(?) and l.who='owner' order by l.id desc limit 10", args!(slug)),
                    "rules": hive.db.all("select id,text,scope from rules where active=1 and lower(scope)=lower(?) order by id", args!(format!("project:{slug}"))),
                }))
            }
            "task" => {
                let task = hive
                    .db
                    .get("select * from tasks where id=?", args!(id))
                    .ok_or(format!("no task #{id}"))?;
                let worker = task["agent_id"].as_i64().and_then(|aid| hive.db.get("select id,role,kind,name,status,model,effort,task_id from agents where id=?", args!(aid)));
                let log = hive.db.all("select id,at,who,text from log where task_id=? and who not in ('session input','session configuration','model input') order by id desc limit 15", args!(id));
                let messages = hive.db.all("select id,at,from_task,to_task,kind,hops,text from messages where from_task=? or to_task=? order by id desc limit 10", args!(id, id));
                Ok(
                    json!({ "task": task, "worker": worker, "recent_log": log, "messages": messages }),
                )
            }
            "request" => Ok(json!({
                "request": hive.db.get("select * from requests where id=?", args!(id)).ok_or(format!("no request #{id}"))?,
                "tasks": hive.db.all("select id,title,project,status,nodes,outcome,why,need from tasks where request_id=? order by id", args!(id)),
                "followups": hive.db.all("select id,task_id,at,text from log where (request_id=? or task_id in (select id from tasks where request_id=?)) and who='owner' order by id desc limit 15", args!(id, id)),
            })),
            "rules" => Ok(
                json!({ "rules": if name.trim().is_empty() { hive.db.all("select id,text,scope,quote from rules where active=1 order by id", &[]) }
            else { hive.db.all("select id,text,scope,quote from rules where active=1 and lower(scope) like lower(?) order by id", args!(format!("{}%", name.trim()))) } }),
            ),
            "worker" if id <= 0 => Ok(json!({
                "workers": hive.db.all("select a.id,a.role,a.kind,a.name,a.status,a.task_id,a.model,t.title,t.project from agents a left join tasks t on t.id=a.task_id where a.status in ('working','idle') order by a.id desc limit 20", &[]),
                "locks": hive.locks(),
            })),
            "worker" => Ok(json!({
                "worker": hive.db.get("select id,role,kind,name,status,task_id,model,effort,updated from agents where id=?", args!(id)).ok_or(format!("no worker #{id}"))?,
                "tasks": hive.db.all("select id,title,project,status,updated from tasks where agent_id=? order by id desc limit 5", args!(id)),
            })),
            other => Err(format!(
                "unknown inspect kind '{other}' (use project, task, request, rules, or worker)"
            )),
        }
    }

    pub fn grant_nodes(
        hive: &Hive,
        actor: Actor,
        task_id: i64,
        extra: &[String],
    ) -> Result<Vec<String>, String> {
        if !actor.is_control_plane() {
            return Err(
                "Only the owner or orchestrator can grant additional nodes to a task.".into(),
            );
        }
        let task = hive
            .db
            .get("select nodes from tasks where id=?", args!(task_id))
            .ok_or(format!("no task #{task_id}"))?;
        let (mut nodes, allowed) = (list(&task["nodes"]), hive.kinds());
        for n in extra {
            let n = n.trim();
            if !n.is_empty() && allowed.iter().any(|k| k == n) && !nodes.iter().any(|k| k == n) {
                nodes.push(n.into());
            }
        }
        hive.db.run(
            "update tasks set nodes=?, updated=? where id=?",
            args!(json!(nodes).to_string(), now(), task_id),
        );
        hive.log(
            0,
            task_id,
            0,
            "hive",
            &format!("Granted nodes {:?} to task #{task_id}", nodes),
        );
        hive.bump();
        Ok(nodes)
    }

    pub fn handoff(
        hive: &Arc<Hive>,
        actor: Actor,
        to_task: i64,
        kind: &str,
        text: &str,
    ) -> Result<String, String> {
        let text = text.trim();
        if to_task <= 0 || text.is_empty() {
            return Err("Give the target task id and handoff text.".into());
        }
        if to_task == actor.task_id {
            return Err("Cannot hand off to your own task.".into());
        }
        let kind =
            match kind.trim() {
                "" | "fact" => "fact",
                "artifact" => "artifact",
                "lock_release" => "lock_release",
                "question" => "question",
                o => return Err(format!(
                    "invalid handoff kind '{o}' (use artifact, fact, lock_release, or question)"
                )),
            };
        let target = hive
            .db
            .get(
                "select id, project, request_id, status, agent_id from tasks where id=?",
                args!(to_task),
            )
            .ok_or(format!("there's no task #{to_task}"))?;
        if !matches!(
            s(&target["status"]).as_str(),
            "open" | "queued" | "working" | "needs" | "idle"
        ) {
            return Err(format!(
                "task #{to_task} is {}, not active",
                s(&target["status"])
            ));
        }
        if actor.role == Role::Worker && actor.task_id > 0 {
            let src = hive
                .db
                .get(
                    "select project, request_id from tasks where id=?",
                    args!(actor.task_id),
                )
                .unwrap_or(json!({}));
            let (sp, tp) = (
                s(&src["project"]).trim().to_string(),
                s(&target["project"]).trim().to_string(),
            );
            let (sr, tr) = (
                src["request_id"].as_i64().unwrap_or(0),
                target["request_id"].as_i64().unwrap_or(0),
            );
            if !sp.is_empty()
                && !tp.is_empty()
                && !sp.eq_ignore_ascii_case(&tp)
                && !(sr > 0 && sr == tr)
            {
                return Err(format!("Handoffs stay within the same project or request (yours is '{sp}', task #{to_task} is '{tp}'). Use request_help so the orchestrator can coordinate across projects."));
            }
            let reset = hive.db.get("select coalesce(max(at),0) as at from log where task_id in (?,?) and (who='owner' or (who='hive' and text not like 'New task #%'))",
            args!(actor.task_id, to_task)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let hops = hive.db.get("select count(*) as n from messages where at>? and ((from_task=? and to_task=?) or (from_task=? and to_task=?))",
            args!(reset, actor.task_id, to_task, to_task, actor.task_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
            if hops >= MAX_HANDOFF_HOPS {
                return Err(format!("Handoff hop limit ({MAX_HANDOFF_HOPS}) reached between task #{} and #{to_task}. Use request_help.", actor.task_id));
            }
            let hop = hops + 1;
            hive.db.run("insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,?,?,?,?)", args!(now(), actor.agent_id, actor.task_id, to_task, kind, hop, text));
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
                return Ok(format!(
                    "Queued {kind} handoff (hop {hop}/{MAX_HANDOFF_HOPS}) for task #{to_task}."
                ));
            }
            hive.message_task(to_task, 0, &format!("[handoff:{kind} from worker on task #{} (hop {hop}/{MAX_HANDOFF_HOPS})]: {text}", actor.task_id), &format!("worker #{}", actor.task_id))?;
            return Ok(format!("Delivered {kind} handoff (hop {hop}/{MAX_HANDOFF_HOPS}) to worker on task #{to_task}."));
        }
        hive.message_task(to_task, 0, text, "orchestrator")?;
        Ok(format!("Delivered to worker on task #{to_task}."))
    }

    pub fn request_help(
        hive: &Hive,
        actor: Actor,
        kind: &str,
        text: &str,
        node: &str,
    ) -> Result<String, String> {
        let (text, node) = (text.trim(), node.trim());
        if text.is_empty() {
            return Err("Explain what you need from the orchestrator.".into());
        }
        let kind = match kind.trim() {
            "" | "orchestrator" => "orchestrator",
            "capability" => "capability",
            "propose_task" => "propose_task",
            o => {
                return Err(format!(
                    "invalid help kind '{o}' (use orchestrator, capability, or propose_task)"
                ))
            }
        };
        if kind == "capability" && node.is_empty() {
            return Err("Name the needed node kind when kind='capability'.".into());
        }
        if actor.task_id > 0 {
            let reset = hive.db.get("select coalesce(max(at),0) as at from log where task_id=? and (who='owner' or (who='hive' and text not like 'New task #%'))", args!(actor.task_id))
            .and_then(|r| r["at"].as_i64()).unwrap_or(0);
            let count = hive
                .db
                .get(
                    "select count(*) as n from messages where from_task=? and to_task=0 and at>?",
                    args!(actor.task_id, reset),
                )
                .and_then(|r| r["n"].as_i64())
                .unwrap_or(0);
            if count >= MAX_HELP_PER_TASK {
                return Err(format!("Orchestrator help limit ({MAX_HELP_PER_TASK}) reached for task #{}. Finish or end with done=false.", actor.task_id));
            }
        }
        hive.db.run("insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,0,?,1,?)", args!(now(), actor.agent_id, actor.task_id, format!("help:{kind}"), text));
        let prompt = match kind {
            "capability" => format!(
                "Worker on task #{} requests extra node capability '{node}': {text}",
                actor.task_id
            ),
            "propose_task" => format!(
                "Worker on task #{} proposes a separate follow-up task: {text}",
                actor.task_id
            ),
            _ => format!(
                "Worker on task #{} asks the orchestrator: {text}",
                actor.task_id
            ),
        };
        let rid = hive.db.run(
            "insert into requests(at,node,agent,text,context) values(?,?,?,?,?)",
            args!(
                now(),
                format!("worker:#{}", actor.task_id),
                "",
                prompt,
                json!({ "from_task": actor.task_id, "help_kind": kind, "requested_node": node })
            ),
        );
        hive.log(
            0,
            actor.task_id,
            rid,
            "worker",
            &format!("Escalated ({kind}): {}", short(text, 400)),
        );
        hive.bump();
        Ok(format!("Escalated to the orchestrator (request #{rid}). Continue other independent work or wait for its steer."))
    }

    pub fn reinstall(hive: &Hive, actor: Actor) -> Result<crate::vm::Reinstall, String> {
        let repo = hive.repo.as_ref().ok_or("Hive isn't on a VM here")?;
        if actor.role == Role::Worker && actor.agent_id > 0 {
            hive.take_lock("repo:hive", actor.agent_id)?;
        }
        crate::vm::reinstall(repo)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::db::Db;
        use crate::hive::Engine;

        #[test]
        fn dedups_replaces_rescopes_and_organizes_rules() {
            let state = std::env::temp_dir().join(format!("hive-ops-rules-{}", std::process::id()));
            let hive = Hive::new(
                Db::open(":memory:"),
                state,
                None,
                Engine::Codex {
                    cmd: "true".into(),
                    env: vec![],
                },
                "t".into(),
                String::new(),
            );
            let r1 = add_rule(
                &hive,
                "Keep Hive harness lean and clean",
                "keep it lean",
                "folder:/repo/hive/",
            )
            .unwrap();
            let r1_dup = add_rule(
                &hive,
                "Keep Hive harness lean and clean!",
                "keep it lean",
                "folder:/repo/hive",
            )
            .unwrap();
            assert_eq!(r1, r1_dup);

            let r2 = add_rule(
                &hive,
                "Always answer questions right away",
                "answer right away",
                "",
            )
            .unwrap();
            let r3 = add_rule_replacing(
                &hive,
                "Always answer the owner's questions first",
                "answer first",
                "",
                r2,
            )
            .unwrap();
            assert_ne!(r2, r3);
            assert!(
                hive.db
                    .get("select active from rules where id=?", args!(r2))
                    .unwrap()["active"]
                    == 0
            );

            let updated =
                update_rule(&hive, Actor::owner(), r1, None, Some("project:hive")).unwrap();
            assert_eq!(updated["scope"], "project:hive");

            let matched = rules_for(&hive, &[], "", "", "", "hive");
            let text = format_rules_organized(&matched);
            let proj_pos = text.find("[project:hive]").unwrap();
            let glob_pos = text.find("[global]").unwrap();
            assert!(
                proj_pos < glob_pos,
                "specific scope rules must appear before global rules:\n{text}"
            );
        }
    }
}
