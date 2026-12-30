use rusqlite::Connection;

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

pub(super) fn run_open_migrations(c: &Connection) -> bool {
    c.execute_batch("pragma auto_vacuum=INCREMENTAL; pragma journal_mode=wal; pragma synchronous=NORMAL; pragma busy_timeout=10000; pragma cache_size=-65536; pragma mmap_size=268435456; pragma temp_store=memory; pragma wal_autocheckpoint=4000;").ok();
    c.execute_batch(SCHEMA).expect("schema");
    for sql in POST_ALTER_MIGRATIONS { c.execute_batch(sql).ok(); }
    c.execute_batch(
        "update tasks set outcome_at=coalesce(nullif(completed_at,0), case when trim(coalesce(outcome,''))!='' or trim(coalesce(outcome_html,''))!='' or trim(coalesce(outcome_diff,''))!='' then coalesce(nullif(updated,0), at, 0) else 0 end) where coalesce(outcome_at,0)=0;
         update tasks set mode='direct' where mode='external' and agent_id in (select id from agents where trim(coalesce(role,''))!='' and role!='external');",
    )
    .ok();
    c.execute_batch(TASK_TIMING_TRIGGERS).expect("task timing triggers");
    c.execute_batch(TASK_OUTCOME_HISTORY_TRIGGER).expect("task outcome history trigger");
    c.execute_batch(
        "update rules set exposures=hits where coalesce(exposures,0)=0 and coalesce(hits,0)>0;
         update rules set source_quote=quote where trim(coalesce(source_quote,''))='' and trim(coalesce(quote,''))!='';
         update rules set namespace=coalesce(json_extract(when_json,'$.namespace'),'') where trim(coalesce(namespace,''))='' and instr(coalesce(when_json,''),'namespace')>0;
         update rules set source_kind=coalesce(json_extract(when_json,'$.source_kind'),'') where trim(coalesce(source_kind,''))='' and instr(coalesce(when_json,''),'source_kind')>0;
         update rules set source_url=coalesce(json_extract(when_json,'$.source_url'),'') where trim(coalesce(source_url,''))='' and instr(coalesce(when_json,''),'source_url')>0;",
    )
    .ok();
    c.execute_batch("update rules set status=case when active=1 then 'active' when coalesce(archived_at,0)>0 then 'archived' else coalesce(nullif(status,''),'active') end where trim(coalesce(status,''))='';").ok();
    if let Ok(mut stmt) = c.prepare("select id, text, coalesce(enforcement_mode,'') as em, coalesce(verifier_kind,'') as vk from rules where active=1 and (coalesce(enforcement_mode,'')='' or coalesce(verifier_kind,'')='')") {
        let rows: Vec<(i64, String, String, String)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
            .ok().into_iter().flatten().flatten().collect();
        for (id, text, em, vk) in rows {
            if em.trim().is_empty() && hive_protocol::rules::infer_enforcement_mode(&text, "") == "negative_guardrail" {
                let _ = c.execute("update rules set enforcement_mode='negative_guardrail' where id=?", rusqlite::params![id]);
            }
            if vk.trim().is_empty() {
                if let Some((kind, cfg)) = hive_protocol::rules::verifiers::compile_verifier_for_rule(&text) {
                    let _ = c.execute("update rules set verifier_kind=?, verifier_config=? where id=?", rusqlite::params![kind, cfg.to_string(), id]);
                }
            }
        }
    }
    let proj_rows: Vec<(String, String)> = c
        .prepare("select slug, path from projects where trim(coalesce(path,''))!=''")
        .ok().and_then(|mut st| st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).ok().map(|it| it.flatten().collect()))
        .unwrap_or_default();
    if let Ok(mut stmt) = c.prepare("select id, scope from rules where active=1 and scope like 'folder:%'") {
        let scoped_rows: Vec<(i64, String)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .ok().into_iter().flatten().flatten().collect();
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
    c.execute_batch(
        "update log set who='owner' where who='orchestrator' and request_id>0 and id in (select l.id from log l left join requests r on r.id=l.request_id left join tasks t on t.id=l.task_id where l.who='orchestrator' and l.request_id>0 and coalesce(r.node,'') not like 'worker:%' and coalesce(r.node,'') not like 'monitor:%' and ((trim(coalesce(r.text,''))!='' and trim(l.text)=trim(r.text)) or (trim(coalesce(t.quote,''))!='' and trim(l.text)=trim(t.quote))))",
    )
    .expect("repair owner message authors");
    let needs_fts_mig = c.query_row("select sql from sqlite_master where type='table' and name='memory_fts'", [], |r| r.get::<_, String>(0)).ok().is_some_and(|s| !s.to_ascii_lowercase().contains("tier unindexed"));
    if needs_fts_mig {
        c.execute_batch("drop table if exists memory_fts; drop table if exists objects_fts; create virtual table memory_fts using fts5(tier unindexed, ref_id unindexed, key_or_host, body, tokenize='porter unicode61'); create virtual table objects_fts using fts5(kind unindexed, ref_id unindexed, scope, title, body, tokenize='porter unicode61');").ok();
    }
    needs_fts_mig
}
