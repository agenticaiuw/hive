//! Project registry listing, archiving, outcome rollups, done-read marking, and task receipts.

use crate::db::ops::{folder_basename, is_named_project, Actor};
use crate::{args, db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn archived_project_keys(hive: &Hive) -> HashSet<String> {
    let norm_p = |raw: &str| crate::db::canonical_folder(raw).trim_end_matches('/').to_ascii_lowercase();
    let mut keys = HashSet::new();
    for r in hive.db.all("select slug, coalesce(path,'') as path from projects where coalesce(status,'active')='archived'", &[]) {
        let slug = s(&r["slug"]).trim().to_ascii_lowercase();
        if !slug.is_empty() { keys.insert(slug); }
        let p = norm_p(&s(&r["path"]));
        if !p.is_empty() { keys.insert(p); }
    }
    keys
}

pub fn archive_project(hive: &Hive, raw_slug: &str) -> Result<Value, String> {
    let raw = raw_slug.trim();
    if raw.is_empty() { return Err("Give a project slug.".into()); }
    let norm_p = |p: &str| crate::db::canonical_folder(p).trim_end_matches('/').to_ascii_lowercase();
    let raw_norm = norm_p(raw);
    let existing = hive.db.get("select slug, title, path from projects where lower(slug)=lower(?)", args!(raw))
        .or_else(|| {
            (!raw_norm.is_empty()).then(|| {
                hive.db.all("select slug, title, path from projects where trim(coalesce(path,''))!=''", &[])
                    .into_iter()
                    .find(|r| norm_p(&s(&r["path"])) == raw_norm)
            }).flatten()
        });
    let slug = existing.as_ref().map(|r| s(&r["slug"])).filter(|x| !x.is_empty()).unwrap_or_else(|| raw.to_string());
    let title = existing.as_ref().map(|r| s(&r["title"])).filter(|x| !x.is_empty()).unwrap_or_else(|| {
        let b = folder_basename(&slug);
        if !b.is_empty() { b } else { slug.clone() }
    });
    let path = existing.as_ref().map(|r| s(&r["path"])).unwrap_or_else(|| {
        if slug.contains('/') || slug.contains('\\') { crate::db::canonical_folder(&slug) } else { String::new() }
    });
    let ts = now();
    hive.db.run(
        "insert into projects(slug,title,summary,default_nodes,path,node,status,updated) values(?,?,'','[]',?,'','archived',?) on conflict(slug) do update set status='archived', updated=excluded.updated",
        args!(slug.clone(), title, path, ts),
    );
    hive.bump();
    Ok(json!({"ok": true, "slug": slug, "status": "archived"}))
}

pub fn list_projects(hive: &Hive) -> Vec<Value> {
    let norm_p = |raw: &str| crate::db::canonical_folder(raw).trim_end_matches('/').to_ascii_lowercase();
    let archived = archived_project_keys(hive);
    let mut rows = hive.db.all("select * from projects where coalesce(status,'active')!='archived' order by updated desc, slug asc limit 50", &[]);
    let known: HashSet<String> = rows.iter().map(|r| s(&r["slug"]).to_ascii_lowercase()).collect();
    for r in hive.db.all("select project, max(updated) as updated from tasks where trim(project)!='' and status!='dropped' group by project order by updated desc limit 30", &[]) {
        let slug = s(&r["project"]).trim().to_string();
        let low = slug.to_ascii_lowercase();
        if !slug.is_empty()
            && is_named_project(&slug)
            && !known.contains(&low)
            && !archived.contains(&low)
            && !archived.contains(&norm_p(&slug))
            && !hive_protocol::is_ephemeral_workspace_dir(&slug)
        {
            rows.push(json!({"slug":slug,"title":slug,"summary":"","default_nodes":"[]","path":"","status":"active","updated":r["updated"]}));
        }
    }
    let mut task_folders: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for r in hive.db.all(
        "select lower(trim(t.project)) as proj, trim(coalesce(json_extract(r.context,'$.folder'),'')) as folder from tasks t join requests r on r.id=t.request_id where trim(coalesce(t.project,''))!='' and trim(coalesce(json_extract(r.context,'$.folder'),''))!='' and t.status!='dropped' order by t.updated desc, t.id desc limit 200",
        &[],
    ) {
        let (proj, folder) = (s(&r["proj"]), crate::db::canonical_folder(&s(&r["folder"])));
        if !proj.is_empty() && !folder.is_empty() && !hive_protocol::is_ephemeral_workspace_dir(&folder) {
            task_folders.entry(proj).or_insert(folder);
        }
    }
    let mut path_to_slug: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut named_slugs: HashSet<String> = HashSet::new();
    for row in &rows {
        let slug = s(&row["slug"]).trim().to_string();
        if !slug.contains('/') && !slug.contains('\\') {
            named_slugs.insert(slug.to_ascii_lowercase());
            let p = norm_p(&s(&row["path"]));
            if !p.is_empty() { path_to_slug.insert(p, slug.to_ascii_lowercase()); }
        }
    }
    let mut out = Vec::with_capacity(rows.len());
    let mut seen_slugs: HashSet<String> = HashSet::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    for mut row in rows {
        let slug = s(&row["slug"]).trim().to_string();
        let slug_low = slug.to_ascii_lowercase();
        if !crate::hive::project_lead::is_named_project(&slug) || hive_protocol::is_ephemeral_workspace_dir(&slug) || !seen_slugs.insert(slug_low.clone()) {
            continue;
        }
        let mut path = crate::db::canonical_folder(&s(&row["path"]));
        if path.is_empty() {
            if let Some(tf) = task_folders.get(&slug_low) {
                let tf_norm = norm_p(tf);
                let tf_base = folder_basename(tf).to_ascii_lowercase();
                let owned_by_other = path_to_slug.get(&tf_norm).is_some_and(|owner| owner != &slug_low)
                    || (!tf_base.is_empty() && tf_base != slug_low && named_slugs.contains(&tf_base));
                if !owned_by_other {
                    path = tf.clone();
                    row["path"] = json!(path);
                }
            }
        }
        let np = norm_p(&path);
        if !np.is_empty() && !seen_paths.insert(np) { continue; }
        let vm_path = hive.project_dir(&slug).ok().filter(|p| p.is_dir())
            .or_else(|| slug.eq_ignore_ascii_case("hive").then(|| hive.repo.clone()).flatten().filter(|p| p.is_dir()))
            .or_else(|| (!path.is_empty() && std::path::Path::new(&path).is_dir()).then(|| std::path::PathBuf::from(&path)))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let has_folder = !path.trim().is_empty() || !vm_path.is_empty();
        let folder_base = if !path.is_empty() {
            folder_basename(&path)
        } else if !vm_path.is_empty() {
            folder_basename(&vm_path)
        } else { String::new() };
        if !folder_base.is_empty() { row["title"] = json!(folder_base); }
        row["vm_path"] = json!(vm_path);
        row["has_folder"] = json!(has_folder);
        out.push(row);
    }
    out
}

pub fn mark_all_done_read(hive: &Hive, project: &str, agent_id: i64) -> Value {
    let ts = now().max(1);
    let trimmed = project.trim();
    let (canon, title, path) = if !trimmed.is_empty() {
        crate::hive::project_lead::project_aliases(hive, trimmed)
    } else {
        (String::new(), String::new(), String::new())
    };
    let use_project_scope = !canon.is_empty()
        && (agent_id <= 0
            || crate::hive::project_lead::resolve_project_lead(hive, &canon)
                .is_some_and(|(lead_aid, _)| lead_aid == agent_id));
    let unread_cond = "(coalesce(reviewed_at,0)<=0 or reviewed_at<max(coalesce(updated,0),coalesce(completed_at,0),coalesce(outcome_at,0)))";
    let affected = if use_project_scope {
        hive.db.all(
            &format!("select id from tasks where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond} and (lower(trim(coalesce(project,'')))=lower(?1) or (?2!='' and lower(trim(coalesce(project,'')))=lower(?2)) or (?3!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?3)) or (?4>0 and agent_id=?4))"),
            args!(canon.clone(), title.clone(), path.clone(), agent_id),
        )
    } else if agent_id > 0 {
        hive.db.all(&format!("select id from tasks where agent_id=? and status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"), args!(agent_id))
    } else {
        hive.db.all(&format!("select id from tasks where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"), &[])
    };
    let count = affected.len();
    if count > 0 {
        if use_project_scope {
            hive.db.run(
                &format!("update tasks set reviewed_at=max(coalesce(updated,1),coalesce(completed_at,0),coalesce(outcome_at,0),?1), checked_at=max(coalesce(checked_at,0),?1) where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond} and (lower(trim(coalesce(project,'')))=lower(?2) or (?3!='' and lower(trim(coalesce(project,'')))=lower(?3)) or (?4!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?4)) or (?5>0 and agent_id=?5))"),
                args!(ts, canon, title, path, agent_id),
            );
        } else if agent_id > 0 {
            hive.db.run(&format!("update tasks set reviewed_at=max(coalesce(updated,1),coalesce(completed_at,0),coalesce(outcome_at,0),?), checked_at=max(coalesce(checked_at,0),?) where agent_id=? and status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"), args!(ts, ts, agent_id));
        } else {
            hive.db.run(&format!("update tasks set reviewed_at=max(coalesce(updated,1),coalesce(completed_at,0),coalesce(outcome_at,0),?), checked_at=max(coalesce(checked_at,0),?) where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"), args!(ts, ts));
        }
        hive.bump();
    }
    json!({"ok": true, "updated": count, "reviewed_at": ts})
}

pub fn upsert_project_full(
    hive: &Hive, actor: Actor, slug: &str, title: &str, summary: &str,
    default_nodes: Option<&Value>, loc: (Option<&str>, Option<&str>),
) -> Result<Value, String> {
    crate::db::ops::upsert_project_full_db(&hive.db, actor, slug, title, summary, default_nodes, loc)
}

pub fn touch_project(hive: &Hive, slug: &str, nodes: &Value) {
    let raw = slug.trim();
    if !is_named_project(raw) || hive_protocol::is_ephemeral_workspace_dir(raw) { return; }
    let slug = hive.db.get("select slug from projects where lower(slug)=lower(?) limit 1", args!(raw)).map(|r| s(&r["slug"])).filter(|x| !x.is_empty()).unwrap_or_else(|| raw.to_string());
    let ns = if nodes.is_array() { nodes.to_string() } else { "[]".into() };
    hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,'',?,'active',?) on conflict(slug) do update set updated=excluded.updated", args!(slug.clone(), slug, ns, now()));
}

pub fn record_project_outcome(hive: &Hive, project: &str, task_id: i64, title: &str, outcome: &str) {
    let canon = crate::hive::project_lead::canonical_project_slug(hive, project);
    let slug = canon.trim();
    if !is_named_project(slug) || hive_protocol::is_ephemeral_workspace_dir(slug) { return; }
    let slug = hive.db.get("select slug from projects where lower(slug)=lower(?) limit 1", args!(slug)).map(|r| s(&r["slug"])).filter(|x| !x.is_empty()).unwrap_or_else(|| slug.to_string());
    let existing = hive.db.get("select summary from projects where slug=?", args!(slug.clone())).map(|r| s(&r["summary"])).unwrap_or_default();
    let mut parts: Vec<String> = existing.split(" | ").map(str::trim).filter(|p| !p.is_empty()).map(String::from).collect();
    parts.push(format!("#{task_id} {}: {}", short(title.trim(), 60), short(outcome.trim(), 160)));
    if parts.len() > 3 { parts = parts.split_off(parts.len() - 3); }
    hive.db.run("insert into projects(slug,title,summary,default_nodes,status,updated) values(?,?,?,'[]','active',?) on conflict(slug) do update set summary=excluded.summary,updated=excluded.updated",
        args!(slug.clone(), slug, short(&parts.join(" | "), 480), now()));
}

pub fn resolve_project(hive: &Hive, folder: &str, project: &str) -> String {
    crate::db::ops::resolve_project_db(&hive.db, folder, project)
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
        "task_id": task_id, "status": s(&aid["status"]),
        "tool_calls": calls["total"].as_i64().unwrap_or(0) + tool_logs["total"].as_i64().unwrap_or(0),
        "tool_errors": calls["errors"].as_i64().unwrap_or(0),
        "approvals_used": aprs["used"].as_i64().unwrap_or(0), "approvals_pending": aprs["pending"].as_i64().unwrap_or(0),
        "checks_passed": checks["passed"].as_i64().unwrap_or(0), "checks_failed": checks["failed"].as_i64().unwrap_or(0),
        "diff_stat": diff_stat, "context_inject": context_inject, "elapsed_sec": elapsed_s,
    })
}
