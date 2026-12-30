//! External-session agent deduplication, project-row deduplication, and alias lookup.
use crate::args;
use crate::domain::project::is_named_project;
use crate::hive::Hive;
use hive_protocol::str_val as s;
use serde_json::Value;
use std::collections::HashMap;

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

pub(super) fn norm_path(raw: &str) -> String {
    let t = raw.trim();
    if t.len() > 1 {
        t.trim_end_matches('/').to_string()
    } else {
        t.to_string()
    }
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

pub(super) fn first_nonempty<'a>(items: &[&'a str]) -> &'a str {
    items
        .iter()
        .copied()
        .find(|x| !x.trim().is_empty())
        .unwrap_or("")
}
