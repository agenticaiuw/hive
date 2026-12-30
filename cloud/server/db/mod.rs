//! Hive's one database: requests, projects, tasks, agents, messages, rules, generalized structured objects, FTS5 memory, nodes, calls, files, log.
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{params_from_iter, Connection};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

pub const SCHEMA: &str = "
create table if not exists requests(id integer primary key, at integer, node text, agent text, text text, context text, status text default 'new', reply text, project text default '');
create table if not exists projects(slug text primary key, title text default '', summary text default '', default_nodes text default '[]', path text default '', node text default '', status text default 'active', updated integer default 0);
create table if not exists tasks(id integer primary key, request_id integer, project text default '', title text, quote text, nodes text default '[]', level text default 'normal', status text default 'open', agent_id integer, outcome text, why text, need text, needs_kind text default '', at integer, updated integer, outcome_at integer default 0, reviewed_at integer default 0, checked_at integer default 0, checked_log_id integer default 0, pinned integer default 0, every integer default 0, depends_on integer default 0, follows_up_id integer default 0, thread_root_id integer default 0, continue_agent integer default 0, external_ref text default '', progress text default '', provider text default '', model text default '', effort text default '', mode text default 'worker', view_html text default '', view_state text default '{}', owner_view_state text default '{}', view_rev integer default 0, estimated_mins integer default 0, started_at integer default 0, completed_at integer default 0, active_ms integer default 0, human_wait_ms integer default 0, phase_changed_at integer default 0, assignee text default 'agent', due_at integer default 0, acceptance_json text default '');
create table if not exists task_outcome_revisions(id integer primary key, task_id integer not null, at integer not null, status text default '', why text default '', need text default '', outcome text default '', outcome_html text default '', outcome_diff text default '');
create table if not exists rules(id integer primary key, text text, quote text, scope text default '', code text, check_cmd text default '', when_json text default '', hits integer default 0, fails integer default 0, last_hit integer default 0, overrides integer default 0, at integer, active integer default 1, rationale text default '', origin_task_id integer default 0, failure_mode text default '', tradeoff text default '', namespace text default '', source_kind text default '', source_url text default '', source_quote text default '');
create table if not exists approvals(id text primary key, at integer, task_id integer default 0, agent_id integer default 0, tool text not null, action text default '', summary text not null, detail text default '', preview_html text default '', exec_json text default '', payload_hash text not null, target_app text default '', target_url text default '', project text default '', folder text default '', purpose text default '', status text default 'pending', decided_at integer default 0);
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
create table if not exists mdm_devices(udid text primary key, name text default '', platform text default '', os_version text default '', push_magic text default '', topic text default '', token_b64 text default '', enrolled integer default 1, last_seen integer default 0);
create table if not exists mdm_commands(id integer primary key, uuid text unique, udid text not null, command_type text not null, payload_json text default '{}', status text default 'queued', result text default '', created integer default 0, updated integer default 0);
create table if not exists santa_rules(id integer primary key, identifier text not null, rule_type text not null, policy text not null, cel_expr text default '', custom_msg text default '', expires_at integer default 0, created integer default 0, unique(identifier, rule_type));
create table if not exists santa_events(id integer primary key, machine_id text default '', kind text default '', detail text default '', at integer default 0);
create table if not exists project_links(id integer primary key autoincrement, project_slug text not null, url text not null, title text not null default '', pinned integer not null default 1, created_at integer not null, updated_at integer not null, unique(project_slug, url));
create table if not exists agent_tabs(task_id integer not null, node_id text not null default '', tab_id integer not null, url text not null default '', keep_open integer not null default 0, opened_at integer not null, primary key(task_id, node_id, tab_id));
create index if not exists agent_tabs_node_tab on agent_tabs(node_id, tab_id);
create index if not exists project_links_slug on project_links(project_slug, updated_at desc);
create index if not exists log_agent on log(agent_id, id);
create index if not exists log_task on log(task_id, id);
create index if not exists log_task_who on log(task_id, who, id);
create index if not exists log_who_id on log(who, id desc);
create index if not exists log_at on log(at);
create index if not exists log_who_at on log(who, at);
create index if not exists log_owner on log(request_id, task_id, id) where who='owner';
create index if not exists log_request_id on log(request_id, id);
create index if not exists tasks_request on tasks(request_id, id);
create index if not exists tasks_agent_id on tasks(agent_id, id);
create index if not exists tasks_status on tasks(status);
create index if not exists tasks_status_upd on tasks(status, updated desc, id desc);
create index if not exists tasks_agent_status on tasks(agent_id, status);
create index if not exists tasks_every_status on tasks(every, status);
create index if not exists tasks_project on tasks(project);
create index if not exists task_outcome_rev_task on task_outcome_revisions(task_id, id);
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
create index if not exists calls_at on calls(at);
create index if not exists objects_kind_scope on objects(kind, scope, status, updated desc);
create index if not exists objects_status_kind_upd on objects(status, kind, updated desc);
";

const TASK_TIMING_TRIGGERS: &str = "
update tasks set active_ms=case when coalesce(started_at,0)>0 and coalesce(updated,0)>started_at then updated-started_at else active_ms end, phase_changed_at=coalesce(nullif(updated,0),nullif(started_at,0),at,0) where status in ('needs','waiting_on') and coalesce(phase_changed_at,0)=0 and coalesce(active_ms,0)=0 and coalesce(human_wait_ms,0)=0;
update tasks set phase_changed_at=coalesce(nullif(started_at,0),nullif(updated,0),at,0) where status='working' and coalesce(phase_changed_at,0)=0;
drop trigger if exists tasks_timing_insert; drop trigger if exists tasks_timing_status;
create trigger tasks_timing_insert after insert on tasks when coalesce(NEW.phase_changed_at,0)=0 and NEW.status in ('working','needs','waiting_on') begin update tasks set started_at=case when NEW.status='working' and coalesce(NEW.started_at,0)=0 then coalesce(nullif(NEW.updated,0),nullif(NEW.at,0),cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) else NEW.started_at end, phase_changed_at=case when NEW.status='working' then coalesce(nullif(NEW.started_at,0),nullif(NEW.updated,0),nullif(NEW.at,0),cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) else coalesce(nullif(NEW.updated,0),nullif(NEW.at,0),nullif(NEW.started_at,0),cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) end where id=NEW.id; end;
create trigger tasks_timing_status after update of status on tasks when NEW.status!=OLD.status and coalesce(NEW.phase_changed_at,0)=coalesce(OLD.phase_changed_at,0) and coalesce(NEW.active_ms,0)=coalesce(OLD.active_ms,0) and coalesce(NEW.human_wait_ms,0)=coalesce(OLD.human_wait_ms,0) begin update tasks set active_ms=coalesce(OLD.active_ms,0)+case when OLD.status='working' then case when coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.started_at,0),nullif(OLD.updated,0),OLD.at,0)>0 and coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer))>coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.started_at,0),nullif(OLD.updated,0),OLD.at,0) and not(coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.started_at,0),nullif(OLD.updated,0),OLD.at,0)<1000000000000 and coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer))>=1000000000000) then coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer))-coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.started_at,0),nullif(OLD.updated,0),OLD.at,0) else 0 end else 0 end, human_wait_ms=coalesce(OLD.human_wait_ms,0)+case when OLD.status in ('needs','waiting_on') then case when coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.updated,0),nullif(OLD.started_at,0),OLD.at,0)>0 and coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer))>coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.updated,0),nullif(OLD.started_at,0),OLD.at,0) and not(coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.updated,0),nullif(OLD.started_at,0),OLD.at,0)<1000000000000 and coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer))>=1000000000000) then coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer))-coalesce(nullif(OLD.phase_changed_at,0),nullif(OLD.updated,0),nullif(OLD.started_at,0),OLD.at,0) else 0 end else 0 end, started_at=case when NEW.status='working' and coalesce(NEW.started_at,0)=0 then coalesce(case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) else NEW.started_at end, phase_changed_at=coalesce(case when NEW.status='done' and coalesce(NEW.completed_at,0)>0 and NEW.completed_at!=OLD.completed_at then NEW.completed_at end,case when coalesce(NEW.updated,0)>0 and NEW.updated!=OLD.updated then NEW.updated end,cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) where id=NEW.id; end;
";

const TASK_OUTCOME_HISTORY_TRIGGER: &str = "
create table if not exists task_outcome_revisions(id integer primary key, task_id integer not null, at integer not null, status text default '', why text default '', need text default '', outcome text default '', outcome_html text default '', outcome_diff text default '');
create index if not exists task_outcome_rev_task on task_outcome_revisions(task_id, id);
drop trigger if exists tasks_outcome_history;
create trigger tasks_outcome_history before update of outcome, outcome_html, outcome_diff on tasks
when (trim(coalesce(OLD.outcome,''))!='' or trim(coalesce(OLD.outcome_html,''))!='' or trim(coalesce(OLD.outcome_diff,''))!='')
 and (trim(coalesce(NEW.outcome,''))!=trim(coalesce(OLD.outcome,''))
   or trim(coalesce(NEW.outcome_html,''))!=trim(coalesce(OLD.outcome_html,''))
   or trim(coalesce(NEW.outcome_diff,''))!=trim(coalesce(OLD.outcome_diff,'')))
begin
  insert into task_outcome_revisions(task_id, at, status, why, need, outcome, outcome_html, outcome_diff)
  values(OLD.id, coalesce(nullif(OLD.updated,0), OLD.at, cast(round((julianday('now')-2440587.5)*86400000.0) as integer)), coalesce(OLD.status,''), coalesce(OLD.why,''), coalesce(OLD.need,''), coalesce(OLD.outcome,''), coalesce(OLD.outcome_html,''), coalesce(OLD.outcome_diff,''));
end;
drop trigger if exists tasks_outcome_at_insert;
create trigger tasks_outcome_at_insert after insert on tasks
when coalesce(NEW.outcome_at,0)=0
 and (trim(coalesce(NEW.outcome,''))!='' or trim(coalesce(NEW.outcome_html,''))!='' or trim(coalesce(NEW.outcome_diff,''))!='')
begin
  update tasks set outcome_at=coalesce(nullif(NEW.completed_at,0), nullif(NEW.updated,0), nullif(NEW.at,0), cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) where id=NEW.id;
end;
drop trigger if exists tasks_outcome_at_update;
create trigger tasks_outcome_at_update after update of outcome, outcome_html, outcome_diff, status on tasks
when (trim(coalesce(NEW.outcome,''))!='' or trim(coalesce(NEW.outcome_html,''))!='' or trim(coalesce(NEW.outcome_diff,''))!='')
 and ((trim(coalesce(NEW.outcome,''))!=trim(coalesce(OLD.outcome,'')) and trim(coalesce(NEW.outcome,''))!='')
   or (trim(coalesce(NEW.outcome_html,''))!=trim(coalesce(OLD.outcome_html,'')) and trim(coalesce(NEW.outcome_html,''))!='')
   or (trim(coalesce(NEW.outcome_diff,''))!=trim(coalesce(OLD.outcome_diff,'')) and trim(coalesce(NEW.outcome_diff,''))!='')
   or (NEW.status='done' and OLD.status!='done'))
begin
  update tasks set outcome_at=coalesce(nullif(NEW.updated,0), cast(round((julianday('now')-2440587.5)*86400000.0) as integer)) where id=NEW.id;
end;
";

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Db {
    write: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    rr: AtomicU64,
    tokens_rev: AtomicU64,
    state_ver: AtomicU64,
    changed: (Mutex<u64>, Condvar),
    slow_sql: Mutex<VecDeque<(i64, u64, String)>>,
    pub(crate) hive_rules_cache: Mutex<HashMap<PathBuf, (u128, Vec<Value>)>>,
    pub(crate) embeddings: embeddings::EmbeddingState,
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

/// Post-SCHEMA incremental migrations run in order; every `create index` referencing
/// a post-ALTER column MUST live here strictly after its corresponding `alter table`.
// @synthesis: extracted POST_ALTER_MIGRATIONS from Db::open and moved post-ALTER task indexes out of SCHEMA so legacy pre-ALTER DBs migrate cleanly without startup crashes
pub(crate) const POST_ALTER_MIGRATIONS: &[&str] = &[
    "alter table approvals add column detail text default ''", "alter table approvals add column preview_html text default ''", "alter table approvals add column exec_json text default ''", "alter table approvals add column comment text default ''",
    "alter table approvals add column project text default ''", "alter table approvals add column folder text default ''", "alter table approvals add column purpose text default ''",
    "alter table tasks add column external_ref text default ''", "alter table tasks add column progress text default ''", "alter table tasks add column provider text default ''",
    "alter table tasks add column model text default ''", "alter table tasks add column effort text default ''", "alter table tasks add column mode text default 'worker'",
    "alter table tasks add column view_html text default ''", "alter table tasks add column view_state text default '{}'", "alter table tasks add column owner_view_state text default '{}'",
    "alter table tasks add column view_rev integer default 0", "alter table apps add column meta text default '{}'", "alter table projects add column path text default ''",
    "alter table projects add column node text default ''", "alter table nodes add column display_name text", "alter table tokens add column node_id text default ''",
    "alter table rules add column check_cmd text default ''", "alter table rules add column when_json text default ''", "alter table rules add column hits integer default 0",
    "alter table rules add column fails integer default 0", "alter table rules add column last_hit integer default 0", "alter table rules add column overrides integer default 0",
    "alter table rules add column exposures integer default 0", "alter table rules add column acks integer default 0", "alter table rules add column last_ack integer default 0",
    "alter table rules add column enforcement_mode text default ''", "alter table rules add column verifier_kind text default ''", "alter table rules add column verifier_config text default ''",
    "alter table rules add column rationale text default ''", "alter table rules add column origin_task_id integer default 0", "alter table rules add column failure_mode text default ''", "alter table rules add column tradeoff text default ''",
    "alter table rules add column namespace text default ''", "alter table rules add column source_kind text default ''", "alter table rules add column source_url text default ''", "alter table rules add column source_quote text default ''",
    "create table if not exists rule_exemptions (id integer primary key, rule_id text not null, scope text default '', reason text not null, approved_by text default 'owner', created_at integer not null, expires_at integer default 0)",
    "alter table rules add column archived_at integer default 0", "alter table rules add column superseded_by integer default 0", "alter table memory add column exposures integer default 0",
    "alter table memory add column acks integer default 0", "alter table memory add column last_exposed integer default 0", "alter table memory add column last_ack integer default 0",
    "alter table memory add column archived_at integer default 0", "alter table memory add column superseded_by integer default 0", "alter table tasks add column depends_on_json text default ''",
    "alter table tasks add column needs_is_error integer default 0", "alter table tasks add column needs_kind text default ''", "alter table tasks add column resume_at integer default 0", "alter table tasks add column reviewed_at integer default 0",
    "alter table tasks add column checked_at integer default 0", "alter table tasks add column checked_log_id integer default 0", "alter table tasks add column pinned integer default 0",
    "alter table tasks add column title_refined integer default 0", "alter table tasks add column outcome_html text default ''", "alter table tasks add column outcome_diff text default ''",
    "alter table tasks add column controls_json text default ''", "alter table tasks add column follows_up_id integer default 0", "alter table tasks add column thread_root_id integer default 0",
    "alter table tasks add column estimated_mins integer default 0", "alter table tasks add column started_at integer default 0", "alter table tasks add column completed_at integer default 0",
    "alter table tasks add column active_ms integer default 0", "alter table tasks add column human_wait_ms integer default 0", "alter table tasks add column phase_changed_at integer default 0",
    "alter table tasks add column assignee text default 'agent'", "alter table tasks add column due_at integer default 0",
    "alter table tasks add column acceptance_json text default ''",
    "alter table nodes add column meta text default '{}'",
    "alter table agents add column session_title text default ''",
    "alter table projects add column lead_agent_id integer default 0",
    "alter table projects add column lead_task_id integer default 0",
    "alter table tasks add column outcome_at integer default 0",
    "alter table requests add column project text default ''",
    "create index if not exists requests_project_at on requests(project, at desc, id desc)",
    "create index if not exists requests_agent_id on requests(agent, id)",
    "create index if not exists requests_at_id on requests(at desc, id desc)",
    "create index if not exists log_agent_who_id on log(agent_id, who, id desc)",
    "create index if not exists messages_kind_to_task on messages(kind, to_task, id)",
    "create index if not exists messages_kind_from_task on messages(kind, from_task, id)",
    "create index if not exists tasks_agent_thread on tasks(agent_id, thread_root_id, id)",
    "create index if not exists log_request_id on log(request_id, id)",
    "create index if not exists tasks_agent_id on tasks(agent_id, id)",
    "create index if not exists calls_at on calls(at)",
    "drop index if exists immune_guards_active_scope",
    "drop index if exists bug_class_links_meta_stage",
    "drop index if exists immune_events_meta_at",
    "drop index if exists immune_events_guard_at",
    "drop table if exists immune_events",
    "drop table if exists immune_guards",
    "drop table if exists bug_class_links",
    "drop table if exists immune_meta_classes",
    "create table if not exists semantic_embeddings(entity_kind text not null, entity_id text not null, project text not null default '', content_hash text not null, model_id text not null, dims integer not null, scale real not null, vec_blob blob not null, updated_at integer not null default 0, primary key(entity_kind, entity_id))",
    "create index if not exists semantic_embeddings_kind_proj on semantic_embeddings(entity_kind, project, updated_at desc)",
    "create index if not exists semantic_embeddings_model_kind on semantic_embeddings(model_id, entity_kind)",
    "delete from semantic_embeddings where entity_kind='bug_class' and entity_id like 'meta:%'",
    "alter table rules add column status text default 'active'",
    "alter table rules add column dry_run_json text default ''",
    "create index if not exists rules_status_scope on rules(status, active, scope)",
    "create index if not exists requests_subagent_parent on requests(coalesce(nullif(cast(json_extract(context,'$.parent_task_id') as integer),0), cast(json_extract(context,'$.monitor_task') as integer), 0), id) where length(context)<=32768 and (instr(context,'parent_task_id')>0 or instr(context,'monitor_task')>0)",
    "create index if not exists log_agent_at_who on log(agent_id, at desc, who, id desc)",
    "create index if not exists log_task_at_who on log(task_id, at desc, who, id desc)",
    "create index if not exists log_req_at_who on log(request_id, at desc, who, id desc)",
];

impl Db {
    pub fn open(path: &str) -> Db {
        if let Some(p) = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p).ok();
        }
        let c = Connection::open(path).expect("open database");
        c.execute_batch("pragma auto_vacuum=INCREMENTAL; pragma journal_mode=wal; pragma synchronous=NORMAL; pragma busy_timeout=10000; pragma cache_size=-65536; pragma mmap_size=268435456; pragma temp_store=memory; pragma wal_autocheckpoint=4000;").ok();
        c.execute_batch(SCHEMA).expect("schema");
        for sql in POST_ALTER_MIGRATIONS { c.execute_batch(sql).ok(); }
        // Idempotent backfill for stable outcome_at timestamps and stale mode='external' on native agents.
        c.execute_batch(
            "update tasks set outcome_at=coalesce(nullif(completed_at,0), case when trim(coalesce(outcome,''))!='' or trim(coalesce(outcome_html,''))!='' or trim(coalesce(outcome_diff,''))!='' then coalesce(nullif(updated,0), at, 0) else 0 end) where coalesce(outcome_at,0)=0;
             update tasks set mode='direct' where mode='external' and agent_id in (select id from agents where trim(coalesce(role,''))!='' and role!='external');",
        )
        .ok();
        // Backfill active/human-wait phase anchors on existing rows and enforce automatic transition accounting via triggers.
        c.execute_batch(TASK_TIMING_TRIGGERS).expect("task timing triggers");
        c.execute_batch(TASK_OUTCOME_HISTORY_TRIGGER).expect("task outcome history trigger");
        // Migrate legacy passive injection counts from rules.hits into rules.exposures
        // so historical auto-injections never masquerade as active agent acknowledgments.
        c.execute_batch(
            "update rules set exposures=hits where coalesce(exposures,0)=0 and coalesce(hits,0)>0;
             update rules set source_quote=quote where trim(coalesce(source_quote,''))='' and trim(coalesce(quote,''))!='';
             update rules set namespace=coalesce(json_extract(when_json,'$.namespace'),'') where trim(coalesce(namespace,''))='' and instr(coalesce(when_json,''),'namespace')>0;
             update rules set source_kind=coalesce(json_extract(when_json,'$.source_kind'),'') where trim(coalesce(source_kind,''))='' and instr(coalesce(when_json,''),'source_kind')>0;
             update rules set source_url=coalesce(json_extract(when_json,'$.source_url'),'') where trim(coalesce(source_url,''))='' and instr(coalesce(when_json,''),'source_url')>0;",
        )
        .ok();
        c.execute_batch("update rules set status=case when active=1 then 'active' when coalesce(archived_at,0)>0 then 'archived' else coalesce(nullif(status,''),'active') end where trim(coalesce(status,''))='';").ok();
        // Backfill negative_guardrail enforcement_mode and compiled verifiers on existing rules.
        if let Ok(mut stmt) = c.prepare("select id, text, coalesce(enforcement_mode,'') as em, coalesce(verifier_kind,'') as vk from rules where active=1 and (coalesce(enforcement_mode,'')='' or coalesce(verifier_kind,'')='')") {
            let rows: Vec<(i64, String, String, String)> = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .collect();
            for (id, text, em, vk) in rows {
                if em.trim().is_empty() {
                    let mode = hive_protocol::rules::infer_enforcement_mode(&text, "");
                    if mode == "negative_guardrail" {
                        let _ = c.execute("update rules set enforcement_mode=? where id=?", rusqlite::params![mode, id]);
                    }
                }
                if vk.trim().is_empty() {
                    if let Some((kind, cfg)) = hive_protocol::rules::verifiers::compile_verifier_for_rule(&text) {
                        let _ = c.execute("update rules set verifier_kind=?, verifier_config=? where id=?", rusqlite::params![kind, cfg.to_string(), id]);
                    }
                }
            }
        }
        // Idempotent machine-agnostic rule scope backfill: canonicalize machine-specific project root paths
        // (`/opt/<slug>`, `/var/lib/hive/work/<slug>`, `/Users/*/<slug>`) to `project:<slug>` so rules apply identically across Mac and VM.
        let proj_rows: Vec<(String, String)> = c
            .prepare("select slug, path from projects where trim(coalesce(path,''))!=''")
            .ok()
            .and_then(|mut st| st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).ok().map(|it| it.flatten().collect()))
            .unwrap_or_default();
        if let Ok(mut stmt) = c.prepare("select id, scope from rules where active=1 and scope like 'folder:%'") {
            let scoped_rows: Vec<(i64, String)> = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .collect();
            for (id, old_scope) in scoped_rows {
                if let Some(raw_f) = old_scope.trim().strip_prefix("folder:") {
                    if let Some(new_scope) = hive_protocol::rules::canonical_project_scope_from_folder(raw_f, &proj_rows) {
                        if new_scope != old_scope {
                            let _ = c.execute("update rules set scope=? where id=?", rusqlite::params![new_scope, id]);
                        }
                    }
                }
            }
        }
        // Idempotent owner-attribution repair: restore owner prompts misattributed as `orchestrator`.
        c.execute_batch(
            "update log set who='owner' where who='orchestrator' and request_id>0 and id in (select l.id from log l left join requests r on r.id=l.request_id left join tasks t on t.id=l.task_id where l.who='orchestrator' and l.request_id>0 and coalesce(r.node,'') not like 'worker:%' and coalesce(r.node,'') not like 'monitor:%' and ((trim(coalesce(r.text,''))!='' and trim(l.text)=trim(r.text)) or (trim(coalesce(t.quote,''))!='' and trim(l.text)=trim(t.quote))))",
        )
        .expect("repair owner message authors");
        let needs_fts_mig = c.query_row("select sql from sqlite_master where type='table' and name='memory_fts'", [], |r| r.get::<_, String>(0)).ok().is_some_and(|s| !s.to_ascii_lowercase().contains("tier unindexed"));
        if needs_fts_mig {
            c.execute_batch("drop table if exists memory_fts; drop table if exists objects_fts; create virtual table memory_fts using fts5(tier unindexed, ref_id unindexed, key_or_host, body, tokenize='porter unicode61'); create virtual table objects_fts using fts5(kind unindexed, ref_id unindexed, scope, title, body, tokenize='porter unicode61');").ok();
        }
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
        let mut slug_by_key: std::collections::HashMap<String, String> = std::collections::HashMap::new();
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
        let mut agent_proj: std::collections::HashMap<String, String> = std::collections::HashMap::new();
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

    pub fn save_usage(&self, thread: &str, agent: i64, usage: &Value) {
        if agent <= 0 || !usage["totalTokens"].is_number() || thread.is_empty() {
            return;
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

    fn uncached_entry_tokens(v: &Value) -> i64 {
        let inp = v["input"].as_i64().unwrap_or(0);
        let out = v["output"].as_i64().unwrap_or(0);
        let cached = v["cached"].as_i64().unwrap_or(0);
        let total = v["total"].as_i64().unwrap_or(0);
        if cached > 0 && inp >= cached { (inp - cached) + out } else { total }
    }

    /// Uncached tokens spent in the agent's current active thread (never sums dead/prior threads or cached prompt tokens).
    pub fn active_thread_tokens(&self, agent: i64) -> i64 {
        let Some(row) = self.get("select thread, usage from agents where id=?", args!(agent)) else { return 0 };
        let Ok(map) = serde_json::from_str::<Map<String, Value>>(row["usage"].as_str().unwrap_or("")) else { return 0 };
        if map.is_empty() { return 0; }
        let thread = row["thread"].as_str().unwrap_or("");
        if !thread.is_empty() {
            return map.get(thread).map(Self::uncached_entry_tokens).unwrap_or(0);
        }
        if map.len() == 1 { map.values().next().map(Self::uncached_entry_tokens).unwrap_or(0) } else { 0 }
    }

    pub fn tokens_rev(&self) -> u64 {
        self.tokens_rev.load(Ordering::Acquire)
    }

    fn record_slow_sql(&self, ms: u64, sql: String) {
        if let Ok(mut q) = self.slow_sql.lock() { if q.len() >= 64 { q.pop_front(); } q.push_back((now(), ms, sql)); }
    }

    pub fn slow_sql_stats(&self) -> Value {
        let ts = now();
        let (cut_15m, cut_2m) = (ts.saturating_sub(900_000), ts.saturating_sub(120_000));
        let (mut count_15m, mut max_ms_15m, mut count_2m, mut count_crit_2m, mut max_ms_2m, mut recent) = (0usize, 0u64, 0usize, 0usize, 0u64, Vec::new());
        if let Ok(q) = self.slow_sql.lock() {
            for (at, ms, sql) in q.iter().rev().filter(|(at, _, _)| *at >= cut_15m) {
                count_15m += 1; max_ms_15m = max_ms_15m.max(*ms);
                if *at >= cut_2m {
                    count_2m += 1; max_ms_2m = max_ms_2m.max(*ms);
                    if *ms >= 5000 { count_crit_2m += 1; }
                }
                if recent.len() < 12 { recent.push(json!({"at": at, "ms": ms, "sql": sql})); }
            }
        }
        json!({"count_15m": count_15m, "max_ms_15m": max_ms_15m, "count_2m": count_2m, "count_crit_2m": count_crit_2m, "max_ms_2m": max_ms_2m, "recent": recent})
    }

    pub fn all(&self, sql: &str, args: &[Value]) -> Vec<Value> {
        let t0 = std::time::Instant::now();
        let is_read = sql.trim_start().len() >= 6 && sql.trim_start()[..6].eq_ignore_ascii_case("select");
        let guard = if is_read && !self.readers.is_empty() {
            let n = self.readers.len();
            let start = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % n;
            let mut acquired = None;
            for off in 0..n {
                if let Ok(g) = self.readers[(start + off) % n].try_lock() {
                    acquired = Some(g);
                    break;
                }
            }
            acquired.unwrap_or_else(|| self.readers[start].lock().unwrap())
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
        let ms = t0.elapsed().as_millis();
        if ms >= 1500 { let s = hive_protocol::short(sql.trim(), 160); eprintln!("slow sql ({ms}ms): {s}"); self.record_slow_sql(ms as u64, s); }
        out
    }

    pub fn get(&self, sql: &str, args: &[Value]) -> Option<Value> {
        self.all(sql, args).into_iter().next()
    }

    pub fn run(&self, sql: &str, args: &[Value]) -> i64 {
        let t0 = std::time::Instant::now();
        let c = self.write.lock().unwrap();
        let Ok(mut st) = c.prepare_cached(sql).map_err(|e| eprintln!("sql {sql}: {e}")) else { return 0 };
        let res = match st.execute(params_from_iter(args.iter().map(to_sql))) {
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
        };
        let ms = t0.elapsed().as_millis();
        if ms >= 1500 { let s = hive_protocol::short(sql.trim(), 160); eprintln!("slow write ({ms}ms): {s}"); self.record_slow_sql(ms as u64, format!("write: {s}")); }
        res
    }

    pub fn vacuum_into(&self, path: &std::path::Path) -> Result<(), String> {
        self.write.lock().unwrap().execute_batch(&format!("VACUUM INTO '{}'", path.to_string_lossy().replace('\'', "''"))).map_err(|e| e.to_string())
    }

    pub(crate) fn with_transaction<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
        let c = self.write.lock().unwrap();
        c.execute_batch("begin immediate").map_err(|e| format!("begin transaction failed: {e}"))?;
        match f(&c) {
            Ok(v) => { c.execute_batch("commit").map_err(|e| format!("commit failed: {e}"))?; Ok(v) }
            Err(e) => { let _ = c.execute_batch("rollback"); Err(e) }
        }
    }

    pub(crate) fn embedding_row_meta(&self, entity_kind: &str, entity_id: &str) -> Option<(String, String, String)> {
        let guard = if !self.readers.is_empty() {
            let n = self.readers.len();
            let start = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % n;
            self.readers[start].lock().unwrap()
        } else {
            self.write.lock().unwrap()
        };
        guard
            .query_row(
                "select content_hash, model_id, project from semantic_embeddings where entity_kind=?1 and entity_id=?2",
                rusqlite::params![entity_kind, entity_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )
            .ok()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upsert_embedding_row(
        &self,
        entity_kind: &str,
        entity_id: &str,
        project: &str,
        content_hash: &str,
        model_id: &str,
        dims: i64,
        scale: f64,
        vec_blob: &[u8],
        updated_at: i64,
    ) {
        let c = self.write.lock().unwrap();
        let _ = c.execute(
            "insert into semantic_embeddings(entity_kind, entity_id, project, content_hash, model_id, dims, scale, vec_blob, updated_at) \
             values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             on conflict(entity_kind, entity_id) do update set \
               project=excluded.project, content_hash=excluded.content_hash, model_id=excluded.model_id, \
               dims=excluded.dims, scale=excluded.scale, vec_blob=excluded.vec_blob, updated_at=excluded.updated_at",
            rusqlite::params![entity_kind, entity_id, project, content_hash, model_id, dims, scale, vec_blob, updated_at],
        );
    }

    pub(crate) fn upsert_embedding_batch(
        &self,
        items: &[(String, String, String, String, hive_protocol::embeddings::QuantizedVec)],
        model_id: &str,
        updated_at: i64,
    ) -> usize {
        if items.is_empty() {
            return 0;
        }
        let c = self.write.lock().unwrap();
        let _ = c.execute_batch("begin immediate");
        let mut written = 0usize;
        if let Ok(mut stmt) = c.prepare_cached(
            "insert into semantic_embeddings(entity_kind, entity_id, project, content_hash, model_id, dims, scale, vec_blob, updated_at) \
             values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             on conflict(entity_kind, entity_id) do update set \
               project=excluded.project, content_hash=excluded.content_hash, model_id=excluded.model_id, \
               dims=excluded.dims, scale=excluded.scale, vec_blob=excluded.vec_blob, updated_at=excluded.updated_at",
        ) {
            for (ek, eid, proj, hash, qv) in items {
                if stmt
                    .execute(rusqlite::params![
                        ek,
                        eid,
                        proj,
                        hash,
                        model_id,
                        qv.dims as i64,
                        qv.scale as f64,
                        qv.bytes.as_slice(),
                        updated_at
                    ])
                    .is_ok()
                {
                    written += 1;
                }
            }
        }
        let _ = c.execute_batch("commit");
        written
    }

    pub(crate) fn delete_embedding_row(&self, entity_kind: &str, entity_id: &str) {
        let c = self.write.lock().unwrap();
        let _ = c.execute(
            "delete from semantic_embeddings where entity_kind=?1 and entity_id=?2",
            rusqlite::params![entity_kind, entity_id],
        );
    }

    pub(crate) fn load_all_embedding_rows(&self) -> Vec<embeddings::CachedVector> {
        let guard = if !self.readers.is_empty() {
            let n = self.readers.len();
            let start = (self.rr.fetch_add(1, Ordering::Relaxed) as usize) % n;
            self.readers[start].lock().unwrap()
        } else {
            self.write.lock().unwrap()
        };
        let Ok(mut stmt) = guard.prepare(
            "select entity_kind, entity_id, project, content_hash, model_id, scale, vec_blob, updated_at from semantic_embeddings",
        ) else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(embeddings::CachedVector {
                entity_kind: r.get(0)?,
                entity_id: r.get(1)?,
                project: r.get(2)?,
                content_hash: r.get(3)?,
                model_id: r.get(4)?,
                scale: r.get::<_, f64>(5)? as f32,
                bytes: r.get(6)?,
                updated_at: r.get(7)?,
            })
        })
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .collect()
    }

    pub fn prune_ephemeral(&self) -> (usize, usize) {
        let ts = now();
        let pause = || if !self.readers.is_empty() { std::thread::sleep(std::time::Duration::from_millis(2)); };
        let batch = |sel: &str, cutoff: i64, chunk_sz: usize, sql: &str| -> usize {
            let ids: Vec<i64> = self.all(sel, args!(cutoff)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
            let mut n = 0;
            for ch in ids.chunks(chunk_sz) {
                let in_list = ch.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                { n += self.write.lock().unwrap().execute(&sql.replace("{}", &in_list), []).unwrap_or(0); }
                pause();
            }
            n
        };
        let calls_del = batch("select id from calls where at<? and status not in ('queued','running') order by id asc limit 10000", ts - 86_400_000, 250, "delete from calls where id in ({}) and status not in ('queued','running')");
        batch("select id from calls where at<? and status not in ('queued','sent','running') and length(coalesce(result,''))>65536 order by id asc limit 500", ts - 3_600_000, 100, "update calls set result=substr(result,1,1024)||'...[pruned]' where id in ({})");
        batch("select id from log where who in ('tool-item','command','session input','model input','orchestrator input','tool result','jit','context') and at<? and length(text)>16384 order by id asc limit 2000", ts - 6 * 3_600_000, 100, "update log set text=substr(text,1,4096)||'...[pruned]' where id in ({})");
        let logs_del = batch("select id from log where who in ('tool-item','orchestrator input','command','tool result','session input','model input','context','jit','influence') and at<? order by id asc limit 25000", ts - 7 * 86_400_000, 500, "delete from log where id in ({})");
        let mut rem = {
            let c = self.write.lock().unwrap();
            let _ = c.execute_batch("pragma wal_checkpoint(PASSIVE); pragma busy_timeout=50;");
            let _ = c.query_row("pragma wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0));
            let _ = c.execute_batch("pragma busy_timeout=10000;");
            let fl: i64 = c.query_row("pragma freelist_count", [], |r| r.get(0)).unwrap_or(0);
            if fl > 10_000 { 8000 } else if fl > 1_000 { 2000 } else if fl > 0 { 200 } else { 0 }
        };
        while rem > 0 {
            let step = rem.min(256); rem -= step;
            { let _ = self.write.lock().unwrap().execute_batch(&format!("pragma incremental_vacuum({step});")); }
            pause();
        }
        (calls_del, logs_del)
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

pub fn consolidate_rules(db: &Db, b: &Value) -> Value {
    use hive_protocol::{rules::canonical_scope_with_projects, str_val as s};
    let mut projects_cleaned = 0usize;
    if let Some(map) = b["project_paths"].as_object() {
        for (slug, path_v) in map {
            let p = canonical_folder(&s(path_v));
            if !slug.trim().is_empty() && !p.is_empty() {
                db.run(
                    "insert into projects(slug,title,summary,default_nodes,status,path,updated) values(?,?,'','[]','active',?,?) on conflict(slug) do update set path=excluded.path, updated=excluded.updated",
                    args!(slug.trim(), slug.trim(), p, now()),
                );
            }
        }
    }
    for row in db.all("select slug, coalesce(path,'') as path from projects", &[]) {
        let (sl, p) = (s(&row["slug"]), s(&row["path"]));
        let is_junk = sl.starts_with('/') || sl.contains("scratch") || sl.contains("/tmp/") || sl.contains("/.");
        if is_junk {
            db.run("delete from projects where slug=?", args!(sl));
            projects_cleaned += 1;
        } else if p.trim().is_empty() {
            let key: String = sl.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
            let has_named = project_paths(db).iter().any(|(os, _)| os != &sl && os.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect::<String>() == key);
            if has_named {
                db.run("delete from projects where slug=?", args!(sl));
                projects_cleaned += 1;
            }
        }
    }
    let projs = project_paths(db);
    let aliases: Vec<(String, String)> = b["aliases"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), s(v))).collect();
    let mut rescoped = 0usize;
    for r in db.all("select id, scope from rules where active=1 order by id", &[]) {
        let (id, old) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]));
        if let Ok(new_sc) = canonical_scope_with_projects(&old, &projs, &aliases) {
            if new_sc != old {
                db.run("update rules set scope=? where id=?", args!(new_sc, id));
                rescoped += 1;
            }
        }
    }
    let mut deduped = 0usize;
    let mut kept: Vec<Value> = Vec::new();
    for r in db.all("select id, text, scope, coalesce(code,'') as code, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, coalesce(hits,0) as hits from rules where active=1 order by id", &[]) {
        if !s(&r["code"]).trim().is_empty() { continue; }
        let (sc, txt) = (s(&r["scope"]), s(&r["text"]));
        if let Some(ex) = kept.iter_mut().find(|k| s(&k["scope"]).eq_ignore_ascii_case(&sc) && rules_ops::is_duplicate_rule(&s(&k["text"]), &txt)) {
            let score = |x: &Value| -> (i64, i64, usize) {
                ((!s(&x["check_cmd"]).trim().is_empty() as i64) * 4 + (!s(&x["when_json"]).trim().is_empty() as i64) * 2, x["hits"].as_i64().unwrap_or(0), s(&x["text"]).len())
            };
            let win_is_new = score(&r) > score(ex);
            let (win, lose) = if win_is_new { (&r, &*ex) } else { (&*ex, &r) };
            let (wid, lid) = (win["id"].as_i64().unwrap_or(0), lose["id"].as_i64().unwrap_or(0));
            let hits = win["hits"].as_i64().unwrap_or(0) + lose["hits"].as_i64().unwrap_or(0);
            let chk = if s(&win["check_cmd"]).trim().is_empty() { s(&lose["check_cmd"]) } else { s(&win["check_cmd"]) };
            let wj = if s(&win["when_json"]).trim().is_empty() { s(&lose["when_json"]) } else { s(&win["when_json"]) };
            db.run("update rules set hits=?, check_cmd=?, when_json=? where id=?", args!(hits, chk, wj, wid));
            db.run("update rules set active=0, status='archived', archived_at=?, superseded_by=? where id=?", args!(now(), wid, lid));
            if win_is_new { *ex = r; }
            ex["hits"] = json!(hits);
            ex["check_cmd"] = json!(chk);
            ex["when_json"] = json!(wj);
            deduped += 1;
        } else {
            kept.push(r);
        }
    }
    if rescoped + deduped + projects_cleaned > 0 { if deduped > 0 { objects::prune_stale_decisions_db(db); } db.bump(); }
    json!({"ok": true, "rescoped": rescoped, "deduped": deduped, "projects_cleaned": projects_cleaned})
}

pub mod config;
pub mod embeddings;
pub mod memory;
pub mod objects;
pub mod ops;
pub(crate) mod outcome_diff;
pub mod rules_ops;
pub mod view_guard;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prune_ephemeral_drops_old_calls_and_raw_dumps_while_preserving_active_and_semantic_history() {
        let (db, ts, big) = (Db::open(":memory:"), now(), "x".repeat(80_000));
        let (h25, h2, m10, d15, d2, d30) = (ts - 25 * 3_600_000, ts - 2 * 3_600_000, ts - 600_000, ts - 15 * 86_400_000, ts - 2 * 86_400_000, ts - 30 * 86_400_000);
        let c_done = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done','ok',1,?)", args!(h25));
        let c_err = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','error','e',1,?)", args!(h25));
        let c_q = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','queued','',1,?)", args!(d2));
        let c_big = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done',?,1,?)", args!(big.clone(), h2));
        let c_fresh = db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done',?,1,?)", args!(big, m10));
        for (who, at) in [("tool-item", d15), ("orchestrator input", d15), ("tool-item", d2), ("owner", d30), ("done", d30)] {
            db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,1,?,'msg')", args!(at, who));
        }
        assert_eq!(db.prune_ephemeral(), (2, 2));
        assert!(db.get("select 1 from calls where id in (?,?)", args!(c_done, c_err)).is_none() && db.get("select 1 from calls where id=?", args!(c_q)).is_some());
        assert!(db.get("select length(result) as n from calls where id=?", args!(c_big)).unwrap()["n"].as_i64().unwrap() < 2048);
        assert_eq!(db.get("select length(result) as n from calls where id=?", args!(c_fresh)).unwrap()["n"].as_i64(), Some(80_000));
        let kept: Vec<String> = db.all("select who from log order by id", &[]).into_iter().map(|r| r["who"].as_str().unwrap().into()).collect();
        assert_eq!(kept, vec!["tool-item", "owner", "done"]);
        assert!(db.get("select 1 from sqlite_master where type='index' and name='calls_at'", &[]).is_some());
        for _ in 0..620 { db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,1,1,1,'tool-item','old')", args!(d15)); }
        for _ in 0..310 { db.run("insert into calls(node,tool,args,status,result,agent_id,at) values('m','t','{}','done','ok',1,?)", args!(d15)); }
        assert_eq!(db.prune_ephemeral(), (310, 620));
    }

    /// Systemic prevention guard: no `create index` inside `SCHEMA` may reference a column added
    /// by `POST_ALTER_MIGRATIONS`, and every post-ALTER index must appear strictly after the
    /// `alter table ... add column` statements for its columns.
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
        let mut alter_pos: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
        for (i, sql) in POST_ALTER_MIGRATIONS.iter().enumerate() {
            if let Some((t, c)) = parse_alter(sql) { alter_pos.insert((t, c), i); }
        }
        assert!(alter_pos.contains_key(&("requests".into(), "project".into())));
        for stmt in SCHEMA.split(';') {
            if let Some((tbl, cols)) = parse_index(stmt) {
                for col in cols {
                    assert!(
                        !alter_pos.contains_key(&(tbl.clone(), col.clone())),
                        "SCHEMA index references post-ALTER column {tbl}.{col}; move it to POST_ALTER_MIGRATIONS after alter table: {stmt}"
                    );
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
        // Re-opening after migration must remain idempotent.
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
            db.all(&format!("EXPLAIN QUERY PLAN {sql}"), &[])
                .into_iter()
                .map(|r| r["detail"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
                .join(" | ")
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
