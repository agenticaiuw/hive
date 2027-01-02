//! Hive's one database: requests, projects, tasks, agents, messages, rules, generalized structured objects, FTS5 memory, nodes, calls, files, log.
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[macro_export]
macro_rules! args { ($($x:expr),* $(,)?) => { &[$(serde_json::json!($x)),*][..] }; }

pub mod config;
pub mod embeddings;
mod embeddings_store;
mod maintenance;
pub mod memory;
pub mod objects;
pub mod ops;
pub(crate) mod outcome_diff;
mod queries;
pub mod rules_ops;
pub mod schema;
pub mod view_guard;

pub use hive_protocol::{canonical_folder, folder_matches, infer_project as infer_project_from_folder};
pub use maintenance::{consolidate_rules, project_paths, scope_applies};
pub use schema::SCHEMA;
#[cfg(test)]
pub(crate) use schema::POST_ALTER_MIGRATIONS;

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Db {
    pub(super) write: Mutex<Connection>,
    pub(super) readers: Vec<Mutex<Connection>>,
    pub(super) rr: AtomicU64,
    pub(super) tokens_rev: AtomicU64,
    state_ver: AtomicU64,
    changed: (Mutex<u64>, Condvar),
    pub(super) slow_sql: Mutex<VecDeque<(i64, u64, String)>>,
    pub(crate) hive_rules_cache: Mutex<HashMap<PathBuf, (u128, Vec<Value>)>>,
    pub(crate) embeddings: embeddings::EmbeddingState,
}

impl Db {
    pub fn open(path: &str) -> Db {
        if let Some(p) = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p).ok();
        }
        let c = Connection::open(path).expect("open database");
        let needs_fts_mig = schema::run_open_migrations(&c);
        let mut readers = Vec::new();
        if path != ":memory:" && !path.is_empty() {
            let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
            for _ in 0..12 {
                if let Ok(rc) = Connection::open_with_flags(path, flags) {
                    rc.execute_batch("pragma busy_timeout=10000; pragma query_only=on; pragma temp_store=memory; pragma cache_size=-16384; pragma mmap_size=268435456;").ok();
                    readers.push(Mutex::new(rc));
                }
            }
        }
        let db = Db {
            write: Mutex::new(c),
            readers,
            rr: AtomicU64::new(0),
            tokens_rev: AtomicU64::new(0),
            state_ver: AtomicU64::new(0),
            changed: (Mutex::new(0), Condvar::new()),
            slow_sql: Mutex::new(VecDeque::with_capacity(64)),
            hive_rules_cache: Mutex::new(HashMap::new()),
            embeddings: embeddings::EmbeddingState::new(path),
        };
        crate::memory::sync_fts(&db);
        if needs_fts_mig {
            for r in db.all("select id, kind, scope, title, data_json from objects where status not in ('deleted','archived')", &[]) {
                db.run("insert into objects_fts(kind, ref_id, scope, title, body) values(?,?,?,?,?)", args!(r["kind"].clone(), r["id"].to_string(), r["scope"].clone(), r["title"].clone(), r["data_json"].clone()));
            }
        }
        let _ = crate::memory::backfill_origins(&db);
        let _ = Self::backfill_historical_prompt_provenance(&db);
        db
    }

    pub fn state_ver(&self) -> u64 {
        self.state_ver.load(Ordering::Acquire)
    }

    pub fn change_seq(&self) -> u64 {
        *self.changed.0.lock().unwrap()
    }

    pub fn bump(&self) {
        self.state_ver.fetch_add(1, Ordering::Release);
        *self.changed.0.lock().unwrap() += 1;
        self.changed.1.notify_all();
    }

    pub fn bump_quiet(&self) {
        *self.changed.0.lock().unwrap() += 1;
        self.changed.1.notify_all();
    }

    pub fn tokens_rev(&self) -> u64 {
        self.tokens_rev.load(Ordering::Acquire)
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
            let _ = self.changed.1.wait_timeout(g, left.min(Duration::from_secs(5))).unwrap();
        }
    }

    pub fn log_row(&self, agent: i64, task: i64, request: i64, who: &str, text: &str) {
        let body = hive_protocol::short(text, 20000);
        self.run(
            "insert into log(at, agent_id, task_id, request_id, who, text) values(?,?,?,?,?,?)",
            args!(now(), agent, task, request, who, body),
        );
        self.bump();
    }

    /// Idempotently normalize legacy 10-digit Unix-second timestamps to milliseconds and
    /// backfill canonical `requests.project` from context (`project`/`folder`), linked tasks,
    /// and linked agents so historical project timelines resolve without full-table scans.
    pub fn backfill_historical_prompt_provenance(db: &Db) -> Value {
        let mut ts_fixed = 0usize;
        {
            let c = db.write.lock().unwrap();
            for sql in [
                "update requests set at=at*1000 where at>1000000000 and at<100000000000",
                "update tasks set at=at*1000 where at>1000000000 and at<100000000000",
                "update log set at=at*1000 where at>1000000000 and at<100000000000",
                "update messages set at=at*1000 where at>1000000000 and at<100000000000",
            ] {
                ts_fixed += c.execute(sql, []).unwrap_or(0);
            }
        }
        let candidates = db.all(
            "select r.id, coalesce(r.agent,'') as agent, coalesce(r.context,'') as context,
                    coalesce((select t.project from tasks t where t.request_id=r.id and trim(coalesce(t.project,''))!='' order by case when t.status!='dropped' then 0 else 1 end, t.id asc limit 1),'') as task_proj
             from requests r
             where trim(coalesce(r.project,''))=''
               and (instr(coalesce(r.context,''),'project')>0
                    or instr(coalesce(r.context,''),'folder')>0
                    or trim(coalesce(r.agent,''))!=''
                    or exists(select 1 from tasks t where t.request_id=r.id and trim(coalesce(t.project,''))!=''))",
            &[],
        );
        if candidates.is_empty() {
            return json!({"ts_fixed": ts_fixed, "requests_backfilled": 0});
        }
        let projects = db.all("select slug, coalesce(title,'') as title, coalesce(path,'') as path from projects", &[]);
        let fold = |raw: &str| -> String { raw.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() };
        let mut slug_by_key: HashMap<String, String> = HashMap::new();
        let mut path_pairs: Vec<(String, String)> = Vec::new();
        for p in &projects {
            let slug = p["slug"].as_str().unwrap_or("").trim().to_string();
            if slug.is_empty() { continue; }
            for k in [slug.as_str(), p["title"].as_str().unwrap_or("")] {
                let t = k.trim();
                if !t.is_empty() {
                    slug_by_key.entry(t.to_ascii_lowercase()).or_insert_with(|| slug.clone());
                    let fk = fold(t);
                    if fk.len() >= 3 { slug_by_key.entry(fk).or_insert_with(|| slug.clone()); }
                }
            }
            let path = p["path"].as_str().unwrap_or("").trim().trim_end_matches('/').to_ascii_lowercase();
            if !path.is_empty() {
                path_pairs.push((path.clone(), slug.clone()));
                if let Some(leaf) = path.rsplit('/').next().filter(|x| !x.is_empty()) {
                    slug_by_key.entry(leaf.to_string()).or_insert_with(|| slug.clone());
                    let fk = fold(leaf);
                    if fk.len() >= 3 { slug_by_key.entry(fk).or_insert_with(|| slug.clone()); }
                }
            }
        }
        path_pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        let resolve = |raw: &str| -> String {
            let t = raw.trim().trim_end_matches('/');
            if t.is_empty() { return String::new(); }
            let low = t.to_ascii_lowercase();
            if let Some(s) = slug_by_key.get(&low) { return s.clone(); }
            let fk = fold(t);
            if fk.len() >= 3 { if let Some(s) = slug_by_key.get(&fk) { return s.clone(); } }
            for (pp, slug) in &path_pairs {
                if low == *pp || low.starts_with(&format!("{pp}/")) { return slug.clone(); }
            }
            if low.contains('/') {
                if let Some(leaf) = low.rsplit('/').next().filter(|x| !x.is_empty()) {
                    if let Some(s) = slug_by_key.get(leaf) { return s.clone(); }
                    let lfk = fold(leaf);
                    if lfk.len() >= 3 { if let Some(s) = slug_by_key.get(&lfk) { return s.clone(); } }
                }
            }
            if !t.contains('/') && !low.eq("general") { t.to_string() } else { String::new() }
        };
        let mut agent_proj: HashMap<String, String> = HashMap::new();
        for r in db.all("select a.name, t.project from agents a join tasks t on t.agent_id=a.id where trim(coalesce(a.name,''))!='' and trim(coalesce(t.project,''))!='' order by t.id desc", &[]) {
            let an = r["name"].as_str().unwrap_or("").trim();
            if !an.is_empty() && !agent_proj.contains_key(an) {
                let rp = resolve(r["project"].as_str().unwrap_or(""));
                if !rp.is_empty() { agent_proj.insert(an.to_string(), rp); }
            }
        }
        let mut updates: Vec<(i64, String)> = Vec::new();
        for r in &candidates {
            let rid = r["id"].as_i64().unwrap_or(0);
            if rid <= 0 { continue; }
            let ctx: Value = serde_json::from_str(r["context"].as_str().unwrap_or("")).unwrap_or(json!({}));
            let mut proj = resolve(ctx["project"].as_str().unwrap_or(""));
            if proj.is_empty() { proj = resolve(ctx["folder"].as_str().unwrap_or("")); }
            if proj.is_empty() { proj = resolve(r["task_proj"].as_str().unwrap_or("")); }
            if proj.is_empty() {
                let ag = r["agent"].as_str().unwrap_or("").trim();
                if let Some(p) = agent_proj.get(ag) { proj = p.clone(); }
            }
            if !proj.is_empty() { updates.push((rid, proj)); }
        }
        let count = updates.len();
        if !updates.is_empty() {
            let c = db.write.lock().unwrap();
            let _ = c.execute_batch("begin immediate");
            if let Ok(mut stmt) = c.prepare("update requests set project=?1 where id=?2 and trim(coalesce(project,''))=''") {
                for (rid, proj) in &updates {
                    let _ = stmt.execute(rusqlite::params![proj, rid]);
                }
            }
            let _ = c.execute_batch("commit");
        }
        json!({"ts_fixed": ts_fixed, "requests_backfilled": count})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prune_ephemeral_drops_old_calls_and_raw_dumps_while_preserving_active_and_semantic_history() {
        let (db, ts, big, big_args, big_log) = (Db::open(":memory:"), now(), "x".repeat(20_000), "a".repeat(70_000), "l".repeat(3_000));
        let (h7, h2, m20, m10, m1, d3, d1, d30) = (ts - 7 * 3_600_000, ts - 2 * 3_600_000, ts - 20 * 60_000, ts - 600_000, ts - 60_000, ts - 3 * 86_400_000, ts - 86_400_000, ts - 30 * 86_400_000);
        let c_done = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done','ok',1,?)", args!(h7));
        let c_err = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','error','e',1,?)", args!(h7));
        let c_q = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t',?,'queued','',1,?)", args!(big_args.clone(), d3));
        let c_sent_old = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t',?,'sent','',1,?)", args!(big_args.clone(), m10));
        let c_sent_fresh = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t',?,'sent','',1,?)", args!(big_args.clone(), m1));
        let c_done_args = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t',?,'done','ok',1,?)", args!(big_args, m1));
        let c_big = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done',?,1,?)", args!(big.clone(), m20));
        let c_fresh = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done',?,1,?)", args!(big, m10));
        let c_recent = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done','ok',1,?)", args!(h2));
        for (who, at, txt) in [
            ("tool-item", d3, "msg"), ("orchestrator input", d3, "msg"),
            ("tool-item", d1, "msg"), ("tool-item", h7, big_log.as_str()), ("command", h7, big_log.as_str()),
            ("owner", d30, big_log.as_str()), ("agent", d30, "msg"), ("done", d30, "msg"),
            ("needs you", d30, "msg"), ("handoff", d30, "msg"), ("progress", d30, "msg"),
        ] {
            db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,1,?,?)", args!(at, who, txt));
        }
        assert_eq!(db.prune_ephemeral(), (2, 2));
        assert!(db.get("select 1 from calls where id in (?,?)", args!(c_done, c_err)).is_none());
        assert!(db.get("select 1 from calls where id=?", args!(c_q)).is_some() && db.get("select 1 from calls where id=?", args!(c_recent)).is_some());
        assert_eq!(db.get("select args from calls where id=?", args!(c_done_args)).unwrap()["args"].as_str(), Some("{}"));
        assert_eq!(db.get("select args from calls where id=?", args!(c_sent_old)).unwrap()["args"].as_str(), Some("{}"));
        assert_eq!(db.get("select length(args) as n from calls where id=?", args!(c_sent_fresh)).unwrap()["n"].as_i64(), Some(70_000));
        assert_eq!(db.get("select length(args) as n from calls where id=?", args!(c_q)).unwrap()["n"].as_i64(), Some(70_000));
        assert!(db.get("select length(result) as n from calls where id=?", args!(c_big)).unwrap()["n"].as_i64().unwrap() < 2048);
        assert_eq!(db.get("select length(result) as n from calls where id=?", args!(c_fresh)).unwrap()["n"].as_i64(), Some(20_000));
        let kept: Vec<(String, i64)> = db.all("select who, length(text) as n from log order by id", &[]).into_iter().map(|r| (r["who"].as_str().unwrap().into(), r["n"].as_i64().unwrap())).collect();
        assert_eq!(kept.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>(), vec!["tool-item", "tool-item", "command", "owner", "agent", "done", "needs you", "handoff", "progress"]);
        assert!(kept[1].1 < 2048 && kept[2].1 < 2048 && kept[3].1 == 3_000);
        assert!(db.get("select 1 from sqlite_master where type='index' and name='calls_at'", &[]).is_some());
        for _ in 0..620 { db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,1,'tool-item','old')", args!(d3)); }
        for _ in 0..310 { db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done','ok',1,?)", args!(d3)); }
        assert_eq!(db.prune_ephemeral(), (310, 620));
    }

    #[test]
    fn schema_indexes_never_reference_post_alter_columns() {
        let parse_alter = |sql: &str| -> Option<(String, String)> {
            let parts: Vec<String> = sql.split_whitespace().map(|w| w.to_ascii_lowercase()).collect();
            if parts.len() >= 6 && parts[0] == "alter" && parts[1] == "table" && parts[3] == "add" && parts[4] == "column" {
                Some((parts[2].clone(), parts[5].clone()))
            } else { None }
        };
        let parse_index = |stmt: &str| -> Option<(String, Vec<String>)> {
            let low = stmt.trim().to_ascii_lowercase();
            if !low.starts_with("create index ") && !low.starts_with("create unique index ") { return None; }
            let on_rest = low.split_once(" on ")?.1.trim();
            let (tbl, rest) = on_rest.split_once('(')?;
            let (cols_part, after_paren) = rest.split_once(')')?;
            let mut cols: Vec<String> = cols_part.split(',').filter_map(|c| c.split_whitespace().next().map(|s| s.to_string())).collect();
            if let Some((_, where_clause)) = after_paren.split_once("where ") {
                for tok in where_clause.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
                    if !tok.is_empty() && !matches!(tok, "and" | "or" | "not" | "is" | "null" | "in") {
                        cols.push(tok.to_string());
                    }
                }
            }
            Some((tbl.trim().to_string(), cols))
        };
        let mut alter_pos: HashMap<(String, String), usize> = HashMap::new();
        for (i, sql) in POST_ALTER_MIGRATIONS.iter().enumerate() {
            if let Some((t, c)) = parse_alter(sql) { alter_pos.insert((t, c), i); }
        }
        assert!(alter_pos.contains_key(&("requests".into(), "project".into())));
        for stmt in SCHEMA.split(';') {
            if let Some((tbl, cols)) = parse_index(stmt) {
                for col in cols {
                    assert!(!alter_pos.contains_key(&(tbl.clone(), col.clone())), "SCHEMA index references post-ALTER column {tbl}.{col}; move it to POST_ALTER_MIGRATIONS after alter table: {stmt}");
                }
            }
        }
        for (i, sql) in POST_ALTER_MIGRATIONS.iter().enumerate() {
            if let Some((tbl, cols)) = parse_index(sql) {
                for col in cols {
                    if let Some(&pos) = alter_pos.get(&(tbl.clone(), col.clone())) {
                        assert!(i > pos, "post-ALTER index `{sql}` at {i} must appear strictly after alter table {tbl}.{col} at {pos}");
                    }
                }
            }
        }
    }

    #[test]
    fn legacy_db_missing_requests_project_and_thread_root_migrates_cleanly() {
        let dir = std::env::temp_dir().join(format!("hive-db-legacy-mig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("legacy.db");
        {
            let raw = Connection::open(&db_path).unwrap();
            raw.execute_batch(
                "create table requests(id integer primary key, at integer, node text, agent text, text text, context text, status text default 'new', reply text);
                 create table tasks(id integer primary key, request_id integer, project text default '', title text, quote text, nodes text default '[]', level text default 'normal', status text default 'open', agent_id integer, outcome text, why text, need text, at integer, updated integer, every integer default 0, depends_on integer default 0, continue_agent integer default 0);
                 create table projects(slug text primary key, title text default '', summary text default '', default_nodes text default '[]', status text default 'active', updated integer default 0);
                 create table rules(id integer primary key, text text, quote text, scope text default '', code text, at integer, active integer default 1);
                 insert into projects(slug,title,updated) values('alpha-app','AlphaApp',1798000000000);
                 insert into requests(id,at,node,agent,text,context,status,reply) values(40,1795286527,'mac','','Legacy owner prompt','{\"project\":\"AlphaApp\"}','planned','');
                 insert into tasks(id,request_id,project,title,quote,status,at,updated) values(10,40,'alpha-app','Legacy task','Legacy owner prompt','done',1795286527,1795286600);
                 create table immune_meta_classes(id integer primary key, slug text);
                 create table bug_class_links(bug_class_id integer primary key, meta_class_id integer);
                 create table immune_guards(id integer primary key, pattern text);
                 create table immune_events(id integer primary key, guard_id integer);
                 create index immune_guards_active_scope on immune_guards(id);
                 create table semantic_embeddings(entity_kind text not null, entity_id text not null, project text not null default '', content_hash text not null, model_id text not null, dims integer not null, scale real not null, vec_blob blob not null, updated_at integer not null default 0, primary key(entity_kind, entity_id));
                 insert into semantic_embeddings values('bug_class','meta:1','','h','m',4,1.0,x'00',1),('bug_class','obj:2','','h','m',4,1.0,x'00',1);",
            ).unwrap();
        }
        let db = Db::open(&db_path.to_string_lossy());
        let row = db.get("select at, project from requests where id=40", &[]).unwrap();
        assert_eq!(row["project"].as_str(), Some("alpha-app"));
        assert_eq!(row["at"].as_i64(), Some(1795286527000));
        for idx in ["requests_project_at", "tasks_agent_thread", "requests_agent_id", "requests_at_id", "log_agent_who_id", "messages_kind_to_task", "messages_kind_from_task", "semantic_embeddings_kind_proj", "semantic_embeddings_model_kind", "rules_status_scope"] {
            assert!(db.get("select 1 from sqlite_master where type='index' and name=?", args!(idx)).is_some(), "missing post-ALTER index {idx}");
        }
        assert!(db.get("select status, dry_run_json from rules limit 1", &[]).is_none() || db.get("select 1 from pragma_table_info('rules') where name='status'", &[]).is_some());
        assert!(db.get("select 1 from sqlite_master where type='table' and name='semantic_embeddings'", &[]).is_some(), "missing semantic_embeddings");
        for tbl in ["immune_meta_classes", "bug_class_links", "immune_guards", "immune_events"] {
            assert!(db.get("select 1 from sqlite_master where type='table' and name=?", args!(tbl)).is_none(), "legacy table {tbl} should be dropped");
        }
        assert!(db.get("select 1 from sqlite_master where type='index' and name='immune_guards_active_scope'", &[]).is_none());
        assert!(db.get("select 1 from semantic_embeddings where entity_id='meta:1'", &[]).is_none());
        assert!(db.get("select 1 from semantic_embeddings where entity_id='obj:2'", &[]).is_some());
        drop(db);
        let db2 = Db::open(&db_path.to_string_lossy());
        assert_eq!(db2.get("select project from requests where id=40", &[]).unwrap()["project"].as_str(), Some("alpha-app"));
        drop(db2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeline_and_triage_hot_queries_use_indexes_not_table_scans() {
        let db = Db::open(":memory:");
        for idx in ["requests_project_at", "requests_subagent_parent", "log_agent_at_who", "log_task_at_who", "log_req_at_who", "rules_status_scope"] {
            assert!(db.get("select 1 from sqlite_master where type='index' and name=?", args!(idx)).is_some(), "missing index {idx}");
        }
        let plan_of = |sql: &str| -> String {
            db.all(&format!("EXPLAIN QUERY PLAN {sql}"), &[]).into_iter().map(|r| r["detail"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join(" | ")
        };
        let p_empty_req = plan_of("select id from requests where (project is null or project='') and status!='dropped' and length(context)<=32768 and (instr(coalesce(context,''),'project')>0 or instr(coalesce(context,''),'folder')>0)");
        assert!(p_empty_req.contains("USING INDEX requests_project_at") && !p_empty_req.contains("SCAN requests"), "expected indexed empty-project requests query, got: {p_empty_req}");
        let p_child_sub = plan_of("select t.id from requests r join tasks t on t.request_id=r.id left join agents a on a.id=t.agent_id where length(r.context)<=32768 and (instr(r.context,'parent_task_id')>0 or instr(r.context,'monitor_task')>0) and coalesce(nullif(cast(json_extract(r.context,'$.parent_task_id') as integer),0), cast(json_extract(r.context,'$.monitor_task') as integer), 0) in (1,2,3) and t.status!='dropped' order by t.id desc limit 400");
        assert!(p_child_sub.contains("USING INDEX requests_subagent_parent") && p_child_sub.contains("USING INDEX tasks_request") && !p_child_sub.contains("SCAN t") && !p_child_sub.contains("SCAN r"), "expected indexed child_subs join, got: {p_child_sub}");
        let p_trace_aid = plan_of("select id from log where agent_id in (1,2) and who in ('thinking','subagent','tool','tool-item') and at>=1700000000000 order by id desc limit 1200");
        assert!(p_trace_aid.contains("USING COVERING INDEX log_agent_at_who") && !p_trace_aid.contains("SCAN log"), "expected covering index on log(agent_id,at,who,id), got: {p_trace_aid}");
        let p_trace_tid = plan_of("select id from log where task_id in (1,2) and who in ('thinking','subagent','tool','tool-item') and at>=1700000000000 order by id desc limit 1200");
        assert!(p_trace_tid.contains("USING COVERING INDEX log_task_at_who") && !p_trace_tid.contains("SCAN log"), "expected covering index on log(task_id,at,who,id), got: {p_trace_tid}");
        let p_trace_rid = plan_of("select id from log where request_id in (1,2) and who in ('thinking','subagent','tool','tool-item') and at>=1700000000000 order by id desc limit 1200");
        assert!(p_trace_rid.contains("USING COVERING INDEX log_req_at_who") && !p_trace_rid.contains("SCAN log"), "expected covering index on log(request_id,at,who,id), got: {p_trace_rid}");
        let p_prop = plan_of("select count(*) from rules where active=0 and status='proposed' and coalesce(archived_at,0)=0 and coalesce(code,'')=''");
        assert!(p_prop.contains("USING INDEX rules_status_scope") && !p_prop.contains("SCAN rules"), "expected indexed proposed rules count, got: {p_prop}");
    }
}
