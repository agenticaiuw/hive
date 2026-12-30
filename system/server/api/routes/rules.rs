//! Authenticated routes for `/api/rules*`, `/api/approvals*`, `/api/knowledge*`, `/api/objects*`, `/api/memory`, `/api/context/brief`, `/api/telemetry/usage`, `/api/feedback`, `/api/immune/*`, and `/api/embeddings/*`.
use crate::{
    api::auth::{ok_or, part_id, s, with_kit},
    args,
    hive::Hive,
    http::{Req, Res},
    ops::{self, Actor},
};
use serde_json::{json, Value};
use std::sync::Arc;

fn audit_folder(hive: &Hive, folder: &str, project: &str) -> Option<String> {
    let (f, p) = (folder.trim(), project.trim());
    if !f.is_empty() && std::path::Path::new(f).is_dir() { return Some(f.into()); }
    if !p.is_empty() {
        if let Some(path) = hive.db.get("select path from projects where lower(slug)=lower(?) and trim(path)!=''", args!(p)).map(|r| s(&r["path"])).filter(|x| std::path::Path::new(x).is_dir()) { return Some(path); }
        if let Ok(d) = hive.project_dir(p) { if d.is_dir() { return Some(d.to_string_lossy().into_owned()); } }
    }
    if let Some(r) = hive.repo.as_deref().filter(|r| r.is_dir()) {
        return Some(r.to_string_lossy().into_owned());
    }
    hive.db.all("select path from projects where trim(path)!='' order by updated desc limit 5", &[])
        .into_iter().map(|r| s(&r["path"])).find(|x| std::path::Path::new(x).is_dir())
}

pub(in crate::api) fn all_active_rules(hive: &Hive) -> Vec<Value> {
    hive.db.all("select * from rules where active=1 order by id", &[])
}

fn git_cache_key(dir: &str) -> (String, u128) {
    let mut cur = Some(std::path::Path::new(dir));
    for _ in 0..8 {
        let Some(d) = cur else { break };
        let dot_git = d.join(".git");
        if dot_git.exists() {
            let gd = if dot_git.is_dir() {
                dot_git
            } else if let Some(rel) = std::fs::read_to_string(&dot_git).ok().and_then(|t| t.trim().strip_prefix("gitdir:").map(|s| s.trim().to_string())) {
                let p = std::path::PathBuf::from(rel);
                if p.is_absolute() { p } else { d.join(p) }
            } else {
                break;
            };
            let head = std::fs::read_to_string(gd.join("HEAD")).unwrap_or_default();
            let oid = if let Some(r) = head.trim().strip_prefix("ref: ") {
                std::fs::read_to_string(gd.join(r.trim())).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| {
                    std::fs::read_to_string(gd.join("packed-refs")).ok().and_then(|pr| {
                        pr.lines().find_map(|l| l.strip_suffix(&format!(" {}", r.trim())).map(|sha| sha.trim().to_string()))
                    }).unwrap_or_default()
                })
            } else {
                head.trim().to_string()
            };
            let idx_mt = std::fs::metadata(gd.join("index")).and_then(|m| m.modified()).ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            return (oid, idx_mt);
        }
        cur = d.parent();
    }
    (String::new(), 0)
}

fn rules_rev(rules: &[Value]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for r in rules {
        r["id"].as_i64().unwrap_or(0).hash(&mut h);
        r["active"].as_i64().unwrap_or(1).hash(&mut h);
        s(&r["when_json"]).hash(&mut h);
        if r["when"].is_object() { r["when"].to_string().hash(&mut h); }
    }
    h.finish()
}

fn cached_scan_rule_refs(hive: &Hive, dir: &str, rules: &[Value]) -> crate::hive::RuleRefsPair {
    let (head_oid, idx_mt) = git_cache_key(dir);
    let key = (hive_protocol::canonical_folder(dir), head_oid, idx_mt, rules_rev(rules));
    if let Some(hit) = hive.rule_refs_cache.lock().unwrap().get(&key).cloned() {
        return hit;
    }
    let val = hive_rules::scan_rule_refs(dir, rules);
    let mut g = hive.rule_refs_cache.lock().unwrap();
    if g.len() >= 32 { g.clear(); }
    g.insert(key, val.clone());
    val
}

pub(in crate::api) fn rules_payload(hive: &Hive, rows: Vec<Value>, folder: &str, project: &str, include_refs: bool) -> Vec<Value> {
    let mut out: Vec<Value> = rows.into_iter().map(ops::hydrate_rule).collect();
    let mut refs_map = if include_refs {
        audit_folder(hive, folder, project).map(|dir| cached_scan_rule_refs(hive, &dir, &out).0).unwrap_or_default()
    } else {
        Default::default()
    };
    for r in &mut out {
        let rid = r["id"].as_i64().unwrap_or(0);
        r["code_refs"] = json!(refs_map.remove(&rid).unwrap_or_default());
    }
    out
}

fn hydrate_memory_item(row: &Value) -> Value {
    let m: Value = serde_json::from_str(&s(&row["meta"])).unwrap_or_else(|_| json!({}));
    let (updated, archived_at) = (row["updated"].as_i64().unwrap_or(0), row["archived_at"].as_i64().unwrap_or(0));
    let at = m["_origin"]["recorded_at"].as_i64().filter(|&x| x > 0).unwrap_or(updated);
    json!({
        "id": row["id"].as_i64().unwrap_or(0), "tier": s(&row["tier"]), "key": s(&row["key"]), "title": s(&row["title"]), "value": s(&row["value"]),
        "category": s(&m["category"]), "org": s(&m["org"]), "email": s(&m["email"]), "phone": s(&m["phone"]), "selectors": s(&m["selectors"]),
        "pinned": m["pinned"] == true, "hidden": m["hidden"] == true, "uses": row["uses"].as_i64().unwrap_or(0), "fails": row["fails"].as_i64().unwrap_or(0),
        "acks": row["acks"].as_i64().unwrap_or(0), "exposures": row["exposures"].as_i64().unwrap_or(0), "verified_at": row["verified_at"].as_i64().unwrap_or(0),
        "archived_at": archived_at, "superseded_by": row["superseded_by"].as_i64().unwrap_or(0), "status": if archived_at > 0 { "archived" } else { "active" },
        "origin": m["_origin"], "at": at, "updated": updated,
    })
}

pub(super) fn handle(hive: &Arc<Hive>, req: &Req, m: &str, parts: &[&str], b: &Value) -> Option<Res> {
    let id = |i: usize| part_id(parts, i);
    let res = match (m, parts) {
        ("GET", ["api", "rules"]) => {
            let st_q = req.q("status").trim().to_ascii_lowercase();
            let include_dev = matches!(req.q("include_dev").trim(), "1" | "true");
            if st_q == "proposed" { return Some(Res::json(&json!(crate::hive::rule_proposals::list_proposed_rules_filtered(hive, req.q("folder"), req.q("project"), include_dev)))); }
            let base = if [req.q("site"), req.q("folder"), req.q("app"), req.q("node"), req.q("project")].iter().all(|x| x.is_empty()) {
                all_active_rules(hive)
            } else {
                ops::rules_for(hive, &[req.q("node").into()], req.q("site"), req.q("app"), req.q("folder"), req.q("project"))
            };
            let mut out = rules_payload(hive, base, req.q("folder"), req.q("project"), req.q("include_refs") == "1");
            if st_q == "all" { out.extend(crate::hive::rule_proposals::list_proposed_rules_filtered(hive, req.q("folder"), req.q("project"), include_dev)); }
            Res::json(&json!(out))
        }
        ("GET", ["api", "rules", "triage"]) => Res::json(&crate::hive::rule_triage::triage_payload(hive)),
        ("POST", ["api", "rules", "triage", "resolve"]) => ok_or(crate::hive::rule_triage::resolve_triage_cluster(hive, b), 400),
        ("POST", ["api", "rules", _, "dry-run"]) => ok_or(crate::hive::rule_proposals::dry_run_proposal(hive, id(2), b), 400),
        ("POST", ["api", "rules", _, "confirm"]) => ok_or(crate::hive::rule_proposals::confirm_rule_proposal(hive, id(2), b), 400),
        ("POST", ["api", "rules", _, "dismiss"]) => ok_or(crate::hive::rule_proposals::dismiss_rule_proposal(hive, id(2)), 400),
        ("POST", ["api", "rules", _, "override"]) => ok_or(ops::override_rule(hive, id(2)), 404),
        ("GET", ["api", "approvals"]) => Res::json(&json!(ops::list_approvals(hive, req.q("status")))),
        ("POST", ["api", "approvals"]) => ok_or(ops::request_external_approval(hive, b), 400),
        ("GET", ["api", "approvals", aid]) => match ops::get_approval(hive, aid) { Some(a) => Res::json(&a), None => Res::err(404, "No such approval request.") },
        ("POST", ["api", "approvals", "policy"]) => ok_or(ops::set_approval_policy(hive, &s(&b["tool"]), &s(&b["action"]), b["allow"].as_bool().unwrap_or(false)), 400),
        ("POST", ["api", "approvals", aid, "decide"]) => ok_or(ops::decide_approval(hive, aid, b), 400),
        ("POST", ["api", "approvals", "resolve-event"]) => ok_or(ops::resolve_matching_approvals(hive, &s(&b["event"]), &s(&b["detail"]), &s(&b["target"])), 400),
        // @synthesis: preserves 2a59a6fe rule provenance enforcement on active rules while routing status="proposed" to non-blocking rule_proposals::propose_rule
        ("POST", ["api", "rules"]) => ok_or(if s(&b["status"]).trim().eq_ignore_ascii_case("proposed") {
            crate::hive::rule_proposals::propose_rule(hive, b)
        } else {
            let ns = { let v = s(&b["namespace"]); if !v.trim().is_empty() { v } else { s(&b["when"]["namespace"]) } };
            let sk = { let v = s(&b["source_kind"]); if !v.trim().is_empty() { v } else { s(&b["when"]["source_kind"]) } };
            let su = { let v = s(&b["source_url"]); if !v.trim().is_empty() { v } else { s(&b["when"]["source_url"]) } };
            let (cmd, wj) = crate::hive::rule_proposals::merge_when_meta(b, "", "", false);
            ops::add_rule_replacing_with_rationale(hive, &s(&b["text"]), &s(&b["quote"]), &s(&b["scope"]), b["replaces"].as_i64().unwrap_or(0), crate::db::rules_ops::RuleRationale { rationale: &s(&b["rationale"]), failure_mode: &s(&b["failure_mode"]), tradeoff: &s(&b["tradeoff"]), synthesis_note: &s(&b["synthesis_note"]), origin_task_id: b["origin_task_id"].as_i64().unwrap_or(0), namespace: &ns, source_kind: &sk, source_url: &su, source_quote: &s(&b["source_quote"]), enforce_provenance: sk.trim() != "system", allow_downgrade: b["allow_downgrade"] == true }).map(|rid| { ops::set_rule_meta(hive, rid, &cmd, &json!(wj)); json!({"id":rid,"open_decisions":crate::hive::manager::open_decisions(hive, &s(&b["scope"])).len()}) })
        }, 400),
        ("GET", ["api", "knowledge", "health"]) => Res::json(&crate::hive::manager::health_report(hive)),
        ("GET", ["api", "knowledge", "view"]) => Res::new(200, "text/html; charset=utf-8", with_kit(hive, &crate::hive::kb_view::render_html_with_focus(&crate::hive::kb_view::snapshot_for_view(hive, req.q("tab")), req.q("tab"), req.q("chrome") == "single", req.q("focus")), json!({"home":"/api/knowledge"})))
            .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: 'self'; font-src data: 'self'; connect-src 'self'; form-action 'none'"),
        ("GET", ["api", "knowledge", "slice"]) => Res::json(&crate::hive::kb_view::slice(hive, req.q("tab"), req.q("item").parse::<i64>().unwrap_or(0))),
        ("POST", ["api", "knowledge", "action"]) => ok_or(crate::hive::kb_view::handle_action(hive, b), 400),
        ("POST", ["api", "knowledge", "consolidate"]) => Res::json(&if s(&b["mode"]) == "hygiene" { crate::hive::manager::run_hygiene(hive) } else { crate::hive::manager::run_manager_cycle(hive) }),
        ("POST", ["api", "knowledge", "resolve"]) => ok_or(crate::hive::manager::resolve_decision(hive, b["id"].as_i64().unwrap_or(0), &s(&b["choice"])), 400),
        ("POST", ["api", "knowledge", "restore"]) => ok_or(crate::hive::manager::restore_item(hive, &s(&b["kind"]), b["id"].as_i64().unwrap_or(0)), 400),
        ("PUT" | "PATCH", ["api", "rules", _]) => ok_or(if hive.db.get("select 1 from rules where id=? and active=0 and status='proposed' and coalesce(archived_at,0)=0", args!(id(2))).is_some() {
            crate::hive::rule_proposals::edit_rule_proposal(hive, id(2), b)
        } else {
            ops::update_rule(hive, Actor::owner(), id(2), b.get("text").and_then(Value::as_str), b.get("scope").and_then(Value::as_str)).inspect(|_| { if b.get("check_cmd").is_some() || b.get("when").is_some() || b.get("path_glob").is_some() || b.get("verifier_snippet").is_some() { let (cmd, wj) = crate::hive::rule_proposals::merge_when_meta(b, "", "", false); ops::set_rule_meta(hive, id(2), &cmd, &json!(wj)); } })
        }, 400),
        ("DELETE", ["api", "rules", _]) => ok_or(ops::delete_rule(hive, Actor::owner(), id(2)).map(|()| json!({"ok":true})), 403),
        ("POST", ["api", "rules", "telemetry"]) => {
            let ids: Vec<i64> = b["rule_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            let mids: Vec<i64> = b["memory_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            let (passed, kind) = (b["passed"].as_bool().unwrap_or(true), s(&b["kind"]));
            let trigger = { let t = s(&b["trigger"]); if t.trim().is_empty() { "on_prompt".into() } else { t } };
            let (mut tid, mut aid) = (b["task_id"].as_i64().unwrap_or(0), 0i64);
            if tid > 0 { aid = hive.db.get("select agent_id from tasks where id=?", args!(tid)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0); }
            else if let Some((rtid, raid)) = ops::resolve_active_session_task(hive, &s(&b["session"])) { tid = rtid; aid = raid; }
            match kind.as_str() {
                "ack" | "check" => { ops::record_rule_acks(hive, &ids, passed); if !mids.is_empty() { crate::memory::record_acks(&hive.db, &mids, passed); } }
                "exposure" => { ops::record_rule_exposures(hive, &ids); if !mids.is_empty() { crate::memory::record_exposures(&hive.db, &mids); } }
                _ => { ops::record_rule_telemetry(hive, &ids, passed); if !mids.is_empty() { crate::memory::record_exposures(&hive.db, &mids); } }
            }
            ops::record_telemetry_event(hive, tid, aid, &trigger, if kind.is_empty() { "shown" } else { &kind }, &ids, &mids, &s(&b["note"]));
            if let Some(infs) = b["influences"].as_array().filter(|a| !a.is_empty()) {
                crate::hive::catchup_view::record_influences(hive, aid, tid, &trigger, infs);
            }
            Res::json(&json!({"ok":true,"task_id":tid,"rules":ids.len(),"memories":mids.len()}))
        }
        ("GET", ["api", "telemetry", "usage"]) => Res::json(&ops::telemetry_usage(hive, req.q("kind"), req.q("id").parse::<i64>().unwrap_or(0))),
        ("GET", ["api", "memory"]) => ok_or(ops::memory(hive, &{ let k = { let x = req.q("kind"); if !x.is_empty() { x } else { req.q("tier") } }; if req.q("q").is_empty() { json!({"action":"get","kind":k,"key":req.q("key"),"host":req.q("host")}) } else { json!({"action":"search","query":req.q("q"),"kind":k,"mode":req.q("mode"),"project":req.q("project"),"folder":req.q("folder"),"include_personal":req.q("include_personal") == "1","limit":req.q("limit").parse::<i64>().unwrap_or(10)}) } }), 400),
        ("POST", ["api", "memory"]) => ok_or(ops::memory(hive, b).inspect(|_| { if matches!(s(&b["action"]).as_str(), "save_profile" | "save_contact" | "save_playbook") { crate::hive::manager::emit_event(hive, "memory_saved", "", 0, &format!("{}: {}", s(&b["key"]), s(&b["value"]))); } }), 400),
        ("GET", ["api", "memory", _]) => match hive.db.get("select * from memory where id=?", args!(id(2))) {
            Some(r) => Res::json(&json!({"ok": true, "item": hydrate_memory_item(&r)})),
            None => Res::err(404, "No such memory entry."),
        },
        ("PUT" | "PATCH", ["api", "memory", _]) => match crate::db::memory::update_entry(&hive.db, id(2), b) {
            Ok(_) => { hive.bump(); match hive.db.get("select * from memory where id=?", args!(id(2))) { Some(r) => Res::json(&json!({"ok": true, "item": hydrate_memory_item(&r)})), None => Res::err(404, "No such memory entry.") } }
            Err(e) => Res::err(if e.starts_with("No memory #") { 404 } else { 400 }, &e),
        },
        ("DELETE", ["api", "memory", _]) => match hive.db.get("select * from memory where id=?", args!(id(2))) {
            None => Res::err(404, "No such memory entry."),
            Some(row) if matches!(req.q("hard"), "1" | "true") => {
                let (mid, tier) = (id(2), s(&row["tier"]));
                let rid = if tier == "profile" { s(&row["key"]) } else { mid.to_string() };
                hive.db.run("delete from memory where id=?", args!(mid));
                hive.db.run("delete from memory_fts where tier=? and ref_id=?", args!(tier, rid));
                crate::db::embeddings::delete_embedding(&hive.db, hive_protocol::embeddings::ENTITY_MEMORY, &format!("mem:{mid}"));
                hive.bump();
                Res::json(&json!({"ok": true, "id": mid, "deleted": true}))
            }
            Some(_) => ok_or(crate::db::memory::archive_row(&hive.db, id(2), 0, "owner archived").inspect(|_| hive.bump()), 400),
        },
        ("GET", ["api", "context", "brief"]) => Res::json(&crate::hive::brief::compile_context_brief(hive, req.q("folder"), req.q("project"), req.q("max_tokens").parse().ok())),
        ("POST", ["api", "context", "brief"]) => ok_or(crate::hive::brief::save_config_or_override(hive, b), 400),
        ("GET", ["api", "objects"]) => Res::json(&json!({"objects": ops::list_objects(hive, req.q("kind"), req.q("scope"), req.q("status"), req.q("q"), req.q("limit").parse::<i64>().unwrap_or(80)), "kinds": ops::object_kinds_summary(hive)})),
        ("POST", ["api", "objects"]) => ok_or(ops::put_object(hive, b), 400),
        ("GET", ["api", "objects", _]) => match hive.db.get("select * from objects where id=?", args!(id(2))) { Some(r) => Res::json(&crate::db::objects::hydrate_object(r)), None => Res::err(404, "No such object.") },
        ("GET", ["api", "objects", _, "view"]) => match hive.db.get("select view_html from objects where id=?", args!(id(2))) {
            Some(r) if !s(&r["view_html"]).trim().is_empty() => Res::new(200, "text/html; charset=utf-8", s(&r["view_html"])).header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:"),
            _ => Res::err(404, "No HTML view for this object."),
        },
        ("PATCH" | "PUT", ["api", "objects", _]) => ok_or(ops::update_object(hive, id(2), b), 400),
        ("DELETE", ["api", "objects", _]) => ok_or(ops::delete_object(hive, id(2)).map(|()| json!({"ok":true})), 404),
        ("GET", ["api", "feedback"]) => Res::json(&json!(ops::list_objects(hive, "feedback", "", req.q("status"), req.q("q"), 100))),
        ("POST", ["api", "feedback"]) => ok_or(ops::report_feedback(hive, &s(&b["category"]), &s(&b["summary"]), &s(&b["detail"]), &s(&b["component"])), 400),
        ("GET", ["api", "immune", "bundle"]) => Res::json(&json!({"version": 0, "guards": [], "meta_classes": [], "jit_alerts": [], "project_lineage": [], "retired": true})),
        ("POST", ["api", "immune", "events"]) => Res::json(&json!({"ok": true, "retired": true})),
        ("GET", ["api", "embeddings", "status"]) => Res::json(&crate::db::embeddings::embedding_stats(&hive.db)),
        ("GET", ["api", "embeddings", "search"]) => Res::json(&crate::db::embeddings::search_api(&hive.db, req.q("q"), req.q("kind"), req.q("project"), req.q("limit").parse().unwrap_or(10))),
        ("POST", ["api", "embeddings", "backfill"]) => {
            let mut repos: Vec<(String, std::path::PathBuf)> = crate::db::project_paths(&hive.db).into_iter().map(|(sl, p)| (sl, std::path::PathBuf::from(p))).filter(|(_, p)| p.is_dir()).collect();
            if let Some(r) = hive.repo.clone().filter(|p| p.is_dir()) { if !repos.iter().any(|(sl, _)| sl.eq_ignore_ascii_case("hive")) { repos.push(("hive".into(), r)); } }
            let res = crate::db::embeddings::backfill_selective_corpus(&hive.db, &repos, 48, 0, b["max"].as_u64().unwrap_or(1000) as usize);
            Res::json(&json!({"backfill": res, "status": crate::db::embeddings::embedding_stats(&hive.db)}))
        }
        _ => return None,
    };
    Some(res)
}
