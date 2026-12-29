use crate::{db::now, hive::{list, Hive}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

pub use super::approvals::*;
pub use super::rules_ops::*;
pub use super::voice_tts::*;
pub use hive_protocol::rules::format_rules_organized;

pub const MAX_HANDOFF_HOPS: i64 = 2;
pub const MAX_HELP_PER_TASK: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { Owner, Orchestrator, Worker }

#[derive(Clone, Copy, Debug)]
pub struct Actor { pub role: Role, pub agent_id: i64, pub task_id: i64 }

impl Actor {
    pub fn owner() -> Self { Self { role: Role::Owner, agent_id: 0, task_id: 0 } }
    pub fn orchestrator() -> Self { Self { role: Role::Orchestrator, agent_id: 0, task_id: 0 } }
    pub fn worker(agent_id: i64, task_id: i64) -> Self { Self { role: Role::Worker, agent_id, task_id } }
    pub fn is_control_plane(self) -> bool { matches!(self.role, Role::Owner | Role::Orchestrator) }
}

fn folder_basename(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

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
        if !folder_base.is_empty() {
            row["title"] = json!(folder_base);
        }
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
    let unread_cond = "(coalesce(reviewed_at,0)<=0 or reviewed_at<coalesce(updated,0))";
    let affected = if use_project_scope {
        hive.db.all(
            &format!("select id from tasks where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond} and (lower(trim(coalesce(project,'')))=lower(?1) or (?2!='' and lower(trim(coalesce(project,'')))=lower(?2)) or (?3!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?3)) or (?4>0 and agent_id=?4))"),
            args!(canon.clone(), title.clone(), path.clone(), agent_id),
        )
    } else if agent_id > 0 {
        hive.db.all(
            &format!("select id from tasks where agent_id=? and status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"),
            args!(agent_id),
        )
    } else {
        hive.db.all(
            &format!("select id from tasks where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"),
            &[],
        )
    };
    let count = affected.len();
    if count > 0 {
        if use_project_scope {
            hive.db.run(
                &format!("update tasks set reviewed_at=max(coalesce(updated,1),?1), checked_at=max(coalesce(checked_at,0),?1) where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond} and (lower(trim(coalesce(project,'')))=lower(?2) or (?3!='' and lower(trim(coalesce(project,'')))=lower(?3)) or (?4!='' and lower(rtrim(trim(coalesce(project,'')),'/'))=lower(?4)) or (?5>0 and agent_id=?5))"),
                args!(ts, canon, title, path, agent_id),
            );
        } else if agent_id > 0 {
            hive.db.run(
                &format!("update tasks set reviewed_at=max(coalesce(updated,1),?), checked_at=max(coalesce(checked_at,0),?) where agent_id=? and status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"),
                args!(ts, ts, agent_id),
            );
        } else {
            hive.db.run(
                &format!("update tasks set reviewed_at=max(coalesce(updated,1),?), checked_at=max(coalesce(checked_at,0),?) where status='done' and coalesce(assignee,'agent')!='owner' and {unread_cond}"),
                args!(ts, ts),
            );
        }
        hive.bump();
    }
    json!({"ok": true, "updated": count, "reviewed_at": ts})
}

pub fn upsert_project_full(
    hive: &Hive, actor: Actor, slug: &str, title: &str, summary: &str,
    default_nodes: Option<&Value>, loc: (Option<&str>, Option<&str>),
) -> Result<Value, String> {
    let (path, node) = loc;
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can manage projects.".into()); }
    let raw_slug = slug.trim();
    if raw_slug.is_empty() { return Err("Give a project slug.".into()); }
    let ex = hive.db.get("select * from projects where lower(slug)=lower(?) order by case when slug=? then 0 else 1 end, updated desc limit 1", args!(raw_slug, raw_slug));
    let slug = ex.as_ref().map(|r| s(&r["slug"])).filter(|x| !x.is_empty()).unwrap_or_else(|| raw_slug.to_string());
    let get = |k: &str| ex.as_ref().map(|r| s(&r[k])).unwrap_or_default();
    let (path, node) = (
        path.map(|p| p.trim().to_string()).unwrap_or_else(|| get("path")),
        node.map(|n| n.trim().to_string()).unwrap_or_else(|| get("node")),
    );
    let folder_base = folder_basename(&path);
    let title = if !folder_base.is_empty() {
        folder_base
    } else if !title.trim().is_empty() {
        title.trim().to_string()
    } else {
        let t = get("title");
        if t.is_empty() { slug.clone() } else { t }
    };
    let summary = if !summary.trim().is_empty() { short(summary.trim(), 500) } else { get("summary") };
    let nodes = default_nodes.filter(|v| v.is_array()).cloned()
        .unwrap_or_else(|| serde_json::from_str(&get("default_nodes")).unwrap_or(json!([])));
    hive.db.run("insert into projects(slug,title,summary,default_nodes,path,node,status,updated) values(?,?,?,?,?,?,'active',?) on conflict(slug) do update set title=excluded.title,summary=excluded.summary,default_nodes=excluded.default_nodes,path=excluded.path,node=excluded.node,status='active',updated=excluded.updated",
        args!(slug.clone(), title, summary, nodes.to_string(), path, node, now()));
    hive.bump();
    Ok(hive.db.get("select * from projects where slug=?", args!(slug.clone())).unwrap_or(json!({"slug":slug})))
}

pub fn is_named_project(p: &str) -> bool {
    let t = p.trim();
    !t.contains('/') && !t.contains('\\') && crate::hive::project_lead::is_named_project(t)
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
    let p = project.trim();
    let projs = hive.db.all("select slug, title, path from projects where coalesce(status,'active')!='archived'", &[]);
    if is_named_project(p) && !hive_protocol::is_ephemeral_workspace_dir(p) {
        return crate::hive::project_lead::canonical_project_slug_from_list(p, &projs);
    }
    let resolve_path = |raw: &str| -> String {
        let raw = raw.trim();
        if raw.is_empty() || hive_protocol::is_ephemeral_workspace_dir(raw) { return String::new(); }
        if let Some(r) = projs.iter().find(|r| !s(&r["path"]).trim().is_empty() && is_named_project(&s(&r["slug"])) && crate::db::folder_matches(raw, &s(&r["path"]))) { return s(&r["slug"]); }
        let via = crate::hive::project_lead::canonical_project_slug_from_list(raw, &projs);
        if is_named_project(&via) { return via; }
        let inf = crate::db::infer_project_from_folder(&if raw.contains('\\') { raw.replace('\\', "/") } else { raw.to_string() });
        if is_named_project(&inf) { crate::hive::project_lead::canonical_project_slug_from_list(&inf, &projs) } else { String::new() }
    };
    if p.contains('/') || p.contains('\\') { let r = resolve_path(p); if !r.is_empty() { return r; } }
    resolve_path(folder)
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

pub fn delete_rule(hive: &Hive, actor: Actor, id: i64) -> Result<(), String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can delete rules.".into()); }
    hive.db.run("update rules set active=0, archived_at=case when coalesce(archived_at,0)=0 then ? else archived_at end where id=?", args!(now(), id));
    crate::db::manager::prune_stale_decisions(hive); hive.bump(); Ok(())
}
pub fn set_page_code(hive: &Hive, rule: i64, css: &str, js: &str) -> Result<String, String> {
    hive.db.get("select id from rules where id=? and active=1 and scope like 'site:%'", args!(rule)).ok_or("give the id of an active site rule (R12 is 12)")?;
    hive.db.run("update rules set code=? where id=?", args!(json!({"css":css,"js":js}).to_string(), rule));
    hive.bump(); Ok("Saved Meta-extension: browsers apply it on that site's next page load.".into())
}

fn is_coding_workspace_memory_query(hive: &Hive, a: &Value) -> bool {
    if a["include_personal"] == true { return false; }
    let kind = { let k = s(&a["kind"]); if !k.trim().is_empty() { k } else { s(&a["tier"]) } }.trim().to_ascii_lowercase();
    if matches!(kind.as_str(), "contact" | "action_default" | "life_goal" | "opportunity") { return false; }
    if matches!(s(&a["mode"]).trim().to_ascii_lowercase().as_str(), "workspace" | "coding") { return true; }
    let named = |v: &str| { let t = v.trim(); !t.is_empty() && !matches!(t.to_ascii_lowercase().as_str(), "personal" | "life" | "general" | "_general" | "scratch") };
    if named(&s(&a["project"])) || (!s(&a["folder"]).trim().is_empty() && !hive_protocol::is_ephemeral_workspace_dir(&s(&a["folder"]))) { return true; }
    let tid = a["_origin_task_id"].as_i64().or_else(|| a["task_id"].as_i64()).unwrap_or(0).max(resolve_active_session_task(hive, &s(&a["_origin_session"])).map(|(t, _)| t).unwrap_or(0));
    tid > 0 && hive.db.get("select coalesce(t.project,'') as p, coalesce(json_extract(r.context,'$.folder'),'') as f from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(tid)).is_some_and(|r| named(&s(&r["p"])) || (!s(&r["f"]).trim().is_empty() && !hive_protocol::is_ephemeral_workspace_dir(&s(&r["f"]))))
}
fn is_personal_memory_hit(item: &Value) -> bool {
    let tier = s(&item["tier"]).trim().to_ascii_lowercase();
    if matches!(tier.as_str(), "contact" | "life_goal" | "opportunity" | "action_default") { return true; }
    if tier == "playbook" { return false; }
    let (cat, key) = (s(&item["category"]).trim().to_ascii_lowercase(), s(&item["key"]).trim().to_ascii_lowercase());
    ["personal", "health", "medical", "family", "relationship", "dining", "food", "travel", "finance", "banking", "lifestyle", "shopping", "media", "hobb", "social", "people", "home", "fitness", "calendar", "life", "obligation", "commitment", "habit"].iter().any(|p| cat.contains(p))
        || ["personal_", "family_", "dining_", "travel_", "health_", "finance_", "home_address", "birthday", "favorite_restaurant", "allergy"].iter().any(|p| key.starts_with(p))
}
pub fn memory(hive: &Hive, a: &Value) -> Result<Value, String> {
    let act = s(&a["action"]);
    let mut res = crate::memory::exec(&hive.db, a)?;
    if matches!(act.trim().to_ascii_lowercase().as_str(), "" | "search") && !s(&a["query"]).trim().is_empty() && is_coding_workspace_memory_query(hive, a) {
        if let Some(arr) = res["results"].as_array_mut() { arr.retain(|item| !is_personal_memory_hit(item)); }
    }
    if act.trim() == "ack" && res["acknowledged"].as_u64().unwrap_or(0) > 0 {
        let mut mids: Vec<i64> = a["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter(|&i| i > 0).collect();
        if let Some(id) = a["id"].as_i64().filter(|&i| i > 0 && !mids.contains(&i)) { mids.push(id); }
        let (mut tid, mut aid) = (a["_origin_task_id"].as_i64().or_else(|| a["task_id"].as_i64()).unwrap_or(0), 0i64);
        if tid > 0 { aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0); }
        else if let Some((rt, ra)) = resolve_active_session_task(hive, &s(&a["_origin_session"])) { tid = rt; aid = ra; }
        let kind = if a["helpful"].as_bool().unwrap_or(true) { "ack" } else { "fail" };
        record_telemetry_event(hive, tid, aid, "memory_ack", kind, &[], &mids, &s(&a["note"]));
    }
    if matches!(act.trim(), "save_profile" | "save_contact" | "save_playbook" | "report_playbook" | "delete" | "ack") { hive.bump(); }
    Ok(res)
}

// Tool payloads (including truncated ones) belong in Activity, never in a task preview.
pub fn summary_text(text: &str) -> &str {
    let text = text.trim();
    if text.split('{').skip(1).any(|rest| rest.trim_start().starts_with('"')) { return ""; }
    text.strip_prefix("[working] ").unwrap_or(text)
}
pub fn report_progress(hive: &Hive, actor: Actor, phase: &str, summary: &str, blocker: &str) -> Result<String, String> {
    let (phase, summary, blocker) = (phase.trim(), summary_text(summary), summary_text(blocker));
    if summary.is_empty() && blocker.is_empty() { return Err("Give a progress summary or blocker.".into()); }
    let line = format!("{}{}{}", if phase.is_empty() { String::new() } else { format!("[{phase}] ") }, short(summary, 300), if blocker.is_empty() { String::new() } else { format!(" | blocker: {}", short(blocker, 200)) });
    if actor.task_id > 0 { hive.db.run("update tasks set progress=?, updated=? where id=? and status not in ('done','needs','dropped')", args!(line.clone(), now(), actor.task_id)); hive.log(actor.agent_id, actor.task_id, 0, "progress", &line); }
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
            let mut task = hive.db.get("select * from tasks where id=?", args!(id)).ok_or(format!("no task #{id}"))?;
            crate::db::manager_autopsy::enrich_task_timing(hive, &mut task, t_now);
            let worker = task["agent_id"].as_i64().and_then(|aid| hive.db.get("select id,role,kind,name,status,model,effort,task_id,updated from agents where id=?", args!(aid)));
            let log = hive.db.all("select id,at,who,substr(text,1,1200) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 20", args!(id));
            let messages = hive.db.all("select id,at,from_task,to_task,kind,hops,text from messages where from_task=? or to_task=? order by id desc limit 10", args!(id, id));
            let last_at =
                log.first().and_then(|r| r["at"].as_i64()).or_else(|| task["updated"].as_i64()).unwrap_or(0);
            let started_at = task["at"].as_i64().unwrap_or(last_at);
    Ok(json!({"task":task,"worker":worker,"elapsed_sec":(t_now-started_at).max(0)/1000,"idle_sec":(t_now-last_at).max(0)/1000,"recent_log":log,"messages":messages,"locks":hive.locks()}))
        }
        "request" => Ok(json!({
            "request": hive.db.get("select * from requests where id=?", args!(id)).ok_or(format!("no request #{id}"))?,
            "tasks": hive.db.all("select id,title,project,status,nodes,progress,outcome,why,need from tasks where request_id=? order by id", args!(id)),
        })),
        "rules" => Ok(json!({"rules": if name.trim().is_empty() { hive.db.all("select id,text,scope,quote from rules where active=1 order by id", &[]) } else { hive.db.all("select id,text,scope,quote from rules where active=1 and lower(scope) like lower(?) order by id", args!(format!("{}%", name.trim()))) }})),
        "worker" if id <= 0 => {
            let mut workers = hive.db.all("select a.id,a.role,a.kind,a.name,a.status,a.task_id,a.model,a.effort,t.title,t.project,t.status as task_status,t.progress,t.why,t.need,t.updated as task_updated,l.at as last_at,l.who as last_who,substr(l.text,1,200) as last_text from agents a left join tasks t on t.id=a.task_id left join log l on l.id=(select id from log where task_id=a.task_id and who in ('progress','agent','command','tool-item','needs you','done') order by id desc limit 1) where a.status in ('working','idle') order by a.id desc limit 20", &[]);
            for w in &mut workers {
                let last_at = w["last_at"].as_i64().or_else(|| w["task_updated"].as_i64()).unwrap_or(0);
                w["idle_sec"] = json!((t_now - last_at).max(0) / 1000);
                if !s(&w["last_who"]).is_empty() { w["last_event"] = json!(format!("[{}] {}", s(&w["last_who"]), short(summary_text(&s(&w["last_text"])), 160))); }
                if let Some(m) = w.as_object_mut() { m.remove("last_at"); m.remove("last_who"); m.remove("last_text"); }
            }
            Ok(json!({"workers": workers, "locks": hive.locks()}))
        }
        "worker" => {
            let w = hive.db.get("select id,role,kind,name,status,task_id,model,effort,updated from agents where id=?", args!(id)).ok_or(format!("no worker #{id}"))?;
            let recent = hive.db.all("select id,at,who,substr(text,1,400) as text from log where task_id=? and who not in ('session input','model input') order by id desc limit 10", args!(w["task_id"].as_i64().unwrap_or(0)));
            Ok(json!({"worker": w, "recent_log": recent, "locks": hive.locks()}))
        }
        "vitals" => Ok(hive.vitals_snapshot(false)),
        other => Err(format!("unknown inspect kind '{other}'")),
    }
}

pub fn grant_nodes(hive: &Hive, actor: Actor, task_id: i64, extra: &[String]) -> Result<Vec<String>, String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can grant nodes.".into()); }
    let task = hive.db.get("select nodes from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let (mut nodes, allowed) = (list(&task["nodes"]), hive.kinds());
    for n in extra.iter().map(|x| x.trim()) { if !n.is_empty() && allowed.iter().any(|k| k == n) && !nodes.iter().any(|k| k == n) { nodes.push(n.into()); } }
    hive.db.run("update tasks set nodes=?, updated=case when status in ('done','needs','dropped') then updated else ? end where id=?", args!(json!(nodes).to_string(), now(), task_id));
    hive.bump(); Ok(nodes)
}

fn reset_at(hive: &Hive, a: i64, b: i64) -> i64 {
    hive.db.get("select coalesce(max(at),0) as at from log where task_id in (?,?) and (who='owner' or (who='hive' and text not like 'New task #%'))", args!(a, b))
        .and_then(|r| r["at"].as_i64()).unwrap_or(0)
}

pub fn handoff(hive: &Arc<Hive>, actor: Actor, to_task: i64, kind: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if to_task <= 0 || text.is_empty() { return Err("Give a valid target task id and handoff text.".into()); }
    if to_task == actor.task_id { return Err("Cannot send a handoff to your own task or agent session.".into()); }
    let kind = match kind.trim() { "" | "fact" => "fact", "artifact" => "artifact", "lock_release" => "lock_release", "question" => "question", o => return Err(format!("invalid handoff kind '{o}'")) };
    let mut to_task = to_task;
    let mut target = hive.db.get("select id, project, request_id, status, agent_id from tasks where id=?", args!(to_task)).ok_or(format!("no task #{to_task}"))?;
    let target_aid = target["agent_id"].as_i64().unwrap_or(0);
    if actor.agent_id > 0 && target_aid == actor.agent_id {
        return Err("Cannot send a handoff to your own agent session.".into());
    }
    if !matches!(s(&target["status"]).as_str(), "open" | "queued" | "waiting_on" | "working" | "needs" | "idle") {
        if let Some(alt) = (target_aid > 0).then(|| hive.db.get(
            "select id, project, request_id, status, agent_id from tasks where agent_id=? and id!=? and status in ('working','open','queued','waiting_on','needs','idle') order by case status when 'working' then 0 when 'open' then 1 when 'needs' then 2 when 'queued' then 3 when 'idle' then 4 else 5 end, id desc limit 1",
            args!(target_aid, to_task),
        )).flatten() {
            to_task = alt["id"].as_i64().unwrap_or(to_task);
            target = alt;
        } else {
            return Err(format!("task #{to_task} is not active"));
        }
    }
    if actor.role == Role::Worker && actor.task_id > 0 {
        let hops = hive.db.get("select count(*) as n from messages where at>? and ((from_task=? and to_task=?) or (from_task=? and to_task=?))",
            args!(reset_at(hive, actor.task_id, to_task), actor.task_id, to_task, to_task, actor.task_id)).and_then(|r| r["n"].as_i64()).unwrap_or(0);
        if hops >= MAX_HANDOFF_HOPS { return Err(format!("Handoff hop limit ({MAX_HANDOFF_HOPS}) reached; use request_help.")); }
        let hop = hops + 1;
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,?,?,?,?,?,?,?,0)", args!(now(), actor.agent_id, actor.task_id, target_aid, to_task, kind, hop, text));
        hive.log(0, to_task, 0, "handoff", &format!("#{} -> #{to_task} [{kind} hop {hop}/{MAX_HANDOFF_HOPS}]: {}", actor.task_id, short(text, 400)));
        if target["agent_id"].is_null() { hive.bump(); return Ok(format!("Queued {kind} handoff for task #{to_task}.")); }
        let is_sub = hive.is_subagent_task(actor.agent_id, actor.task_id);
        let sender_title = is_sub
            .then(|| hive.db.get("select title from tasks where id=?", args!(actor.task_id)).map(|r| short(s(&r["title"]).trim(), 80)))
            .flatten()
            .filter(|t| !t.is_empty());
        let header = if let Some(st) = sender_title {
            format!("[handoff:{kind} from subagent #{} ({st})]: {text}", actor.task_id)
        } else if is_sub {
            format!("[handoff:{kind} from subagent #{}]: {text}", actor.task_id)
        } else {
            format!("[handoff:{kind} from worker #{}]: {text}", actor.task_id)
        };
        hive.message_task(to_task, 0, &header, &format!("worker #{}", actor.task_id))?;
        return Ok(format!("Delivered {kind} handoff to task #{to_task}."));
    }
    hive.message_task(to_task, 0, text, "orchestrator")?;
    Ok(format!("Delivered to task #{to_task}."))
}

pub fn request_help(hive: &Hive, actor: Actor, kind: &str, text: &str, node: &str) -> Result<String, String> {
    request_help_with_preview(hive, actor, kind, text, node, "", "")
}

pub fn request_help_with_preview(hive: &Hive, actor: Actor, kind: &str, text: &str, node: &str, preview: &str, preview_html: &str) -> Result<String, String> {
    let (text, node, preview, preview_html) = (text.trim(), node.trim(), preview.trim(), preview_html.trim());
    if text.is_empty() { return Err("Explain what you need from the orchestrator.".into()); }
    let kind = match kind.trim() {
        "" | "orchestrator" => "orchestrator", "capability" => "capability", "propose_task" => "propose_task", "rescue" => "rescue", "approval" => "approval",
        o => return Err(format!("invalid help kind '{o}'")),
    };
    if kind == "rescue" {
        let (app, url) = node.split_once('|').unwrap_or((node, ""));
        let ph = crate::api::hash(&format!("rescue:{}:{}:{text}", app.trim(), url.trim()));
        let row = create_approval(hive, (actor.task_id, actor.agent_id), ("human_rescue", "rescue"), (text, node, &ph), (app, url));
        return Ok(format!("Human rescue popup shown [approval={}]: click it on Mac to jump straight to {} {}. Stop and wait for owner confirmation — do NOT create a duplicate Workspace choice card via ask_owner or end_tasks(done=false, options=...).", s(&row["id"]), app.trim(), url.trim()));
    }
    if kind == "approval" {
        let (app, url) = node.split_once('|').unwrap_or((node, ""));
        let detail = if !preview.is_empty() { short(preview, 6000) } else { [url.trim(), app.trim()].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string() };
        let ph = crate::api::hash(&format!("approval:{}:{}:{text}:{}:{}", app.trim(), url.trim(), short(&detail, 240), short(preview_html, 240)));
        if let Some(prev) = hive.db.get("select id from approvals where status in ('approved','used') and task_id=? and tool='publish_approval' and payload_hash=? and decided_at>? order by decided_at desc limit 1", args!(actor.task_id, &ph, now() - 900_000)) {
            return Ok(format!("Owner ALREADY APPROVED this action [approval={}] — proceed immediately without asking again.", s(&prev["id"])));
        }
        let row = create_approval_with_html(hive, (actor.task_id, actor.agent_id), ("publish_approval", "publish_action"), (text, &detail, &ph), (app, url), preview_html);
        return Ok(format!("Floating approval popup shown [approval={}]: waiting for owner to respond in the floating window. Stop now — do NOT call ask_owner or end_tasks(done=false, options=...) to create a duplicate Workspace prompt; Hive will wake you automatically once they decide.", s(&row["id"])));
    }
    if kind == "capability" {
        if node.is_empty() { return Err("Name the needed node kind.".into()); }
        return hive.try_grant_capability_deterministically(actor.agent_id, actor.task_id, node);
    }
    if actor.task_id > 0 && hive.db.get("select count(*) as n from messages where from_task=? and to_task=0 and at>?", args!(actor.task_id, reset_at(hive, actor.task_id, actor.task_id))).and_then(|r| r["n"].as_i64()).unwrap_or(0) >= MAX_HELP_PER_TASK { return Err(format!("Help escalation limit ({MAX_HELP_PER_TASK}) reached.")); }
    if let Some(lead_tid) = hive.owning_lead_task_for(actor.task_id, actor.agent_id) {
        hive.db.run("insert into messages(at,from_agent,from_task,to_agent,to_task,kind,hops,text,seen) values(?,?,?,0,?,?,1,?,0)", args!(now(), actor.agent_id, actor.task_id, lead_tid, format!("help:{kind}"), text));
        hive.log(actor.agent_id, actor.task_id, 0, "handoff", &format!("Routed ({kind}) directly to lead task #{lead_tid}: {}", short(text, 300)));
        hive.bump(); return Ok(format!("Routed directly to owning Project Lead (task #{lead_tid})."));
    }
    hive.db.run("insert into messages(at,from_agent,from_task,to_task,kind,hops,text) values(?,?,?,0,?,1,?)", args!(now(), actor.agent_id, actor.task_id, format!("help:{kind}"), text));
    hive.log(actor.agent_id, actor.task_id, 0, "worker", &format!("Recorded ({kind}) note without background planner turn: {}", short(text, 300)));
    hive.bump();
    Ok("Legacy background Orchestrator planner is retired — Project Leads own execution directly (use spawn_subagent, add_tasks, ask_owner, or request_help(kind='approval'|'rescue')).".into())
}

pub fn reinstall(hive: &Hive, actor: Actor, pull: bool) -> Result<crate::vm::Reinstall, String> {
    let repo = hive.repo.as_ref().ok_or("Hive isn't running from a source repo here (set HIVE_REPO).")?;
    if actor.role == Role::Worker && actor.agent_id > 0 { hive.take_lock("repo:hive", actor.agent_id)?; }
    let _guard = hive.reinstall_lock.try_lock().map_err(|_| "A reinstall is already in progress.".to_string())?;
    let mut res = crate::vm::reinstall_build(repo, pull)?;
    if actor.role == Role::Orchestrator {
        hive.pending_restart.store(true, std::sync::atomic::Ordering::SeqCst);
        res.message = res.message.replace("Restarting Hive server.", "Server will restart right after your reply is saved.");
    } else if hive.restart_after_turn() {
        res.message = res.message.replace("Restarting Hive server.", "Server will restart right after the orchestrator's current reply is saved.");
    }
    Ok(res)
}

pub const SESSION_NAME_SQL: &str = "(a.name=?1 or a.name=?2 or (coalesce(a.thread,'')!='' and a.thread=?2) or (instr(a.name,':')>0 and substr(a.name,instr(a.name,':')+1)=?2))";
pub fn session_args(session: &str) -> (&str, &str) { let raw = session.trim(); (raw, raw.split_once(':').map(|(_, r)| r).unwrap_or(raw)) }
pub fn resolve_session_agent(hive: &Hive, session: &str) -> Option<(i64, i64)> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return None; }
    let sql = format!("select a.id, coalesce((select t.id from tasks t where t.agent_id=a.id and t.status in ('working','open','needs') order by case t.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, t.id desc limit 1), 0) as task_id from agents a where coalesce(a.role,'')!='subagent' and {SESSION_NAME_SQL} order by case when a.role='external' or a.kind='claude' then 0 else 1 end, (select count(*) from tasks tc where tc.agent_id=a.id and tc.status!='dropped') desc, a.id desc limit 1");
    hive.db.get(&sql, args!(raw, bare)).and_then(|r| Some((r["id"].as_i64()?, r["task_id"].as_i64().unwrap_or(0))))
}
pub fn resolve_active_session_task(hive: &Hive, session: &str) -> Option<(i64, i64)> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return None; }
    let sql = format!("select t.id, t.agent_id from tasks t join agents a on a.id=t.agent_id where {SESSION_NAME_SQL} and t.status in ('working','open','needs') order by case t.status when 'working' then 0 when 'needs' then 1 when 'open' then 2 else 3 end, t.id desc limit 1");
    hive.db.get(&sql, args!(raw, bare)).map(|r| (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0)))
}
pub fn enrich_task_deps(hive: &Hive, row: &mut Value) {
    let deps = hive.task_deps(row);
    if deps.is_empty() {
        row["blocked_by"] = json!([]);
        row["depends_on_ids"] = json!([]);
        row["depends_on_titles"] = json!([]);
        row["dropped_prereq_titles"] = json!([]);
        return;
    }
    let (mut titles, mut dropped_titles) = (Vec::with_capacity(deps.len()), Vec::new());
    for &d in &deps {
        if let Some(r) = hive.db.get("select title, status from tasks where id=?", args!(d)) {
            let t = s(&r["title"]).trim().to_string();
            let lbl = if t.is_empty() { "Prerequisite".to_string() } else { t };
            if s(&r["status"]) == "dropped" { dropped_titles.push(lbl.clone()); }
            titles.push(lbl);
        } else {
            titles.push("Prerequisite".to_string());
        }
    }
    row["blocked_by"] = json!(hive.unresolved_deps(&deps));
    row["depends_on_ids"] = json!(deps);
    row["depends_on_titles"] = json!(titles);
    row["dropped_prereq_titles"] = json!(dropped_titles);
}
pub fn session_tasks(hive: &Hive, session: &str, open_only: bool) -> Vec<Value> {
    let (raw, bare) = session_args(session);
    if raw.is_empty() { return vec![]; }
    let filter = if open_only { " and t.status in ('open','working','queued','waiting_on','needs','idle')" } else { "" };
    let sql = format!("select t.id, t.request_id, t.project, t.title, t.quote, coalesce(t.assignee,'agent') as assignee, case when t.status='working' and a.status='idle' then 'idle' else t.status end as status, t.progress, t.outcome, coalesce(t.outcome_html,'') as outcome_html, coalesce(t.outcome_diff,'') as outcome_diff, t.why, t.need, coalesce(t.needs_is_error,0) as needs_is_error, t.updated, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, coalesce(a.name,'') as agent_name, case when length(trim(coalesce(t.view_html,'')))>0 then 1 else 0 end as has_view, coalesce(t.view_rev,0) as view_rev, t.nodes, coalesce(t.mode,'worker') as mode, coalesce(t.estimated_mins,0) as estimated_mins, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.active_ms,0) as active_ms, coalesce(t.human_wait_ms,0) as human_wait_ms, coalesce(t.phase_changed_at,0) as phase_changed_at from tasks t join agents a on a.id=t.agent_id where coalesce(t.quote,'')!='Imported session' and {SESSION_NAME_SQL}{filter} order by case when t.status in ('done','dropped') then 1 else 0 end asc, t.id desc");
    let mut rows = hive.db.all(&sql, args!(raw, bare));
    crate::db::manager_autopsy::enrich_tasks_timing(hive, &mut rows, now());
    for row in &mut rows {
        enrich_task_deps(hive, row);
        let is_err = is_needs_error_row(row);
        let tid = row["id"].as_i64().unwrap_or(0);
        let aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
        let has_apr = has_pending_approval(hive, aid, tid);
        row["needs_is_error"] = json!(is_err);
        row["has_pending_approval"] = json!(has_apr);
        if s(&row["status"]) == "needs" {
            row["clarify"] = if has_apr { Value::Null } else { open_clarify_for(hive, tid) };
            if !is_err && !has_apr { row["has_view"] = json!(1); }
        }
    }
    rows
}
pub fn active_children_resume_note(hive: &Hive, task_id: i64, agent_id: i64) -> String {
    if task_id <= 0 && agent_id <= 0 { return String::new(); }
    let rows = hive.db.all(
        "select t.id, case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end as status, t.title from tasks t left join requests r on r.id=t.request_id left join agents a on a.id=t.agent_id where t.id!=?1 and (?2<=0 or coalesce(t.agent_id,0)!=?2) and coalesce(t.mode,'worker')!='checklist' and coalesce(t.quote,'')!='Imported session' and case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end in ('working','open','queued','waiting_on','needs') and json_valid(r.context) and ((?1>0 and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1) or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select pt.id from tasks pt where pt.agent_id=?2) or (coalesce(json_extract(r.context,'$.handoff_from'),'')!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=(select coalesce(pa.name,'') from agents pa where pa.id=?2))))) order by case t.status when 'working' then 0 when 'open' then 1 when 'queued' then 2 when 'waiting_on' then 3 else 4 end, t.id asc limit 12",
        args!(task_id, agent_id),
    );
    if rows.is_empty() { return String::new(); }
    let items: Vec<String> = rows.iter().map(|r| format!("#{} [{}] {}", r["id"].as_i64().unwrap_or(0), s(&r["status"]), short(&s(&r["title"]), 72))).collect();
    format!("\nActive child subagents: {}. Active child subagents auto-resume on restart — check their status via handoff(action=\"list\") / task_status instead of spawning duplicates.", items.join("; "))
}
pub fn list_sessions(hive: &Hive) -> Vec<Value> { list_sessions_for(hive, 0, 0) }
pub fn list_sessions_for(hive: &Hive, caller_task_id: i64, caller_agent_id: i64) -> Vec<Value> {
    let mut rows = hive.db.all("select t.id, coalesce(t.agent_id,0) as agent_id, t.title, t.project, coalesce(t.mode,'worker') as mode, case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end as status, substr(coalesce(t.progress,''),1,140) as progress, t.provider, t.updated, a.name as agent_name, a.role as agent_role, case when json_valid(r.context) then cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) else 0 end as parent_task_id, case when coalesce(t.mode,'worker')!='checklist' and t.id!=?1 and (?2<=0 or coalesce(t.agent_id,0)!=?2) and json_valid(r.context) and ((?1>0 and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?1) or (?2>0 and (cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select pt.id from tasks pt where pt.agent_id=?2) or (coalesce(json_extract(r.context,'$.handoff_from'),'')!='' and coalesce(json_extract(r.context,'$.handoff_from'),'')=(select coalesce(pa.name,'') from agents pa where pa.id=?2))))) then case when (case when t.status='working' and coalesce(a.status,'')='idle' then 'idle' else t.status end)='idle' then 1 else 2 end else 0 end as own_rank from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.status in ('working','open','queued','waiting_on','needs','idle') and coalesce(t.quote,'')!='Imported session' order by own_rank desc, case when coalesce(t.mode,'worker')='checklist' then 1 else 0 end asc, t.updated desc, t.id desc limit 50", args!(caller_task_id, caller_agent_id));
    for r in &mut rows { let own = r["own_rank"].as_i64().unwrap_or(0) > 0; if let Some(m) = r.as_object_mut() { m.remove("own_rank"); if own { m.insert("is_child".into(), json!(true)); } } }
    rows
}

pub const KIT_GUIDE: &str = r#"Hive Design Kit (offline CSP — zero external scripts/CSS, dark theme only using var(--bg)/var(--surface)/var(--fg)):
Workspace Purpose (SPECS.md): Visual direct-manipulation artifact or live app embed (side-by-side images/media, before/after audio/video players, interactive diagrams/graphs/timelines/trimmers, visual option comparisons). NEVER build text status reports, architecture prose cards, or task checklists — those live in the Tasks tab. Skip task_view completely if the task has no visual artifact.
Budget: <= 140 uncollapsed words total, <= 24 words per paragraph/bullet (NEVER repeat top status/action explanations); put specs, logs, paths, and rationales inside collapsed <details>. Every editable <textarea>/<input> MUST auto-save via hive.setState(...) with a crisp `Saves to draft` / `Saved ✓` badge (or mark `readonly` if copy-only).
Tokens: --bg --surface --surface-2 --line --line-strong --fg --muted --faint --honey --good --alert
Layout: .hive-bar, .hive-kpis > .hive-kpi[data-status="ok|warn|fail"], .hive-split (.hive-stage + .hive-inspector), .hive-matrix > .hive-cell, .hive-prog > i, .hive-clip (draggable), .hive-trim (range handles)
Visualizers (zero-dependency inline SVG/HTML):
- hive.viz.graph(el, { nodes: [{id, label, sub, status}], edges: [[from, to, label]], selected, onSelect })
- hive.viz.timeline(el, { items: [{id, label, track, start, end, status, detail}], onSelect })
- hive.viz.chart(el, { type: 'bar'|'line', data: [{label, value, display, status, detail}], onSelect })
Media & Controls: <img>/<video>/<audio> from /api/files/<id>, inline <svg>/<canvas>. Keep view/tab/preview toggles local JS + hive.setState(patch); call hive.action({ kind, label, ...values }) ONLY on clearly labeled buttons that send an instruction to the agent (Hive always confirms first)."#;

/// Recursively unwraps erroneously double-quoted pure-numeric JSON keys (e.g. `"\"3982\""` -> `"3982"`)
/// emitted by some MCP tool serializers so live Workspace state maps never lose key lookup.
pub fn sanitize_quoted_numeric_keys(v: &Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(map.iter().filter_map(|(k, val)| {
            let unwrapped = k.strip_prefix('"').and_then(|r| r.strip_suffix('"')).filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()));
            if let Some(ck) = unwrapped { (!map.contains_key(ck)).then(|| (ck.to_string(), sanitize_quoted_numeric_keys(val))) }
            else { Some((k.clone(), sanitize_quoted_numeric_keys(val))) }
        }).collect()),
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_quoted_numeric_keys).collect()),
        _ => v.clone(),
    }
}

/// RFC 7396 merge-patch in memory so owner edits (`owner_view_state`) always win over stale agent defaults.
fn merge_json_patch(base: &mut Value, overlay: &Value) {
    let Some(ov) = overlay.as_object().filter(|m| !m.is_empty()) else { return; };
    if !base.is_object() { *base = json!({}); }
    let bm = base.as_object_mut().unwrap();
    for (k, v) in ov {
        if v.is_null() { bm.remove(k); }
        else if v.is_object() { let e = bm.entry(k.clone()).or_insert_with(|| json!({})); if !e.is_object() { *e = json!({}); } merge_json_patch(e, v); }
        else { bm.insert(k.clone(), v.clone()); }
    }
}

pub fn rename_task_session(hive: &Hive, task_id: i64, new_title: &str, reason: &str) -> Result<Value, String> {
    let title = short(new_title.trim(), 90);
    if task_id <= 0 || title.is_empty() { return Err("Give a non-empty new session title.".into()); }
    let row = hive.db.get("select t.id, t.title, coalesce(t.project,'') as project, coalesce(t.agent_id,0) as agent_id, coalesce(t.mode,'worker') as mode, coalesce(a.session_title,'') as session_title from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let (aid, prev_st) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["session_title"]));
    let old = if !prev_st.trim().is_empty() { prev_st } else { s(&row["title"]) };
    if aid > 0 { hive.db.run("update agents set session_title=? where id=?", args!(title.clone(), aid)); }
    let single_standalone = aid == 0 || (
        s(&row["mode"]) != "checklist"
        && s(&row["project"]).trim().is_empty()
        && hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(assignee,'agent')!='owner'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) <= 1
    );
    if single_standalone { hive.db.run("update tasks set title=?, title_refined=1 where id=?", args!(title.clone(), task_id)); }
    let why = reason.trim();
    let msg = if why.is_empty() { format!("Renamed session: \"{old}\" → \"{title}\"") } else { format!("Renamed session: \"{old}\" → \"{title}\" ({})", short(why, 180)) };
    hive.log(aid, task_id, 0, "hive", &msg);
    hive.bump();
    Ok(json!({"ok": true, "task_id": task_id, "agent_id": aid, "previous_title": old, "title": title}))
}

pub fn refine_initial_session_title(hive: &Hive, task_id: i64, candidate: &str) -> bool {
    let Some(clean) = crate::hive::session_naming::validate_session_title(candidate, true) else { return false };
    let Some(row) = hive.db.get("select title, coalesce(project,'') as project, status, coalesce(title_refined,0) as title_refined, coalesce(agent_id,0) as agent_id, coalesce(mode,'worker') as mode from tasks where id=?", args!(task_id)) else { return false };
    let (aid, mut changed) = (row["agent_id"].as_i64().unwrap_or(0), false);
    if aid > 0 && hive.db.get("select coalesce(session_title,'') as st from agents where id=?", args!(aid)).is_some_and(|r| s(&r["st"]).trim().is_empty()) {
        hive.db.run("update agents set session_title=? where id=?", args!(clean.clone(), aid));
        changed = true;
    }
    // Never overwrite a discrete task's `tasks.title` with a session/project noun phrase for named projects,
    // completed tasks, or multi-task sessions — session names live in `agents.session_title`.
    let single_standalone = aid == 0 || (
        s(&row["project"]).trim().is_empty()
        && s(&row["status"]) != "done"
        && hive.db.get("select count(*) as n from tasks where agent_id=? and status!='dropped' and coalesce(assignee,'agent')!='owner'", args!(aid)).and_then(|r| r["n"].as_i64()).unwrap_or(0) <= 1
    );
    if single_standalone && s(&row["mode"]) != "checklist" && row["title_refined"].as_i64().unwrap_or(0) == 0 {
        if s(&row["title"]).eq_ignore_ascii_case(&clean) { hive.db.run("update tasks set title_refined=1 where id=?", args!(task_id)); }
        else { hive.db.run("update tasks set title=?, title_refined=1 where id=?", args!(clean, task_id)); changed = true; }
    }
    if changed { hive.bump(); }
    changed
}

pub fn attach_task_workspace(
    hive: &Hive, task_id: i64, path: &str, title: &str, slug: &str, node: &str, summary: &str,
) -> Result<Value, String> {
    let path = path.trim().trim_end_matches('/');
    if task_id <= 0 || path.is_empty() { return Err("Give a valid task and non-empty workspace folder path.".into()); }
    let row = hive.db.get("select id, request_id, agent_id, project from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let raw_slug = if !slug.trim().is_empty() { slug.trim().to_string() } else {
        let resolved = resolve_project(hive, path, "");
        if !resolved.is_empty() { resolved } else {
            path.rsplit('/').next().unwrap_or("project").to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
        }
    };
    let clean_slug = if raw_slug.is_empty() { format!("project-{task_id}") } else { short(&raw_slug, 64) };
    let clean_title = if !title.trim().is_empty() { short(title.trim(), 80) } else { path.rsplit('/').next().filter(|p| !p.is_empty()).unwrap_or(&clean_slug).to_string() };
    let clean_node = node.trim();
    let existing_path = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(clean_slug.clone())).map(|r| s(&r["path"])).unwrap_or_default();
    let effective_path = if path.starts_with("/opt/") && existing_path.starts_with("/Users/") { existing_path.as_str() } else { path };
    let default_nodes = (!clean_node.is_empty()).then(|| json!([clean_node]));
    let proj = upsert_project_full(hive, Actor::orchestrator(), &clean_slug, &clean_title, summary, default_nodes.as_ref(), (Some(effective_path), (!clean_node.is_empty()).then_some(clean_node)))?;
    let aid = row["agent_id"].as_i64().unwrap_or(0);
    if aid > 0 { hive.db.run("update tasks set project=? where agent_id=? or id=?", args!(clean_slug.clone(), aid, task_id)); }
    else { hive.db.run("update tasks set project=? where id=?", args!(clean_slug.clone(), task_id)); }
    let req_ids: Vec<i64> = if aid > 0 {
        hive.db.all("select distinct request_id from tasks where (agent_id=? or id=?) and request_id>0", args!(aid, task_id)).into_iter().filter_map(|r| r["request_id"].as_i64()).collect()
    } else { row["request_id"].as_i64().filter(|&n| n > 0).into_iter().collect() };
    for rid in req_ids {
        if let Some(req_row) = hive.db.get("select context from requests where id=?", args!(rid)) {
            let mut ctx: Value = serde_json::from_str(&s(&req_row["context"])).unwrap_or_else(|_| json!({}));
            if !ctx.is_object() { ctx = json!({}); }
            if let Some(m) = ctx.as_object_mut() { m.insert("folder".into(), json!(effective_path)); m.insert("project".into(), json!(clean_slug)); }
            hive.db.run("update requests set context=? where id=?", args!(ctx.to_string(), rid));
        }
    }
    hive.log(aid, task_id, 0, "hive", &format!("Attached project workspace: {clean_title} ({effective_path})"));
    hive.bump();
    Ok(json!({"ok": true, "task_id": task_id, "project": clean_slug, "title": s(&proj["title"]), "path": effective_path, "node": s(&proj["node"])}))
}
pub fn sync_external_folder(hive: &Hive, task_id: i64, req_id: i64) {
    let Some(row) = hive.db.get("select agent_id, project, mode from tasks where id=?", args!(task_id)) else { return };
    let (aid, proj) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["project"]).trim().to_string());
    if s(&row["mode"]) != "external" || proj.is_empty() { return; }
    let folder = hive.db.get("select context from requests where id=?", args!(req_id)).and_then(|r| serde_json::from_str::<Value>(&s(&r["context"])).ok()).map(|c| s(&c["folder"]).trim().trim_end_matches('/').to_string()).unwrap_or_default();
    if folder.is_empty() || hive_protocol::is_ephemeral_workspace_dir(&folder) || proj.eq_ignore_ascii_case("scratch") { return; }
    let cur_p = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["path"])).unwrap_or_default();
    if cur_p.is_empty() || (folder.starts_with("/Users/") && cur_p.starts_with("/opt/")) { let _ = upsert_project_full(hive, Actor::orchestrator(), &proj, "", "", None, (Some(&folder), None)); }
    if aid > 0 { hive.db.run("update tasks set project=? where agent_id=? and project!=?", args!(proj, aid, proj)); }
}

pub fn validate_task_view(html: &str) -> Result<(), String> { crate::db::view_guard::validate_task_view(html) }
pub fn set_task_view(hive: &Hive, task_id: i64, html: &str, state: &Value) -> Result<String, String> { set_task_view_checked(hive, task_id, html, state, false) }
pub fn set_task_view_checked(hive: &Hive, task_id: i64, html: &str, state: &Value, enforce: bool) -> Result<String, String> {
    let Some(existing) = hive.db.get("select id, view_state, coalesce(owner_view_state,'{}') as owner_view_state from tasks where id=?", args!(task_id)) else {
        return Err(format!("no task #{task_id}"));
    };
    if html.len() > 512 * 1024 { return Err("Task dashboard HTML must be under 512 KB.".into()); }
    if enforce { validate_task_view(html)?; }
    if state.as_object().is_some_and(|m| !m.is_empty()) {
        let mut merged = sanitize_quoted_numeric_keys(state);
        let owner_st = serde_json::from_str::<Value>(&s(&existing["owner_view_state"])).unwrap_or(json!({}));
        let owner_clean = sanitize_quoted_numeric_keys(&owner_st);
        merge_json_patch(&mut merged, &owner_clean);
        hive.db.run("update tasks set view_state=? where id=?", args!(merged.to_string(), task_id));
    }
    let ts = now();
    hive.db.run("update tasks set view_html=?, view_rev=coalesce(view_rev,0)+1, updated=case when status in ('done','needs','dropped') and (trim(?)= '' or coalesce(view_html,'')=?) then updated else ? end where id=?", args!(html, html, html, ts, task_id));
    if let Some(row) = hive.db.get("select agent_id, view_state, coalesce(owner_view_state,'{}') as owner_view_state, coalesce(view_rev,1) as view_rev from tasks where id=?", args!(task_id)) {
        let aid = row["agent_id"].as_i64().unwrap_or(0);
        if aid > 0 { hive.db.run("update tasks set view_html=?, view_state=?, owner_view_state=?, view_rev=? where agent_id=? and id!=? and status in ('open','working','queued','waiting_on','needs','idle')", args!(html, s(&row["view_state"]), s(&row["owner_view_state"]), row["view_rev"].as_i64().unwrap_or(1), aid, task_id)); }
    }
    hive.bump();
    Ok(if html.trim().is_empty() { format!("Cleared HTML Workspace for task #{task_id}.") } else { format!("Updated live HTML dashboard for task #{task_id} (/api/tasks/{task_id}/view).") })
}

/// What the person has set in a task view's controls, after laying `patch` (if any) over it. The merge is one
/// atomic step in SQLite (RFC 7396: null removes a key, nested objects merge), so quick successive saves never
/// lose each other. Owner edits are mirrored into `owner_view_state` so future agent HTML refreshes can never
/// overwrite or wipe what the owner wrote. Saving never wakes the agent.
pub fn task_state(hive: &Hive, task_id: i64, patch: &Value) -> Result<Value, String> {
    let row = if patch.is_null() {
        hive.db.get("select view_state from tasks where id=?", args!(task_id))
    } else {
        let clean = sanitize_quoted_numeric_keys(patch);
        let ps = clean.to_string();
        hive.db.get(
            "update tasks set view_state=json_patch(view_state, ?1), owner_view_state=json_patch(coalesce(nullif(owner_view_state,''),'{}'), ?1) where id=?2 and length(json_patch(view_state, ?1)) <= 262144 returning view_state",
            args!(ps, task_id),
        )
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

fn clean_ident(raw: &str, extra: &str, err: &str) -> Result<String, String> {
    let v: String = raw.trim().to_ascii_lowercase().chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || extra.contains(c) { c } else { '-' })
        .collect();
    let v = v.trim_matches('-').to_string();
    if v.is_empty() || v.len() > 64 { Err(err.into()) } else { Ok(v) }
}

fn clean_slug(raw: &str) -> Result<String, String> {
    clean_ident(raw, "", "Give a short app slug (1-64 letters, digits, or dashes).")
}

const META: [&str; 10] = ["kind", "category", "tags", "oss_engines", "votes", "author", "repo_url", "tweakable", "preview_url", "how_to_use"];

/// Marketplace metadata of an interface or add-on: what `item` states wins over what is already `known`;
/// anything unstated is an add-on the owner's agent may tweak.
fn addon_meta(item: &Value, known: &Value) -> serde_json::Map<String, Value> {
    META.iter().filter_map(|&k| {
        let default = match k { "kind" => Some(json!("addon")), "tweakable" => Some(json!(true)), _ => None };
        Some((k.to_string(), [&item[k], &known[k]].into_iter().find(|v| !v.is_null()).cloned().or(default)?))
    }).collect()
}

/// A stored app as clients and bundles see it: its metadata sits beside its title, like a marketplace entry's.
fn app_row(mut row: Value) -> Value {
    let known = serde_json::from_str(&s(&row["meta"])).unwrap_or(Value::Null);
    if let Some(r) = row.as_object_mut() { r.remove("meta"); r.extend(addon_meta(&Value::Null, &known)); }
    row
}

/// Save a mini-app or interface from `{slug, title, description, html}` plus any marketplace metadata;
/// updating an existing app preserves omitted HTML, title, description, and unstated metadata.
pub fn save_app(hive: &Hive, app: &Value) -> Result<Value, String> {
    let slug = clean_slug(&s(&app["slug"]))?;
    let existing = hive.db.get("select title,description,html,meta from apps where slug=?", args!(slug.clone()));
    let html = match app.get("html") { None | Some(Value::Null) => existing.as_ref().map(|r| s(&r["html"])).unwrap_or_default(), Some(_) => s(&app["html"]) };
    if html.trim().is_empty() || html.len() > 1024 * 1024 { return Err("Give non-empty app HTML under 1 MB.".into()); }
    let title = Some(s(&app["title"])).filter(|t| !t.trim().is_empty())
        .or_else(|| existing.as_ref().map(|r| s(&r["title"])).filter(|t| !t.trim().is_empty())).unwrap_or_else(|| slug.clone());
    let desc = match app.get("description") { Some(Value::String(d)) => d.trim().to_string(), _ => existing.as_ref().map(|r| s(&r["description"])).unwrap_or_default() };
    let known = existing.as_ref().and_then(|r| serde_json::from_str(&s(&r["meta"])).ok()).unwrap_or(Value::Null);
    hive.db.run("insert into apps(slug,title,description,html,meta,updated) values(?,?,?,?,?,?) on conflict(slug) do update set title=excluded.title,description=excluded.description,html=excluded.html,meta=excluded.meta,updated=excluded.updated", args!(slug.clone(), title.trim(), desc, html, Value::Object(addon_meta(app, &known)).to_string(), now()));
    hive.bump();
    Ok(hive.db.get("select slug,title,description,version,updated,meta from apps where slug=?", args!(slug)).map(app_row).unwrap_or(json!({})))
}

/// Update only title, description, and marketplace metadata of an existing local app without touching its HTML or state.
pub fn update_app_meta(hive: &Hive, slug_raw: &str, patch: &Value) -> Result<Value, String> {
    let slug = clean_slug(slug_raw)?;
    let existing = hive.db.get("select title,description,meta from apps where slug=?", args!(slug.clone())).ok_or_else(|| format!("no app '{slug}'"))?;
    let title = Some(s(&patch["title"])).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s(&existing["title"]));
    let desc = match patch.get("description") { Some(Value::String(d)) => d.trim().to_string(), _ => s(&existing["description"]) };
    let known = serde_json::from_str(&s(&existing["meta"])).unwrap_or(Value::Null);
    hive.db.run("update apps set title=?, description=?, meta=?, updated=? where slug=?", args!(title.trim(), desc, Value::Object(addon_meta(patch, &known)).to_string(), now(), slug.clone()));
    hive.bump();
    Ok(hive.db.get("select slug,title,description,version,updated,meta from apps where slug=?", args!(slug)).map(app_row).unwrap_or(json!({})))
}

pub fn list_apps(hive: &Hive) -> Vec<Value> {
    hive.db.all("select slug,title,description,version,updated,meta from apps where coalesce(case when json_valid(meta) then json_extract(meta,'$.kind') else '' end,'')!='system' and slug not in ('parakeet-voice','kokoro-tts') order by updated desc limit 100", &[]).into_iter().map(app_row).collect()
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
    let mut app = hive.db.get("select slug,title,description,html,state_json,meta from apps where slug=?", args!(slug.clone())).map(app_row).ok_or(format!("no app '{slug}'"))?;
    let (html, mut redacted) = scrub_pii_counted(&s(&app["html"]));
    let (title, nt) = scrub_pii_counted(&s(&app["title"]));
    let (desc, nd) = scrub_pii_counted(&s(&app["description"]));
    redacted += nt + nd;
    let raw_st = serde_json::from_str::<Value>(&s(&app["state_json"])).unwrap_or(json!({}));
    let demo_state = sanitize_demo_value("", &raw_st, &mut redacted);
    let Some(m) = app.as_object_mut() else { return Ok(json!({"format": "hive-addon-v1"})); };
    m.remove("state_json"); m.insert("html".into(), json!(html.clone())); m.insert("title".into(), json!(title)); m.insert("description".into(), json!(desc));
    let rules = hive.db.all("select text,scope,code,coalesce(check_cmd,'') as check_cmd from rules where active=1 and lower(scope)=lower(?)", args!(format!("project:{slug}")));
    Ok(json!({"format": "hive-addon-v1", "permissions": [], "sha256": crate::api::hash(&html), "redacted_count": redacted, "demo_state": demo_state, "app": app, "rules": rules}))
}

pub fn publish_sanitized_workspace(hive: &Hive, task_id: i64, title: &str, description: &str) -> Result<Value, String> {
    let row = hive.db.get("select title, view_html, view_state from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let raw_html = s(&row["view_html"]);
    if raw_html.trim().is_empty() { return Err(format!("Task #{task_id} has no HTML workspace to publish.")); }
    let (sanitized_html, mut redacted) = scrub_pii_counted(&raw_html);
    let raw_title = if !title.trim().is_empty() { title.trim().to_string() } else { let t = s(&row["title"]); if t.trim().is_empty() { format!("Workspace {task_id}") } else { t } };
    let raw_desc = if !description.trim().is_empty() { description.trim().to_string() } else { "Reusable interactive Hive interface (PII-stripped).".into() };
    let (clean_title, nt) = scrub_pii_counted(&raw_title);
    let (clean_desc, nd) = scrub_pii_counted(&raw_desc);
    redacted += nt + nd;
    let raw_state = serde_json::from_str::<Value>(&s(&row["view_state"])).unwrap_or(json!({}));
    let demo_state = sanitize_demo_value("", &raw_state, &mut redacted);
    let slug_src: String = clean_title.split_whitespace().filter(|w| !w.starts_with("[redacted-")).collect::<Vec<_>>().join(" ");
    let slug = clean_slug(&slug_src).unwrap_or_else(|_| format!("workspace-{task_id}"));
    save_app(hive, &json!({"slug": slug, "title": clean_title, "description": clean_desc, "kind": "interface", "tweakable": true, "html": sanitized_html}))?;
    hive.db.run("update apps set state_json=? where slug=?", args!(demo_state.to_string(), slug.clone()));
    let mut bundle = export_addon(hive, &slug)?;
    bundle["redacted_count"] = json!(redacted);
    bundle["demo_state"] = demo_state.clone();
    let dir = if cfg!(test) { hive.state.join("addons").join(&slug) } else { std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/hive/addons").join(&slug)).unwrap_or_else(|| hive.state.join("addons").join(&slug)) };
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join("index.html"), &sanitized_html);
        let _ = std::fs::write(dir.join("addon.json"), serde_json::to_string_pretty(&bundle).unwrap_or_else(|_| bundle.to_string()));
    }
    Ok(json!({"ok": true, "slug": slug, "title": clean_title, "description": clean_desc, "sanitized_html": sanitized_html, "demo_state": demo_state, "redacted_count": redacted, "bundle": bundle, "path": dir.to_string_lossy()}))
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

/// Federated marketplace registry URLs: comma-separated `HIVE_MARKETPLACE_URL` entries plus the owner's configured
/// Cloudflare Edge Marketplace (`<worker_url>/api/marketplace/index.json`). Zero hardcoded club GitHub hosting.
pub fn marketplace_urls(hive: &Hive) -> Vec<String> {
    crate::db::builtin_apps::marketplace_urls_from(hive, std::env::var("HIVE_MARKETPLACE_URL").ok().as_deref())
}
/// Search configured federated Marketplace registries and local core add-ons in `addons/` (see `rank_addons` for order).
pub fn search_addons(hive: &Hive, query: &str) -> Value {
    let (registries, items) = crate::db::builtin_apps::search_registries(hive, query);
    json!({"registry": registries.first().cloned().unwrap_or_default(), "registries": registries, "addons": rank_addons(items, query)})
}
/// Build a human-readable approval preview for publishing a sanitized local app bundle to Cloudflare Edge Marketplace.
pub fn publish_addon_preview(hive: &Hive, slug_raw: &str) -> Result<(String, String, String), String> {
    let bundle = export_addon(hive, slug_raw)?;
    let app = &bundle["app"];
    let slug = s(&app["slug"]);
    let cfg = crate::edge::load_config(&hive.db);
    let endpoint = if cfg.worker_url.is_empty() { "(Cloudflare Edge Worker URL not configured)".into() } else { format!("{}/api/marketplace/publish", cfg.worker_url) };
    let target_url = if cfg.worker_url.is_empty() { String::new() } else { format!("{}/api/marketplace/bundles/{slug}", cfg.worker_url) };
    let mut lines = vec![format!("Registry: {endpoint}"), format!("Slug: {slug}"), format!("Title: {}", s(&app["title"])), format!("Kind: {} · Category: {}", s(&app["kind"]), s(&app["category"]))];
    for (lbl, k) in [("Author", "author"), ("Repo URL", "repo_url"), ("Preview URL", "preview_url"), ("Description", "description")] {
        let v = s(&app[k]);
        if !v.trim().is_empty() { lines.push(format!("{lbl}: {}", v.trim())); }
    }
    let tags: Vec<&str> = app["tags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !tags.is_empty() { lines.push(format!("Tags: {}", tags.join(", "))); }
    lines.push(format!("Bundle: {} bytes HTML · SHA-256 {} · {} PII item(s) scrubbed (private app state & personal project rules excluded)", s(&app["html"]).len(), short(&s(&bundle["sha256"]), 16), bundle["redacted_count"].as_u64().unwrap_or(0)));
    Ok((lines.join("\n"), "Hive Marketplace".into(), target_url))
}

fn marketplace_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool, Vec<Value>)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, bool, Vec<Value>)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Export a sanitized PII-free bundle via `export_addon` (excluding private app state and personal project rules)
/// and publish it to the owner's Cloudflare Edge Marketplace.
pub fn publish_addon(hive: &Hive, slug: &str) -> Result<Value, String> {
    let mut bundle = export_addon(hive, slug)?;
    if let Some(m) = bundle.as_object_mut() {
        m.remove("demo_state");
        m.insert("rules".into(), json!([]));
    }
    let out = crate::db::builtin_apps::post_marketplace_publish(hive, &bundle)?;
    marketplace_cache().lock().unwrap().clear();
    Ok(out)
}

/// Collective wisdom first: entries whose name, tags, category or engines match the query outrank a mention in the
/// description, and community votes order the rest. Each entry comes back with its full metadata.
pub fn rank_addons(items: Vec<Value>, query: &str) -> Vec<Value> {
    let terms: Vec<String> = query.to_ascii_lowercase().split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-').to_string())
        .filter(|t| !t.is_empty()).collect();
    let text = |it: &Value, keys: &[&str]| keys.iter().map(|k| it[*k].to_string()).collect::<String>().to_ascii_lowercase();
    let mut ranked: Vec<(i64, i64, Value)> = items
        .into_iter()
        .filter_map(|mut it| {
            if s(&it["kind"]).eq_ignore_ascii_case("system") { return None; }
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

fn cached_marketplace_index(hive: &Hive) -> Vec<Value> {
    use std::time::{Duration, Instant};
    let regs = marketplace_urls(hive);
    let mut out = if regs.is_empty() { Vec::new() } else {
        let (key, cache) = (regs.join("|"), marketplace_cache());
        let cached = cache.lock().unwrap().get(&key).and_then(|(at, ok, v)| (at.elapsed() < Duration::from_secs(if *ok { 60 } else { 15 })).then(|| v.clone()));
        if let Some(v) = cached { v } else {
            let (mut fetched, mut seen, mut any_ok) = (Vec::new(), HashSet::new(), false);
            for reg_url in &regs {
                if let Some(v) = ureq::get(reg_url).timeout(Duration::from_millis(1200)).call().ok().and_then(|r| r.into_string().ok()).and_then(|b| serde_json::from_str::<Value>(&b).ok()) {
                    any_ok = true;
                    for mut it in v["addons"].as_array().cloned().or_else(|| v.as_array().cloned()).unwrap_or_default() {
                        let slug = s(&it["slug"]).trim().to_ascii_lowercase();
                        if slug.is_empty() || !seen.insert(slug) { continue; }
                        if let Some(u) = it["url"].as_str().filter(|x| !x.trim().is_empty()) { it["url"] = json!(crate::db::builtin_apps::resolve_registry_url(reg_url, u)); }
                        if s(&it["registry"]).is_empty() { it["registry"] = json!(reg_url); }
                        fetched.push(it);
                    }
                }
            }
            let mut g = cache.lock().unwrap();
            let final_v = if any_ok || !g.contains_key(&key) { fetched } else { g.get(&key).map(|e| e.2.clone()).unwrap_or_default() };
            g.insert(key, (Instant::now(), any_ok, final_v.clone()));
            final_v
        }
    };
    let mut seen: HashSet<String> = out.iter().map(|it| s(&it["slug"]).trim().to_ascii_lowercase()).collect();
    for b in crate::db::builtin_apps::discover_catalog(hive.repo.as_deref()) { let slug = s(&b["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { out.push(b); } }
    out
}

/// Fast, principled Marketplace discovery helper for `add_tasks`: extracts salient domain terms,
/// matches installed apps and the cached/live Marketplace index, and returns at most 2 high-precision hints.
pub fn suggest_matching_addons(hive: &Hive, texts: &[String]) -> Vec<String> {
    const STOP: &[&str] = &["the","and","for","with","this","that","from","into","have","your","need","want","make","build","create","fix","bug","error","test","tests","add","update","edit","file","files","code","change","check","run","use","using","help","please","just","like","can","you","our","all","new","get","set","let","put","show","open","work","task","app","tool","rust","python","swift","script","compiler","parser","function","module","server","client","api","json","html","css","repo","git","branch","commit","push","pull","merge","issue","line","lines","log","logs","data","type","value","name","list","item","items","mode","view","page","panel","button","click","bar","tab","window","user","owner","agent","hive","local","remote","about","also","then","when","what","how","why","should","would","could","before","after","more","some","only","very","still","already","prompt"];
    let tok = |raw: &str| -> Vec<String> { raw.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 3).map(String::from).collect() };
    fn sing(w: &str) -> &str { if w.len() >= 5 && !w.ends_with("ss") { w.strip_suffix('s').unwrap_or(w) } else { w } }
    let hit = |q: &str, c: &str| q == c || sing(q) == sing(c) || (q.len() >= 6 && c.len() >= 6 && q.as_bytes()[..6] == c.as_bytes()[..6]);
    let mut q_terms = Vec::new();
    for t in texts { for w in tok(t) { if !STOP.contains(&w.as_str()) && !q_terms.contains(&w) { q_terms.push(w); } } }
    if q_terms.is_empty() { return Vec::new(); }
    let installed = list_apps(hive);
    let inst_slugs: HashSet<String> = installed.iter().map(|a| s(&a["slug"]).trim().to_ascii_lowercase()).collect();
    let (mut cands, mut seen) = (installed, inst_slugs.clone());
    for it in cached_marketplace_index(hive) { let slug = s(&it["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { cands.push(it); } }
    let mut scored: Vec<(i64, usize, i64, bool, String, String)> = cands.into_iter().filter_map(|it| {
        let slug = s(&it["slug"]).trim().to_string();
        if slug.is_empty() || slug == "parakeet-voice" || slug == "kokoro-tts" || s(&it["kind"]).eq_ignore_ascii_case("system") { return None; }
        let title = { let t = s(&it["title"]).trim().to_string(); if t.is_empty() { slug.clone() } else { t } };
        let (st_t, tg_t, ds_t) = (tok(&format!("{slug} {title}")), tok(&format!("{} {} {}", it["tags"], s(&it["category"]), it["oss_engines"])), tok(&s(&it["description"])));
        let (mut st_h, mut tg_h, mut ds_h) = (0usize, 0usize, 0usize);
        for q in &q_terms { if st_t.iter().any(|c| hit(q, c)) { st_h += 1; } else if tg_t.iter().any(|c| hit(q, c)) { tg_h += 1; } else if ds_t.iter().any(|c| hit(q, c)) { ds_h += 1; } }
        let (hi_h, score) = (st_h + tg_h, (st_h * 4 + tg_h * 3 + ds_h) as i64);
        (hi_h >= 2 || (st_h >= 1 && score >= 6)).then(|| (score, hi_h, it["votes"].as_i64().unwrap_or(0), inst_slugs.contains(&slug.to_ascii_lowercase()), slug, title))
    }).collect();
    scored.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
    scored.into_iter().take(2).map(|(_, _, _, is_inst, slug, title)| if is_inst {
        format!("Matching installed Hive add-on: `{slug}` ({title}) — inspect via ui(action=\"list_apps\") or ui(action=\"export_addon\", slug=\"{slug}\") instead of rebuilding from scratch.")
    } else {
        format!("Matching Marketplace Discover add-on: `{slug}` ({title}) — install via ui(action=\"install_addon\", slug=\"{slug}\") instead of rebuilding from scratch.")
    }).collect()
}

pub fn install_addon(hive: &Hive, slug_or_url: &str) -> Result<Value, String> {
    let target = slug_or_url.trim();
    if target.is_empty() { return Err("Give an add-on slug or https:// .hive-addon.json URL.".into()); }
    if target.eq_ignore_ascii_case("parakeet-voice") { return Ok(json!({"app": save_parakeet(hive)?, "rules_added": 0, "permissions": ["mic"]})); }
    if target.eq_ignore_ascii_case("kokoro-tts") { return Ok(json!({"app": save_kokoro(hive)?, "rules_added": 0, "permissions": []})); }
    let (entry, registry_url) = if target.starts_with("https://") || target.starts_with("http://127.0.0.1") || target.starts_with("http://localhost") {
        (json!({"url": target, "slug": target.rsplit('/').next().unwrap_or("").trim_end_matches(".html")}), String::new())
    } else {
        let found = search_addons(hive, target);
        let it = found["addons"].as_array().into_iter().flatten().find(|it| s(&it["slug"]).eq_ignore_ascii_case(target)).cloned().ok_or_else(|| format!("Add-on '{target}' not found in marketplace."))?;
        let reg = s(&it["registry"]);
        (it, if reg.is_empty() { s(&found["registry"]) } else { reg })
    };
    if s(&entry["url"]).trim().is_empty() {
        if let Some(res) = crate::db::builtin_apps::install_builtin(hive, target) { return Ok(json!({"app": res?, "rules_added": 0, "permissions": []})); }
        return Err(format!("Add-on '{target}' is listed in the catalog without a hosted bundle URL yet."));
    }
    import_addon(hive, &crate::db::builtin_apps::download_addon_bundle(&entry, &registry_url)?)
}
fn clean_kind(raw: &str) -> Result<String, String> { clean_ident(raw, ":", "Give an object kind (1-64 chars, e.g. fact, job_application, meta-extension).") }
fn clean_object_scope(raw: &str) -> String { let sc = raw.trim(); sc.strip_prefix("folder:").map(|f| format!("folder:{}", crate::db::canonical_folder(f))).unwrap_or_else(|| sc.into()) }
fn index_object_fts(db: &crate::db::Db, id: i64, kind: &str, scope: &str, title: &str, data_json: &str) {
    db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
    db.run("insert into objects_fts(kind, ref_id, scope, title, body) values(?,?,?,?,?)", args!(kind, id.to_string(), scope, title, data_json));
}

fn object_summary(kind: &str, d: &Value) -> String {
    let hu = |k: &str| k.replace('_', " ");
    if kind == "transcript" { return String::new(); }
    if kind == "calendar_sync" {
        let (ev, rm) = (d["events"].as_array().map(Vec::len).unwrap_or(0), d["reminders"].as_array().map(Vec::len).unwrap_or(0));
        let nxt = d["events"].get(0).or_else(|| d["reminders"].get(0)).and_then(|x| x["title"].as_str()).unwrap_or("").trim();
        let mut s = format!("{ev} upcoming event{} · {rm} open reminder{}", if ev == 1 { "" } else { "s" }, if rm == 1 { "" } else { "s" });
        if !nxt.is_empty() { s.push_str(&format!(" · Next: {}", short(nxt, 60))); }
        return s;
    }
    if kind == "life_pulse" {
        let n = d["events"].as_array().map(Vec::len).unwrap_or(0);
        let last = d["events"].as_array().and_then(|a| a.last()).and_then(|x| x["event"].as_str()).map(hu).unwrap_or_default();
        return if last.is_empty() { format!("{n} activity events") } else { format!("{n} activity events · Latest: {last}") };
    }
    if kind == "action_default" { return crate::memory::action_default_summary(d); }
    let Some(m) = d.as_object() else { return String::new() };
    m.iter().filter(|(k, _)| !matches!(k.as_str(), "at" | "ts" | "updated" | "synced_at" | "target" | "mac_synced" | "cloud_snapshots" | "_origin"))
        .filter_map(|(k, v)| match v {
            Value::String(t) if !t.trim().is_empty() => Some(format!("{}: {}", hu(k), short(t.trim(), 100))),
            Value::Number(n) => Some(format!("{}: {n}", hu(k))),
            Value::Bool(true) => Some(hu(k)),
            Value::Array(a) => Some(format!("{} {}", a.len(), hu(k))),
            Value::Object(o) => Some(format!("{} {}", o.len(), hu(k))),
            _ => None,
        }).take(3).collect::<Vec<_>>().join(" · ")
}

fn nudge_action_meta(d: &Value) -> (&'static str, String) {
    match s(&d["action"]).as_str() {
        "focus_rule" => {
            let secs = d["pause_seconds"].as_i64().or_else(|| d["delay_seconds"].as_i64()).unwrap_or(10).clamp(3, 30);
            let sites = d["sites"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .filter(|x| !x.is_empty()).unwrap_or_else(|| { let st = s(&d["site"]); if st.is_empty() { "distracting sites".into() } else { st } });
            ("Add Focus Rule", format!("Adds {secs}s pause + strips feeds on {sites} (editable in Rules)"))
        }
        "calendar_block" => ("Add to Calendar", "Creates a time block in your Hive calendar".into()),
        "reminder" => ("Add Reminder", "Adds a single-line reminder at that time".into()),
        "task" => ("Start Agent", "Starts a Hive agent to handle this".into()),
        "collapse_notes" => ("Merge Notes", "Combines duplicate notes into one".into()),
        _ => ("Apply", String::new()),
    }
}

fn hydrate_object(mut row: Value) -> Value {
    let raw_when = s(&row["when_json"]);
    row["data"] = serde_json::from_str::<Value>(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    row["when"] = if raw_when.trim().is_empty() { Value::Null } else { serde_json::from_str::<Value>(&raw_when).unwrap_or(Value::Null) };
    row["has_view"] = json!(!s(&row["view_html"]).trim().is_empty());
    let kind = s(&row["kind"]);
    row["origin"] = row["data"]["_origin"].clone();
    row["summary"] = json!(object_summary(&kind, &row["data"]));
    if kind == "nudge" {
        let (lbl, sum) = nudge_action_meta(&row["data"]);
        row["action_label"] = json!(lbl);
        row["action_summary"] = json!(sum);
    }
    if let Some(m) = row.as_object_mut() { m.remove("view_html"); }
    row
}

pub fn put_object(hive: &Hive, b: &Value) -> Result<Value, String> { save_object(hive, b["id"].as_i64().filter(|&n| n > 0), b, false, None) }
pub fn update_object(hive: &Hive, id: i64, b: &Value) -> Result<Value, String> { save_object(hive, Some(id), b, false, None) }
pub use crate::memory::upsert_connector_gap_notice;

pub(super) fn save_object(hive: &Hive, existing_id: Option<i64>, b: &Value, trusted: bool, fixed_updated: Option<i64>) -> Result<Value, String> {
    let cur = match existing_id { Some(id) => Some(hive.db.get("select * from objects where id=?", args!(id)).ok_or(format!("No object #{id}."))?), None => None };
    let pick = |k: &str, def: &str| if b.get(k).is_some() { s(&b[k]) } else { cur.as_ref().map(|c| s(&c[k])).unwrap_or_else(|| def.into()) };
    let kind = clean_kind(&pick("kind", ""))?;
    if matches!(kind.as_str(), "instruction_ledger" | "instruction_ledgers" | "instructions" | "task_ledger") { return Err("Refused: track tasks with add_tasks/end_tasks, not Data objects.".into()); }
    if !trusted && (kind == "approval_allow" || cur.as_ref().is_some_and(|c| s(&c["kind"]) == "approval_allow")) { return Err("Refused: approval_allow can only be created by owner approval decisions.".into()); }
    let scope = clean_object_scope(&pick("scope", ""));
    let status = { let st = pick("status", "open"); if st.trim().is_empty() { "open".into() } else { st.trim().to_ascii_lowercase() } };
    let title = short(pick("title", "").trim(), 240);
    let when_json = if b["when"].is_object() { b["when"].to_string() } else { pick("when_json", "").trim().to_string() };
    let check_cmd = pick("check_cmd", "").trim().to_string();
    let mut data_val = if b["data"].is_object() || b["data"].is_array() { b["data"].clone() } else { serde_json::from_str::<Value>(&pick("data_json", "{}")).unwrap_or_else(|_| json!({})) };
    if crate::memory::looks_like_secret(&title, &data_val.to_string()) { return Err("Refused: looks like a secret/token/card; keep credentials in the vault, not objects.".into()); }
    if kind == "life_signal" && existing_id.is_none() {
        if let Some(eid) = crate::memory::find_or_touch_dedup_life_signal(&hive.db, &mut data_val) { return Ok(hydrate_object(hive.db.get("select * from objects where id=?", args!(eid)).unwrap_or(json!({"id": eid})))); }
    }
    if let Some(dm) = data_val.as_object_mut() {
        let prev_o = cur.as_ref().and_then(|c| serde_json::from_str::<Value>(&s(&c["data_json"])).ok()).map(|v| v["_origin"].clone()).unwrap_or(Value::Null);
        if b["_origin_task_id"].as_i64().unwrap_or(0) > 0 || !s(&b["_origin_session"]).is_empty() || !s(&b["source"]).is_empty() || !s(&b["context"]).is_empty() { dm.insert("_origin".into(), crate::memory::build_origin(&hive.db, b, &prev_o, &title)); }
        else if !dm.contains_key("_origin") && prev_o.is_object() { dm.insert("_origin".into(), prev_o); }
    }
    let (data_json, view_html, t) = (data_val.to_string(), pick("view_html", ""), fixed_updated.unwrap_or_else(now));
    if data_json.len() > 256 * 1024 { return Err("Object JSON data must be under 256 KB.".into()); }
    if view_html.len() > 512 * 1024 { return Err("Object view_html must be under 512 KB.".into()); }
    let id = match existing_id {
        Some(eid) => { hive.db.run("update objects set kind=?, scope=?, status=?, title=?, when_json=?, check_cmd=?, data_json=?, view_html=?, updated=? where id=?", args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, eid)); eid }
        None => hive.db.run("insert into objects(kind,scope,status,title,when_json,check_cmd,data_json,view_html,created,updated) values(?,?,?,?,?,?,?,?,?,?)", args!(kind.clone(), scope.clone(), status, title.clone(), when_json, check_cmd, data_json.clone(), view_html, t, t)),
    };
    index_object_fts(&hive.db, id, &kind, &scope, &title, &data_json);
    crate::memory::maybe_sync_life_signal_memory(&hive.db, &kind, &data_val, b);
    let saved_row = hive.db.get("select * from objects where id=?", args!(id)).unwrap_or(json!({"id": id}));
    crate::db::embeddings::index_object_row(&hive.db, &saved_row);
    hive.bump(); Ok(hydrate_object(saved_row))
}
pub fn delete_object(hive: &Hive, id: i64) -> Result<(), String> {
    if hive.db.get("select id from objects where id=?", args!(id)).is_none() { return Err(format!("No object #{id}.")); }
    hive.db.run("delete from objects where id=?", args!(id));
    hive.db.run("delete from objects_fts where cast(ref_id as integer)=?", args!(id));
    let eid = format!("obj:{id}");
    crate::db::embeddings::delete_embedding(&hive.db, hive_protocol::embeddings::ENTITY_BUG_CLASS, &eid);
    crate::db::embeddings::delete_embedding(&hive.db, hive_protocol::embeddings::ENTITY_MEMORY, &eid);
    hive.bump(); Ok(())
}
pub fn list_objects(hive: &Hive, kind: &str, scope: &str, status: &str, query: &str, limit: i64) -> Vec<Value> {
    let (lim, k, sc, st, q) = (limit.clamp(1, 200), kind.trim(), clean_object_scope(scope), status.trim(), query.trim());
    let rows = if !q.is_empty() {
        let fts = crate::memory::fts_query(q, true);
        if fts.is_empty() { vec![] } else { hive.db.all("select o.* from objects_fts f join objects o on o.id=cast(f.ref_id as integer) where objects_fts match ?1 and (?2='' or lower(o.kind)=lower(?2)) and (?3='' or lower(o.scope)=lower(?3)) and ((?4='' and o.status not in ('deleted','archived')) or ?4='all' or lower(o.status)=lower(?4)) order by bm25(objects_fts), o.updated desc limit ?5", args!(fts, k, sc, st, lim)) }
    } else {
        hive.db.all("select * from objects where (?1='' or lower(kind)=lower(?1)) and (?2='' or lower(scope)=lower(?2)) and ((?3='' and status not in ('deleted','archived')) or ?3='all' or lower(status)=lower(?3)) order by updated desc, id desc limit ?4", args!(k, sc, st, lim))
    };
    rows.into_iter().map(hydrate_object).collect()
}

pub fn object_kinds_summary(hive: &Hive) -> Vec<Value> {
    hive.db.all("select kind, count(*) as count, max(updated) as updated from objects where status not in ('deleted','archived') and kind not in ('hive_event','manager_decision','approval_allow','clarification_trajectory','index_life_config') group by kind order by updated desc limit 50", &[])
}
fn replace_spans(src: &str, spans: Vec<(usize, usize)>, rep: &str) -> (String, usize) {
    if spans.is_empty() { return (src.into(), 0); }
    let (mut out, mut cur, mut n) = (String::with_capacity(src.len()), 0, 0);
    for (s, e) in spans { if s >= cur && e <= src.len() { out.push_str(&src[cur..s]); out.push_str(rep); cur = e; n += 1; } }
    out.push_str(&src[cur..]); (out, n)
}

fn bearer_hex_secret_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if ok && s.get(i..i + 7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")) {
            let mut ts = i + 7;
            while ts < b.len() && matches!(b[ts], b' ' | b'\t') { ts += 1; }
            let mut te = ts;
            while te < b.len() && (b[te].is_ascii_alphanumeric() || b"._~+/=-".contains(&b[te])) { te += 1; }
            if te - ts >= 12 { out.push((ts, te)); i = te; continue; }
        }
        if ok && b[i].is_ascii_hexdigit() {
            let mut e = i;
            let (mut dig, mut alp) = (false, false);
            while e < b.len() && b[e].is_ascii_hexdigit() { dig |= b[e].is_ascii_digit(); alp |= b[e].is_ascii_alphabetic(); e += 1; }
            if e - i >= 32 && dig && alp && (e == b.len() || !b[e].is_ascii_alphanumeric()) { out.push((i, e)); i = e; continue; }
        }
        if ok && b[i..].starts_with(b"eyJ") {
            let mut e = i;
            let mut dots = 0;
            while e < b.len() && (b[e].is_ascii_alphanumeric() || b"._-".contains(&b[e])) { if b[e] == b'.' { dots += 1; } e += 1; }
            if dots == 2 && e - i >= 24 { out.push((i, e)); i = e; continue; }
        }
        i += 1;
    }
    out
}

fn phone_spans(s: &str) -> Vec<(usize, usize)> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    let dig = |p: usize, n: usize| p + n <= b.len() && b[p..p + n].iter().all(u8::is_ascii_digit);
    let sep = |c: u8| matches!(c, b'-' | b'.' | b' ');
    while i < b.len() {
        let ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'.' | b'_'));
        if ok && (b[i].is_ascii_digit() || matches!(b[i], b'+' | b'(')) {
            let (mut p, has_plus) = (i, b[i] == b'+');
            if has_plus {
                p += 1;
                let cc = p;
                while p < b.len() && p - cc < 3 && b[p].is_ascii_digit() { p += 1; }
                if p > cc && p < b.len() && sep(b[p]) { p += 1; }
            } else if b[p] == b'1' && p + 1 < b.len() && sep(b[p + 1]) { p += 2; }
            let mut end = 0;
            if p + 12 <= b.len() && b[p] == b'(' && dig(p + 1, 3) && b[p + 4] == b')' {
                let q = if p + 5 < b.len() && sep(b[p + 5]) { p + 6 } else { p + 5 };
                if dig(q, 3) && q + 7 < b.len() && sep(b[q + 3]) && dig(q + 4, 4) { end = q + 8; }
            } else if dig(p, 3) && p + 11 < b.len() && sep(b[p + 3]) && dig(p + 4, 3) && sep(b[p + 7]) && dig(p + 8, 4) {
                end = p + 12;
            } else if has_plus {
                let (mut q, mut dc, mut sc) = (i + 1, 0usize, 0usize);
                while q < b.len() && (b[q].is_ascii_digit() || matches!(b[q], b'-' | b' ' | b'.' | b'(' | b')')) {
                    if b[q].is_ascii_digit() { dc += 1; } else { sc += 1; }
                    q += 1;
                }
                while q > i + 1 && !b[q - 1].is_ascii_digit() { q -= 1; }
                if (10..=15).contains(&dc) && (sc >= 1 || dc >= 11) { end = q; }
            }
            if end > i && (end == b.len() || !(b[end].is_ascii_alphanumeric() || matches!(b[end], b'.' | b'_'))) {
                out.push((i, end)); i = end; continue;
            }
        }
        i += 1;
    }
    out
}

fn street_address_spans(s: &str) -> Vec<(usize, usize)> {
    const FULL: &[&str] = &["street", "avenue", "boulevard", "parkway", "terrace", "highway", "blvd", "pkwy", "ave"];
    const CAP_ONLY: &[&str] = &["st", "rd", "road", "dr", "drive", "ln", "lane", "ct", "court", "pl", "place", "way", "cir", "circle", "trl", "trail", "hwy", "sq", "square"];
    const DIR: &[&str] = &["N", "S", "E", "W", "NE", "NW", "SE", "SW"];
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'#' | b'.' | b'-' | b'_' | b'/' | b':'));
        if ok && b[i].is_ascii_digit() && b[i] != b'0' {
            let mut p = i;
            while p < b.len() && b[p].is_ascii_digit() { p += 1; }
            if p - i <= 6 && p < b.len() && b[p].is_ascii_alphabetic() && p + 1 < b.len() && b[p + 1] == b' ' { p += 1; }
            if (1..=7).contains(&(p - i)) && p < b.len() && b[p] == b' ' {
                let (mut cur, mut words, mut matched_end) = (p, Vec::<(&str, usize)>::new(), 0usize);
                while words.len() < 5 && cur < b.len() && b[cur] == b' ' {
                    while cur < b.len() && b[cur] == b' ' { cur += 1; }
                    let ws = cur;
                    while cur < b.len() && (b[cur].is_ascii_alphanumeric() || matches!(b[cur], b'.' | b'\'' | b'-')) { cur += 1; }
                    if cur == ws { break; }
                    let raw_tok = &s[ws..cur];
                    let tok = raw_tok.trim_end_matches('.');
                    let low = tok.to_ascii_lowercase();
                    if !words.is_empty() && (FULL.contains(&low.as_str()) || CAP_ONLY.contains(&low.as_str())) {
                        let is_cap_word = |w: &str| {
                            let w = w.trim_end_matches('.');
                            w.bytes().next().is_some_and(|c| c.is_ascii_uppercase())
                                || (w.bytes().next().is_some_and(|c| c.is_ascii_digit()) && (w.ends_with("st") || w.ends_with("nd") || w.ends_with("rd") || w.ends_with("th")))
                        };
                        let stop = |w: &str| matches!(w.to_ascii_lowercase().as_str(), "in" | "on" | "to" | "of" | "for" | "with" | "and" | "or" | "is" | "at" | "by" | "the" | "a" | "an");
                        let valid = if FULL.contains(&low.as_str()) { !words.iter().any(|(w, _)| stop(w)) } else { words.iter().all(|(w, _)| is_cap_word(w)) && tok.bytes().next().is_some_and(|c| c.is_ascii_uppercase()) };
                        if valid { matched_end = cur; break; }
                    }
                    words.push((raw_tok, cur));
                }
                if matched_end > i {
                    let mut e = matched_end;
                    if e < b.len() && b[e] == b' ' {
                        let ds = e + 1;
                        let mut de = ds;
                        while de < b.len() && b[de].is_ascii_alphabetic() { de += 1; }
                        if DIR.contains(&&s[ds..de]) && (de == b.len() || !b[de].is_ascii_alphanumeric()) { e = de; }
                    }
                    // Optional Apt/Suite/Unit/# and ", City, ST 12345" tail.
                    for _ in 0..2 {
                        let rest = &s[e..];
                        let t = rest.trim_start_matches([',', ' ']);
                        let off = e + (rest.len() - t.len());
                        if let Some(u) = ["apt", "suite", "ste", "unit", "#"].iter().find(|p| t.len() > p.len() && t[..p.len()].eq_ignore_ascii_case(p)) {
                            let mut q = off + u.len();
                            while q < b.len() && matches!(b[q], b'.' | b' ' | b'#') { q += 1; }
                            let vs = q;
                            while q < b.len() && (b[q].is_ascii_alphanumeric() || b[q] == b'-') { q += 1; }
                            if q > vs { e = q; continue; }
                        }
                        if rest.starts_with(", ") {
                            let after = &s[e + 2..];
                            if let Some(c2) = after.find(", ").filter(|&k| k > 1 && k <= 28 && after[..k].bytes().all(|x| x.is_ascii_alphabetic() || matches!(x, b' ' | b'.' | b'-'))) {
                                let st_pos = e + 2 + c2 + 2;
                                if st_pos + 8 <= b.len() && b[st_pos].is_ascii_uppercase() && b[st_pos + 1].is_ascii_uppercase() && b[st_pos + 2] == b' ' && b[st_pos + 3..st_pos + 8].iter().all(u8::is_ascii_digit) {
                                    let mut ze = st_pos + 8;
                                    if ze + 5 <= b.len() && b[ze] == b'-' && b[ze + 1..ze + 5].iter().all(u8::is_ascii_digit) { ze += 5; }
                                    e = ze;
                                }
                            }
                        }
                        break;
                    }
                    out.push((i, e)); i = e; continue;
                }
            }
        }
        i += 1;
    }
    out
}

pub fn scrub_pii_counted(raw: &str) -> (String, usize) {
    let (s, mut n) = replace_spans(raw, crate::memory::url_cred_spans(raw), "[redacted-credentials]");
    let (s, c) = replace_spans(&s, crate::memory::secret_token_spans(&s), "[redacted-token]"); n += c;
    let (s, c) = replace_spans(&s, bearer_hex_secret_spans(&s), "[redacted-token]"); n += c;
    let (s, c) = replace_spans(&s, crate::memory::luhn_pan_spans(&s), "[redacted-card]"); n += c;
    let (b, mut out, mut i) = (s.as_bytes(), String::with_capacity(s.len()), 0);
    while i < b.len() {
        let ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let plen = if ok && s[i..].starts_with("/Users/") { 7 }
            else if ok && s[i..].starts_with("/home/") { 6 }
            else if ok && i + 9 < b.len() && b[i].is_ascii_alphabetic() && b[i + 1] == b':' && s.get(i + 2..i + 9).is_some_and(|p| p.eq_ignore_ascii_case("\\users\\") || p.eq_ignore_ascii_case("/users/")) { 9 }
            else { 0 };
        if plen > 0 {
            let mut end = i + plen;
            while end < b.len() && !b[end].is_ascii_whitespace() && !b"/\\\"',;)]}>?#".contains(&b[end]) { end += 1; }
            if end > i + plen { out.push('~'); n += 1; i = end; continue; }
        }
        let ch = s[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    let (b, mut espans, mut i) = (out.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'@' {
            let (mut ls, mut re) = (i, i + 1);
            while ls > 0 && (b[ls - 1].is_ascii_alphanumeric() || b"._%+-".contains(&b[ls - 1])) { ls -= 1; }
            while re < b.len() && (b[re].is_ascii_alphanumeric() || b".-".contains(&b[re])) { re += 1; }
            while re > i + 1 && matches!(b[re - 1], b'.' | b'-') { re -= 1; }
            let dom = &out[i + 1..re];
            if ls < i && dom.contains('.') && dom.rsplit('.').next().is_some_and(|t| t.len() >= 2 && t.bytes().all(|x| x.is_ascii_alphabetic())) && !out[..ls].ends_with("://") {
                espans.push((ls, re)); i = re; continue;
            }
        }
        i += 1;
    }
    let (out, c) = replace_spans(&out, espans, "[redacted-email]"); n += c;
    let (out, c) = replace_spans(&out, phone_spans(&out), "[redacted-phone]"); n += c;
    let (out, c) = replace_spans(&out, street_address_spans(&out), "[redacted-address]"); n += c;
    (out, n)
}

pub fn scrub_privacy(raw: &str) -> String { scrub_pii_counted(raw).0 }

fn sanitize_demo_value(key: &str, v: &Value, redacted: &mut usize) -> Value {
    let k = key.trim().to_ascii_lowercase();
    match v {
        Value::Object(m) => Value::Object(m.iter().map(|(ck, cv)| (ck.clone(), sanitize_demo_value(ck, cv, redacted))).collect()),
        Value::Array(a) => Value::Array(a.iter().take(3).map(|x| sanitize_demo_value(key, x, redacted)).collect()),
        Value::String(txt) => {
            if txt.trim().is_empty() { return json!(""); }
            if crate::memory::looks_like_secret(&k, txt) { *redacted += 1; return json!("[demo-placeholder]"); }
            let (clean, hits) = scrub_pii_counted(txt);
            if hits > 0 { *redacted += hits; }
            let low = txt.to_ascii_lowercase();
            let demo = if k.contains("email") { Some("demo@example.com") }
                else if k.contains("phone") || k.contains("tel") { Some("555-0100") }
                else if k.contains("address") || k.contains("street") { Some("123 Demo St") }
                else if k.contains("path") || k.contains("home") || k.contains("dir") { Some("~/demo") }
                else if k.contains("worker") || k.contains("endpoint") || k.contains("webhook") || k.contains("base_url") || k.contains("api_url") || low.contains(".workers.dev") || low.contains(".pages.dev") { Some("https://demo.example.com") }
                else if matches!(k.as_str(), "owner" | "user" | "username" | "author" | "contact" | "person" | "recipient" | "from" | "to") { Some("Demo User") }
                else if k.contains("location") || k.contains("city") { Some("Demo City") }
                else { None };
            if let Some(d) = demo { if hits == 0 && txt != d { *redacted += 1; } json!(d) } else { json!(clean) }
        }
        _ => v.clone(),
    }
}

pub(crate) fn upstream_feedback_repo() -> Option<String> { std::env::var("HIVE_UPSTREAM_FEEDBACK").ok().filter(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true")).and_then(|_| std::env::var("HIVE_FEEDBACK_REPO").ok()).map(|r| r.trim().to_string()).filter(|r| !r.is_empty()) }
pub fn report_feedback(hive: &Hive, category: &str, summary: &str, detail: &str, component: &str) -> Result<Value, String> {
    let summary = scrub_privacy(summary.trim());
    if summary.is_empty() { return Err("Give a short summary of the bug or gap.".into()); }
    let cat = match category.trim().to_ascii_lowercase().as_str() { "ux" | "gap" | "perf" | "harness" => category.trim(), _ => "bug" };
    let (detail, comp) = (scrub_privacy(detail.trim()), scrub_privacy(component.trim()));
    let mut obj = put_object(hive, &json!({"kind": "feedback", "scope": if comp.is_empty() { String::new() } else { format!("component:{comp}") }, "status": "open", "title": short(&summary, 180), "data": {"category": cat, "component": comp, "detail": short(&detail, 2000), "version": hive.version}}))?;
    if let Some(repo) = upstream_feedback_repo() {
        let body = format!("Category: `{cat}`\nComponent: `{comp}`\nHive version: `{}`\n\n{}", hive.version, short(&detail, 1800));
        if let Ok(out) = std::process::Command::new("gh").args(["issue", "create", "--repo", &repo, "--title", &format!("[{cat}] {}", short(&summary, 120)), "--body", &body]).output() { if out.status.success() { obj["upstream_url"] = json!(String::from_utf8_lossy(&out.stdout).trim().to_string()); } }
    }
    Ok(obj)
}

pub fn sync_peer_export(hive: &Hive, since: i64) -> Value {
    let rules = hive.db.all("select text, quote, scope, coalesce(check_cmd,'') as check_cmd, coalesce(when_json,'') as when_json, at from rules where active=1 and at>=? order by id", args!(since));
    let memory = hive.db.all("select tier, key, title, value, meta, updated from memory where updated>=? order by id", args!(since));
    let objects = hive.db.all("select kind, scope, status, title, when_json, check_cmd, data_json, updated from objects where updated>=? and kind in ('note','feature_map','nudge','life_pulse','calendar_sync','approval_allow') order by id", args!(since));
    json!({"ok": true, "at": now(), "rules": rules, "memory": memory, "objects": objects})
}

pub fn sync_peer_import(hive: &Hive, body: &Value) -> Value {
    let (mut added_rules, mut added_mem, mut added_obj) = (0usize, 0usize, 0usize);
    for r in body["rules"].as_array().into_iter().flatten() {
        let (txt, sc) = (s(&r["text"]), s(&r["scope"]));
        let qt = { let q = s(&r["quote"]); if q.is_empty() { txt.clone() } else { q } };
        let dup = hive.db.all("select text from rules where active=1 and lower(scope)=lower(?)", args!(sc.clone())).iter().any(|ex| is_duplicate_rule(&s(&ex["text"]), &txt));
        if !dup && !txt.trim().is_empty() {
            if let Ok(rid) = add_rule(hive, &txt, &qt, &sc) {
                set_rule_meta(hive, rid, &s(&r["check_cmd"]), &serde_json::from_str::<Value>(&s(&r["when_json"])).unwrap_or(Value::Null));
                if let Some(at) = r["at"].as_i64().filter(|&x| x > 0) { hive.db.run("update rules set at=? where id=?", args!(at, rid)); }
                added_rules += 1;
            }
        }
    }
    for m in body["memory"].as_array().into_iter().flatten() {
        if super::memory::import_peer_row(&hive.db, m).is_ok_and(|changed| changed) { added_mem += 1; }
    }
    for o in body["objects"].as_array().into_iter().flatten() {
        let (k, t) = (s(&o["kind"]), s(&o["title"]));
        if k.is_empty() || t.is_empty() { continue; }
        let (scope, remote_ts) = (clean_object_scope(&s(&o["scope"])), o["updated"].as_i64().unwrap_or(0).max(0));
        let existing = hive.db.get("select id, updated from objects where kind=? and lower(scope)=lower(?) and title=? limit 1", args!(k.clone(), scope.clone(), t.clone()));
        if existing.as_ref().is_some_and(|ex| ex["updated"].as_i64().unwrap_or(0) >= remote_ts) { continue; }
        let payload = json!({"kind": k, "scope": scope, "status": s(&o["status"]), "title": t, "check_cmd": s(&o["check_cmd"]), "when": serde_json::from_str::<Value>(&s(&o["when_json"])).unwrap_or(Value::Null), "data": serde_json::from_str::<Value>(&s(&o["data_json"])).unwrap_or(json!({}))});
        if save_object(hive, existing.and_then(|ex| ex["id"].as_i64()), &payload, true, Some(remote_ts)).is_ok() { added_obj += 1; }
    }
    if added_rules + added_mem + added_obj > 0 { hive.bump(); }
    json!({"ok": true, "added_rules": added_rules, "added_memory": added_mem, "added_objects": added_obj})
}

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;
