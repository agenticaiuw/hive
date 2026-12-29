//! Out-of-band Ambient Hive Manager: deterministic Knowledge Base hygiene and decision management.
//! Never modifies, merges, or deletes the owner's raw Ideas/Notes (`kind='note'`) or transcripts.
use crate::{db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

pub fn index_life_config(_hive: &Hive) -> Value { json!({"enabled": false, "retired": true}) }
pub fn save_index_life_config(_hive: &Hive, _patch: &Value) -> Result<Value, String> { Err("Continuous Index My Life runner has been retired.".into()) }
pub fn research_backing() -> Value { json!([{"area":"Active Acknowledgments","summary":"Counts only active agent citations, check_cmd passes, and memory acks instead of passive prompt injections, while exempting negative guardrails from silent-compliance bias.","sources":["MemRL (2025)","ACE Utility (2025)","ACT-R Activation"]},{"area":"Knowledge Base & Soft-Archive","summary":"Stores durable facts with free-form categories and bi-temporal soft-archiving so synthesized or superseded entries remain auditable and 1-click restorable.","sources":["Graphiti Bi-Temporal Memory (arXiv:2501.13956)","Letta MemFS"]},{"area":"Deterministic Hygiene","summary":"Reconciles duplicate rules, memories, contacts, and scopes deterministically over shared state without background LLM polling.","sources":["Google/MIT Multi-Agent Scaling (arXiv:2512.08296)"]},{"area":"Proactive Clarification","summary":"Decouples pre-flight ambiguity detection from execution before committing work, compounding answers into preference memory and logging trajectories.","sources":["Su & Cardie Action-Judgment Dissociation (arXiv:2605.25284)","UserBench (arXiv:2507.22034)","InteractComp (arXiv:2510.24668)"]}]) }
pub fn emit_event(hive: &Hive, kind: &str, scope: &str, ref_id: i64, summary: &str) {
    let ts = now(); let data = json!({"event_kind": kind, "ref_id": ref_id, "summary": short(summary, 240), "at": ts});
    hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('hive_event',?,'open',?,?,?,?)", args!(scope.trim(), short(&format!("{kind}: {summary}"), 120), data.to_string(), ts, ts));
    hive.db.run("delete from objects where kind='hive_event' and id not in (select id from objects where kind='hive_event' order by id desc limit 200)", &[]);
}
pub fn open_decisions(hive: &Hive, scope_filter: &str) -> Vec<Value> {
    prune_stale_decisions(hive); let sf = scope_filter.trim().to_ascii_lowercase();
    ops::list_objects(hive, "manager_decision", "", "open", "", 40).into_iter().filter(|o| sf.is_empty() || { let sc = s(&o["scope"]).to_ascii_lowercase(); sc.is_empty() || sc == sf || sf.contains(&sc) || sc.contains(&sf) }).collect()
}
pub fn archived_items(hive: &Hive) -> Value { json!({"rules":hive.db.all("select id, text, scope, archived_at, superseded_by from rules where active=0 and coalesce(archived_at,0)>0 order by archived_at desc limit 30",&[]),"memories":hive.db.all("select id, tier, key, title, value, coalesce(json_extract(meta,'$.category'),'') as category, archived_at, superseded_by from memory where coalesce(archived_at,0)>0 order by archived_at desc limit 40",&[]),"objects":hive.db.all("select id, kind, title, updated from objects where status='archived' order by updated desc limit 30",&[])}) }
fn manager_status_row(hive: &Hive) -> (Option<i64>, Value) { let cur = hive.db.get("select id, data_json from objects where kind='manager_status' and status!='deleted' order by id desc limit 1", &[]); (cur.as_ref().and_then(|r| r["id"].as_i64()), cur.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}))) }
fn save_manager_status_data(hive: &Hive, id: Option<i64>, data: Value) { let pay = json!({"kind":"manager_status","scope":"","status":"open","title":"Consolidation Manager","data":data}); let _ = match id { Some(eid) => ops::update_object(hive, eid, &pay), None => ops::put_object(hive, &pay) }; }
fn record_manager_status(hive: &Hive, status: &str, summary: Option<&Value>, llm_ran: bool) {
    let ((id, mut data), ts) = (manager_status_row(hive), now()); data["status"] = json!(status);
    if status == "running" { data["started_at"] = json!(ts); } else {
        data["last_run_at"] = json!(ts); if llm_ran { data["last_llm_run_at"] = json!(ts); }
        if let Some(sum) = summary { if let Some(rc) = sum["retrospective_cursor_ms"].as_i64().filter(|&x| x > 0) { data["retrospective_cursor_ms"] = json!(rc); } data["last_summary"] = sum.clone(); let mut hist = data["history"].as_array().cloned().unwrap_or_default(); hist.insert(0, json!({"at": ts, "summary": sum})); hist.truncate(12); data["history"] = Value::Array(hist); }
    }
    save_manager_status_data(hive, id, data);
}
fn format_pass_summary(sum: &Value) -> String {
    if !sum.is_object() { return String::new(); }
    let h = &sum["hygiene"];
    let mut p: Vec<String> = [(h["contacts_merged"].as_i64(),"contact merged","contacts merged"),(h["orgs_unified"].as_i64(),"org unified","orgs unified"),(h["memories_deduped"].as_i64(),"duplicate merged","duplicates merged"),(h["rules"]["deduped"].as_i64(),"rule deduped","rules deduped"),(h["rule_scope_flagged"].as_i64(),"rule scope review","rule scope reviews")].into_iter().filter_map(|(n, sg, pl)| n.filter(|&x| x > 0).map(|x| format!("{x} {}", if x == 1 { sg } else { pl }))).collect();
    if sum["brief_compiled"] == true { p.push("context summary refreshed".into()); }
    if p.is_empty() { let tot = h["backfill"]["total_memory"].as_i64().unwrap_or(0); if tot > 0 { format!("All clean ({tot} entries checked)") } else { "All clean".into() } } else { p.join(", ") }
}
fn backfill_pass_changes(hive: &Hive, pass_at: i64) -> Vec<Value> {
    if pass_at <= 0 { return Vec::new(); }
    let (lo, hi, mut out) = (pass_at.saturating_sub(120_000), pass_at.saturating_add(15_000), Vec::new());
    for r in hive.db.all("select id, kind, scope, title, coalesce(json_extract(data_json,'$.rationale'),'') as rat, coalesce(nullif(json_extract(data_json,'$.summary'),''), nullif(json_extract(data_json,'$.invariant'),''), json_extract(data_json,'$.trigger'), '') as sum, coalesce(json_extract(data_json,'$.event_kind'),'') as ek from objects where updated between ? and ? and status!='deleted' and kind in ('action_default','playbook','bug_class','opportunity','manager_decision','hive_event','compiled_brief') order by updated desc limit 24", args!(lo, hi)) {
        let (id, kind, scope, title) = (r["id"].as_i64().unwrap_or(0), s(&r["kind"]), s(&r["scope"]), s(&r["title"]));
        let item = match kind.as_str() {
            "action_default" => Some(json!({"kind":"action_default","label":"Default","id":id,"title":title,"detail":scope,"tab":"defaults","open_key":format!("o:{id}")})),
            "playbook" => Some(json!({"kind":"playbook","label":"Playbook","id":id,"title":title,"detail":s(&r["sum"]),"tab":"data","obj_kind":"playbook","open_key":format!("x:{id}")})),
            "bug_class" => Some(json!({"kind":"bug_class","label":"Bug class","id":id,"title":title,"detail":s(&r["sum"]),"tab":"data","obj_kind":"bug_class","open_key":format!("x:{id}")})),
            "opportunity" => Some(json!({"kind":"opportunity","label":"Opportunity","id":id,"title":title,"detail":s(&r["rat"]),"tab":"data","obj_kind":"opportunity","open_key":format!("x:{id}")})),
            "manager_decision" => Some(json!({"kind":"decision","label":"Decision","id":id,"title":title,"detail":s(&r["sum"]),"tab":"agents","open_key":format!("d:{id}")})),
            "hive_event" if s(&r["ek"]) == "index_gap" => Some(json!({"kind":"index_gap","label":"Index gap","id":id,"title":if scope.is_empty() { title } else { scope },"detail":s(&r["sum"]),"tab":"agents"})),
            "compiled_brief" => Some(json!({"kind":"brief","label":"Brief","id":0,"title":"Session Brief refreshed","detail":scope,"tab":"brief"})),
            _ => None,
        };
        if let Some(v) = item { out.push(v); }
    }
    out
}
fn always_on_agents_inner(hive: &Hive, summary_only: bool) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let (ms, pending) = (manager_status_row(hive).1, cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"));
    let cm_run = s(&ms["status"]) == "running";
    let history: Vec<Value> = ms["history"].as_array().into_iter().flatten().map(|h| {
        let at = h["at"].as_i64().unwrap_or(0);
        let mut e = json!({"at": at, "summary_text": format_pass_summary(&h["summary"]), "llm_error": ""});
        if !summary_only { let stored = h["summary"]["changes"].as_array().cloned().unwrap_or_default(); e["changes"] = json!(if !stored.is_empty() { stored } else { backfill_pass_changes(hive, at) }); }
        e
    }).collect();
    let cm_sum = { let t = format_pass_summary(&ms["last_summary"]); if t.is_empty() { "Deterministic Knowledge Base hygiene and rule scope reconciliation".into() } else { t } };
    let open_dec = if summary_only { cnt("select count(*) as n from objects where kind='manager_decision' and status='open'") as usize } else { open_decisions(hive, "").len() };
    let mut last_sum = ms["last_summary"].clone();
    if summary_only { if let Some(m) = last_sum.as_object_mut() { m.remove("changes"); } }
    let mut cm = json!({"id":"consolidation_manager","name":"Consolidation Manager","status":if cm_run{"consolidating"}else{"watching"},"status_label":if cm_run{"Consolidating…"}else{"Watching"},"last_run_at":ms["last_run_at"].as_i64().unwrap_or(0),"pending_events":pending,"open_decisions":open_dec,"summary":cm_sum,"last_summary":last_sum,"history":history});
    if !summary_only {
        let (live_overruns, friction_themes, scorecard) = crate::db::manager_autopsy::autopsy_bundle(hive);
        for (k, v) in [("adaptation_scorecard", scorecard), ("live_overruns", json!(live_overruns)), ("friction_themes", json!(friction_themes)), ("workflow_preferences", json!([]))] { cm[k] = v; }
    }
    json!([cm])
}
pub fn always_on_agents(hive: &Hive) -> Value { always_on_agents_inner(hive, false) }
pub fn always_on_agents_summary(hive: &Hive) -> Value { always_on_agents_inner(hive, true) }
fn title_overlap(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::HashSet<String> {
        hive_protocol::strip_hive_apple_prefix(t)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() >= 3)
            .map(|w| w.to_ascii_lowercase())
            .collect()
    };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() { 0.0 } else { wa.intersection(&wb).count() as f64 / (wa.len().min(wb.len()) as f64) }
}
pub fn health_report(hive: &Hive) -> Value {
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let agents = always_on_agents(hive);
    json!({"rules":{"active":cnt("select count(*) as n from rules where active=1 and (code is null or code='')"),"archived":cnt("select count(*) as n from rules where active=0 and coalesce(archived_at,0)>0"),"unused_exposed":cnt("select count(*) as n from rules where active=1 and (code is null or code='') and coalesce(acks,0)=0 and coalesce(exposures,hits,0)>=5 and coalesce(enforcement_mode,'')!='negative_guardrail'"),"guardrails":cnt("select count(*) as n from rules where active=1 and coalesce(enforcement_mode,'')='negative_guardrail'")},"memories":{"active":cnt("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0"),"contacts":cnt("select count(*) as n from memory where tier='contact' and coalesce(archived_at,0)=0"),"archived":cnt("select count(*) as n from memory where coalesce(archived_at,0)>0")},"immune":crate::db::immune::immune_health_summary(hive),"embeddings":crate::db::embeddings::embedding_stats(&hive.db),"pending_events":cnt("select count(*) as n from objects where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'"),"open_decisions":open_decisions(hive,""),"archived":archived_items(hive),"index_life":index_life_config(hive),"adaptation_scorecard":agents[0]["adaptation_scorecard"],"live_overruns":agents[0]["live_overruns"],"friction_themes":agents[0]["friction_themes"],"workflow_preferences":[],"always_on_agents":agents,"spare_quota_suggestions":[],"research_backing":research_backing()})
}
fn item_active(hive: &Hive, itype: &str, id: i64) -> bool { id <= 0 || if itype == "memory" { hive.db.get("select 1 from memory where id=? and coalesce(archived_at,0)=0", args!(id)).is_some() } else { hive.db.get("select 1 from rules where id=? and active=1", args!(id)).is_some() } }
fn norm_decision_title(t: &str) -> String { t.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !(w.is_empty() || matches!(*w, "rule" | "rules") || w.chars().all(|c| c.is_ascii_digit()) || (w.starts_with('r') && w.len() > 1 && w[1..].chars().all(|c| c.is_ascii_digit())))).collect::<Vec<_>>().join(" ") }
pub fn prune_stale_decisions(hive: &Hive) -> usize {
    let (ts, mut pruned, mut seen_keys, mut seen_titles, mut seen_prop) = (now(), 0usize, BTreeSet::<String>::new(), BTreeSet::<String>::new(), Vec::<(String, String)>::new());
    for r in hive.db.all("select id, title, created, updated, data_json from objects where kind='manager_decision' and status='open' order by id desc", &[]) {
        let (id, title, created, updated) = (r["id"].as_i64().unwrap_or(0), s(&r["title"]), r["created"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0));
        let mut d = serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let (itype, a, b, dk, dkey) = (s(&d["item_type"]), d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["decision_kind"]), s(&d["dedup_key"]).trim().to_ascii_lowercase());
        let scoped = dk == "rule_scope" && a > 0 && hive.db.get("select scope from rules where id=? and active=1", args!(a)).is_some_and(|x| !s(&x["scope"]).trim().is_empty());
        let (age_at, nt, pscope, ptext) = (if updated > 0 { updated } else { created }, norm_decision_title(&title), s(&d["proposed_scope"]), s(&d["proposed_text"]));
        let is_dup = (!dkey.is_empty() && !seen_keys.insert(dkey.clone())) || (!nt.is_empty() && !seen_titles.insert(nt)) || (dk == "proposed_rule" && !ptext.trim().is_empty() && seen_prop.iter().any(|(sc, tx)| sc.eq_ignore_ascii_case(&pscope) && ops::is_duplicate_rule(tx, &ptext)));
        let choice = if (a > 0 && a == b) || !item_active(hive, &itype, a) || !item_active(hive, &itype, b) || scoped { Some("auto_pruned") }
            else if title.trim().starts_with("Overrun check:") || title.trim().starts_with("Recurring overruns") || dkey.starts_with("overrun_pattern:") { Some("auto_pruned_overrun") }
            else if age_at > 0 && ts.saturating_sub(age_at) > 14 * 86_400_000 { Some("auto_expired_14d") }
            else if is_dup { Some("auto_pruned_dup") } else { None };
        if let Some(ch) = choice { d["choice"] = json!(ch); hive.db.run("update objects set status='dismissed', data_json=?, updated=? where id=?", args!(d.to_string(), ts, id)); pruned += 1; }
        else if dk == "proposed_rule" && !ptext.trim().is_empty() { seen_prop.push((pscope, ptext)); }
    }
    pruned
}
fn contains_token(hay: &str, tok: &str) -> bool {
    let t = tok.trim().to_ascii_lowercase(); if t.len() < 3 { return false; }
    let (b, mut off) = (hay.as_bytes(), 0);
    while let Some(i) = hay[off..].find(&t) { let (st, en) = (off + i, off + i + t.len()); if (st == 0 || !b[st - 1].is_ascii_alphanumeric()) && (en == b.len() || !b[en].is_ascii_alphanumeric()) { return true; } off = st + 1; }
    false
}
fn detect_rule_scope_target(text: &str, quote: &str, projects: &[(String, String)]) -> Option<(String, String, String)> {
    let qlow = quote.to_ascii_lowercase();
    if projects.is_empty() || ["all projects", "every project", "across all", "every repo", "all repos", "across projects", "apply globally", "global rule"].iter().any(|p| qlow.contains(p)) { return None; }
    let low = format!("{text} {quote}").to_ascii_lowercase();
    let projs: Vec<(String, String)> = projects.iter().map(|(sl, p)| (sl.trim().to_string(), hive_protocol::canonical_folder(p))).filter(|(_, p)| p.len() >= 4).collect();
    if let Some((sl, p)) = projs.iter().find(|(_, p)| low.contains(&p.to_ascii_lowercase())) { return Some((sl.clone(), p.clone(), format!("mentions repo path `{p}`"))); }
    const HIVE_SURFACES: &[&str] = &["hive.app", "quickbar", "planner.html", "knowledge.html", "mcp-tasks.html", "catchup.html", "life-os.html", "hive-kit.html", "hive desktop", "hive ide", "hive board", "approvals hud", "next-task hud"];
    const HIVE_CODE_ARTIFACTS: &[&str] = &["hive.app", "quickbar", ".swift", ".rs", ".html", ".tsx", ".css", "automation/", "cloud/", "product-design/"];
    let is_global_hive_workflow = ["owner task", "assignee=", "end_tasks", "add_tasks", "task updates", "life coach", "external harness", "all agents", "every agent"].iter().any(|k| low.contains(k));
    if HIVE_SURFACES.iter().any(|k| low.contains(k)) && (!is_global_hive_workflow || HIVE_CODE_ARTIFACTS.iter().any(|k| low.contains(k))) { if let Some((sl, p)) = projs.iter().find(|(sl, p)| sl.eq_ignore_ascii_case("hive") || p.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("hive"))) { return Some((sl.clone(), p.clone(), "references a Hive-specific UI/app surface".into())); } }
    let has_keybind = ["cmd+", "ctrl+", "opt+", "alt+", "shift+", "⌘", "⌥", "⌃", "hotkey", "keybind", "keyboard shortcut"].iter().any(|k| low.contains(k));
    if !(has_keybind || ["panel", "sidebar", "button", "drawer", "modal", "popover", "topbar", "toolbar", "hud", ".html", ".swift", ".tsx", ".css", ".app"].iter().any(|k| low.contains(k))) { return None; }
    for (sl, p) in &projs { let base = p.rsplit('/').next().unwrap_or(""); if (sl.eq_ignore_ascii_case("hive") || base.eq_ignore_ascii_case("hive")) && is_global_hive_workflow && !HIVE_CODE_ARTIFACTS.iter().any(|k| low.contains(k)) { continue; } if (sl.len() >= 4 && contains_token(&low, sl)) || (base.len() >= 4 && contains_token(&low, base)) { return Some((sl.clone(), p.clone(), format!("references `{}`-specific UI/shortcut behavior", if !sl.is_empty() { sl.as_str() } else { base }))); } }
    (has_keybind && projs.len() == 1).then(|| (projs[0].0.clone(), projs[0].1.clone(), "binds a project-specific keyboard shortcut".into()))
}
fn audit_global_rule_scopes(hive: &Hive) -> usize {
    let projects = crate::db::project_paths(&hive.db);
    if projects.is_empty() { return 0; }
    let mut flagged = 0usize;
    for r in hive.db.all("select id, text, coalesce(quote,'') as quote from rules where active=1 and trim(coalesce(scope,''))='' and (code is null or code='') order by id desc limit 300", &[]) {
        let (rid, txt, qt) = (r["id"].as_i64().unwrap_or(0), s(&r["text"]), s(&r["quote"]));
        let Some((slug, path, reason)) = (rid > 0).then(|| detect_rule_scope_target(&txt, &qt, &projects)).flatten() else { continue };
        let (scope, lbl) = (format!("folder:{path}"), if slug.is_empty() { path.rsplit('/').next().unwrap_or(&path).to_string() } else { slug });
        if upsert_decision(hive, &json!({"decision_kind":"rule_scope","scope":scope,"title":format!("Narrow to {lbl}: {}", short(&txt, 72)),"summary":format!("\"{}\" is currently global, but {reason}. Narrow to `{scope}`?", short(&txt, 140)),"item_type":"rule","item_a_id":rid,"item_b_id":0,"proposed_scope":scope,"proposed_project":lbl,"recommendation":"narrow","options":[{"choice":"narrow","label":format!("Narrow to {lbl} (Recommended)"),"recommended":true},{"choice":"keep_global","label":"Keep global","recommended":false}],"urgent":false})) { flagged += 1; }
    }
    flagged
}
pub fn run_hygiene(hive: &Hive) -> Value {
    let (rc, bf) = (crate::db::consolidate_rules(hive, &json!({})), crate::memory::backfill_origins(&hive.db));
    let (contacts_merged, orgs_unified) = crate::memory::dedup_contacts_and_orgs(&hive.db);
    let (mut mem_deduped, mut opp_deduped, mut seen) = (0usize, 0usize, std::collections::HashMap::<String, (i64, i64)>::new());
    for r in hive.db.all("select id, value, coalesce(acks,0) as acks from memory where tier='profile' and coalesce(archived_at,0)=0 order by id asc", &[]) {
        let (id, val, acks) = (r["id"].as_i64().unwrap_or(0), s(&r["value"]).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase(), r["acks"].as_i64().unwrap_or(0));
        if val.len() < 12 { continue; }
        if let Some(&(pid, packs)) = seen.get(&val) { let (win, lose) = if acks > packs { (id, pid) } else { (pid, id) }; let _ = crate::memory::archive_row(&hive.db, lose, win, "exact duplicate"); seen.insert(val, (win, acks.max(packs))); mem_deduped += 1; } else { seen.insert(val, (id, acks)); }
    }
    let mut kept_opps: Vec<String> = Vec::new();
    for o in hive.db.all("select id, title from objects where kind='opportunity' and status='open' order by updated desc, id desc limit 120", &[]) {
        let (oid, title) = (o["id"].as_i64().unwrap_or(0), s(&o["title"]));
        if kept_opps.iter().any(|k| title_overlap(k, &title) >= 0.50) { hive.db.run("update objects set status='archived', updated=? where id=?", args!(now(), oid)); opp_deduped += 1; } else { kept_opps.push(title); }
    }
    let (pruned, scope_flagged, (ov_q, fr_q), immune_c, b) = (prune_stale_decisions(hive), audit_global_rule_scopes(hive), crate::db::manager_autopsy::queue_autopsy_decisions(hive), crate::db::immune::consolidate_immune_memory(hive), crate::db::brief::compile_context_brief(hive, "", "", None));
    if mem_deduped + contacts_merged + orgs_unified + opp_deduped + pruned + scope_flagged + ov_q + fr_q + immune_c["guards_promoted"].as_u64().unwrap_or(0) as usize + immune_c["prose_rules_sunset"].as_u64().unwrap_or(0) as usize > 0 { hive.bump(); }
    json!({"ok": true, "rules": rc, "backfill": bf, "immune": immune_c, "memories_deduped": mem_deduped, "opportunities_deduped": opp_deduped, "decisions_pruned": pruned, "rule_scope_flagged": scope_flagged, "autopsy_decisions_queued": ov_q, "friction_decisions_queued": fr_q, "contacts_merged": contacts_merged, "orgs_unified": orgs_unified, "brief_tokens": b["token_estimate"], "raw_kb_tokens": b["raw_kb_tokens"], "compression_pct": b["compression_pct"]})
}
pub(crate) fn upsert_decision(hive: &Hive, d: &Value) -> bool {
    let (itype, a, b, sc, raw_title, dk, dkey) = (if s(&d["item_type"]) == "memory" { "memory" } else { "rule" }, d["item_a_id"].as_i64().unwrap_or(0), d["item_b_id"].as_i64().unwrap_or(0), s(&d["scope"]), s(&d["title"]), s(&d["decision_kind"]), s(&d["dedup_key"]).trim().to_ascii_lowercase());
    let title = raw_title.trim();
    if title.is_empty() || (a > 0 && a == b) || !item_active(hive, itype, a) || !item_active(hive, itype, b) { return false; }
    prune_stale_decisions(hive);
    let (nt, cut) = (norm_decision_title(title), now().saturating_sub(30 * 86_400_000));
    let dup = hive.db.all("select status, title, data_json, updated from objects where kind='manager_decision' and (status='open' or (status in ('resolved','dismissed') and updated>=?)) order by updated desc, id desc limit 400", args!(cut)).into_iter().any(|o| {
        let st = s(&o["status"]);
        let od: Value = serde_json::from_str(&s(&o["data_json"])).unwrap_or_else(|_| json!({}));
        let (oa, ob, ot, oitype, odk, odkey) = (od["item_a_id"].as_i64().unwrap_or(0), od["item_b_id"].as_i64().unwrap_or(0), s(&o["title"]), if s(&od["item_type"]) == "memory" { "memory" } else { "rule" }, s(&od["decision_kind"]), s(&od["dedup_key"]).trim().to_ascii_lowercase());
        if !dkey.is_empty() && !odkey.is_empty() && dkey == odkey { return true; }
        if dk == "rule_scope" || odk == "rule_scope" { return dk == odk && oitype == itype && a > 0 && oa == a; }
        if dk == "proposed_rule" || odk == "proposed_rule" {
            return dk == odk && ((s(&od["proposed_scope"]).eq_ignore_ascii_case(&s(&d["proposed_scope"])) && ops::is_duplicate_rule(&s(&od["proposed_text"]), &s(&d["proposed_text"]))) || (st == "open" && !nt.is_empty() && norm_decision_title(&ot) == nt));
        }
        (oitype == itype && a > 0 && b > 0 && ((oa == a && ob == b) || (oa == b && ob == a)))
            || (st == "open" && oitype == itype && ((a > 0 && (oa == a || ob == a)) || (b > 0 && (oa == b || ob == b))))
            || (!nt.is_empty() && norm_decision_title(&ot) == nt) || ot.eq_ignore_ascii_case(title) || (st == "open" && title_overlap(&ot, title) >= 0.55)
    });
    if dup { return false; }
    let mut payload = json!({"item_type": itype, "item_a_id": a, "item_b_id": b, "summary": short(&s(&d["summary"]), 360), "recommendation": short(&s(&d["recommendation"]), 160), "urgent": d["urgent"] == true});
    for k in ["decision_kind", "dedup_key", "proposed_scope", "fallback_project_scope", "proposed_project", "proposed_text", "rationale", "source_task_ids", "sample_titles", "friction_theme", "preference_theme", "habit_kind", "allow_global", "options"] { if !d[k].is_null() { payload[k] = d[k].clone(); } }
    ops::put_object(hive, &json!({"kind": "manager_decision", "scope": sc, "status": "open", "title": short(title, 120), "data": payload})).is_ok()
}
pub(crate) fn has_active_rule(hive: &Hive, scope: &str, text: &str) -> bool { hive.db.all("select text from rules where active=1 and (trim(coalesce(scope,''))='' or lower(scope)=lower(?))", args!(scope)).iter().any(|r| ops::is_duplicate_rule(&s(&r["text"]), text)) }
pub(crate) fn resolve_project_scope(raw: &str, projects: &[(String, String)]) -> String {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("global") { return String::new(); }
    if let Some(rest) = t.strip_prefix("folder:") { let c = hive_protocol::canonical_folder(rest); return if c.is_empty() { String::new() } else { format!("folder:{c}") }; }
    if ["app:", "site:", "node:"].iter().any(|p| t.starts_with(p)) { return t.to_string(); }
    let sl = t.strip_prefix("project:").unwrap_or(t).trim();
    if sl.is_empty() { return String::new(); }
    projects.iter().find(|(k, _)| k.eq_ignore_ascii_case(sl)).map(|(_, p)| hive_protocol::canonical_folder(p)).filter(|c| !c.is_empty()).map(|c| format!("folder:{c}")).unwrap_or_else(|| format!("project:{sl}"))
}
pub fn run_manager_cycle(hive: &Arc<Hive>) -> Value {
    record_manager_status(hive, "running", None, false);
    let hygiene = run_hygiene(hive);
    let out = json!({"ok": true, "mode": "hygiene_only", "hygiene": hygiene, "decisions_created": 0, "friction_reviewed": 0, "playbooks_updated": 0, "scoped_rules_proposed": 0});
    hive.db.run("update objects set status='done', updated=? where kind='hive_event' and status='open' and coalesce(json_extract(data_json,'$.event_kind'),'')!='index_gap'", args!(now()));
    record_manager_status(hive, "idle", Some(&out), false);
    hive.bump();
    out
}
pub fn resolve_decision(hive: &Hive, decision_id: i64, choice: &str) -> Result<Value, String> {
    let row = hive.db.get("select * from objects where id=? and kind='manager_decision'", args!(decision_id)).ok_or("No such decision.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or(json!({}));
    let (itype, a, b, ch) = (s(&data["item_type"]), data["item_a_id"].as_i64().unwrap_or(0), data["item_b_id"].as_i64().unwrap_or(0), choice.trim().to_ascii_lowercase());
    if s(&data["decision_kind"]) == "rule_scope" {
        let target_scope = s(&data["proposed_scope"]);
        let (st, applied) = match ch.as_str() { "narrow" | "approve" | "apply" | "keep_newer" => { if a <= 0 || target_scope.trim().is_empty() { return Err("Missing rule id or proposed scope.".into()); } hive.db.run("update rules set scope=?, at=? where id=? and active=1", args!(target_scope.trim(), now(), a)); ("resolved", Some(target_scope.trim().to_string())) } "keep_global" | "keep_both" | "keep_older" => ("resolved", None), "dismiss" | "ignore" => ("dismissed", None), other => return Err(format!("Unknown choice '{other}' (use narrow|keep_global|dismiss|ignore).")) };
        data["choice"] = json!(ch); if let Some(sc) = &applied { data["applied_scope"] = json!(sc); }
        ops::update_object(hive, decision_id, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "rule_id": a, "scope": applied, "archived": Value::Null}));
    }
    if s(&data["decision_kind"]) == "proposed_rule" {
        let (rtxt, rscope, fallback_sc, rat, allow_g) = (s(&data["proposed_text"]), s(&data["proposed_scope"]), s(&data["fallback_project_scope"]), s(&data["rationale"]), data["allow_global"] == true);
        let qt = if rat.trim().is_empty() { "Approved from retrospective log reflection".into() } else { format!("Retrospective reflection: {}", short(rat.trim(), 200)) };
        let (st, rid, applied_sc) = match ch.as_str() {
            "approve" | "apply" | "add_rule" | "create" | "keep_newer" => { if rtxt.trim().is_empty() || (!allow_g && rscope.trim().is_empty()) { return Err("Missing proposed rule text or non-global scope.".into()); } let sc = rscope.trim().to_string(); let id = ops::add_rule(hive, rtxt.trim(), &qt, &sc)?; let saved_sc = hive.db.get("select scope from rules where id=?", args!(id)).map(|r| s(&r["scope"])).unwrap_or(sc); ("resolved", Some(id), Some(saved_sc)) }
            "approve_global" => { if rtxt.trim().is_empty() || !allow_g { return Err("Global activation is not enabled for this proposed rule.".into()); } ("resolved", Some(ops::add_rule(hive, rtxt.trim(), &qt, "")?), Some(String::new())) }
            "approve_scoped" => { let sc = if !fallback_sc.trim().is_empty() { fallback_sc.trim() } else { rscope.trim() }; if rtxt.trim().is_empty() || sc.is_empty() { return Err("Missing proposed rule text or project scope.".into()); } let id = ops::add_rule(hive, rtxt.trim(), &qt, sc)?; let saved_sc = hive.db.get("select scope from rules where id=?", args!(id)).map(|r| s(&r["scope"])).unwrap_or_else(|| sc.to_string()); ("resolved", Some(id), Some(saved_sc)) }
            "dismiss" | "ignore" | "keep_older" => ("dismissed", None, None),
            other => return Err(format!("Unknown choice '{other}' (use approve|approve_global|approve_scoped|dismiss|ignore).")),
        };
        data["choice"] = json!(ch); if let Some(id) = rid { data["created_rule_id"] = json!(id); } if let Some(sc) = &applied_sc { data["applied_scope"] = json!(sc); }
        ops::update_object(hive, decision_id, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "rule_id": rid, "scope": applied_sc, "archived": Value::Null}));
    }
    let (older, newer) = if a > 0 && b > 0 { if itype != "memory" { let at = |id: i64| hive.db.get("select coalesce(at,0) as at from rules where id=?", args!(id)).and_then(|r| r["at"].as_i64()).unwrap_or(0); if (at(a), a) <= (at(b), b) { (a, b) } else { (b, a) } } else { (a.min(b), a.max(b)) } } else { (a, b) };
    let archive_one = |lose: i64, win: i64| -> Option<Value> { (lose > 0).then(|| { if itype == "memory" { let _ = crate::memory::archive_row(&hive.db, lose, win, "owner decision"); } else { hive.db.run("update rules set active=0, archived_at=?, superseded_by=? where id=?", args!(now(), win, lose)); } json!({"kind": if itype == "memory" { "memory" } else { "rule" }, "id": lose}) }) };
    let (st, archived) = match ch.as_str() { "keep_newer" => ("resolved", archive_one(older, newer)), "keep_older" => ("resolved", archive_one(newer, older)), "keep_both" => ("resolved", None), "dismiss" | "ignore" => ("dismissed", None), other => return Err(format!("Unknown choice '{other}' (use keep_newer|keep_older|keep_both|dismiss|ignore).")) };
    ops::update_object(hive, decision_id, &json!({"status": st, "data": {"item_type": itype, "item_a_id": a, "item_b_id": b, "summary": data["summary"], "choice": ch, "archived": archived}}))?;
    if archived.is_some() { prune_stale_decisions(hive); } hive.bump(); Ok(json!({"ok": true, "decision_id": decision_id, "choice": ch, "archived": archived}))
}
pub fn restore_item(hive: &Hive, kind: &str, id: i64) -> Result<Value, String> {
    if id <= 0 { return Err("Give a valid id.".into()); }
    let r = match kind.trim() { "rule" => { hive.db.run("update rules set active=1, archived_at=0, superseded_by=0 where id=?", args!(id)); json!({"ok": true, "kind": "rule", "id": id}) } "memory" => crate::memory::restore_row(&hive.db, id)?, "object" => { hive.db.run("update objects set status='open', updated=? where id=?", args!(now(), id)); json!({"ok": true, "kind": "object", "id": id}) } other => return Err(format!("Unknown kind '{other}' (use rule|memory|object).")) };
    hive.bump(); Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    fn test_hive() -> Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new()) }

    #[test]
    fn deterministic_hygiene_dedups_resolves_decisions_and_retires_legacy_background_runners() {
        let hive = test_hive();
        let note_id = ops::put_object(&hive, &json!({"kind":"note","title":"raw thought","data":{"text":"my raw idea"}})).unwrap()["id"].as_i64().unwrap();
        let r1 = ops::add_rule(&hive, "Use port 8080 for dev panel", "q", "folder:/tmp/p").unwrap();
        let r2 = hive.db.run("insert into rules(text,quote,scope,at) values('Use port 8080 for dev panel','q','folder:/tmp/p',1)", &[]);
        emit_event(&hive, "rule_added", "folder:/tmp/p", r2, "Added duplicate rule");
        let cyc = run_manager_cycle(&hive);
        assert_eq!((s(&cyc["mode"]).as_str(), cyc["hygiene"]["rules"]["deduped"].as_u64()), ("hygiene_only", Some(1)));
        assert!(hive.db.get("select id from objects where id=? and kind='note' and status='open'", args!(note_id)).is_some());
        assert_eq!(always_on_agents(&hive).as_array().unwrap().len(), 1);
        assert_eq!((index_life_config(&hive)["enabled"].as_bool(), index_life_config(&hive)["retired"].as_bool()), (Some(false), Some(true)));
        assert!(save_index_life_config(&hive, &json!({"enabled": true})).is_err());

        let r3 = ops::add_rule(&hive, "Serve dev panel on port 9000", "q", "folder:/tmp/p").unwrap();
        assert!(upsert_decision(&hive, &json!({"scope":"folder:/tmp/p","title":"Conflicting dev panel port","summary":"R1 vs R3","item_a_id":r1,"item_b_id":r3,"item_type":"rule","recommendation":"keep_newer","urgent":false})));
        let did = health_report(&hive)["open_decisions"][0]["id"].as_i64().unwrap();
        assert_eq!(resolve_decision(&hive, did, "keep_newer").unwrap()["archived"]["id"].as_i64(), Some(r1.min(r3)));
        restore_item(&hive, "rule", r1.min(r3)).unwrap();
        assert_eq!(hive.db.get("select active from rules where id=?", args!(r1.min(r3))).unwrap()["active"], 1);
    }

    #[test]
    fn consolidation_manager_audits_overly_global_rules_narrows_and_dedups() {
        let hive = test_hive();
        hive.db.run("insert into projects(slug,title,summary,default_nodes,status,path,updated) values('hive','Hive','','[]','active','/Users/you/hive',1),('demo-app','Demo App','','[]','active','/Users/you/demo-app',1)", &[]);
        let (r_hive, r_demo, r_univ) = (ops::add_rule(&hive, "Keep Cmd+K QuickBar search pinned in Hive.app", "pin quickbar button", "").unwrap(), ops::add_rule(&hive, "Bind Cmd+Shift+P to open demo-app sidebar panel", "sidebar hotkey", "").unwrap(), ops::add_rule(&hive, "Always answer questions directly first", "answer first", "").unwrap());
        let _r_wf1 = ops::add_rule(&hive, "When creating human action items or schedule blocks, create Hive owner tasks (assignee=\"owner\") and consult Life Coach", "global owner task rule", "").unwrap();
        let _r_wf2 = ops::add_rule(&hive, "Keep automated task updates compact in chat. Put full task lists in the sidebar.", "hive chat sidebar", "").unwrap();
        assert_eq!((run_hygiene(&hive)["rule_scope_flagged"].as_u64(), run_hygiene(&hive)["rule_scope_flagged"].as_u64()), (Some(2), Some(0)));
        let decs = open_decisions(&hive, ""); assert_eq!(decs.len(), 2);
        let (d_hive, d_demo) = (decs.iter().find(|d| d["data"]["item_a_id"].as_i64() == Some(r_hive)).unwrap(), decs.iter().find(|d| d["data"]["item_a_id"].as_i64() == Some(r_demo)).unwrap());
        assert_eq!((&d_hive["data"]["decision_kind"], &d_hive["data"]["proposed_scope"], &d_hive["data"]["options"][0]["label"]), (&json!("rule_scope"), &json!("folder:/Users/you/hive"), &json!("Narrow to hive (Recommended)")));
        assert_eq!(resolve_decision(&hive, d_hive["id"].as_i64().unwrap(), "narrow").unwrap()["scope"], json!("folder:/Users/you/hive"));
        assert_eq!((s(&hive.db.get("select scope from rules where id=?", args!(r_hive)).unwrap()["scope"]), s(&resolve_decision(&hive, d_demo["id"].as_i64().unwrap(), "dismiss").unwrap()["choice"])), ("folder:/Users/you/hive".into(), "dismiss".into()));
        assert_eq!((s(&hive.db.get("select scope from rules where id=?", args!(r_demo)).unwrap()["scope"]), s(&hive.db.get("select scope from rules where id=?", args!(r_univ)).unwrap()["scope"])), (String::new(), String::new()));
        assert_eq!((run_hygiene(&hive)["rule_scope_flagged"].as_u64(), open_decisions(&hive, "").len()), (Some(0), 0));
    }

    #[test]
    fn decision_expiry_14d_and_legacy_overrun_pruning_work() {
        let (hive, ts, d) = (test_hive(), now(), 86_400_000i64);
        let ins = |sc: &str, title: &str, data: Value, age: i64| hive.db.run("insert into objects(kind,scope,status,title,data_json,created,updated) values('manager_decision',?,'open',?,?,?,?)", args!(sc, title, data.to_string(), age, age));
        let id_old = ins("", "Stale 16d decision", json!({"decision_kind":"proposed_rule","dedup_key":"stale:1","proposed_text":"Old rule"}), ts - 16 * d);
        let id_ov1 = ins("project:demo", "Overrun check: Task A", json!({"decision_kind":"proposed_rule","proposed_text":"Check early"}), ts - d);
        let id_ov2 = ins("project:demo", "Overrun check: Task A", json!({"decision_kind":"proposed_rule","proposed_text":"Pause on errors"}), ts - d);
        let id_dup_old = ins("", "Habit A", json!({"decision_kind":"proposed_rule","dedup_key":"habit:concise","proposed_text":"Keep answers concise"}), ts - 2 * d);
        let id_dup_new = ins("", "Habit A (newer)", json!({"decision_kind":"proposed_rule","dedup_key":"habit:concise","proposed_text":"Keep answers concise"}), ts - d);
        let st = |id: i64| s(&hive.db.get("select status from objects where id=?", args!(id)).unwrap()["status"]);
        assert_eq!((prune_stale_decisions(&hive), st(id_old).as_str(), st(id_ov1).as_str(), st(id_ov2).as_str(), st(id_dup_old).as_str(), st(id_dup_new).as_str()), (4, "dismissed", "dismissed", "dismissed", "dismissed", "open"));
        assert!(!upsert_decision(&hive, &json!({"decision_kind":"proposed_rule","dedup_key":"habit:concise","title":"Different title","proposed_text":"Other wording"})));
    }
}
