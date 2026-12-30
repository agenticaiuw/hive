//! Canonical project lead resolution and subagent parent/role attachment helpers.
use super::dedupe::{canonical_project_slug, project_aliases};
use crate::args;
use crate::domain::project::is_named_project;
use crate::hive::Hive;
use hive_protocol::str_val as s;
use serde_json::Value;

/// Resolves the canonical `(lead_agent_id, lead_task_id)` for a named project and
/// persists `projects.lead_agent_id` when a project row exists.
/// Healthy agents (with non-error tasks) always outrank purely errored `launch_agent`
/// runs (`status='needs' AND needs_is_error=1`), and owner tasks (`assignee='owner'`)
/// are strictly excluded.
pub fn resolve_project_lead(hive: &Hive, slug: &str) -> Option<(i64, i64)> {
    let (canon, title, path) = project_aliases(hive, slug);
    if !is_named_project(&canon) {
        return None;
    }
    let candidates = hive.db.all(
        r#"select t.agent_id,
            case when sum(case when not (t.status='needs' and coalesce(t.needs_is_error,0)!=0) then 1 else 0 end) > 0 then 0 else 1 end as errored_only,
            max(case
                when t.status='needs' and coalesce(t.needs_is_error,0)=0 then 4
                when t.status='working' or coalesce(a.status,'')='working' then 3
                when t.status in ('open','queued','idle','waiting_on') then 2
                when t.status='done' then 1
                else 0
            end) as prio,
            count(*) as task_count,
            max(coalesce(t.updated, t.at, 0)) as latest,
            coalesce(
                (select pt.id from tasks pt
                 left join agents pa on pa.id=pt.agent_id
                 where pt.agent_id=t.agent_id
                   and (lower(trim(pt.project))=lower(?1)
                        or (?2!='' and lower(trim(pt.project))=lower(?2))
                        or (?3!='' and lower(rtrim(trim(pt.project),'/'))=lower(?3)))
                   and pt.status!='dropped'
                   and coalesce(pt.assignee,'agent')!='owner'
                 order by case when coalesce(pt.mode,'worker')!='checklist' then 0 else 1 end,
                          case when coalesce(pt.mode,'worker')!='checklist' and coalesce(pa.task_id,0)>0 and pt.id=pa.task_id and not (pt.status='needs' and coalesce(pt.needs_is_error,0)=0) then 0 else 1 end,
                          case
                              when pt.status='working' then 0
                              when pt.status='open' then 1
                              when pt.status='queued' then 2 --
                              when pt.status='idle' then 3
                              when pt.status='waiting_on' then 4
                              when pt.status='done' then 5
                              when pt.status='needs' and coalesce(pt.needs_is_error,0)!=0 then 6
                              when pt.status='needs' and coalesce(pt.needs_is_error,0)=0 then 8
                              else 7
                          end, coalesce(pt.updated, pt.at, 0) desc, pt.id desc limit 1),
                max(t.id)
            ) as rep_tid
           from tasks t
           left join agents a on a.id=t.agent_id
           left join requests r on r.id=t.request_id
           where (lower(trim(t.project))=lower(?1)
                  or (?2!='' and lower(trim(t.project))=lower(?2))
                  or (?3!='' and lower(rtrim(trim(t.project),'/'))=lower(?3)))
             and t.agent_id>0
             and t.status!='dropped'
             and coalesce(t.assignee,'agent')!='owner'
             and coalesce(t.quote,'')!='Imported session'
             and coalesce(a.role,'')!='subagent'
             and coalesce(t.mode,'worker')!='subagent'
             and (t.request_id=0 or (
                 (instr(coalesce(r.context,''), 'parent_task_id')=0 or coalesce(cast(json_extract(r.context,'$.parent_task_id') as integer),0)=0)
                 and (instr(coalesce(r.context,''), 'monitor_task')=0 or coalesce(cast(json_extract(r.context,'$.monitor_task') as integer),0)=0)
                 and (instr(coalesce(r.context,''), 'handoff_from')=0 or trim(coalesce(json_extract(r.context,'$.handoff_from'),''))='')
             ))
           group by t.agent_id
           order by errored_only asc,
                    case when prio >= 3 then 2 when prio >= 2 then 1 else 0 end desc,
                    case when task_count >= 3 then 1 else 0 end desc,
                    prio desc,
                    task_count desc,
                    latest desc,
                    t.agent_id desc"#,
        args!(canon.clone(), title, path),
    );
    if candidates.is_empty() {
        return None;
    }
    let stored_row = hive
        .db
        .get(
            "select coalesce(lead_agent_id,0) as lid from projects where lower(slug)=lower(?)",
            args!(canon.clone()),
        )
        .and_then(|r| r["lid"].as_i64());
    let stored = stored_row.unwrap_or(0);
    let top_err = candidates[0]["errored_only"].as_i64().unwrap_or(1);
    let top_prio = candidates[0]["prio"].as_i64().unwrap_or(0);
    let chosen = if stored > 0 {
        candidates
            .iter()
            .find(|c| {
                let c_err = c["errored_only"].as_i64().unwrap_or(1);
                let c_prio = c["prio"].as_i64().unwrap_or(0);
                let c_cnt = c["task_count"].as_i64().unwrap_or(0);
                c["agent_id"].as_i64() == Some(stored)
                    && c_err <= top_err
                    && if top_prio >= 3 {
                        c_prio >= top_prio
                    } else {
                        c_prio >= top_prio || c_prio >= 2 || c_cnt >= 3
                    }
            })
            .unwrap_or(&candidates[0])
    } else {
        &candidates[0]
    };
    let aid = chosen["agent_id"].as_i64().unwrap_or(0);
    let tid = chosen["rep_tid"].as_i64().unwrap_or(0);
    if aid <= 0 || tid <= 0 {
        return None;
    }
    if stored_row.is_some_and(|cur| cur != aid) {
        hive.db.run(
            "update projects set lead_agent_id=? where lower(slug)=lower(?)",
            args!(aid, canon),
        );
    }
    Some((aid, tid))
}

/// Returns the active canonical lead `(agent_id, task_id)` for a named project, if any.
pub fn resolve_active_project_lead(hive: &Hive, slug: &str) -> Option<(i64, i64)> {
    let (canon, title, path) = project_aliases(hive, slug);
    let (aid, tid) = resolve_project_lead(hive, &canon)?;
    let active = hive
        .db
        .get(
            "select 1 from tasks t left join agents a on a.id=t.agent_id where t.agent_id=?1 and (lower(trim(t.project))=lower(?2) or (?3!='' and lower(trim(t.project))=lower(?3)) or (?4!='' and lower(rtrim(trim(t.project),'/'))=lower(?4))) and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and (t.status in ('needs','working','open','queued','idle','waiting_on') or coalesce(a.status,'')='working') limit 1",
            args!(aid, canon, title, path),
        )
        .is_some();
    active.then_some((aid, tid))
}

/// When starting any new direct session, worker, or `launch_agent` in a named project
/// that already has a canonical Lead Agent, attach it as a subagent
/// (`parent_task_id = lead_tid`) so named projects never spawn a second top-level agent.
pub fn effective_parent_task_id(
    hive: &Hive,
    b: &Value,
    proj: &str,
    explicit_parent: i64,
    is_special_standalone: bool,
) -> i64 {
    let canon = canonical_project_slug(hive, proj);
    if explicit_parent > 0 || is_special_standalone || !is_named_project(&canon) {
        return explicit_parent;
    }
    if b["standalone_lead"].as_bool() == Some(true) {
        return 0;
    }
    resolve_project_lead(hive, &canon)
        .map(|(_, lead_tid)| lead_tid)
        .unwrap_or(0)
}

/// Chooses `"subagent"` for any worker spawned under an explicit parent/handoff or
/// inside a named project that already has a canonical Lead Agent (except standalone
/// scheduled/audit runs); otherwise `"worker"`.
pub fn worker_role_for_task(hive: &Hive, task: &Value) -> &'static str {
    let req_ctx = hive.db.get(
        "select coalesce(nullif(cast(json_extract(context,'$.parent_task_id') as integer),0), cast(json_extract(context,'$.monitor_task') as integer), 0) as pid, trim(coalesce(json_extract(context,'$.handoff_from'),'')) as hf, trim(coalesce(json_extract(context,'$.personal_audit_mode'),'')) as pa, cast(coalesce(json_extract(context,'$.repeat_every_mins'),0) as integer) as rep from requests where id=?",
        args!(task["request_id"].clone()),
    );
    let is_special = req_ctx.as_ref().is_some_and(|r| !s(&r["pa"]).is_empty() || r["rep"].as_i64().unwrap_or(0) > 0);
    let has_parent = req_ctx.as_ref().is_some_and(|r| r["pid"].as_i64().unwrap_or(0) > 0 || !s(&r["hf"]).is_empty());
    if has_parent || (!is_special && resolve_project_lead(hive, &s(&task["project"])).is_some()) {
        "subagent"
    } else {
        "worker"
    }
}
