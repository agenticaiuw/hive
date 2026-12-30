//! First-principles Compiled Working Memory ("Memory Compiler").
//! Compiles a frozen, cache-stable, passively framed Session Brief once per session
//! (partitioned cleanly by workspace vs. personal context) plus a compact Living Atlas
//! for tail-appended on-demand pull — replacing noisy per-turn FTS5 injection.
use crate::{args, db::now, hive::Hive, memory, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

const DEFAULT_PERSONAL_TOKENS: usize = 1500;
const DEFAULT_WORKSPACE_TOKENS: usize = 600;
const CPT: usize = 4;
const BRIEF_KINDS: &str = "'action_default','life_goal','life_signal','knowledge_node','opportunity','person_profile','behavioral_model','relationships','life_timeline','playbook'";

pub fn config(hive: &Hive) -> Value {
    let cur = hive.db.get("select data_json from objects where kind='hive_config' and scope='context_brief' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}));
    json!({
        "enabled": cur["enabled"].as_bool().unwrap_or(true),
        "personal_tokens": cur["personal_tokens"].as_u64().unwrap_or(DEFAULT_PERSONAL_TOKENS as u64).clamp(400, 32000),
        "workspace_tokens": cur["workspace_tokens"].as_u64().unwrap_or(DEFAULT_WORKSPACE_TOKENS as u64).clamp(250, 16000),
    })
}

pub fn kb_revision(hive: &Hive) -> String {
    let m = hive.db.get("select coalesce(max(updated),0) as u, count(*) as c from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection')", &[]).unwrap_or_else(|| json!({}));
    let o = hive.db.get(&format!("select coalesce(max(updated),0) as u, count(*) as c from objects where kind in ({BRIEF_KINDS}) and status not in ('deleted','archived')"), &[]).unwrap_or_else(|| json!({}));
    format!("{}:{}:{}:{}", m["u"].as_i64().unwrap_or(0), m["c"].as_i64().unwrap_or(0), o["u"].as_i64().unwrap_or(0), o["c"].as_i64().unwrap_or(0))
}

pub fn save_compiled_brief(hive: &Hive, mode: &str, text: &str, source_rev: &str, memory_ids: &[i64], manual: bool) -> Result<Value, String> {
    let mode = if mode.trim().eq_ignore_ascii_case("workspace") { "workspace" } else { "personal" };
    let clean = text.trim();
    let ex = hive.db.get("select id from objects where kind='compiled_brief' and scope=? and status!='deleted' order by id desc limit 1", args!(mode)).and_then(|r| r["id"].as_i64());
    if clean.is_empty() {
        if let Some(id) = ex { hive.db.run("update objects set status='deleted', updated=? where id=?", args!(now(), id)); hive.bump(); }
        return Ok(json!({"ok": true, "mode": mode, "reset": true}));
    }
    let pay = json!({"kind":"compiled_brief","scope":mode,"status":"open","title":format!("Compiled {} Session Brief", if mode == "workspace" { "Workspace" } else { "Personal" }),"data":{"brief_text":clean,"source_rev":source_rev,"memory_ids":memory_ids,"manual_override":manual,"compiled_at":now(),"token_estimate":(clean.chars().count()+CPT-1)/CPT}});
    match ex { Some(id) => ops::update_object(hive, id, &pay)?, None => ops::put_object(hive, &pay)? };
    hive.bump();
    Ok(json!({"ok": true, "mode": mode, "manual_override": manual}))
}

pub fn save_config_or_override(hive: &Hive, body: &Value) -> Result<Value, String> {
    if body.get("brief_text").is_some() || body["reset"] == true {
        let mode = if s(&body["mode"]).eq_ignore_ascii_case("workspace") { "workspace" } else { "personal" };
        let text = if body["reset"] == true { String::new() } else { s(&body["brief_text"]) };
        save_compiled_brief(hive, mode, &text, &kb_revision(hive), &[], body["reset"] != true)?;
        return Ok(compile_context_brief(hive, if mode == "workspace" { "/workspace" } else { "" }, "", None));
    }
    let mut cfg = config(hive);
    if let Some(v) = body["enabled"].as_bool() { cfg["enabled"] = json!(v); }
    if let Some(v) = body["personal_tokens"].as_u64() { cfg["personal_tokens"] = json!(v.clamp(400, 32000)); }
    if let Some(v) = body["workspace_tokens"].as_u64() { cfg["workspace_tokens"] = json!(v.clamp(250, 16000)); }
    let pay = json!({"kind":"hive_config","scope":"context_brief","status":"open","title":"Session Context Brief Config","data":cfg});
    let ex = hive.db.get("select id from objects where kind='hive_config' and scope='context_brief' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64());
    match ex { Some(id) => ops::update_object(hive, id, &pay)?, None => ops::put_object(hive, &pay)? };
    hive.bump();
    Ok(cfg)
}

fn toks(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for t in raw.split(|c: char| !c.is_alphanumeric()).map(|x| x.to_ascii_lowercase()) {
        if t.len() >= 3 && !out.contains(&t) { out.push(t); }
    }
    out
}

fn ws_terms(folder: &str, project: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for raw in [project, folder.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("")] {
        let low = raw.trim().to_ascii_lowercase();
        if low.len() >= 3 && !terms.contains(&low) { terms.push(low); }
        for t in toks(raw) { if !terms.contains(&t) { terms.push(t); } }
    }
    terms
}

fn visible(m: &Value, ts: i64) -> bool {
    m["hidden"] != true && m["_hidden"] != true && { let vu = m["valid_until"].as_i64().unwrap_or(0); vu <= 0 || vu > ts }
}

fn ws_clean(t: &str) -> String { t.split_whitespace().collect::<Vec<_>>().join(" ") }
fn pretty(k: &str) -> String { if k.contains('_') && !k.contains(' ') { k.replace('_', " ") } else { k.into() } }
fn hit_terms(blob: &str, terms: &[String]) -> bool {
    if terms.is_empty() { return false; }
    let words = toks(blob);
    terms.iter().any(|t| words.iter().any(|w| w == t))
}

fn score(blob: &str, acks: i64, exps: i64, pin: bool, gterms: &[String], ws_hit: bool) -> i64 {
    let low = blob.to_ascii_lowercase();
    let gh = gterms.iter().filter(|t| low.contains(t.as_str())).take(3).count() as i64;
    (if pin { 1000 } else { 0 }) + (if ws_hit { 500 } else { 0 }) + acks * 60 + gh * 25 - if exps >= 12 && acks == 0 && !pin { 40 } else { 0 }
}

fn pack(items: &[(i64, i64, i64, String)], max_chars: usize) -> (Vec<String>, Vec<i64>, usize) {
    let (mut out, mut ids, mut used) = (Vec::new(), Vec::new(), 0usize);
    for (id, _, _, line) in items {
        let need = line.chars().count() + 1;
        if used + need > max_chars && !out.is_empty() { break; }
        let pushed = if used + need > max_chars { short(line, max_chars.saturating_sub(1).max(40)) } else { line.clone() };
        used += pushed.chars().count() + 1;
        out.push(pushed);
        if *id > 0 { ids.push(*id); }
        if used >= max_chars { break; }
    }
    (out, ids, used)
}

fn collect_workflow_playbooks(hive: &Hive, ctx: (&[String], &str, &str, &str, &str), in_ws: bool, wterms: &[String], ts: i64) -> (Vec<(i64, i64, i64, String)>, usize) {
    let (nodes, site, app, folder, eff_proj) = ctx;
    let rows = hive.db.all("select id, scope, title, data_json, updated from objects where kind='playbook' and status not in ('deleted','archived','done','dismissed') order by updated desc, id desc limit 60", &[]);
    let (total, mut out) = (rows.len(), Vec::new());
    for r in rows {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        let (id, scope, title, upd) = (r["id"].as_i64().unwrap_or(0), s(&r["scope"]).trim().to_string(), ws_clean(&s(&r["title"])), r["updated"].as_i64().unwrap_or(0));
        if !visible(&d, ts) || title.is_empty() { continue; }
        let (sc_low, sc_empty, sc_match) = (scope.to_ascii_lowercase(), scope.is_empty(), !scope.is_empty() && crate::db::scope_applies(&scope, nodes, site, app, folder, eff_proj));
        if !sc_empty && !sc_match && (sc_low.starts_with("folder:") || sc_low.starts_with("project:")) { continue; }
        let (trig, pat) = (ws_clean(&s(&d["trigger"])), ws_clean(&s(&d["friction_pattern"])));
        let steps: Vec<String> = d["prevention_steps"].as_array().map(|a| a.iter().map(|x| ws_clean(&s(x))).filter(|x| !x.is_empty()).take(3).collect()).unwrap_or_else(|| { let o = ws_clean(&s(&d["prevention_steps"])); if o.is_empty() { vec![] } else { vec![o] } });
        let detail = if !steps.is_empty() { steps.join("; ") } else if !pat.is_empty() { pat.clone() } else { ws_clean(&s(&d["summary"])) };
        let kw_hit = in_ws && hit_terms(&format!("{title} {scope} {trig} {pat}"), wterms);
        if (in_ws && !sc_match && !sc_empty && !kw_hit) || (!in_ws && !sc_empty) { continue; }
        let sc_val = (if sc_match { 700 } else if sc_empty { 250 } else { 0 }) + if kw_hit { 350 } else { 0 } + if d["_pinned"] == true { 500 } else { 0 } + d["source_task_ids"].as_array().map(Vec::len).unwrap_or(0).min(6) as i64 * 25;
        out.push((0, sc_val, upd, format!("- [PB{id}] {}{}{}", short(&title, 72), if trig.is_empty() { String::new() } else { format!(" (when: {})", short(&trig, 64)) }, if detail.is_empty() { String::new() } else { format!(": {}", short(&detail, 150)) })));
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)).then_with(|| a.3.cmp(&b.3)));
    (out, total)
}
pub fn format_scoped_playbooks_block(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, project: &str, max_items: usize) -> String {
    let eff = ops::resolve_project(hive, folder, project);
    let in_ws = !folder.trim().is_empty() || !eff.trim().is_empty();
    let (items, _) = collect_workflow_playbooks(hive, (nodes, site, app, folder, &eff), in_ws, &if in_ws { ws_terms(folder, &eff) } else { vec![] }, now());
    if items.is_empty() { String::new() } else { format!("Learned playbooks:\n{}", items.into_iter().take(max_items.max(1)).map(|x| x.3).collect::<Vec<_>>().join("\n")) }
}

pub fn compile_context_brief(hive: &Hive, folder: &str, project: &str, max_tokens_override: Option<usize>) -> Value {
    let cfg = config(hive);
    let eff_proj = ops::resolve_project(hive, folder, project);
    let in_ws = !folder.trim().is_empty() || !eff_proj.trim().is_empty();
    let (mode, rev, ts) = (if in_ws { "workspace" } else { "personal" }, kb_revision(hive), now());
    let cnt = |sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0) as usize;
    let raw_chars = cnt("select coalesce(sum(length(key)+length(title)+length(value)+length(meta)),0) as n from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection')")
        + cnt(&format!("select coalesce(sum(length(title)+length(data_json)),0) as n from objects where kind in ({BRIEF_KINDS}) and status not in ('deleted','archived')"));
    let raw_tokens = (raw_chars + CPT - 1) / CPT;

    let goal_rows = hive.db.all("select id, scope, title, data_json, updated from objects where kind='life_goal' and status not in ('deleted','archived','done','dismissed') order by updated desc, id desc limit 40", &[]);
    let gterms: Vec<String> = goal_rows.iter().flat_map(|r| toks(&format!("{} {}", s(&r["title"]), s(&r["scope"])))).take(32).collect();
    let wterms = if in_ws { ws_terms(folder, &eff_proj) } else { Vec::new() };

    let (mut profiles, mut contacts, mut playbooks_n) = (Vec::new(), Vec::new(), 0usize);
    for r in hive.db.all("select id, tier, key, title, value, meta, coalesce(acks,0) as acks, coalesce(exposures,0) as exposures, updated from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by updated desc, id desc limit 600", &[]) {
        let meta: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        if !visible(&meta, ts) { continue; }
        let tier = s(&r["tier"]);
        if tier == "playbook" { playbooks_n += 1; continue; }
        let (id, acks, exps, upd, pin) = (r["id"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0), r["exposures"].as_i64().unwrap_or(0), r["updated"].as_i64().unwrap_or(0), meta["pinned"] == true);
        let (key, title, val) = (s(&r["key"]), s(&r["title"]), ws_clean(&s(&r["value"])));
        let org = s(&meta["org"]);
        // Match workspace terms against title/key/org/category (not buried substrings inside 500-word biographical notes).
        let ws_head = format!("{key} {title} {} {org}", s(&meta["category"]));
        let blob = format!("{ws_head} {val}");
        let ws_hit = in_ws && (hit_terms(&ws_head, &wterms) || (pin && hit_terms(&blob, &wterms)));
        let sc = score(&blob, acks, exps, pin, &gterms, ws_hit);
        if tier == "contact" {
            let meta_s = [title.trim(), org.trim()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
            let chan = [s(&meta["email"]), s(&meta["phone"]), short(&val, 100)].into_iter().filter(|x| !x.trim().is_empty()).take(2).collect::<Vec<_>>().join(" · ");
            let line = format!("- [M{id}] {key}{}{}", if meta_s.is_empty() { String::new() } else { format!(" ({meta_s})") }, if chan.is_empty() { String::new() } else { format!(" — {chan}") });
            if !in_ws || ws_hit { contacts.push((id, sc, upd, line)); }
        } else if !in_ws || ws_hit {
            profiles.push((id, sc, upd, format!("- [M{id}] {}: {}", pretty(&key), short(&val, if in_ws { 200 } else { 240 }))));
        }
    }
    let total_profiles = cnt("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0 and key!='chat.selection'");
    let total_contacts = cnt("select count(*) as n from memory where tier='contact' and coalesce(archived_at,0)=0");

    let mut goals = Vec::new();
    for r in &goal_rows {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        if !visible(&d, ts) { continue; }
        let (title, scope, upd) = (s(&r["title"]), s(&r["scope"]), r["updated"].as_i64().unwrap_or(0));
        let sum = short(&ws_clean(&memory::action_default_summary(&d)), 160);
        // Never match workspace terms against raw data_json (_origin paths/debug metadata leak unrelated life goals into coding sessions).
        let ws_hit = in_ws && hit_terms(&format!("{title} {scope}"), &wterms);
        if in_ws && !ws_hit { continue; }
        let h = s(&d["horizon"]);
        let tag = [h.as_str(), scope.as_str()].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ");
        goals.push((0, score(&format!("{title} {scope}"), 1, 0, d["_pinned"] == true, &gterms, ws_hit), upd, format!("- {}{}{}", if tag.is_empty() { String::new() } else { format!("[{tag}] ") }, title, if sum.is_empty() { String::new() } else { format!(": {sum}") })));
    }
    let opp_rows = hive.db.all("select id, scope, title, data_json, updated from objects where kind='opportunity' and status not in ('deleted','archived','done','dismissed') order by updated desc, id desc limit 40", &[]);
    let mut opps = Vec::new();
    for r in &opp_rows {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        if !visible(&d, ts) { continue; }
        let (title, scope, upd) = (s(&r["title"]), s(&r["scope"]), r["updated"].as_i64().unwrap_or(0));
        let ws_hit = in_ws && hit_terms(&format!("{title} {scope}"), &wterms);
        if in_ws && !ws_hit { continue; }
        let ak = s(&d["action_kind"]);
        opps.push((0, d["priority"].as_i64().unwrap_or(50) + if ws_hit { 400 } else { 0 }, upd, format!("- [opp{}] {}{}", if scope.is_empty() { String::new() } else { format!(":{scope}") }, title, if ak.is_empty() { String::new() } else { format!(" ({ak})") })));
    }
    let def_rows = hive.db.all("select id, scope, title, data_json, updated from objects where kind='action_default' and status not in ('deleted','archived') order by updated desc, id desc limit 120", &[]);
    let (mut defaults, mut domains) = (Vec::new(), Vec::new());
    for r in &def_rows {
        let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        if !visible(&d, ts) { continue; }
        let (title, scope, upd) = (s(&r["title"]), s(&r["scope"]), r["updated"].as_i64().unwrap_or(0));
        if !scope.trim().is_empty() && !domains.contains(&scope) { domains.push(scope.clone()); }
        let sum = short(&ws_clean(&memory::action_default_summary(&d)), 170);
        let ws_hit = in_ws && hit_terms(&format!("{title} {scope} {sum}"), &wterms);
        if in_ws && !ws_hit { continue; }
        defaults.push((0, score(&format!("{title} {scope} {sum}"), d["evidence_count"].as_i64().unwrap_or(0).min(8), 0, d["_pinned"] == true, &gterms, ws_hit), upd, format!("- [{}] {title}: {sum}", if scope.is_empty() { "general" } else { scope.as_str() })));
    }
    domains.sort();
    let (mut wf_playbooks, wf_playbooks_total) = collect_workflow_playbooks(hive, (&[], "", "", folder, &eff_proj), in_ws, &wterms, ts);
    let kn_n = cnt("select count(*) as n from objects where kind='knowledge_node' and status not in ('deleted','archived')");
    let sig_n = cnt("select count(*) as n from objects where kind='life_signal' and status not in ('deleted','archived')");
    let manifest = json!({"profiles":total_profiles,"contacts":total_contacts,"defaults":def_rows.len(),"playbooks":playbooks_n,"workflow_playbooks":wf_playbooks_total,"goals":goal_rows.len(),"opportunities":opp_rows.len(),"knowledge_nodes":kn_n,"signals":sig_n,"default_domains":domains});
    let atlas = {
        let parts: Vec<String> = [(total_profiles, "profile facts"), (total_contacts, "contacts"), (def_rows.len(), "action defaults"), (playbooks_n + wf_playbooks_total, "playbooks"), (goal_rows.len(), "goals"), (kn_n, "knowledge nodes"), (opp_rows.len(), "opportunities")].into_iter().filter(|(n, _)| *n > 0).map(|(n, l)| format!("{n} {l}")).collect();
        if parts.is_empty() { String::new() } else { format!("Hive Knowledge Atlas ({}; raw ~{raw_tokens} tok): pull full records or receipts on demand via `memory(action=\"search\", query=...)` or `objects(action=\"list\", kind=...)`.", parts.join(", ")) }
    };
    if cfg["enabled"] != true {
        return json!({"mode":mode,"source":"disabled","brief_text":"","memory_ids":[],"token_estimate":0,"raw_kb_tokens":raw_tokens,"compression_pct":100.0,"manifest":manifest,"rev":rev,"compiled_at":ts,"manual_override":false,"vitals_brief":hive.vitals_brief_line(),"vitals_alerts":hive.vitals_alerts()});
    }
    let budget = max_tokens_override.unwrap_or_else(|| cfg[if in_ws { "workspace_tokens" } else { "personal_tokens" }].as_u64().unwrap_or(DEFAULT_PERSONAL_TOKENS as u64) as usize).clamp(200, 32000);
    let max_chars = budget * CPT;

    if let Some(saved) = hive.db.get("select data_json from objects where kind='compiled_brief' and scope=? and status='open' order by id desc limit 1", args!(mode)).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()) {
        let (manual, fresh, txt) = (saved["manual_override"] == true, s(&saved["source_rev"]) == rev, s(&saved["brief_text"]).trim().to_string());
        if !txt.is_empty() && (manual || (fresh && !in_ws)) && txt.chars().count() <= max_chars + 400 {
            let full = if atlas.is_empty() || txt.contains("Hive Knowledge Atlas") { txt } else { format!("{txt}\n\n{atlas}") };
            let tok = (full.chars().count() + CPT - 1) / CPT;
            let comp = if raw_tokens > 0 { ((1.0 - tok as f64 / raw_tokens as f64).clamp(0.0, 1.0) * 1000.0).round() / 10.0 } else { 0.0 };
            return json!({"mode":mode,"source":if manual { "owner_edited" } else { "synthesized" },"brief_text":full,"memory_ids":saved["memory_ids"].as_array().cloned().unwrap_or_default(),"token_estimate":tok,"budget_tokens":budget,"raw_kb_tokens":raw_tokens,"compression_pct":comp,"manifest":manifest,"rev":rev,"compiled_at":saved["compiled_at"].as_i64().unwrap_or(ts),"manual_override":manual,"vitals_brief":hive.vitals_brief_line(),"vitals_alerts":hive.vitals_alerts()});
        }
    }

    let sort_det = |v: &mut Vec<(i64, i64, i64, String)>| v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)).then_with(|| b.0.cmp(&a.0)).then_with(|| a.3.cmp(&b.3)));
    for v in [&mut profiles, &mut goals, &mut opps, &mut defaults, &mut contacts, &mut wf_playbooks] { sort_det(v); }
    let header = if in_ws {
        format!("Background owner working brief{} (compiled snapshot — ignore anything unrelated to the task; cite `[M<id>]` only when a fact actually shapes your work):", if eff_proj.is_empty() { String::new() } else { format!(" for workspace `{eff_proj}`") })
    } else {
        "Background owner dossier (compiled snapshot of Hive's Knowledge Base — ignore anything unrelated to the current conversation; cite `[M<id>]` only when a fact actually shapes your answer or action):".into()
    };
    let mut rem = max_chars.saturating_sub(header.chars().count() + atlas.chars().count() + 180).max(400);
    let (mut mem_ids, mut sections) = (Vec::new(), Vec::new());
    if in_ws {
        let (pbl, _, pbu) = pack(&wf_playbooks, (rem * 28 / 100).max(240)); rem = rem.saturating_sub(pbu);
        let (pl, pi, pu) = pack(&profiles, (rem * 50 / 100).max(240)); rem = rem.saturating_sub(pu); mem_ids.extend(pi);
        let (dl, _, du) = pack(&defaults, rem / 2); rem = rem.saturating_sub(du);
        let (gl, _, gu) = pack(&goals, rem / 2); rem = rem.saturating_sub(gu);
        let (cl, ci, _) = pack(&contacts, rem); mem_ids.extend(ci);
        for (h, l) in [("Learned playbooks", pbl), ("Working context", pl), ("Workspace defaults", dl), ("Related goals", gl), ("Related people", cl)] {
            if !l.is_empty() { sections.push(format!("{h}:\n{}", l.join("\n"))); }
        }
    } else {
        let (pbl, _, pbu) = pack(&wf_playbooks, rem * 12 / 100); rem = rem.saturating_sub(pbu);
        let mut go = goals; go.extend(opps.into_iter().take(6));
        let (gl, _, gu) = pack(&go, rem * 20 / 100); rem = rem.saturating_sub(gu);
        let (dl, _, du) = pack(&defaults, rem * 30 / 100); rem = rem.saturating_sub(du);
        let (cl, ci, cu) = pack(&contacts, rem * 28 / 100); rem = rem.saturating_sub(cu); mem_ids.extend(ci);
        let (pl, pi, _) = pack(&profiles, rem); mem_ids.extend(pi);
        for (h, l) in [("Profile & background", pl), ("Learned playbooks", pbl), ("Active goals & focus", gl), ("Actionable usuals & defaults", dl), ("Key people", cl)] {
            if !l.is_empty() { sections.push(format!("{h}:\n{}", l.join("\n"))); }
        }
    }
    mem_ids.sort_unstable(); mem_ids.dedup();
    let brief_text = if sections.is_empty() && atlas.is_empty() { String::new() } else {
        let mut out = header;
        for sec in &sections { out.push_str("\n\n"); out.push_str(sec); }
        if !atlas.is_empty() { out.push_str("\n\n"); out.push_str(&atlas); }
        out
    };
    let tok = if brief_text.is_empty() { 0 } else { (brief_text.chars().count() + CPT - 1) / CPT };
    let comp = if raw_tokens > 0 && tok > 0 { ((1.0 - tok as f64 / raw_tokens as f64).clamp(0.0, 1.0) * 1000.0).round() / 10.0 } else { 0.0 };
    json!({"mode":mode,"source":"compiled","brief_text":brief_text,"memory_ids":mem_ids,"token_estimate":tok,"budget_tokens":budget,"raw_kb_tokens":raw_tokens,"compression_pct":comp,"manifest":manifest,"rev":rev,"compiled_at":ts,"manual_override":false,"vitals_brief":hive.vitals_brief_line(),"vitals_alerts":hive.vitals_alerts()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};

    fn test_hive() -> std::sync::Arc<Hive> {
        Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new())
    }

    #[test]
    fn memory_compiler_partitions_workspace_vs_personal_preserves_cache_stability_and_honors_overrides() {
        let hive = test_hive();
        memory::exec(&hive.db, &json!({"action":"save_profile","key":"home_city","value":"Lives in Portland, Oregon","category":"biography"})).unwrap();
        memory::exec(&hive.db, &json!({"action":"save_profile","key":"hive_deploy_vm","value":"Deploys hive-server on Oracle ARM VM","category":"environment"})).unwrap();
        memory::exec(&hive.db, &json!({"action":"save_profile","key":"hiking_trip","value":"2022 weekend journal about a hiking trip","category":"biography"})).unwrap();
        memory::exec(&hive.db, &json!({"action":"save_profile","key":"podcast_login_note","value":"Unrelated podcast show note","category":"media"})).unwrap();
        hive.db.run("update memory set acks=5 where key='podcast_login_note'", &[]);
        memory::exec(&hive.db, &json!({"action":"save_profile","key":"pinned_personal_note","value":"Personal pinned morning routine","category":"health","meta":{"pinned":true}})).unwrap();
        memory::exec(&hive.db, &json!({"action":"save_contact","name":"Alex Rivera","relation":"Friend","notes":"Shared photo album last November"})).unwrap();
        memory::exec(&hive.db, &json!({"action":"save_contact","name":"Jordan Taylor","relation":"Operations Lead","email":"jordan@example.org","org":"Acme Org"})).unwrap();
        ops::put_object(&hive, &json!({"kind":"action_default","scope":"dining","title":"Cafe Usual","data":{"entity":"Corner Cafe","items_or_params":"Oat latte, croissant","evidence_count":8}})).unwrap();
        ops::put_object(&hive, &json!({"kind":"action_default","scope":"commerce","title":"Online Store","data":{"entity":"Online Store","items_or_params":{"winter_gloves":"Medium","pad":"x".repeat(4000)}}})).unwrap();
        ops::put_object(&hive, &json!({"kind":"life_goal","scope":"hive","title":"Ship Memory Compiler","data":{"horizon":"short_term","summary":"Compiled working memory"}})).unwrap();
        let (p1, p2) = (compile_context_brief(&hive, "", "", None), compile_context_brief(&hive, "", "", None));
        assert_eq!((&p1["mode"], &p1["brief_text"]), (&json!("personal"), &p2["brief_text"]));
        let pt = s(&p1["brief_text"]);
        assert!(pt.contains("ignore anything unrelated") && pt.contains("Cafe Usual") && pt.contains("Jordan Taylor") && pt.contains("Hive Knowledge Atlas") && !pt.contains(&"x".repeat(400)));
        let w = compile_context_brief(&hive, "/Users/you/hive", "hive", None);
        let wt = s(&w["brief_text"]);
        assert_eq!(w["mode"], "workspace");
        assert!((wt.contains("hive deploy vm") || wt.contains("hive_deploy_vm")) && wt.contains("Ship Memory Compiler") && !wt.contains("hiking trip") && !wt.contains("Cafe Usual") && !wt.contains("Unrelated podcast show note") && !wt.contains("Alex Rivera") && !wt.contains("morning routine"));
        save_compiled_brief(&hive, "personal", "Synthesized crisp brief.", &s(&p1["rev"]), &[1], false).unwrap();
        assert_eq!(compile_context_brief(&hive, "", "", None)["source"], "synthesized");
        memory::exec(&hive.db, &json!({"action":"save_profile","key":"new_fact","value":"Fresh fact"})).unwrap();
        assert_eq!(compile_context_brief(&hive, "", "", None)["source"], "compiled");
        assert_eq!(save_config_or_override(&hive, &json!({"mode":"personal","brief_text":"Owner pinned."})).unwrap()["source"], "owner_edited");
        assert_eq!(save_config_or_override(&hive, &json!({"mode":"personal","reset":true})).unwrap()["source"], "compiled");
    }

    #[test]
    fn brief_injects_sleep_time_playbooks_and_gates_cover_idle_waiting_recheck_and_worker_jit() {
        let (hive, ts) = (test_hive(), now());
        let rev0 = kb_revision(&hive);
        for p in [json!({"kind":"playbook","scope":"project:hive","status":"open","title":"Verify UI on dark canvas","data":{"trigger":"editing UI","prevention_steps":["Capture dark screenshot"],"source_task_ids":[1,2]}}), json!({"kind":"playbook","scope":"project:other-app","status":"open","title":"Other app release","data":{"prevention_steps":["Unrelated"]}}), json!({"kind":"playbook","scope":"","status":"open","title":"Global verification checklist","data":{"prevention_steps":["Run unit tests"]}})] { ops::put_object(&hive, &p).unwrap(); }
        let (ws_txt, pers_txt) = (s(&compile_context_brief(&hive, "/Users/you/hive", "hive", None)["brief_text"]), s(&compile_context_brief(&hive, "", "", None)["brief_text"]));
        assert!(rev0 != kb_revision(&hive) && ws_txt.contains("Learned playbooks:") && ws_txt.contains("Verify UI on dark canvas") && ws_txt.contains("Global verification checklist") && !ws_txt.contains("Other app release") && pers_txt.contains("Global verification checklist") && !pers_txt.contains("Verify UI on dark canvas"));
        let req = hive.db.run("insert into requests(text,node,context,status,at) values('Build a new dashboard page','mac','{\"folder\":\"/Users/you/hive\"}','done',?)", args!(ts));
        let root_tid = hive.add_task(req, &json!({"title":"Build a new dashboard page","quote":"Build a new dashboard page","project":"hive","nodes":["vm"],"mode":"direct"}));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'antigravity','worker','Dashboard','working',?,?)", args!(root_tid, ts, ts));
        hive.db.run("update tasks set agent_id=?, project='hive' where id=?", args!(aid, root_tid));
        let t_idle = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,at,updated) values(?,'hive','Finish idle step','q','idle',?,'checklist',?,?)", args!(req, aid, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,status,progress,agent_id,mode,at,updated) values(?,'hive','Owner paused step','q','idle','Paused by owner.',?,'checklist',?,?)", args!(req, aid, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(?,'hive','Already done idle step','q','idle',?,'checklist','Shipped',?,?,?)", args!(req, aid, ts, ts, ts));
        let t_wait = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,depends_on,at,updated) values(?,'hive','Downstream deploy','q','waiting_on',?,'checklist',?,?,?)", args!(req, aid, t_idle, ts, ts));
        let instr = hive.instructions(&hive.db.get("select * from tasks where id=?", args!(root_tid)).unwrap());
        assert!(instr.contains("Finish idle step") && !instr.contains("Owner paused step") && !instr.contains("Already done idle step") && instr.contains("Blocked / waiting_on tasks") && instr.contains(&format!("#{t_wait} [waiting_on] Downstream deploy (waiting on #{t_idle})")) && instr.contains("Learned playbooks:") && instr.contains("Pre-flight alignment:") && hive.check_completion_gates(aid, root_tid, &json!({"done":true,"outcome":"Done."})).unwrap_err().0 == "unfinished session tasks");
        let t_first = hive.db.run("insert into tasks(request_id,project,title,quote,status,agent_id,mode,outcome,completed_at,at,updated) values(?,'hive','First step','q','done',?,'checklist','Finished first',?,?,?)", args!(req, aid, ts, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(t_first, aid)); hive.last.lock().unwrap().insert(aid, json!({"done":true,"outcome":"Closed first step."}).to_string()); hive.after_turn(aid, t_first, "completed", None);
        assert!(s(&hive.db.get("select status from tasks where id=?", args!(t_idle)).unwrap()["status"]) == "working" && Hive::is_structured_clarification(&json!({"done":false,"options":[{"label":"A"}]})) && Hive::is_structured_clarification(&json!({"done":false,"fields":[{"id":"x","label":"X","kind":"text"}]})) && !Hive::is_structured_clarification(&json!({"done":false,"why":"stuck"})));
        let greq = hive.db.run("insert into requests(text,node,context,status,at) values('/goal Pick stack','mac','{\"goal\":true}','done',?)", args!(ts));
        let gtid = hive.add_task(greq, &json!({"title":"/goal Pick stack","quote":"/goal Pick stack","nodes":["vm"],"mode":"direct"}));
        let gaid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(?,'antigravity','worker','Arch','working',?,?)", args!(gtid, ts, ts));
        hive.db.run("update tasks set agent_id=?, status='working' where id=?", args!(gaid, gtid)); hive.last.lock().unwrap().insert(gaid, json!({"done":false,"why":"Need stack","need":"Pick DB","options":[{"label":"SQLite","recommended":true},{"label":"Postgres"}]}).to_string()); hive.after_turn(gaid, gtid, "completed", None);
        let jrid = hive.db.run("insert into rules(text,quote,scope,when_json,active,at) values('Use dark popover','popover','','{\"path_glob\":\"**/*.html\"}',1,?)", args!(ts));
        hive.db.run("update agents set task_id=? where id=?", args!(root_tid, aid)); hive.record_evidence(aid, true, r#"{"path":"/Users/you/hive/web/index.html"}"#, None);
        assert!(s(&hive.db.get("select status from tasks where id=?", args!(gtid)).unwrap()["status"]) == "needs" && hive.db.get("select 1 from log where task_id=? and who='gate' and text in ('done:false recheck','goal continue')", args!(gtid)).is_none() && hive.db.get("select text from log where task_id=? and who='jit' order by id desc limit 1", args!(root_tid)).is_some_and(|r| s(&r["text"]).contains(&format!("R{jrid}"))) && hive.observe_worker_jit(aid, true, r#"{"path":"/Users/you/hive/web/index.html"}"#).is_empty());
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(16))]
        #[test]
        fn prop_compiled_brief_respects_budget_and_determinism(n in 1usize..30, budget in 250usize..1200) {
            let hive = test_hive();
            for i in 0..n { let _ = memory::exec(&hive.db, &json!({"action":"save_profile","key":format!("k_{i}"),"value":format!("Fact {i} {}", "detail ".repeat(35))})); }
            let (a, b) = (compile_context_brief(&hive, "", "", Some(budget)), compile_context_brief(&hive, "", "", Some(budget)));
            proptest::prop_assert_eq!(&a["brief_text"], &b["brief_text"]);
            proptest::prop_assert!(a["token_estimate"].as_u64().unwrap() as usize <= budget + 120);
        }
    }
}
