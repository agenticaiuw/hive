use crate::{args, db::now, hive::{list, Hive}};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

pub use super::approvals::*;
pub use super::voice_tts::*;
pub use crate::db::ops::{
    action_text, clean_ident, folder_basename, is_named_project, sanitize_demo_value,
    sanitize_quoted_numeric_keys, scrub_pii_counted, scrub_privacy, session_args, summary_text,
    validate_task_view, Actor, Role, MAX_HANDOFF_HOPS, MAX_HELP_PER_TASK, SESSION_NAME_SQL,
};
#[cfg(test)]
pub(crate) use crate::db::ops::upstream_feedback_repo;
pub use crate::db::rules_ops::{
    hydrate_rule, is_duplicate_rule, resolve_rule_scope, rule_is_noisy, RuleRationale,
};
pub use hive_protocol::rules::format_rules_organized;

pub fn override_rule(hive: &Hive, id: i64) -> Result<Value, String> { crate::db::rules_ops::override_rule(&hive.db, id) }
pub fn rules_for(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, project: &str) -> Vec<Value> { crate::db::rules_ops::rules_for(&hive.db, nodes, site, app, folder, project) }
pub(crate) fn validate_scope(hive: &Hive, scope: &str) -> Result<String, String> { crate::db::rules_ops::validate_scope(&hive.db, hive.repo.as_deref(), scope) }
pub fn add_rule(hive: &Hive, text: &str, quote: &str, scope: &str) -> Result<i64, String> { crate::db::rules_ops::add_rule(&hive.db, hive.repo.as_deref(), text, quote, scope) }
pub fn add_rule_in_folder(hive: &Hive, text: &str, quote: &str, scope: &str, folder: &str, owner_confirmed_global: bool, replaces: i64) -> Result<(i64, String, Option<String>), String> { crate::db::rules_ops::add_rule_in_folder(&hive.db, hive.repo.as_deref(), text, quote, scope, folder, owner_confirmed_global, replaces) }
#[allow(clippy::too_many_arguments)]
pub fn add_rule_in_folder_with_rationale(hive: &Hive, text: &str, quote: &str, scope: &str, folder: &str, owner_confirmed_global: bool, replaces: i64, meta: RuleRationale<'_>) -> Result<(i64, String, Option<String>), String> { crate::db::rules_ops::add_rule_in_folder_with_rationale(&hive.db, hive.repo.as_deref(), text, quote, scope, folder, owner_confirmed_global, replaces, meta) }
pub fn add_rule_replacing(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64) -> Result<i64, String> { crate::db::rules_ops::add_rule_replacing(&hive.db, hive.repo.as_deref(), text, quote, scope, replaces) }
pub fn add_rule_replacing_with_rationale(hive: &Hive, text: &str, quote: &str, scope: &str, replaces: i64, meta: RuleRationale<'_>) -> Result<i64, String> { crate::db::rules_ops::add_rule_replacing_with_rationale(&hive.db, hive.repo.as_deref(), text, quote, scope, replaces, meta) }
pub fn update_rule(hive: &Hive, actor: Actor, id: i64, text: Option<&str>, scope: Option<&str>) -> Result<Value, String> { crate::db::rules_ops::update_rule(&hive.db, hive.repo.as_deref(), actor, id, text, scope) }
pub fn set_rule_meta(hive: &Hive, id: i64, check_cmd: &str, when: &Value) { crate::db::rules_ops::set_rule_meta(&hive.db, id, check_cmd, when) }
pub fn record_rule_exposures(hive: &Hive, ids: &[i64]) { crate::db::rules_ops::record_rule_exposures(&hive.db, ids) }
pub fn record_rule_acks(hive: &Hive, ids: &[i64], passed: bool) { crate::db::rules_ops::record_rule_acks(&hive.db, ids, passed) }
pub fn record_rule_telemetry(hive: &Hive, ids: &[i64], passed: bool) { crate::db::rules_ops::record_rule_telemetry(&hive.db, ids, passed) }
#[allow(clippy::too_many_arguments)]
pub fn record_telemetry_event(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, kind: &str, rule_ids: &[i64], memory_ids: &[i64], note: &str) { crate::db::rules_ops::record_telemetry_event(&hive.db, task_id, agent_id, trigger, kind, rule_ids, memory_ids, note) }
pub fn record_context_inject(hive: &Hive, task_id: i64, agent_id: i64, trigger: &str, rule_ids: &[i64], note: &str) { crate::db::rules_ops::record_context_inject(&hive.db, task_id, agent_id, trigger, rule_ids, note) }
pub fn telemetry_usage(hive: &Hive, kind: &str, id: i64) -> Value { crate::db::rules_ops::telemetry_usage(&hive.db, kind, id) }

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

pub fn delete_rule(hive: &Hive, actor: Actor, id: i64) -> Result<(), String> {
    if !actor.is_control_plane() { return Err("Only the owner or orchestrator can delete rules.".into()); }
    hive.db.run("update rules set active=0, archived_at=case when coalesce(archived_at,0)=0 then ? else archived_at end where id=?", args!(now(), id));
    crate::hive::manager::prune_stale_decisions(hive); hive.bump(); Ok(())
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
            crate::hive::manager_autopsy::enrich_task_timing(hive, &mut task, t_now);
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
        let ph = crate::util::hash(&format!("rescue:{}:{}:{text}", app.trim(), url.trim()));
        let row = create_approval(hive, (actor.task_id, actor.agent_id), ("human_rescue", "rescue"), (text, node, &ph), (app, url));
        return Ok(format!("Human rescue popup shown [approval={}]: click it on Mac to jump straight to {} {}. Stop and wait for owner confirmation — do NOT create a duplicate Workspace choice card via ask_owner or end_tasks(done=false, options=...).", s(&row["id"]), app.trim(), url.trim()));
    }
    if kind == "approval" {
        let (app, url) = node.split_once('|').unwrap_or((node, ""));
        let detail = if !preview.is_empty() { short(preview, 6000) } else { [url.trim(), app.trim()].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string() };
        let ph = crate::util::hash(&format!("approval:{}:{}:{text}:{}:{}", app.trim(), url.trim(), short(&detail, 240), short(preview_html, 240)));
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
    crate::hive::manager_autopsy::enrich_tasks_timing(hive, &mut rows, now());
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
    crate::hive::project_rename::attach_task_workspace(hive, task_id, path, title, slug, node, summary)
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
    Ok(json!({"format": "hive-addon-v1", "permissions": [], "sha256": crate::util::hash(&html), "redacted_count": redacted, "demo_state": demo_state, "app": app, "rules": rules}))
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
    if !want_hash.is_empty() && crate::util::hash(&html) != want_hash.trim().to_ascii_lowercase() {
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
    crate::hive::builtin_apps::marketplace_urls_from(hive, std::env::var("HIVE_MARKETPLACE_URL").ok().as_deref())
}
/// Search configured federated Marketplace registries and local core add-ons in `addons/` (see `rank_addons` for order).
pub fn search_addons(hive: &Hive, query: &str) -> Value {
    let (registries, items) = crate::hive::builtin_apps::search_registries(hive, query);
    json!({"registry": registries.first().cloned().unwrap_or_default(), "registries": registries, "addons": rank_addons(items, query)})
}
/// Build a human-readable approval preview for publishing a sanitized local app bundle to Cloudflare Edge Marketplace.
pub fn publish_addon_preview(hive: &Hive, slug_raw: &str) -> Result<(String, String, String), String> {
    let bundle = export_addon(hive, slug_raw)?;
    let app = &bundle["app"];
    let slug = s(&app["slug"]);
    let cfg = crate::db::config::load_edge_config(&hive.db);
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
    let out = crate::hive::builtin_apps::post_marketplace_publish(hive, &bundle)?;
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
                        if let Some(u) = it["url"].as_str().filter(|x| !x.trim().is_empty()) { it["url"] = json!(crate::hive::builtin_apps::resolve_registry_url(reg_url, u)); }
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
    for b in crate::hive::builtin_apps::discover_catalog(hive.repo.as_deref()) { let slug = s(&b["slug"]).trim().to_ascii_lowercase(); if !slug.is_empty() && seen.insert(slug) { out.push(b); } }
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
        if let Some(res) = crate::hive::builtin_apps::install_builtin(hive, target) { return Ok(json!({"app": res?, "rules_added": 0, "permissions": []})); }
        return Err(format!("Add-on '{target}' is listed in the catalog without a hosted bundle URL yet."));
    }
    import_addon(hive, &crate::hive::builtin_apps::download_addon_bundle(&entry, &registry_url)?)
}
pub fn put_object(hive: &Hive, b: &Value) -> Result<Value, String> { crate::db::objects::put_object_db(&hive.db, b) }
pub fn update_object(hive: &Hive, id: i64, b: &Value) -> Result<Value, String> { crate::db::objects::update_object_db(&hive.db, id, b) }
pub fn upsert_connector_gap_notice(hive: &Hive, connector: &str, gap_kind: &str, title: &str, summary: &str, action_hint: &str) -> Result<Value, String> {
    crate::memory::upsert_connector_gap_notice_db(&hive.db, connector, gap_kind, title, summary, action_hint)
}
pub(super) fn save_object(hive: &Hive, existing_id: Option<i64>, b: &Value, trusted: bool, fixed_updated: Option<i64>) -> Result<Value, String> {
    crate::db::objects::save_object_db(&hive.db, existing_id, b, trusted, fixed_updated)
}
pub fn delete_object(hive: &Hive, id: i64) -> Result<(), String> { crate::db::objects::delete_object_db(&hive.db, id) }
pub fn list_objects(hive: &Hive, kind: &str, scope: &str, status: &str, query: &str, limit: i64) -> Vec<Value> { crate::db::objects::list_objects_db(&hive.db, kind, scope, status, query, limit) }
pub fn object_kinds_summary(hive: &Hive) -> Vec<Value> { crate::db::objects::object_kinds_summary_db(&hive.db) }

pub fn report_feedback(hive: &Hive, category: &str, summary: &str, detail: &str, component: &str) -> Result<Value, String> {
    crate::db::ops::report_feedback_db(&hive.db, &hive.version, category, summary, detail, component)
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
        if crate::memory::import_peer_row(&hive.db, m).is_ok_and(|changed| changed) { added_mem += 1; }
    }
    for o in body["objects"].as_array().into_iter().flatten() {
        let (k, t) = (s(&o["kind"]), s(&o["title"]));
        if k.is_empty() || t.is_empty() { continue; }
        let (scope, remote_ts) = (crate::db::objects::clean_object_scope(&s(&o["scope"])), o["updated"].as_i64().unwrap_or(0).max(0));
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
