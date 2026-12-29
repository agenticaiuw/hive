//! Single lead agent per named project & owner-vs-agent task isolation helpers.
//! Each named project (non-General) resolves to one canonical Lead Agent; any other
//! sessions or workers spawned in that project attach and surface as subagents under it.

use crate::{args, db::now};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;

use super::Hive;

pub fn is_external_session_name(name: &str) -> bool {
    let Some((prefix, sid)) = name.trim().split_once(':') else { return false; };
    matches!(prefix.to_ascii_lowercase().as_str(), "antigravity" | "claude" | "codex" | "cursor" | "gemini")
        && sid.len() >= 8
        && !sid.chars().any(char::is_whitespace)
}

pub fn is_healthy_external_project_task(task: &Value) -> bool {
    s(&task["mode"]) == "external"
        && task["needs_is_error"].as_i64().unwrap_or(0) == 0
        && task["needs_is_error"].as_bool() != Some(true)
}

/// Consolidates duplicate `agents` rows sharing the exact same external harness session
/// identifier (e.g. an external Antigravity/Claude/Codex session split after transfer-to-Hive)
/// into one canonical agent row so all tasks, logs, messages, and lead routing stay unified.
pub fn merge_duplicate_session_agents(hive: &Hive) -> usize {
    let rows = hive.db.all(
        "select a.id, coalesce(a.task_id,0) as task_id, coalesce(a.kind,'') as kind, coalesce(a.role,'') as role, coalesce(a.status,'') as status, coalesce(a.name,'') as name, coalesce(a.session_title,'') as session_title, coalesce(a.model,'') as model, coalesce(a.effort,'') as effort, coalesce(a.updated, a.at, 0) as updated, (select count(*) from tasks t where t.agent_id=a.id and t.status!='dropped') as tcnt, exists (select 1 from projects p where p.lead_agent_id=a.id) as is_lead from agents a where coalesce(a.role,'')!='subagent'",
        &[],
    );
    let mut groups: HashMap<String, Vec<Value>> = HashMap::new();
    for r in rows {
        let nm = s(&r["name"]);
        if is_external_session_name(&nm) {
            groups.entry(nm.trim().to_ascii_lowercase()).or_default().push(r);
        }
    }
    let mut merged = 0usize;
    for (_, mut list) in groups {
        if list.len() < 2 { continue; }
        list.sort_by(|a, b| {
            b["is_lead"].as_i64().unwrap_or(0).cmp(&a["is_lead"].as_i64().unwrap_or(0))
                .then_with(|| b["tcnt"].as_i64().unwrap_or(0).cmp(&a["tcnt"].as_i64().unwrap_or(0)))
                .then_with(|| a["id"].as_i64().unwrap_or(0).cmp(&b["id"].as_i64().unwrap_or(0)))
        });
        let canon = &list[0];
        let cid = canon["id"].as_i64().unwrap_or(0);
        if cid <= 0 { continue; }
        let mut best_upd = canon["updated"].as_i64().unwrap_or(0);
        let canon_working = s(&canon["status"]) == "working";
        for dup in &list[1..] {
            let did = dup["id"].as_i64().unwrap_or(0);
            if did <= 0 || did == cid { continue; }
            for sql in [
                "update tasks set agent_id=?1 where agent_id=?2",
                "update log set agent_id=?1 where agent_id=?2",
                "update messages set from_agent=?1 where from_agent=?2",
                "update messages set to_agent=?1 where to_agent=?2",
                "update calls set agent_id=?1 where agent_id=?2",
                "update approvals set agent_id=?1 where agent_id=?2",
                "update projects set lead_agent_id=?1 where lead_agent_id=?2",
            ] {
                hive.db.run(sql, args!(cid, did));
            }
            let dup_upd = dup["updated"].as_i64().unwrap_or(0);
            let dup_tid = dup["task_id"].as_i64().unwrap_or(0);
            let canon_transferred = hive.db.get(
                "select 1 from tasks t join requests r on r.id=t.request_id where t.agent_id=? and coalesce(json_extract(r.context,'$.transferred_to'),'')='hive' limit 1",
                args!(cid),
            ).is_some();
            if dup_upd > best_upd {
                best_upd = dup_upd;
                if !canon_working && !canon_transferred && s(&dup["role"]) == "external" {
                    hive.db.run(
                        "update agents set task_id=case when ?1>0 then ?1 else task_id end, role='external', kind='claude', status=case when ?!='' then ? else status end, updated=? where id=?",
                        args!(dup_tid, s(&dup["status"]), s(&dup["status"]), dup_upd, cid),
                    );
                } else {
                    hive.db.run(
                        "update agents set task_id=case when ?1>0 and status!='working' then ?1 else task_id end, updated=?2 where id=?3",
                        args!(dup_tid, dup_upd, cid),
                    );
                }
            }
            hive.db.run(
                "update agents set session_title=case when trim(coalesce(session_title,''))='' then ?1 else session_title end, model=case when trim(coalesce(model,''))='' then ?2 else model end, effort=case when trim(coalesce(effort,''))='' then ?3 else effort end where id=?4",
                args!(s(&dup["session_title"]), s(&dup["model"]), s(&dup["effort"]), cid),
            );
            hive.db.run("delete from agents where id=?", args!(did));
            merged += 1;
        }
    }
    merged
}

/// Consolidates duplicate `projects` rows differing only by case (e.g. `Hive` vs `hive`)
/// or aliasing the same workspace folder/basename (e.g. `/Users/you/hive`, `/opt/hive`, `hive`).
pub fn dedupe_projects(hive: &Hive) -> usize {
    let rows = hive.db.all("select slug, coalesce(title,'') as title, coalesce(summary,'') as summary, coalesce(default_nodes,'[]') as default_nodes, coalesce(path,'') as path, coalesce(node,'') as node, coalesce(status,'active') as status, coalesce(lead_agent_id,0) as lead_agent_id, coalesce(lead_task_id,0) as lead_task_id, coalesce(updated,0) as updated from projects order by updated desc, slug asc", &[]);
    if rows.len() < 2 { return 0; }
    let mut groups: HashMap<String, Vec<Value>> = HashMap::new();
    for r in rows {
        let slug = s(&r["slug"]).trim().to_string();
        if slug.is_empty() { continue; }
        let base = if slug.contains('/') || slug.contains('\\') { crate::db::infer_project_from_folder(&slug) } else { slug.clone() };
        let key = base.trim().to_ascii_lowercase();
        if !key.is_empty() { groups.entry(key).or_default().push(r); }
    }
    let mut merged = 0usize;
    for (_, mut list) in groups {
        if list.len() < 2 { continue; }
        list.sort_by(|a, b| {
            let score = |x: &Value| {
                let sl = s(&x["slug"]);
                (i32::from(is_named_project(&sl)), i32::from(sl == sl.to_ascii_lowercase()), i32::from(s(&x["status"]) != "archived"), i32::from(!s(&x["path"]).trim().is_empty()), i32::from(x["lead_agent_id"].as_i64().unwrap_or(0) > 0), x["updated"].as_i64().unwrap_or(0))
            };
            score(b).cmp(&score(a))
        });
        let canon = s(&list[0]["slug"]);
        let (mut path, mut node, mut summary, mut laid, mut ltid, mut upd) = (s(&list[0]["path"]), s(&list[0]["node"]), s(&list[0]["summary"]), list[0]["lead_agent_id"].as_i64().unwrap_or(0), list[0]["lead_task_id"].as_i64().unwrap_or(0), list[0]["updated"].as_i64().unwrap_or(0));
        for dup in &list[1..] {
            let dslug = s(&dup["slug"]);
            if dslug.is_empty() || dslug == canon { continue; }
            if path.trim().is_empty() { path = s(&dup["path"]); }
            if node.trim().is_empty() { node = s(&dup["node"]); }
            if summary.trim().is_empty() { summary = s(&dup["summary"]); }
            if laid <= 0 { laid = dup["lead_agent_id"].as_i64().unwrap_or(0); }
            if ltid <= 0 { ltid = dup["lead_task_id"].as_i64().unwrap_or(0); }
            upd = upd.max(dup["updated"].as_i64().unwrap_or(0));
            hive.db.run("update tasks set project=?1 where lower(trim(project))=lower(?2) and project!=?1", args!(canon.clone(), dslug.clone()));
            hive.db.run("update or ignore project_links set project_slug=?1 where lower(project_slug)=lower(?2) and project_slug!=?1", args!(canon.to_ascii_lowercase(), dslug.clone()));
            hive.db.run("delete from project_links where lower(project_slug)=lower(?1) and project_slug!=?2", args!(dslug.clone(), canon.to_ascii_lowercase()));
            hive.db.run("delete from projects where slug=?", args!(dslug));
            merged += 1;
        }
        hive.db.run("update projects set path=?, node=?, summary=?, lead_agent_id=?, lead_task_id=?, updated=? where slug=?", args!(path, node, summary, laid, ltid, upd, canon));
    }
    merged
}

pub fn is_named_project(slug: &str) -> bool {
    let trimmed = slug.trim();
    !trimmed.is_empty()
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "general" | "_general" | "scratch"
        )
}

fn norm_path(raw: &str) -> String {
    let t = raw.trim();
    if t.len() > 1 {
        t.trim_end_matches('/').to_string()
    } else {
        t.to_string()
    }
}

/// Resolves a raw project string (slug, title, or folder path) against a project list.
pub fn canonical_project_slug_from_list(raw: &str, projects: &[Value]) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let low = trimmed.to_ascii_lowercase();
    let np = norm_path(trimmed).to_ascii_lowercase();
    for p in projects {
        let slug = s(&p["slug"]).trim().to_string();
        if slug.is_empty() {
            continue;
        }
        if slug.to_ascii_lowercase() == low {
            return slug;
        }
        let title = s(&p["title"]).trim().to_string();
        if !title.is_empty() && title.to_ascii_lowercase() == low {
            return slug;
        }
        let path = norm_path(&s(&p["path"]));
        if !path.is_empty() && path.to_ascii_lowercase() == np {
            return slug;
        }
    }
    trimmed.to_string()
}

/// Looks up `(canonical_slug, title, normalized_path)` for a project slug, title, or path.
pub(crate) fn project_aliases(hive: &Hive, raw: &str) -> (String, String, String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new(), String::new());
    }
    let np = norm_path(trimmed);
    if let Some(p) = hive.db.get(
        "select slug, coalesce(title,'') as title, coalesce(path,'') as path from projects where lower(trim(slug))=lower(?1) or (trim(coalesce(title,''))!='' and lower(trim(title))=lower(?1)) or (trim(coalesce(path,''))!='' and lower(rtrim(trim(path),'/'))=lower(?2)) limit 1",
        args!(trimmed, np),
    ) {
        let slug = s(&p["slug"]).trim().to_string();
        let title = s(&p["title"]).trim().to_string();
        let path = norm_path(&s(&p["path"]));
        return (if slug.is_empty() { trimmed.to_string() } else { slug }, title, path);
    }
    (trimmed.to_string(), String::new(), String::new())
}

pub fn canonical_project_slug(hive: &Hive, raw: &str) -> String {
    project_aliases(hive, raw).0
}

fn first_nonempty<'a>(items: &[&'a str]) -> &'a str {
    items
        .iter()
        .copied()
        .find(|x| !x.trim().is_empty())
        .unwrap_or("")
}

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

fn rep_task_status_rank(status: &str, needs_is_error: i64) -> u8 {
    match status {
        "working" => 0,
        "open" => 1,
        "queued" => 2,
        "idle" => 3,
        "waiting_on" => 4,
        "done" => 5,
        "needs" if needs_is_error != 0 => 6,
        "needs" => 8,
        _ => 7,
    }
}

type RepTaskKey = (u8, u8, u8, std::cmp::Reverse<i64>, std::cmp::Reverse<i64>);

fn rep_task_sort_key(
    tid: i64,
    mode: &str,
    agent_task_id: i64,
    status: &str,
    needs_is_error: i64,
    updated: i64,
) -> RepTaskKey {
    let is_checklist = mode == "checklist";
    let is_owner_needs = status == "needs" && needs_is_error == 0;
    let mode_rank = u8::from(is_checklist);
    let root_rank = u8::from(!(!is_checklist && agent_task_id > 0 && tid == agent_task_id && !is_owner_needs));
    let status_rank = rep_task_status_rank(status, needs_is_error);
    (mode_rank, root_rank, status_rank, std::cmp::Reverse(updated), std::cmp::Reverse(tid))
}

/// Annotates each project row with its resolved `lead_agent_id` and `lead_task_id`
/// using batched queries instead of N per-project full-table scans.
pub fn annotate_projects_with_leads(hive: &Hive, projects: &mut [Value]) -> HashMap<String, (i64, i64)> {
    let mut map = HashMap::new();
    for p in projects.iter_mut() {
        p["lead_agent_id"] = json!(0);
        p["lead_task_id"] = json!(0);
    }
    if projects.is_empty() {
        return map;
    }
    // Load stored DB project metadata (canonical slug, title, path, lead_agent_id) in one query
    // so alias matching and persistence match `resolve_project_lead` without per-project queries
    // or spurious writes for inferred non-DB projects.
    let db_proj_rows = hive.db.all(
        "select slug, coalesce(title,'') as title, coalesce(path,'') as path, coalesce(lead_agent_id,0) as lid from projects",
        &[],
    );
    let mut db_by_slug: HashMap<String, (String, String, String, i64)> = HashMap::new();
    for r in db_proj_rows {
        let slug = s(&r["slug"]).trim().to_string();
        if slug.is_empty() { continue; }
        db_by_slug.insert(
            slug.to_ascii_lowercase(),
            (slug, s(&r["title"]).trim().to_string(), norm_path(&s(&r["path"])), r["lid"].as_i64().unwrap_or(0)),
        );
    }
    struct ProjMeta {
        idx: usize,
        canon: String,
        slug_low: String,
        title_low: String,
        path_low: String,
        stored_row: Option<i64>,
    }
    let mut metas: Vec<ProjMeta> = Vec::with_capacity(projects.len());
    for (idx, p) in projects.iter().enumerate() {
        let raw_slug = s(&p["slug"]).trim().to_string();
        if raw_slug.is_empty() { continue; }
        let raw_low = raw_slug.to_ascii_lowercase();
        let (canon, title, path, stored_row) = if let Some((cs, ct, cp, lid)) = db_by_slug.get(&raw_low) {
            (cs.clone(), ct.clone(), cp.clone(), Some(*lid))
        } else {
            let raw_np = norm_path(&raw_slug).to_ascii_lowercase();
            if let Some((cs, ct, cp, lid)) = db_by_slug.values().find(|(_, ct, cp, _)| {
                (!ct.is_empty() && ct.to_ascii_lowercase() == raw_low)
                    || (!cp.is_empty() && cp.to_ascii_lowercase() == raw_np)
            }) {
                (cs.clone(), ct.clone(), cp.clone(), Some(*lid))
            } else {
                (raw_slug.clone(), s(&p["title"]).trim().to_string(), norm_path(&s(&p["path"])), None)
            }
        };
        if !is_named_project(&canon) { continue; }
        metas.push(ProjMeta {
            idx,
            slug_low: canon.to_ascii_lowercase(),
            title_low: title.to_ascii_lowercase(),
            path_low: path.to_ascii_lowercase(),
            canon,
            stored_row,
        });
    }
    if metas.is_empty() {
        return map;
    }
    // Single batched scan for all candidate (project, agent_id) aggregates across the entire DB.
    let agg_rows = hive.db.all(
        r#"select lower(trim(t.project)) as proj,
                  t.agent_id,
                  sum(case when not (t.status='needs' and coalesce(t.needs_is_error,0)!=0) then 1 else 0 end) as non_err,
                  max(case
                      when t.status='needs' and coalesce(t.needs_is_error,0)=0 then 4
                      when t.status='working' or coalesce(a.status,'')='working' then 3
                      when t.status in ('open','queued','idle','waiting_on') then 2
                      when t.status='done' then 1
                      else 0
                  end) as prio,
                  count(*) as task_count,
                  max(coalesce(t.updated, t.at, 0)) as latest,
                  max(t.id) as max_tid
           from tasks t
           left join agents a on a.id=t.agent_id
           left join requests r on r.id=t.request_id
           where trim(coalesce(t.project,''))!=''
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
           group by lower(trim(t.project)), t.agent_id"#,
        &[],
    );
    let matches_proj = |raw_proj: &str, m: &ProjMeta| -> bool {
        raw_proj == m.slug_low
            || (!m.title_low.is_empty() && raw_proj == m.title_low)
            || (!m.path_low.is_empty() && norm_path(raw_proj) == m.path_low)
    };
    // Index candidate rows by each project meta and aggregate per agent_id.
    let mut chosen_by_meta: Vec<Option<(i64, i64)>> = vec![None; metas.len()];
    let mut chosen_aids: Vec<i64> = Vec::new();
    for (mi, meta) in metas.iter().enumerate() {
        let mut by_agent: HashMap<i64, (i64, i64, i64, i64, i64)> = HashMap::new();
        for r in &agg_rows {
            let rp = s(&r["proj"]);
            if !matches_proj(&rp, meta) { continue; }
            let aid = r["agent_id"].as_i64().unwrap_or(0);
            if aid <= 0 { continue; }
            let non_err = r["non_err"].as_i64().unwrap_or(0);
            let prio = r["prio"].as_i64().unwrap_or(0);
            let cnt = r["task_count"].as_i64().unwrap_or(0);
            let latest = r["latest"].as_i64().unwrap_or(0);
            let max_tid = r["max_tid"].as_i64().unwrap_or(0);
            by_agent
                .entry(aid)
                .and_modify(|e| {
                    e.0 += non_err;
                    e.1 = e.1.max(prio);
                    e.2 += cnt;
                    e.3 = e.3.max(latest);
                    e.4 = e.4.max(max_tid);
                })
                .or_insert((non_err, prio, cnt, latest, max_tid));
        }
        if by_agent.is_empty() { continue; }
        let mut cands: Vec<(i64, i64, i64, i64, i64, i64)> = by_agent
            .into_iter()
            .map(|(aid, (non_err, prio, cnt, latest, max_tid))| {
                (aid, if non_err > 0 { 0 } else { 1 }, prio, cnt, latest, max_tid)
            })
            .collect();
        let prio_tier = |p: i64| if p >= 3 { 2 } else if p >= 2 { 1 } else { 0 };
        cands.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| prio_tier(b.2).cmp(&prio_tier(a.2)))
                .then_with(|| (b.3 >= 3).cmp(&(a.3 >= 3)))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.4.cmp(&a.4))
                .then_with(|| b.0.cmp(&a.0))
        });
        let stored = meta.stored_row.unwrap_or(0);
        let (top_err, top_prio) = (cands[0].1, cands[0].2);
        let chosen = if stored > 0 {
            cands
                .iter()
                .find(|c| {
                    c.0 == stored
                        && c.1 <= top_err
                        && if top_prio >= 3 {
                            c.2 >= top_prio
                        } else {
                            c.2 >= top_prio || c.2 >= 2 || c.3 >= 3
                        }
                })
                .unwrap_or(&cands[0])
        } else {
            &cands[0]
        };
        if chosen.0 > 0 {
            chosen_by_meta[mi] = Some((chosen.0, chosen.5));
            if !chosen_aids.contains(&chosen.0) { chosen_aids.push(chosen.0); }
        }
    }
    // Fetch representative tasks for all chosen lead agents in a single indexed query (`tasks_agent_id`).
    let mut tasks_by_agent: HashMap<i64, Vec<(String, i64, RepTaskKey)>> = HashMap::new();
    for chunk in chosen_aids.chunks(200) {
        let in_list = chunk.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let sql = format!(
            "select t.agent_id, lower(trim(t.project)) as proj, t.id, coalesce(t.mode,'worker') as mode, coalesce(a.task_id,0) as agent_task_id, t.status, coalesce(t.needs_is_error,0) as needs_is_error, coalesce(t.updated, t.at, 0) as upd from tasks t left join agents a on a.id=t.agent_id where t.agent_id in ({in_list}) and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and trim(coalesce(t.project,''))!=''"
        );
        for r in hive.db.all(&sql, &[]) {
            let aid = r["agent_id"].as_i64().unwrap_or(0);
            let tid = r["id"].as_i64().unwrap_or(0);
            if aid <= 0 || tid <= 0 { continue; }
            let key = rep_task_sort_key(
                tid,
                &s(&r["mode"]),
                r["agent_task_id"].as_i64().unwrap_or(0),
                &s(&r["status"]),
                r["needs_is_error"].as_i64().unwrap_or(0),
                r["upd"].as_i64().unwrap_or(0),
            );
            tasks_by_agent.entry(aid).or_default().push((s(&r["proj"]), tid, key));
        }
    }
    for (mi, meta) in metas.iter().enumerate() {
        let Some((aid, fallback_tid)) = chosen_by_meta[mi] else { continue };
        let rep_tid = tasks_by_agent
            .get(&aid)
            .into_iter()
            .flatten()
            .filter(|(rp, _, _)| matches_proj(rp, meta))
            .min_by_key(|x| x.2)
            .map(|x| x.1)
            .unwrap_or(fallback_tid);
        if rep_tid <= 0 { continue; }
        if meta.stored_row.is_some_and(|cur| cur != aid) {
            hive.db.run(
                "update projects set lead_agent_id=? where lower(slug)=lower(?)",
                args!(aid, meta.canon.clone()),
            );
        }
        let key = s(&projects[meta.idx]["slug"]).to_ascii_lowercase();
        projects[meta.idx]["lead_agent_id"] = json!(aid);
        projects[meta.idx]["lead_task_id"] = json!(rep_tid);
        map.insert(key, (aid, rep_tid));
    }
    map
}

/// Annotates `/api/state` tasks so every explicit subagent AND every non-lead secondary
/// session/task in a named project carries `is_subagent = true` and
/// `parent_task_id = lead_task_id` (`effective_parent_task_id = lead_task_id`), ensuring
/// neither Mac nor Web ever renders secondary/subagent sessions as top-level rows on the
/// Agents page. Owner tasks (`assignee='owner'`) are never marked as subagents.
pub fn annotate_tasks_with_project_leads(
    tasks: &mut [Value],
    projects: &[Value],
    leads: &HashMap<String, (i64, i64)>,
) {
    for task in tasks.iter_mut() {
        if s(&task["assignee"]) == "owner" {
            task["is_subagent"] = json!(false);
            continue;
        }
        let cur_pid = task["parent_task_id"].as_i64().unwrap_or(0);
        let explicit_sub = cur_pid > 0
            || !s(&task["handoff_from"]).trim().is_empty()
            || s(&task["agent_role"]) == "subagent"
            || s(&task["mode"]) == "subagent";
        if explicit_sub {
            task["is_subagent"] = json!(true);
            let tid = task["id"].as_i64().unwrap_or(0);
            let eff = if cur_pid > 0 {
                cur_pid
            } else {
                let canon = canonical_project_slug_from_list(&s(&task["project"]), projects);
                if is_named_project(&canon) {
                    leads
                        .get(&canon.to_ascii_lowercase())
                        .map(|&(_, ltid)| ltid)
                        .filter(|&ltid| ltid > 0 && ltid != tid)
                        .unwrap_or(0)
                } else {
                    0
                }
            };
            if eff > 0 {
                task["parent_task_id"] = json!(eff);
                task["effective_parent_task_id"] = json!(eff);
            }
            continue;
        }
        if task["is_system_service"] == true {
            task["is_subagent"] = json!(false);
            continue;
        }
        let canon = canonical_project_slug_from_list(&s(&task["project"]), projects);
        if is_named_project(&canon) && !is_healthy_external_project_task(task) {
            if let Some(&(lead_aid, lead_tid)) = leads.get(&canon.to_ascii_lowercase()) {
                let aid = task["agent_id"].as_i64().unwrap_or(0);
                let tid = task["id"].as_i64().unwrap_or(0);
                let is_lead = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
                if lead_aid > 0 && lead_tid > 0 && !is_lead && tid != lead_tid {
                    task["parent_task_id"] = json!(lead_tid);
                    task["effective_parent_task_id"] = json!(lead_tid);
                    task["is_subagent"] = json!(true);
                    continue;
                }
            }
        }
        task["is_subagent"] = json!(false);
    }
}

/// Returns true when a non-owner task belongs to a named project whose canonical Lead Agent
/// is a different agent (used by Catch-Up / review queues to exclude secondary sessions).
pub fn is_secondary_project_task(hive: &Hive, task: &Value) -> bool {
    if s(&task["assignee"]) == "owner" || is_healthy_external_project_task(task) {
        return false;
    }
    let proj = s(&task["project"]);
    let canon = canonical_project_slug(hive, &proj);
    if !is_named_project(&canon) {
        return false;
    }
    let Some((lead_aid, lead_tid)) = resolve_project_lead(hive, &canon) else {
        return false;
    };
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    let tid = task["id"].as_i64().unwrap_or(0);
    let is_lead = (aid > 0 && aid == lead_aid) || (aid == 0 && tid == lead_tid);
    !is_lead && tid != lead_tid
}

/// Surfaces ALL secondary (non-lead) project agents and agentless tasks (including
/// errored `needs` / failed `launch_agent` runs) as subagent entries under that project's
/// Lead Agent so nothing is lost and everything lives under Subagents with full logs.
pub fn project_secondary_subagents(hive: &Hive, task: &Value, nodes: &[Value]) -> Vec<Value> {
    let (canon, title, path) = project_aliases(hive, &s(&task["project"]));
    if !is_named_project(&canon) {
        return Vec::new();
    }
    let Some((lead_aid, lead_tid)) = resolve_project_lead(hive, &canon) else {
        return Vec::new();
    };
    let tid_aid = task["agent_id"].as_i64().unwrap_or(0);
    if tid_aid != lead_aid {
        return Vec::new();
    }
    let mut out = Vec::new();

    // 1. Secondary agents in the same named project (`agent_id > 0 && agent_id != lead_aid`).
    let rows = hive.db.all(
        r#"select t.agent_id,
            coalesce(a.session_title,'') as agent_session_title,
            coalesce(a.name,'') as agent_name,
            coalesce(a.role,'') as agent_role,
            coalesce(a.kind,'') as agent_kind,
            coalesce(nullif(a.model,''), nullif(max(t.model),''), '') as model,
            coalesce(nullif(a.effort,''), nullif(max(t.effort),''), '') as effort,
            max(coalesce(t.updated, t.at, 0)) as latest,
            count(*) as task_count,
            coalesce(
                (select pt.id from tasks pt
                 where pt.agent_id=t.agent_id
                   and (lower(trim(pt.project))=lower(?1)
                        or (?2!='' and lower(trim(pt.project))=lower(?2))
                        or (?3!='' and lower(rtrim(trim(pt.project),'/'))=lower(?3)))
                   and pt.status!='dropped'
                   and coalesce(pt.assignee,'agent')!='owner'
                 order by case pt.status when 'needs' then 0 when 'working' then 1 when 'open' then 2 when 'queued' then 3 when 'idle' then 4 when 'waiting_on' then 5 else 6 end,
                          coalesce(pt.updated, pt.at, 0) desc, pt.id desc limit 1),
                max(t.id)
            ) as rep_tid
           from tasks t
           left join agents a on a.id=t.agent_id
           where (lower(trim(t.project))=lower(?1)
                  or (?2!='' and lower(trim(t.project))=lower(?2))
                  or (?3!='' and lower(rtrim(trim(t.project),'/'))=lower(?3)))
             and t.agent_id>0
             and t.agent_id!=?4
             and t.status!='dropped'
             and coalesce(t.assignee,'agent')!='owner'
             and coalesce(t.quote,'')!='Imported session'
             and (coalesce(a.role,'')='subagent' or coalesce(t.mode,'worker')!='external' or (t.status='needs' and coalesce(t.needs_is_error,0)!=0))
           group by t.agent_id
           order by latest desc
           limit 50"#,
        args!(canon.clone(), title.clone(), path.clone(), lead_aid),
    );
    for r in rows {
        let aid = r["agent_id"].as_i64().unwrap_or(0);
        let rep_tid = r["rep_tid"].as_i64().unwrap_or(0);
        if aid <= 0 || rep_tid <= 0 {
            continue;
        }
        let Some(rep) = hive.db.get(
            "select t.*, case when t.status='working' and a.status='idle' then 'idle' else t.status end as eff_status from tasks t left join agents a on a.id=t.agent_id where t.id=?",
            args!(rep_tid),
        ) else {
            continue;
        };
        let exp_title = s(&r["agent_session_title"]);
        let name = if !exp_title.trim().is_empty() {
            short(exp_title.trim(), 72)
        } else {
            super::session_naming::clean_agent_topic(&s(&rep["title"]))
        };
        let log_txt = hive
            .db
            .get(
                "select text from log where (agent_id=?1 or task_id=?2) and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1",
                args!(aid, rep_tid),
            )
            .map(|l| s(&l["text"]))
            .unwrap_or_default();
        let (out_s, why_s, prog_s, need_s) = (
            s(&rep["outcome"]),
            s(&rep["why"]),
            s(&rep["progress"]),
            s(&rep["need"]),
        );
        let sr = first_nonempty(&[&log_txt, &out_s, &why_s, &prog_s, &need_s]);
        let dev = crate::api::task_device_label(&rep, nodes);
        let is_err = crate::db::ops::is_needs_error_row(&rep);
        let has_apr = crate::db::ops::has_pending_approval(hive, aid, rep_tid);
        let nk = if has_apr { "owner" } else { crate::db::ops::row_needs_kind(&rep, true) };
        let raw_st = s(&rep["eff_status"]);
        let st = if is_err {
            "error".to_string()
        } else if raw_st.is_empty() {
            s(&rep["status"])
        } else {
            raw_st
        };
        let human_req = st == "needs" && (has_apr || nk == "owner");
        out.push(json!({
            "id": format!("agent-{aid}"),
            "kind": "project_subagent",
            "task_id": rep_tid,
            "agent_id": aid,
            "name": if name.is_empty() { "Subagent".into() } else { name },
            "status": st,
            "needs_is_error": is_err,
            "needs_kind": nk,
            "has_pending_approval": has_apr,
            "human_required": human_req,
            "why": short(why_s.trim(), 320),
            "need": short(crate::db::ops::summary_text(&need_s), 500),
            "model": s(&r["model"]),
            "effort": s(&r["effort"]),
            "has_history": true,
            "prompt": s(&rep["quote"]),
            "summary": crate::db::ops::summary_text(sr),
            "activity": crate::db::ops::summary_text(sr),
            "device": dev,
            "started_at": rep["started_at"].as_i64().unwrap_or(0),
            "at": rep["at"].as_i64().unwrap_or(0),
            "updated": r["latest"].as_i64().unwrap_or_else(now),
        }));
    }

    // 2. Agentless secondary tasks (e.g. failed `launch_agent` tasks that errored before an agent row was created).
    let orphan_rows = hive.db.all(
        r#"select t.*
           from tasks t
           where (lower(trim(t.project))=lower(?1)
                  or (?2!='' and lower(trim(t.project))=lower(?2))
                  or (?3!='' and lower(rtrim(trim(t.project),'/'))=lower(?3)))
             and coalesce(t.agent_id,0)=0
             and t.id!=?4
             and t.status!='dropped'
             and coalesce(t.assignee,'agent')!='owner'
             and coalesce(t.mode,'worker')!='checklist'
             and coalesce(t.quote,'')!='Imported session'
           order by coalesce(t.updated, t.at, 0) desc, t.id desc
           limit 30"#,
        args!(canon, title, path, lead_tid),
    );
    for t in orphan_rows {
        let tid = t["id"].as_i64().unwrap_or(0);
        if tid <= 0 {
            continue;
        }
        let name = super::session_naming::clean_agent_topic(&s(&t["title"]));
        let log_txt = hive
            .db
            .get(
                "select text from log where task_id=? and who in ('agent','done','needs you','hive') and text not like '%{\"%' order by id desc limit 1",
                args!(tid),
            )
            .map(|l| s(&l["text"]))
            .unwrap_or_default();
        let (out_s, why_s, prog_s, need_s) = (
            s(&t["outcome"]),
            s(&t["why"]),
            s(&t["progress"]),
            s(&t["need"]),
        );
        let sr = first_nonempty(&[&log_txt, &out_s, &why_s, &prog_s, &need_s]);
        let is_err = crate::db::ops::is_needs_error_row(&t);
        let has_apr = crate::db::ops::has_pending_approval(hive, 0, tid);
        let nk = if has_apr { "owner" } else { crate::db::ops::row_needs_kind(&t, true) };
        let st = if is_err {
            "error".to_string()
        } else {
            s(&t["status"])
        };
        let human_req = st == "needs" && (has_apr || nk == "owner");
        out.push(json!({
            "id": format!("task-{tid}"),
            "kind": "project_subagent",
            "task_id": tid,
            "agent_id": 0,
            "name": if name.is_empty() { "Subagent".into() } else { name },
            "status": st,
            "needs_is_error": is_err,
            "needs_kind": nk,
            "has_pending_approval": has_apr,
            "human_required": human_req,
            "why": short(why_s.trim(), 320),
            "need": short(crate::db::ops::summary_text(&need_s), 500),
            "model": s(&t["model"]),
            "effort": s(&t["effort"]),
            "has_history": true,
            "prompt": s(&t["quote"]),
            "summary": crate::db::ops::summary_text(sr),
            "activity": crate::db::ops::summary_text(sr),
            "device": crate::api::task_device_label(&t, nodes),
            "updated": t["updated"].as_i64().or_else(|| t["at"].as_i64()).unwrap_or_else(now),
        }));
    }

    out
}

/// Loads full chronological logs for an `agent-<aid>` secondary project subagent.
pub fn agent_subagent_logs(hive: &Hive, aid: i64) -> Vec<Value> {
    let mut rows = hive.db.all(
        "select * from log where (agent_id=?1 or task_id in (select id from tasks where agent_id=?1 and coalesce(assignee,'agent')!='owner')) and who not in ('orchestrator','orchestrator input','session configuration','tool result','monitor') order by id limit 4000",
        args!(aid),
    );
    let proj_dir = hive.db.get("select id from tasks where agent_id=? and status!='dropped' order by id asc limit 1", args!(aid))
        .and_then(|t| { let f = hive.task_folder(t["id"].as_i64().unwrap_or(0)); let p = std::path::PathBuf::from(f); p.is_dir().then_some(p) });
    let mut git_cache = std::collections::HashMap::new();
    for r in &mut rows {
        hive_protocol::compact_log_row(r);
        crate::db::catchup_view::enrich_step_edit_fields(proj_dir.as_deref(), r, &mut git_cache);
    }
    if !rows.iter().any(|r| s(&r["who"]) == "owner") {
        if let Some(ft) = hive.db.get(
            "select id, quote, at from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status!='dropped' order by id asc limit 1",
            args!(aid),
        ) {
            let p = s(&ft["quote"]);
            if !p.trim().is_empty() {
                rows.insert(
                    0,
                    json!({"id": 0, "at": ft["at"], "task_id": ft["id"], "who": "owner", "text": p}),
                );
            }
        }
    }
    if !rows
        .iter()
        .any(|r| matches!(s(&r["who"]).as_str(), "agent" | "done" | "needs you" | "hive"))
    {
        if let Some(lt) = hive.db.get(
            "select id, updated, at, coalesce(why,'') as why, coalesce(need,'') as need, coalesce(outcome,'') as outcome from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and status!='dropped' order by updated desc, id desc limit 1",
            args!(aid),
        ) {
            let (out_s, why_s, need_s) = (s(&lt["outcome"]), s(&lt["why"]), s(&lt["need"]));
            let msg = if !why_s.trim().is_empty() && !need_s.trim().is_empty() {
                format!("{} Needs: {}", why_s.trim(), need_s.trim())
            } else {
                first_nonempty(&[&out_s, &why_s, &need_s]).trim().to_string()
            };
            if !msg.is_empty() {
                let nid = rows.last().and_then(|r| r["id"].as_i64()).unwrap_or(0) + 1;
                rows.push(json!({
                    "id": nid,
                    "at": lt["updated"].as_i64().or_else(|| lt["at"].as_i64()).unwrap_or_else(now),
                    "task_id": lt["id"],
                    "who": if !why_s.trim().is_empty() { "needs you" } else { "agent" },
                    "text": msg,
                }));
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    use std::sync::Arc;

    fn mk_hive(tag: &str) -> (Arc<Hive>, std::path::PathBuf) {
        let state = std::env::temp_dir().join(format!("hive-proj-lead-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&state).ok();
        std::fs::create_dir_all(&state).unwrap();
        let hive = Hive::new(
            Db::open(":memory:"),
            state.clone(),
            None,
            Engine::Codex { cmd: String::new(), env: vec![] },
            "dev".into(),
            String::new(),
        );
        (hive, state)
    }

    fn api_get_json(hive: &Arc<Hive>, path_and_q: &str) -> Value {
        let tok = "p".repeat(48);
        hive.db.run("insert or ignore into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), now()));
        let auth = format!("Bearer {tok}");
        let (path, qs) = path_and_q.split_once('?').unwrap_or((path_and_q, ""));
        let query: std::collections::HashMap<String, String> = qs
            .split('&')
            .filter_map(|p| p.split_once('=').map(|(k, v)| (k.into(), v.into())))
            .collect();
        let res = crate::api::handle(
            hive,
            crate::http::Req {
                method: "GET".into(),
                path: path.into(),
                query,
                headers: [("authorization".into(), auth)].into(),
                body: vec![],
                peer: "127.0.0.1".into(),
            },
        );
        assert_eq!(res.status, 200, "GET {path_and_q} returned {}", res.status);
        serde_json::from_slice(&res.body).unwrap()
    }

    fn get_state_json(hive: &Arc<Hive>) -> Value {
        api_get_json(hive, "/api/state")
    }

    #[test]
    fn named_project_resolves_one_lead_surfaces_secondary_as_subagent_and_attaches_new_workers() {
        let (hive, state) = mk_hive("core");
        let ts = now();
        hive.db.run(
            "insert into projects(slug,title,path,node,updated) values('alpha','Alpha','/tmp/alpha','mac',?)",
            args!(ts),
        );
        let a_lead = hive.db.run(
            "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','Alpha Lead','working','gemini-4-neon','high',?,?)",
            args!(ts, ts),
        );
        let a_sec = hive.db.run(
            "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','Alpha Helper','done','gemini-helium','low',?,?)",
            args!(ts - 5000, ts - 5000),
        );
        let t_lead = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Ship core engine','q1','[]','normal','working',?,'direct',?,?)",
            args!(a_lead, ts, ts),
        );
        let t_sec = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'alpha','Audit CSS spacing','q2','[]','normal','done',?,'direct',?,?)",
            args!(a_sec, ts - 5000, ts - 5000),
        );
        // Owner task inside same project & agent must never be counted as agent lead/subagent.
        let t_own = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'alpha','Review roadmap doc','q3','[]','normal','open',?,'checklist','owner',?,?)",
            args!(a_lead, ts + 1000, ts + 1000),
        );
        hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));
        hive.db.run("update agents set task_id=? where id=?", args!(t_sec, a_sec));
        hive.log(a_sec, t_sec, 0, "agent", "Audited 12 CSS rules.");

        assert_eq!(resolve_project_lead(&hive, "alpha"), Some((a_lead, t_lead)));
        assert_eq!(resolve_project_lead(&hive, "general"), None);
        assert_eq!(resolve_project_lead(&hive, ""), None);

        let lead_row = hive.db.get("select * from tasks where id=?", args!(t_lead)).unwrap();
        let secs = project_secondary_subagents(&hive, &lead_row, &[]);
        assert_eq!(secs.len(), 1);
        assert_eq!(secs[0]["id"], json!(format!("agent-{a_sec}")));
        assert_eq!(secs[0]["model"], json!("gemini-helium"));
        assert_eq!(secs[0]["effort"], json!("low"));
        let logs = agent_subagent_logs(&hive, a_sec);
        assert!(logs.iter().any(|l| s(&l["text"]).contains("Audited 12 CSS rules")));

        // Starting another direct session on the same named project attaches under lead_tid as a subagent.
        let spawned = hive
            .start_direct_session(&json!({"prompt": "Run perf benchmark", "project": "alpha", "folder": "/tmp/alpha"}))
            .unwrap();
        let req_ctx: Value = serde_json::from_str(&s(
            &hive.db.get("select context from requests where id=?", args!(spawned["request_id"].clone())).unwrap()["context"],
        ))
        .unwrap();
        assert_eq!(req_ctx["parent_task_id"].as_i64(), Some(t_lead));

        // Open tracked tasks prompt for lead must EXCLUDE owner task t_own!
        let instr = hive.instructions(&lead_row);
        assert!(!instr.contains(&format!("#{t_own}")), "owner task leaked into agent instructions: {instr}");

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn lead_agent_plus_five_errored_launch_agents_returns_single_lead_marks_subagents_and_surfaces_all() {
        let (hive, state) = mk_hive("five-errored");
        let ts = now();
        hive.db.run(
            "insert into projects(slug,title,path,node,updated) values('acme','Acme','/tmp/acme','mac',?)",
            args!(ts),
        );
        // Real canonical lead agent with multiple healthy tasks (even if currently idle/done!).
        let a_lead = hive.db.run(
            "insert into agents(task_id,kind,role,name,status,session_title,model,effort,at,updated) values(0,'claude','external','antigravity:lead-acme','idle','Fix Store Rejections','gemini-4-neon','high',?,?)",
            args!(ts - 20_000, ts - 20_000),
        );
        let mut lead_tids = Vec::new();
        for i in 0..4 {
            let tid = hive.db.run(
                "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'acme',?,'lead brief','[]','normal','done',?,'checklist',?,?)",
                args!(format!("Ship release milestone {}", i + 1), a_lead, ts - 30_000 + i * 1000, ts - 25_000 + i * 1000),
            );
            lead_tids.push(tid);
        }
        let t_lead = *lead_tids.last().unwrap();
        hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));

        // 5 legacy failed `launch_agent` runs on the same project with status='needs', needs_is_error=1,
        // parent_task_id=0, and NEWER timestamps than the real lead agent (mix of agent_id>0 and agent_id=NULL).
        let mut errored_tids = Vec::new();
        for i in 0..5 {
            let err_ts = ts + (i as i64 + 1) * 1000;
            let err_aid = if i < 3 {
                Some(hive.db.run(
                    "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'codex','worker',?,'idle','gpt-5','low',?,?)",
                    args!(format!("Failed helper {}", i + 1), err_ts, err_ts),
                ))
            } else {
                None
            };
            let tid = hive.db.run(
                "insert into tasks(request_id,project,title,quote,nodes,level,status,needs_is_error,why,need,agent_id,mode,at,updated) values(0,'acme',?,?,'[]','normal','needs',1,'Provider login expired','Sign in on Accounts or choose another AI provider.',?,'direct',?,?)",
                args!(format!("Failed launch worker {}", i + 1), format!("Run check {}", i + 1), err_aid, err_ts, err_ts),
            );
            if let Some(aid) = err_aid {
                hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
            }
            errored_tids.push(tid);
        }

        // 1. Canonical lead MUST be the real lead agent, NEVER any of the 5 errored launch_agent tasks.
        assert_eq!(resolve_project_lead(&hive, "acme"), Some((a_lead, t_lead)));

        // 2. `/api/state` annotates projects with lead_agent_id/lead_task_id AND marks ALL 5 secondary tasks
        //    as subagents under t_lead so top-level non-subagent agents in 'acme' == 1.
        let st = get_state_json(&hive);
        let acme = st["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| s(&p["slug"]) == "acme")
            .expect("acme project in /api/state");
        assert_eq!(acme["lead_agent_id"].as_i64(), Some(a_lead));
        assert_eq!(acme["lead_task_id"].as_i64(), Some(t_lead));

        let tasks = st["tasks"].as_array().unwrap();
        for &etid in &errored_tids {
            let row = tasks.iter().find(|t| t["id"].as_i64() == Some(etid)).expect("errored task present in state");
            assert_eq!(row["parent_task_id"].as_i64(), Some(t_lead), "errored task #{etid} must point to lead_task_id");
            assert_eq!(row["is_subagent"].as_bool(), Some(true), "errored task #{etid} must be flagged is_subagent=true");
        }
        let top_level_acme_agents: std::collections::HashSet<i64> = tasks
            .iter()
            .filter(|t| {
                s(&t["project"]) == "acme"
                    && s(&t["assignee"]) != "owner"
                    && t["is_subagent"] != true
                    && t["parent_task_id"].as_i64().unwrap_or(0) == 0
            })
            .map(|t| t["agent_id"].as_i64().unwrap_or(0))
            .collect();
        assert_eq!(top_level_acme_agents.len(), 1);
        assert!(top_level_acme_agents.contains(&a_lead));

        // 3. `project_secondary_subagents` surfaces ALL 5 errored secondary tasks under the lead agent!
        let lead_row = hive.db.get("select * from tasks where id=?", args!(t_lead)).unwrap();
        let secs = project_secondary_subagents(&hive, &lead_row, &[]);
        assert_eq!(secs.len(), 5, "all 5 errored secondary tasks must surface in project_secondary_subagents: {secs:?}");
        for &etid in &errored_tids {
            let hit = secs.iter().find(|x| x["task_id"].as_i64() == Some(etid)).expect("errored task in secondary subagents");
            assert_eq!(s(&hit["status"]), "error");
            assert!(s(&hit["summary"]).contains("Provider login expired"));
        }

        // 4. Even when the lead agent is `done`, any new `start_direct_session` / `launch_agent` on 'acme'
        //    still attaches under `t_lead` instead of spawning a second top-level agent!
        let new_launch = hive
            .start_direct_session(&json!({"title": "Post-deploy smoke", "prompt": "Check prod health", "project": "acme"}))
            .unwrap();
        let new_ctx: Value = serde_json::from_str(&s(
            &hive.db.get("select context from requests where id=?", args!(new_launch["request_id"].clone())).unwrap()["context"],
        ))
        .unwrap();
        assert_eq!(new_ctx["parent_task_id"].as_i64(), Some(t_lead));

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn owner_tasks_never_pollute_agent_task_count_session_title_or_lead_selection() {
        let (hive, state) = mk_hive("owner-isolation");
        let ts = now();
        hive.db.run(
            "insert into projects(slug,title,path,node,updated) values('beacon','Beacon','/tmp/beacon','mac',?)",
            args!(ts),
        );
        // Project containing ONLY owner tasks must never resolve a Lead Agent.
        let orphan_owner = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon','Sign vendor contract','Sign vendor contract','[]','normal','open',0,'worker','owner',?,?)",
            args!(ts, ts),
        );
        assert_eq!(resolve_project_lead(&hive, "beacon"), None);

        // Now add a real agent with an earlier-ID owner task + 1 real agent task + 12 more owner tasks
        // attached to the same agent_id. If owner tasks leaked into session_title derivation, the earlier
        // owner task ("Personal Contract Signoff") would hijack the title; if they leaked into
        // agent_task_count (1 + 13 = 14 >= 12), resolve_agent_session_title would flip "API Specification"
        // to the project label "Beacon".
        let a_lead = hive.db.run(
            "insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','worker','Beacon Worker','working','gemini-4-neon','medium',?,?)",
            args!(ts, ts),
        );
        let earlier_owner = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon','Personal Contract Signoff','Sign off contract','[]','normal','open',?,'direct','owner',?,?)",
            args!(a_lead, ts - 2000, ts - 2000),
        );
        let t_agent = hive.db.run(
            "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon','API Specification','API Specification','[]','normal','working',?,'direct','agent',?,?)",
            args!(a_lead, ts, ts),
        );
        hive.db.run("update agents set task_id=? where id=?", args!(t_agent, a_lead));
        let mut owner_tids = vec![orphan_owner, earlier_owner];
        for i in 0..12 {
            let ot = hive.db.run(
                "insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,assignee,at,updated) values(0,'beacon',?,?,'[]','normal','open',?,'checklist','owner',?,?)",
                args!(format!("Owner approval step {}", i + 1), format!("Step {}", i + 1), a_lead, ts + (i as i64 + 1) * 500, ts + (i as i64 + 1) * 500),
            );
            owner_tids.push(ot);
        }

        // Lead selection must pick the single real agent task, ignoring all 14 owner tasks.
        assert_eq!(resolve_project_lead(&hive, "beacon"), Some((a_lead, t_agent)));

        // Worker spawned on a named project that already has a lead must get role="subagent",
        // while a worker in "general" or a project without a lead gets role="worker".
        assert_eq!(worker_role_for_task(&hive, &json!({"request_id": 0, "project": "beacon"})), "subagent");
        assert_eq!(worker_role_for_task(&hive, &json!({"request_id": 0, "project": "general"})), "worker");
        assert_eq!(worker_role_for_task(&hive, &json!({"request_id": 0, "project": "fresh-proj"})), "worker");

        // `/api/state`: agent_task_count must be 1 (NOT 14!), and session_title must ignore earlier_owner,
        // staying "API Specification".
        let st = get_state_json(&hive);
        let tasks = st["tasks"].as_array().unwrap();
        let agent_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_agent)).unwrap();
        assert_eq!(s(&agent_row["session_title"]), "API Specification");
        assert_eq!(agent_row["is_subagent"].as_bool(), Some(false));

        // Personal assignee='owner' tasks are excluded from `/api/state` and `/api/state?view=popup`, and `/api/owner-tasks` is retired (404).
        for &otid in &owner_tids {
            assert!(!tasks.iter().any(|t| t["id"].as_i64() == Some(otid)), "personal assignee='owner' task must be excluded from /api/state");
        }
        let tok = "p".repeat(48);
        hive.db.run("insert or ignore into tokens(hash,node,node_id,at) values(?,'owner','',?)", args!(crate::api::hash(&tok), now()));
        let owner_res = crate::api::handle(&hive, crate::http::Req { method: "GET".into(), path: "/api/owner-tasks".into(), query: Default::default(), headers: [("authorization".into(), format!("Bearer {tok}"))].into(), body: vec![], peer: "127.0.0.1".into() });
        assert_eq!(owner_res.status, 404);
        let popup_res = api_get_json(&hive, "/api/state?view=popup");
        assert!(
            popup_res["tasks"].as_array().unwrap().iter().all(|t| s(&t["assignee"]) != "owner"),
            "owner tasks must never appear in /api/state?view=popup"
        );

        // Owner tasks must NEVER appear in `project_secondary_subagents`.
        let lead_row = hive.db.get("select * from tasks where id=?", args!(t_agent)).unwrap();
        assert!(project_secondary_subagents(&hive, &lead_row, &[]).is_empty());

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn duplicate_session_agents_merge_and_healthy_external_project_tasks_stay_visible() {
        let (hive, state) = mk_hive("dedup-ext");
        let ts = now();
        hive.db.run("insert into projects(slug,title,path,node,updated) values('glyph','Glyph','/tmp/glyph','mac',?)", args!(ts));
        let sess = "antigravity:6cc30e38-fd29-4164-bb87-1ae6f2d4161c";
        let a_worker = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker',?,'done',?,?)", args!(sess, ts - 10_000, ts - 5000));
        let a_dup = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external',?,'done',?,?)", args!(sess, ts - 3000, ts));
        let t_old1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'glyph','Older work 1','q','[]','normal','done',?,'checklist',?,?)", args!(a_worker, ts - 9000, ts - 9000));
        let t_old2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'glyph','Older work 2','q','[]','normal','open',?,'checklist',?,?)", args!(a_worker, ts - 8000, ts - 8000));
        let t_brk = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(0,'glyph','Full K1 breakdown','q','[]','normal','done',?,'external','Full breakdown saved',?,?)", args!(a_dup, ts - 1000, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(t_old2, a_worker));
        hive.db.run("update agents set task_id=? where id=?", args!(t_brk, a_dup));
        hive.log(a_dup, t_brk, 0, "done", "Full breakdown saved");

        assert_eq!(merge_duplicate_session_agents(&hive), 1);
        assert!(hive.db.get("select id from agents where id=?", args!(a_dup)).is_none());
        assert_eq!(hive.db.get("select agent_id from tasks where id=?", args!(t_brk)).unwrap()["agent_id"].as_i64(), Some(a_worker));
        assert_eq!(s(&hive.db.get("select role from agents where id=?", args!(a_worker)).unwrap()["role"]), "external");
        let t_next = hive.try_add_task(0, &json!({"title":"Follow-up profit ranking","quote":"rank","project":"glyph","mode":"external","agent":sess})).unwrap();
        assert_eq!(hive.db.get("select agent_id from tasks where id=?", args!(t_next)).unwrap()["agent_id"].as_i64(), Some(a_worker));
        assert!(t_old1 > 0);

        let a_ext2 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude','external','antigravity:99999999-aaaa-bbbb-cccc-111111111111','done',?,?)", args!(ts, ts));
        let t_ext2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(0,'glyph','Second chat breakdown','q','[]','normal','done',?,'external','Saved here',?,?)", args!(a_ext2, ts, ts));
        let a_err = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Failed launch','idle',?,?)", args!(ts, ts));
        let t_err = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,needs_is_error,why,agent_id,mode,at,updated) values(0,'glyph','Failed launch','q','[]','normal','needs',1,'Auth error',?,'direct',?,?)", args!(a_err, ts, ts));
        let st = get_state_json(&hive);
        let tasks = st["tasks"].as_array().unwrap();
        assert_eq!(tasks.iter().find(|t| t["id"].as_i64() == Some(t_ext2)).unwrap()["is_subagent"].as_bool(), Some(false));
        assert_eq!(tasks.iter().find(|t| t["id"].as_i64() == Some(t_err)).unwrap()["is_subagent"].as_bool(), Some(true));
        let lead_row = hive.db.get("select * from tasks where id=?", args!(t_next)).unwrap();
        let secs = project_secondary_subagents(&hive, &lead_row, &[]);
        assert!(secs.iter().any(|x| x["task_id"].as_i64() == Some(t_err)));
        assert!(!secs.iter().any(|x| x["task_id"].as_i64() == Some(t_ext2)));

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn subagent_checklist_tasks_always_carry_is_subagent_true_in_state() {
        let (hive, state) = mk_hive("subagent-checklist");
        let ts = now();
        hive.db.run("insert into projects(slug,title,path,node,updated) values('nova','Nova','/tmp/nova','mac',?)", args!(ts));
        let a_lead = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Nova Lead','working',?,?)", args!(ts, ts));
        let t_lead = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'nova','Lead work','Lead work','[\"vm\"]','normal','working',?,'direct',?,?)", args!(a_lead, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(t_lead, a_lead));

        let a_sub_named = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','Named Sub','working',?,?)", args!(ts, ts));
        let t_sub_ck_named = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'nova','Internal sub step','Internal sub step','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(a_sub_named, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(t_sub_ck_named, a_sub_named));

        let a_sub_gen = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','subagent','General Sub','working',?,?)", args!(ts, ts));
        let t_sub_ck_gen = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'general','General sub step','General sub step','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(a_sub_gen, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(t_sub_ck_gen, a_sub_gen));

        let st = get_state_json(&hive);
        let tasks = st["tasks"].as_array().unwrap();
        let lead_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_lead)).unwrap();
        let sub_named_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_sub_ck_named)).unwrap();
        let sub_gen_row = tasks.iter().find(|t| t["id"].as_i64() == Some(t_sub_ck_gen)).unwrap();
        assert_eq!(lead_row["is_subagent"].as_bool(), Some(false));
        assert_eq!(sub_named_row["is_subagent"].as_bool(), Some(true), "named-project subagent checklist task must have is_subagent=true");
        assert_eq!(sub_gen_row["is_subagent"].as_bool(), Some(true), "general-project subagent checklist task must have is_subagent=true");

        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn dedupe_projects_and_case_insensitive_writes_prevent_duplicate_hive_rows() {
        let (hive, state) = mk_hive("dedupe-hive");
        let ts = now();
        hive.db.run("insert into projects(slug,title,path,node,status,updated) values('hive','hive','/Users/you/hive','mac','active',?)", args!(ts - 5_000));
        hive.db.run("insert into projects(slug,title,path,node,status,updated) values('Hive','Hive','','vm','active',?)", args!(ts - 1_000));
        hive.db.run("insert into projects(slug,title,path,node,status,updated) values('/opt/hive','hive','/opt/hive','vm','active',?)", args!(ts));
        let t_cap = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'Hive','Cap task','q','done',?,?)", args!(ts, ts));
        let t_path = hive.db.run("insert into tasks(request_id,project,title,quote,status,at,updated) values(0,'/opt/hive','Path task','q','done',?,?)", args!(ts, ts));

        assert_eq!(dedupe_projects(&hive), 2);
        assert_eq!(hive.db.all("select slug from projects where lower(slug)='hive' or slug like '%hive%'", &[]).len(), 1);
        assert_eq!(s(&hive.db.get("select project from tasks where id=?", args!(t_cap)).unwrap()["project"]), "hive");
        assert_eq!(s(&hive.db.get("select project from tasks where id=?", args!(t_path)).unwrap()["project"]), "hive");

        // Case-variant writes & outcomes never re-introduce a second `Hive` row.
        crate::ops::touch_project(&hive, "Hive", &json!(["vm"]));
        crate::ops::upsert_project_full(&hive, crate::ops::Actor::owner(), "HIVE", "Hive", "Summary", None, (None, None)).unwrap();
        crate::ops::record_project_outcome(&hive, "/opt/hive", t_path, "Path task", "Done cleanly");
        let listed = crate::ops::list_projects(&hive);
        let hive_rows: Vec<&Value> = listed.iter().filter(|p| s(&p["slug"]).eq_ignore_ascii_case("hive")).collect();
        assert_eq!(hive_rows.len(), 1, "must never emit duplicate hive project rows: {listed:?}");
        assert_eq!(s(&hive_rows[0]["slug"]), "hive");
        std::fs::remove_dir_all(state).ok();
    }

    #[test]
    fn annotate_projects_with_leads_matches_resolve_project_lead_in_batch() {
        let (hive, state) = mk_hive("batch-leads");
        let ts = now();
        hive.db.run("insert into projects(slug,title,path,node,updated) values('alpha','Alpha App','/tmp/alpha','mac',?)", args!(ts));
        hive.db.run("insert into projects(slug,title,path,node,updated) values('beta','Beta Tool','/tmp/beta','mac',?)", args!(ts));
        let a1 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Alpha Lead','working',?,?)", args!(ts, ts));
        let a_err = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','Alpha Errored','idle',?,?)", args!(ts, ts));
        let a2 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Beta Lead','idle',?,?)", args!(ts, ts));
        let a3 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Gamma Inferred','idle',?,?)", args!(ts, ts));
        let t1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'/tmp/alpha/','Alpha path task','q','[]','normal','working',?,'direct',?,?)", args!(a1, ts, ts));
        let _t_err = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,needs_is_error,why,agent_id,mode,at,updated) values(0,'alpha','Errored launch','q','[]','normal','needs',1,'boom',?,'direct',?,?)", args!(a_err, ts + 100, ts + 100));
        let t2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'Beta Tool','Beta title task','q','[]','normal','open',?,'direct',?,?)", args!(a2, ts, ts));
        let t3 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(0,'gamma','Inferred task','q','[]','normal','done',?,'direct',?,?)", args!(a3, ts, ts));

        let mut projs = vec![
            json!({"slug":"alpha","title":"Alpha App","path":"/tmp/alpha"}),
            json!({"slug":"beta","title":"Beta Tool","path":"/tmp/beta"}),
            json!({"slug":"gamma","title":"gamma","path":""}),
            json!({"slug":"general","title":"General","path":""}),
        ];
        let map = annotate_projects_with_leads(&hive, &mut projs);
        assert_eq!(map.get("alpha"), Some(&(a1, t1)));
        assert_eq!(map.get("beta"), Some(&(a2, t2)));
        assert_eq!(map.get("gamma"), Some(&(a3, t3)));
        assert_eq!(map.get("general"), None);
        assert_eq!(resolve_project_lead(&hive, "alpha"), Some((a1, t1)));
        assert_eq!(resolve_project_lead(&hive, "beta"), Some((a2, t2)));
        assert_eq!(resolve_project_lead(&hive, "gamma"), Some((a3, t3)));
        assert_eq!(hive.db.get("select lead_agent_id from projects where slug='alpha'", &[]).unwrap()["lead_agent_id"].as_i64(), Some(a1));

        std::fs::remove_dir_all(state).ok();
    }
}
