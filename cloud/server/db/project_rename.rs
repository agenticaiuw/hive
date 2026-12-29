//! Atomic project rename and workspace-attachment migration across all project-scoped tables.
use crate::{args, db::{now, ops::{resolve_project, upsert_project_full, Actor}}, hive::{project_lead::is_named_project, Hive}};
use hive_protocol::{short, str_val as s};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

struct ProjRow { slug: String, title: String, summary: String, default_nodes: String, path: String, node: String, status: String, updated: i64, lead_agent_id: i64, lead_task_id: i64 }

fn path_base(raw: &str) -> Option<&str> { raw.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().map(str::trim).filter(|v| !v.is_empty()) }
pub(crate) fn sanitize_project_slug(raw: &str) -> String {
    let c = raw.trim().to_ascii_lowercase().chars().map(|ch| if ch.is_ascii_alphanumeric() || ch == '_' { ch } else { '-' }).collect::<String>();
    short(&c.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-"), 64)
}
fn rewrite_path(cur: &str, old_p: &str, new_p: &str) -> Option<String> {
    let (f, old, new) = (cur.trim().trim_end_matches('/'), old_p.trim().trim_end_matches('/'), new_p.trim().trim_end_matches('/'));
    if f.is_empty() || old.is_empty() || new.is_empty() || old.eq_ignore_ascii_case(new) { return None; }
    if f.eq_ignore_ascii_case(old) { return Some(new.into()); }
    (f.len() > old.len() && f.as_bytes().get(old.len()) == Some(&b'/') && f[..old.len()].eq_ignore_ascii_case(old)).then(|| format!("{new}{}", &f[old.len()..]))
}
fn rewrite_scope(scope: &str, from: &str, to: &str, old_p: &str, new_p: &str) -> Option<String> {
    let one = |part: &str| -> Option<String> {
        let (k, v) = part.trim().split_once(':')?;
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("project") && v.eq_ignore_ascii_case(from) { Some(format!("project:{to}")) }
        else if k.eq_ignore_ascii_case("folder") { rewrite_path(v, old_p, new_p).map(|p| format!("folder:{p}")) }
        else { None }
    };
    let sc = scope.trim();
    if sc.is_empty() { return None; }
    if !sc.contains(',') { return one(sc); }
    let mut changed = false;
    let out: Vec<String> = sc.split(',').map(|p| match one(p) { Some(r) => { changed = true; r } None => p.trim().into() }).collect();
    changed.then(|| out.join(","))
}
fn merge_summaries(parts: &[&str]) -> String {
    let mut kept: Vec<String> = Vec::new();
    for seg in parts.iter().flat_map(|r| r.split(" | ")).map(str::trim).filter(|t| !t.is_empty()) {
        let low = seg.to_ascii_lowercase();
        if kept.iter().any(|k| { let kl = k.to_ascii_lowercase(); kl == low || kl.contains(&low) }) { continue; }
        kept.retain(|k| !low.contains(&k.to_ascii_lowercase()));
        kept.push(seg.into());
    }
    short(&kept.join(" | "), 500)
}
fn merge_nodes(src: &str, dst: &str, fallback: &str) -> String {
    let mut nodes: Vec<String> = Vec::new();
    for n in [src, dst].into_iter().filter_map(|r| serde_json::from_str::<Value>(r).ok()).flat_map(|v| v.as_array().cloned().unwrap_or_default()).filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|v| !v.is_empty()) {
        if !nodes.iter().any(|x| x.eq_ignore_ascii_case(&n)) { nodes.push(n); }
    }
    if nodes.is_empty() && !fallback.trim().is_empty() { nodes.push(fallback.trim().into()); }
    json!(nodes).to_string()
}
fn load_project(c: &Connection, slug: &str) -> Result<Option<ProjRow>, String> {
    c.query_row("select slug,coalesce(title,''),coalesce(summary,''),coalesce(default_nodes,'[]'),coalesce(path,''),coalesce(node,''),coalesce(status,'active'),coalesce(updated,0),coalesce(lead_agent_id,0),coalesce(lead_task_id,0) from projects where lower(slug)=lower(?1) order by case when slug=?1 then 0 else 1 end, updated desc limit 1", params![slug], |r| Ok(ProjRow { slug: r.get(0)?, title: r.get(1)?, summary: r.get(2)?, default_nodes: r.get(3)?, path: r.get(4)?, node: r.get(5)?, status: r.get(6)?, updated: r.get(7)?, lead_agent_id: r.get(8)?, lead_task_id: r.get(9)? })).optional().map_err(|e| e.to_string())
}

pub fn rename_project_body(hive: &Hive, from_slug: &str, b: &Value) -> Result<Value, String> {
    let to = { let ts = s(&b["to_slug"]); if !ts.trim().is_empty() { ts } else { s(&b["slug"]) } };
    rename_project(hive, from_slug, &to, &s(&b["title"]), &s(&b["path"]), &s(&b["node"]), &s(&b["summary"]))
}

/// Atomically renames an existing project and migrates all project-scoped rows across SQLite tables.
pub fn rename_project(hive: &Hive, from_slug: &str, to_slug: &str, title: &str, path: &str, node: &str, summary: &str) -> Result<Value, String> {
    let from_raw = from_slug.trim();
    if !is_named_project(from_raw) { return Err("Give a valid existing non-reserved source project slug.".into()); }
    let to = sanitize_project_slug(to_slug);
    if !is_named_project(&to) { return Err("Give a valid non-reserved target project slug.".into()); }
    if from_raw.eq_ignore_ascii_case(&to) { return Err("Source and target project slugs must be different.".into()); }
    let res = hive.db.with_transaction(|c| {
        let src = load_project(c, from_raw)?.ok_or_else(|| format!("No project `{from_raw}` found."))?;
        if src.slug.eq_ignore_ascii_case(&to) { return Err("Source and target project slugs must be different.".into()); }
        let dst = load_project(c, &to)?;
        if let Some(ref d) = dst {
            if d.lead_agent_id > 0 && d.lead_agent_id != src.lead_agent_id {
                return Err(format!("Cannot rename project `{}` to `{to}`: target project already has a different active Lead agent (#{}).", src.slug, d.lead_agent_id));
            }
        }
        let lead_aid = if src.lead_agent_id > 0 { src.lead_agent_id } else { dst.as_ref().map_or(0, |d| d.lead_agent_id) };
        let lead_tid = if src.lead_task_id > 0 { src.lead_task_id } else { dst.as_ref().map_or(0, |d| d.lead_task_id) };
        let old_p = src.path.trim().trim_end_matches('/');
        let new_p: String = if !path.trim().is_empty() { path.trim().trim_end_matches('/').to_string() } else if !old_p.is_empty() { old_p.to_string() } else { dst.as_ref().map(|d| d.path.trim().trim_end_matches('/').to_string()).unwrap_or_default() };
        let new_node: String = if !node.trim().is_empty() { node.trim().to_string() } else if !src.node.trim().is_empty() { src.node.trim().to_string() } else { dst.as_ref().map(|d| d.node.trim().to_string()).unwrap_or_default() };
        let new_title = if !title.trim().is_empty() { short(title.trim(), 80) } else if let Some(b) = path_base(&new_p) { short(b, 80) } else { to.clone() };
        let new_nodes = merge_nodes(&src.default_nodes, dst.as_ref().map_or("[]", |d| d.default_nodes.as_str()), &new_node);
        let new_status = if !src.status.trim().is_empty() { src.status.trim().into() } else { "active".to_string() };
        let new_summary = merge_summaries(&[summary, &src.summary, dst.as_ref().map_or("", |d| d.summary.as_str())]);
        let new_upd = src.updated.max(dst.as_ref().map_or(0, |d| d.updated)).max(now());
        c.execute("delete from projects where lower(slug)=lower(?1)", params![src.slug]).map_err(|e| e.to_string())?;
        if let Some(ref d) = dst { if d.slug != to { c.execute("delete from projects where slug=?1", params![d.slug]).map_err(|e| e.to_string())?; } }
        c.execute("insert into projects(slug,title,summary,default_nodes,path,node,status,updated,lead_agent_id,lead_task_id) values(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) on conflict(slug) do update set title=excluded.title,summary=excluded.summary,default_nodes=excluded.default_nodes,path=excluded.path,node=excluded.node,status=excluded.status,updated=excluded.updated,lead_agent_id=excluded.lead_agent_id,lead_task_id=excluded.lead_task_id",
            params![to, new_title, new_summary, new_nodes, new_p, new_node, new_status, new_upd, lead_aid, lead_tid]).map_err(|e| e.to_string())?;
        let tasks = c.execute("update tasks set project=?1 where lower(project)=lower(?2)", params![to, src.slug]).map_err(|e| e.to_string())?;
        let _ = c.execute("update tasks set project=?1 where lower(project)=lower(?1) and project!=?1", params![to]);
        let reqs: Vec<(i64, String)> = c.prepare("select id,coalesce(context,'') from requests where lower(project)=lower(?1) or (json_valid(context) and lower(coalesce(json_extract(context,'$.project'),''))=lower(?1))").map_err(|e| e.to_string())?.query_map(params![src.slug], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        for (rid, ctx_raw) in &reqs {
            if let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(ctx_raw) {
                m.insert("project".into(), json!(to));
                if let Some(f) = m.get("folder").and_then(Value::as_str).map(String::from) { if let Some(rw) = rewrite_path(&f, old_p, &new_p) { m.insert("folder".into(), json!(rw)); } }
                c.execute("update requests set project=?1, context=?2 where id=?3", params![to, Value::Object(m).to_string(), rid]).map_err(|e| e.to_string())?;
            } else { c.execute("update requests set project=?1 where id=?2", params![to, rid]).map_err(|e| e.to_string())?; }
        }
        let aprs: Vec<(String, String)> = c.prepare("select id,coalesce(folder,'') from approvals where lower(project)=lower(?1)").map_err(|e| e.to_string())?.query_map(params![src.slug], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        for (aid, af) in &aprs {
            if let Some(rw) = rewrite_path(af, old_p, &new_p) { c.execute("update approvals set project=?1, folder=?2 where id=?3", params![to, rw, aid]).map_err(|e| e.to_string())?; }
            else { c.execute("update approvals set project=?1 where id=?2", params![to, aid]).map_err(|e| e.to_string())?; }
        }
        let mut rules = 0usize;
        for (rid, sc) in c.prepare("select id,coalesce(scope,'') from rules where trim(coalesce(scope,''))!=''").map_err(|e| e.to_string())?.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())? {
            if let Some(nsc) = rewrite_scope(&sc, &src.slug, &to, old_p, &new_p) { c.execute("update rules set scope=?1 where id=?2", params![nsc, rid]).map_err(|e| e.to_string())?; rules += 1; }
        }
        if let Ok(mut st) = c.prepare("select id,coalesce(scope,'') from rule_exemptions where trim(coalesce(scope,''))!=''") {
            for (eid, sc) in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).ok().into_iter().flatten().flatten() {
                if let Some(nsc) = rewrite_scope(&sc, &src.slug, &to, old_p, &new_p) { let _ = c.execute("update rule_exemptions set scope=?1 where id=?2", params![nsc, eid]); }
            }
        }
        let mut objects = 0usize;
        for (oid, kind, sc, st, ot, dj) in c.prepare("select id,kind,scope,status,title,data_json from objects where trim(coalesce(scope,''))!=''").map_err(|e| e.to_string())?.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?))).map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())? {
            if let Some(nsc) = rewrite_scope(&sc, &src.slug, &to, old_p, &new_p) {
                c.execute("update objects set scope=?1 where id=?2", params![nsc, oid]).map_err(|e| e.to_string())?;
                c.execute("delete from objects_fts where cast(ref_id as integer)=?1", params![oid]).map_err(|e| e.to_string())?;
                if !matches!(st.as_str(), "deleted" | "archived") { c.execute("insert into objects_fts(kind,ref_id,scope,title,body) values(?1,?2,?3,?4,?5)", params![kind, oid.to_string(), nsc, ot, dj]).map_err(|e| e.to_string())?; }
                objects += 1;
            }
        }
        c.execute("delete from semantic_embeddings where lower(project)=lower(?1) and exists(select 1 from semantic_embeddings s2 where s2.entity_kind=semantic_embeddings.entity_kind and s2.entity_id=semantic_embeddings.entity_id and lower(s2.project)=lower(?2))", params![to, src.slug]).map_err(|e| e.to_string())?;
        let embeddings = c.execute("update semantic_embeddings set project=?1 where lower(project)=lower(?2)", params![to, src.slug]).map_err(|e| e.to_string())?;
        c.execute("delete from project_links where lower(project_slug)=lower(?1) and url in (select url from project_links where lower(project_slug)=lower(?2))", params![to, src.slug]).map_err(|e| e.to_string())?;
        let links = c.execute("update or ignore project_links set project_slug=?1 where lower(project_slug)=lower(?2)", params![to, src.slug]).map_err(|e| e.to_string())?;
        c.execute("delete from project_links where lower(project_slug)=lower(?1)", params![src.slug]).map_err(|e| e.to_string())?;
        if lead_aid > 0 {
            if let Some(cur) = c.query_row("select coalesce(session_title,'') from agents where id=?1", params![lead_aid], |r| r.get::<_, String>(0)).optional().map_err(|e| e.to_string())? {
                let ct = cur.trim();
                if !ct.is_empty() && (ct.eq_ignore_ascii_case(&src.slug) || (!src.title.trim().is_empty() && ct.eq_ignore_ascii_case(src.title.trim()))) {
                    c.execute("update agents set session_title=?1 where id=?2", params![new_title, lead_aid]).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(json!({"ok":true,"renamed":true,"from_slug":src.slug,"project":to,"title":new_title,"path":new_p,"node":new_node,"migrated":{"tasks":tasks,"requests":reqs.len(),"approvals":aprs.len(),"rules":rules,"objects":objects,"embeddings":embeddings,"links":links}}))
    })?;
    crate::db::embeddings::invalidate_cache(&hive.db);
    hive.bump();
    Ok(res)
}

fn should_auto_rename(hive: &Hive, row: &Value, aid: i64, old_p: &str, old_lead: i64, eff_p: &str) -> bool {
    let (na, nb) = (old_p.trim().trim_end_matches(['/', '\\']), eff_p.trim().trim_end_matches(['/', '\\']));
    let same_parent = !na.is_empty() && !nb.is_empty() && !na.eq_ignore_ascii_case(nb)
        && Path::new(na).parent().zip(Path::new(nb).parent()).is_some_and(|(pa, pb)| { let (sa, sb) = (pa.to_string_lossy(), pb.to_string_lossy()); !sa.is_empty() && sa != "/" && sa != "\\" && sa.eq_ignore_ascii_case(&sb) });
    if same_parent || (aid > 0 && old_lead == aid && !eff_p.eq_ignore_ascii_case(na)) { return true; }
    let ag = (aid > 0).then(|| hive.db.get("select coalesce(role,'') as role, coalesce(name,'') as name, coalesce(session_title,'') as st from agents where id=?", args!(aid))).flatten();
    if !(ag.as_ref().is_some_and(|r| s(&r["role"]).eq_ignore_ascii_case("subagent")) || matches!(s(&row["mode"]).as_str(), "checklist" | "worker" | "direct" | "subagent" | "external" | "")) { return false; }
    let rid = row["request_id"].as_i64().unwrap_or(0);
    let rtxt = (rid > 0).then(|| hive.db.get("select coalesce(text,'') as t from requests where id=?", args!(rid)).map(|r| s(&r["t"]))).flatten().unwrap_or_default();
    let has_kw = |t: &str| { let l = t.to_ascii_lowercase(); ["renam", "rebrand", "re-brand", "re-nam"].iter().any(|k| l.contains(k)) };
    let hay = format!("{}\n{}\n{}\n{}\n{}", s(&row["title"]), s(&row["quote"]), ag.as_ref().map(|r| s(&r["st"])).unwrap_or_default(), ag.as_ref().map(|r| s(&r["name"])).unwrap_or_default(), rtxt);
    has_kw(&hay) || (aid > 0 && hive.db.all("select coalesce(title,'') as t, coalesce(quote,'') as q from tasks where agent_id=? order by id desc limit 5", args!(aid)).iter().any(|r| has_kw(&format!("{} {}", s(&r["t"]), s(&r["q"])))))
}

/// Attaches a workspace folder to a task/session, or atomically renames/migrates its existing project.
pub fn attach_task_workspace(hive: &Hive, task_id: i64, path: &str, title: &str, slug: &str, node: &str, summary: &str) -> Result<Value, String> {
    let path = path.trim().trim_end_matches('/');
    if task_id <= 0 || path.is_empty() { return Err("Give a valid task and non-empty workspace folder path.".into()); }
    let row = hive.db.get("select id,request_id,agent_id,coalesce(project,'') as project,coalesce(title,'') as title,coalesce(quote,'') as quote,coalesce(mode,'worker') as mode from tasks where id=?", args!(task_id)).ok_or(format!("no task #{task_id}"))?;
    let raw_slug = if !slug.trim().is_empty() { sanitize_project_slug(slug) } else {
        let resolved = resolve_project(hive, path, "");
        if !resolved.is_empty() { resolved } else { sanitize_project_slug(path.rsplit('/').next().unwrap_or("project")) }
    };
    let clean_slug = if raw_slug.is_empty() { format!("project-{task_id}") } else { short(&raw_slug, 64) };
    let clean_title = if !title.trim().is_empty() { short(title.trim(), 80) } else { path_base(path).unwrap_or(&clean_slug).into() };
    let clean_node = node.trim();
    let existing_path = hive.db.get("select path from projects where lower(slug)=lower(?)", args!(clean_slug.clone())).map(|r| s(&r["path"])).unwrap_or_default();
    let eff_path = if path.starts_with("/opt/") && existing_path.starts_with("/Users/") { existing_path.as_str() } else { path };
    let aid = row["agent_id"].as_i64().unwrap_or(0);
    let old_proj = s(&row["project"]).trim().to_string();
    if is_named_project(&old_proj) && !old_proj.eq_ignore_ascii_case(&clean_slug) {
        if let Some(old_row) = hive.db.get("select slug,coalesce(path,'') as path,coalesce(lead_agent_id,0) as lead from projects where lower(slug)=lower(?) limit 1", args!(old_proj)) {
            let (old_slug, old_path, old_lead) = (s(&old_row["slug"]), s(&old_row["path"]), old_row["lead"].as_i64().unwrap_or(0));
            let conflict = hive.db.get("select coalesce(lead_agent_id,0) as lead from projects where lower(slug)=lower(?) limit 1", args!(clean_slug.clone())).is_some_and(|r| { let tl = r["lead"].as_i64().unwrap_or(0); tl > 0 && tl != old_lead });
            if !conflict && should_auto_rename(hive, &row, aid, &old_path, old_lead, eff_path) {
                let ren = rename_project(hive, &old_slug, &clean_slug, &clean_title, eff_path, clean_node, summary)?;
                hive.log(aid, task_id, 0, "hive", &format!("Renamed project workspace: {old_slug} -> {clean_slug} ({eff_path})"));
                hive.bump();
                return Ok(json!({"ok":true,"renamed":true,"from_slug":ren["from_slug"],"task_id":task_id,"project":ren["project"],"title":ren["title"],"path":ren["path"],"node":ren["node"],"migrated":ren["migrated"]}));
            }
        }
    }
    let default_nodes = (!clean_node.is_empty()).then(|| json!([clean_node]));
    let proj = upsert_project_full(hive, Actor::orchestrator(), &clean_slug, &clean_title, summary, default_nodes.as_ref(), (Some(eff_path), (!clean_node.is_empty()).then_some(clean_node)))?;
    if aid > 0 { hive.db.run("update tasks set project=? where agent_id=? or id=?", args!(clean_slug.clone(), aid, task_id)); }
    else { hive.db.run("update tasks set project=? where id=?", args!(clean_slug.clone(), task_id)); }
    let req_ids: Vec<i64> = if aid > 0 { hive.db.all("select distinct request_id from tasks where (agent_id=? or id=?) and request_id>0", args!(aid, task_id)).into_iter().filter_map(|r| r["request_id"].as_i64()).collect() } else { row["request_id"].as_i64().filter(|&n| n > 0).into_iter().collect() };
    for rid in req_ids {
        if let Some(req_row) = hive.db.get("select context from requests where id=?", args!(rid)) {
            let mut ctx: Value = serde_json::from_str(&s(&req_row["context"])).unwrap_or_else(|_| json!({}));
            if !ctx.is_object() { ctx = json!({}); }
            if let Some(m) = ctx.as_object_mut() { m.insert("folder".into(), json!(eff_path)); m.insert("project".into(), json!(clean_slug)); }
            hive.db.run("update requests set context=? where id=?", args!(ctx.to_string(), rid));
        }
    }
    hive.log(aid, task_id, 0, "hive", &format!("Attached project workspace: {clean_title} ({eff_path})"));
    hive.bump();
    Ok(json!({"ok":true,"task_id":task_id,"project":clean_slug,"title":s(&proj["title"]),"path":eff_path,"node":s(&proj["node"])}))
}

#[cfg(test)]
#[path = "project_rename_tests.rs"]
mod tests;
