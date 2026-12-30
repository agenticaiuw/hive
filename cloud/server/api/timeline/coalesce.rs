use super::parse::{is_internal_who, norm, norm_ts, normalize_trace_path, normalize_trace_step_paths, strip_ids, task_ts};
use super::{Scope, Trace};
use crate::api::s;
use crate::{args, hive::Hive};
use hive_protocol::short;
use serde_json::{json, Value};

pub(super) fn add_thinking(tr: &mut Trace, at: i64, raw: String, dur_ms: i64) {
    let txt = raw.trim().to_string(); if txt.is_empty() || tr.thinking.len() >= 60 { return; }
    let nt = norm(&txt); if !tr.thinking.iter().any(|(t, x, _)| (*t - at).abs() <= 5_000 && norm(x) == nt) { tr.thinking.push((at, short(&txt, 1600), dur_ms.max(0))); }
}

pub(super) fn clean_sub_name(raw: &str) -> String {
    let c = strip_ids(raw);
    if c.is_empty() || c.eq_ignore_ascii_case("subagent") || c.eq_ignore_ascii_case("agent") { String::new() } else { short(&c, 120) }
}

pub(super) fn norm_sub_st(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "working" | "running" | "active" | "in_progress" | "inprogress" => "working",
        "done" | "completed" | "complete" => "done",
        "error" | "failed" => "error",
        "needs" | "paused" => "needs",
        _ => "other",
    }
}

fn canon_sub_key(id: &str, tid: i64) -> String {
    if tid > 0 { format!("task:{tid}") } else { let t = id.trim(); t.strip_prefix("task:").or_else(|| t.strip_prefix("task-")).unwrap_or(t).parse::<i64>().ok().filter(|&n| n > 0).map_or_else(|| t.into(), |n| format!("task:{n}")) }
}

fn upsert_trace_subagent(tr: &mut Trace, entry: Value, db_auth: bool) {
    let (e_id, e_tid, e_nm, e_st) = (s(&entry["id"]), entry["task_id"].as_i64().unwrap_or(0), clean_sub_name(&s(&entry["name"])), norm_sub_st(&s(&entry["status"])));
    let (ec, enk, is_syn) = (canon_sub_key(&e_id, e_tid), norm(&e_nm), |id: &str| id.trim().is_empty() || ["sub-", "s-", "toolu_", "call_", "ext-"].iter().any(|p| id.trim().starts_with(p)));
    let Some(pos) = tr.sub_ord.iter().position(|k| tr.sub_map.get(k).is_some_and(|ex| { let (x_id, x_tid, x_nm) = (s(&ex["id"]), ex["task_id"].as_i64().unwrap_or(0), clean_sub_name(&s(&ex["name"]))); k == &ec || (!e_id.is_empty() && x_id == e_id) || (!ec.is_empty() && canon_sub_key(&x_id, x_tid) == ec) || (e_tid > 0 && x_tid == e_tid) || (!enk.is_empty() && !x_nm.is_empty() && norm(&x_nm) == enk && (norm_sub_st(&s(&ex["status"])) == e_st || x_tid == 0 || e_tid == 0)) })) else { let k = if ec.is_empty() { format!("sub-{}", tr.sub_ord.len()) } else { ec }; if !tr.sub_map.contains_key(&k) { tr.sub_ord.push(k.clone()); } tr.sub_map.insert(k, entry); return; };
    let old_k = tr.sub_ord[pos].clone(); let mut ex = tr.sub_map.remove(&old_k).unwrap_or_else(|| json!({}));
    let (x_id, x_tid, x_upd, e_upd) = (s(&ex["id"]), ex["task_id"].as_i64().unwrap_or(0), ex["updated"].as_i64().unwrap_or(0), entry["updated"].as_i64().unwrap_or(0));
    let (mtid, p_nid) = (if e_tid > 0 { e_tid } else { x_tid }, (e_tid > 0 && x_tid == 0) || (e_tid > 0 && x_tid == e_tid && e_id == e_tid.to_string()) || (!is_syn(&e_id) && is_syn(&x_id)));
    let mid = if p_nid && !e_id.is_empty() { e_id } else if !x_id.is_empty() { x_id } else { e_id };
    if clean_sub_name(&s(&ex["name"])).is_empty() || (!e_nm.is_empty() && e_upd >= x_upd && s(&entry["name"]).len() > s(&ex["name"]).len()) { ex["name"] = entry["name"].clone(); }
    let p_st = db_auth || e_upd > x_upd || (e_upd == x_upd && norm_sub_st(&s(&ex["status"])) == "working" && e_st != "working") || (s(&ex["status"]).is_empty() && !s(&entry["status"]).is_empty());
    if p_st { if !s(&entry["status"]).is_empty() { ex["status"] = entry["status"].clone(); }; if e_upd > 0 { ex["updated"] = json!(e_upd); } }
    for f in ["model", "effort"] { if s(&ex[f]).trim().is_empty() && !s(&entry[f]).trim().is_empty() { ex[f] = entry[f].clone(); } }
    for f in ["summary", "activity"] { let (xs, es) = (s(&ex[f]), s(&entry[f])); if !es.trim().is_empty() && (xs.trim().is_empty() || (p_st && es.len() >= xs.len())) { ex[f] = json!(es); } }
    ex["id"] = json!(mid.clone()); ex["task_id"] = json!(mtid); let fk = { let nk = canon_sub_key(&mid, mtid); if nk.is_empty() { old_k } else { nk } }; tr.sub_ord[pos] = fk.clone(); tr.sub_map.insert(fk, ex);
}

pub(super) fn push_child_sub(tr: &mut Trace, ch: &Value) {
    let cid = ch["id"].as_i64().unwrap_or(0); if cid <= 0 { return; }
    let nm = { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { let a = clean_sub_name(&s(&ch["agent_name"])); if !a.is_empty() { a } else { "Worker".into() } } };
    let sum = short({ let p = s(&ch["progress"]); if !p.trim().is_empty() { p } else { s(&ch["outcome"]) } }.trim(), 240);
    upsert_trace_subagent(tr, json!({"id": cid.to_string(), "name": nm, "status": s(&ch["status"]), "task_id": cid, "model": s(&ch["agent_model"]), "effort": s(&ch["agent_effort"]), "summary": sum, "activity": sum, "updated": norm_ts(ch["updated"].as_i64().unwrap_or_else(|| task_ts(ch)))}), true);
}

fn is_bookkeeping_step(tool: &str, label: &str, text: &str) -> bool {
    let (tl, ll, tx) = (tool.trim().to_ascii_lowercase(), label.trim().to_ascii_lowercase(), text.trim().to_ascii_lowercase());
    const TOOLS: &[&str] = &["add_tasks", "start_tasks", "end_tasks", "task_status", "report_progress"];
    let is_tool = |v: &str| TOOLS.iter().any(|k| v == *k || ['_', ':', '.'].iter().any(|sep| v.ends_with(&format!("{sep}{k}"))));
    let l0 = ll.split([' ', '(']).next().unwrap_or("");
    is_tool(&tl) || is_tool(l0) || matches!(tl.as_str(), "progress" | "update_steps" | "update_focus")
        || ["created task:", "start_tasks", "add_tasks", "end_tasks", "task_status", "report_progress", "progress working", "progress open", "progress done", "progress needs", "progress waiting", "progress idle", "started #"].iter().any(|p| ll.starts_with(p) || tx.starts_with(p))
}

pub(super) fn is_running_step_status(st: &str) -> bool {
    matches!(st.trim().to_ascii_lowercase().as_str(), "running" | "working" | "in_progress" | "inprogress" | "pending" | "started")
}

fn step_kind_bucket(v: &Value) -> &'static str {
    let (w, k, t) = (s(&v["who"]).to_ascii_lowercase(), s(&v["kind"]).to_ascii_lowercase(), s(&v["tool"]).to_ascii_lowercase());
    let l = t.rsplit([':', '/', '.']).next().unwrap_or(&t);
    if w == "command" || matches!(k.as_str(), "cmd" | "command") || matches!(l, "run_command" | "bash" | "shell" | "exec" | "mac_shell" | "vm_shell" | "windows_shell") { "cmd" }
    else if matches!(w.as_str(), "files" | "edit") || k == "edit" || l.contains("edit") || l.contains("write") || l.contains("patch") { "edit" }
    else if w == "search" || k == "search" || l.contains("grep") || l.contains("search") { "search" }
    else if matches!(w.as_str(), "read" | "file") || k == "read" || l.starts_with("read") || l.starts_with("view") { "read" } else { "other" }
}

fn step_match_label(v: &Value) -> String {
    let raw = [s(&v["label"]), s(&v["command"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_else(|| { let t = s(&v["text"]); if s(&v["who"]) == "command" { t.lines().next().unwrap_or("").into() } else { t } });
    let mut n = norm(&raw);
    while let Some(r) = n.strip_prefix("$ ").or_else(|| n.strip_prefix("ran ")).or_else(|| n.strip_prefix("exec ")) { n = r.trim_start().into(); }
    n
}

fn step_labels_match(a: &str, b: &str) -> bool {
    fn se(r: &str) -> (&str, bool) { let t = r.trim_end(); t.strip_suffix("...").map(|p| (p.trim_end(), true)).or_else(|| t.strip_suffix('…').map(|p| (p.trim_end(), true))).unwrap_or((t, false)) }
    if a.is_empty() || b.is_empty() { return false; }
    if a == b { return true; }
    let ((sa, ea), (sb, eb)) = (se(a), se(b));
    if !sa.is_empty() && sa == sb { return true; }
    let (sh, ell, lg) = if sa.len() <= sb.len() { (sa, ea, sb) } else { (sb, eb, sa) };
    let body = ["read ", "edited ", "wrote ", "created ", "patched ", "searched ", "web search: ", "browsed "].iter().find_map(|p| sh.strip_prefix(p)).unwrap_or(sh).trim();
    ((ell && body.chars().count() >= 24) || body.chars().count() >= 80) && lg.starts_with(sh)
}

fn prefer_fuller_str(prev: &str, next: &str) -> bool {
    let (p, n) = (prev.trim(), next.trim());
    if n.is_empty() { false } else if p.is_empty() { true } else { let (pe, ne) = (p.ends_with("...") || p.ends_with('…'), n.ends_with("...") || n.ends_with('…')); (pe && !ne) || (pe == ne && n.chars().count() >= p.chars().count()) }
}

pub(super) fn settle_stale_running_steps(steps: &mut [Value], live: bool) {
    let tail = if live { steps.iter().rposition(|st| !is_running_step_status(&s(&st["status"]))).map_or(0, |i| i + 1) } else { steps.len() };
    for st in &mut steps[..tail] { if is_running_step_status(&s(&st["status"])) { st["status"] = json!("completed"); } }
}

pub(super) fn push_trace_row(hive: &Hive, sc: &Scope, tr: &mut Trace, row: &Value, enrich_git: bool) {
    let who = s(&row["who"]);
    if is_internal_who(&who) || who == "owner" || who.starts_with("owner ") || who == "agent" || who == "handoff" || who.starts_with("worker #") { return; }
    let (at, txt) = (norm_ts(row["at"].as_i64().unwrap_or(0)), s(&row["text"]));
    if who == "thinking" { add_thinking(tr, at, txt, 0); return; }
    if who == "subagent" {
        if let Ok(o) = serde_json::from_str::<Value>(&txt) {
            let (sid, stid) = ({ let id = s(&o["id"]); if !id.is_empty() { id } else { format!("sub-{}", row["id"].as_i64().unwrap_or(0)) } }, o["task_id"].as_i64().unwrap_or(0));
            let mut nm = [s(&o["name"]), s(&o["role"]), s(&o["title"])].into_iter().map(|x| clean_sub_name(&x)).find(|x| !x.is_empty()).unwrap_or_default();
            if nm.is_empty() && stid > 0 { nm = sc.child_subs.iter().chain(sc.all_tasks.iter()).find(|t| t["id"].as_i64() == Some(stid)).map(|t| clean_sub_name(&s(&t["title"]))).filter(|x| !x.is_empty()).or_else(|| hive.db.get("select coalesce(title,'') as t from tasks where id=?", args!(stid)).map(|r| clean_sub_name(&s(&r["t"])))).unwrap_or_default(); }
            if nm.is_empty() { let sh = clean_sub_name(&s(&o["summary"])); if !sh.is_empty() { nm = short(&sh, 60); } }
            let sum = short(s(&o["summary"]).trim(), 240);
            let raw_st = if s(&o["status"]).is_empty() { "working".into() } else { s(&o["status"]) };
            let eff_st = if stid == 0 && norm_sub_st(&raw_st) == "working" && at > 0 && crate::db::now().saturating_sub(at) >= 120_000 { "done".into() } else { raw_st };
            upsert_trace_subagent(tr, json!({"id": sid, "name": if nm.is_empty() { "Subagent".into() } else { nm }, "status": eff_st, "task_id": stid, "model": s(&o["model"]), "effort": s(&o["effort"]), "summary": sum, "activity": sum, "updated": at}), false);
        }
        return;
    }
    if matches!(who.as_str(), "tool" | "tool-item" | "command" | "files" | "edit" | "read" | "file" | "search" | "error") {
        let mut obj = json!({"id": row["id"].as_i64().unwrap_or(0), "at": at, "who": who, "text": txt});
        let mut ext_id = String::new();
        if txt.trim_start().starts_with('{') {
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&txt) {
                for ik in ["item_id", "call_id", "step_id", "id"] {
                    if let Some(v) = m.get(ik) { let sv = v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())).unwrap_or_default(); if !sv.trim().is_empty() { ext_id = sv; break; } }
                }
                for k in ["tool", "kind", "label", "path", "file", "file_path", "command", "output", "status", "added", "removed", "diff", "duration_ms", "changes"] { if let Some(v) = m.get(k) { obj[k] = v.clone(); } }
                if s(&obj["command"]).trim().is_empty() { if let Some(cmd) = ["arguments", "args"].iter().filter_map(|ak| m.get(*ak)?.as_object()).find_map(|am| ["command", "CommandLine", "cmd", "toolSummary"].iter().filter_map(|k| am.get(*k)?.as_str()).find(|v| !v.trim().is_empty())) { obj["command"] = json!(cmd.trim()); } }
                if !["path", "file", "file_path"].iter().any(|k| !s(&obj[*k]).trim().is_empty()) {
                    if let Some(raw) = ["arguments", "args"].iter().filter_map(|ak| m.get(*ak)?.as_object()).find_map(|am| ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "target_file"].iter().filter_map(|k| am.get(*k)?.as_str()).find(|v| !v.trim().is_empty())) {
                        let np = normalize_trace_path(raw, sc.project_dir.as_deref());
                        if np != raw.trim() { obj["path"] = json!(np); }
                    }
                }
            }
        }
        normalize_trace_step_paths(&mut obj, sc.project_dir.as_deref());
        let (tl, lbl) = (s(&obj["tool"]), { let l = s(&obj["label"]); if !l.is_empty() { l } else { s(&obj["command"]) } });
        if is_bookkeeping_step(&tl, &lbl, &txt) { return; }
        if enrich_git {
            crate::hive::catchup_view::enrich_step_edit_fields(sc.project_dir.as_deref(), &mut obj, &mut tr.git_cache);
            normalize_trace_step_paths(&mut obj, sc.project_dir.as_deref());
        }
        let (cur_lbl, cur_bucket) = (step_match_label(&obj), step_kind_bucket(&obj));
        let mut hit = (!ext_id.is_empty()).then(|| tr.step_idx.get(&format!("id:{ext_id}")).copied()).flatten();
        if hit.is_none() && !cur_lbl.is_empty() {
            hit = tr.steps.iter().rposition(|prev| {
                let (pb, pl) = (step_kind_bucket(prev), step_match_label(prev));
                let kind_ok = pb == cur_bucket || pb == "other" || cur_bucket == "other";
                kind_ok && step_labels_match(&pl, &cur_lbl) && (is_running_step_status(&s(&prev["status"])) || (at - prev["at"].as_i64().unwrap_or(0)).abs() <= 15_000)
            });
        }
        if let Some(idx) = hit {
            if let Some(prev) = tr.steps.get_mut(idx) {
                let (prev_at, prev_run, next_st, pa, pr) = (prev["at"].as_i64().unwrap_or(at), is_running_step_status(&s(&prev["status"])), s(&obj["status"]), prev["added"].as_u64().unwrap_or(0), prev["removed"].as_u64().unwrap_or(0));
                if let (Some(pm), Some(nm)) = (prev.as_object_mut(), obj.as_object()) {
                    for (k, v) in nm {
                        if v.is_null() || v.as_str() == Some("") { continue; }
                        if !matches!(k.as_str(), "label" | "command") || prefer_fuller_str(pm.get(k).and_then(Value::as_str).unwrap_or(""), v.as_str().unwrap_or("")) { pm.insert(k.clone(), v.clone()); }
                    }
                    if prev_run && next_st.is_empty() { pm.insert("status".into(), json!("completed")); }
                    if pa > pm.get("added").and_then(Value::as_u64).unwrap_or(0) { pm.insert("added".into(), json!(pa)); }
                    if pr > pm.get("removed").and_then(Value::as_u64).unwrap_or(0) { pm.insert("removed".into(), json!(pr)); }
                    pm.insert("at".into(), json!(prev_at));
                }
            }
            if !ext_id.is_empty() { tr.step_idx.insert(format!("id:{ext_id}"), idx); }
            return;
        }
        if tr.steps.len() >= 120 { return; }
        let idx = tr.steps.len();
        tr.steps.push(obj);
        if !ext_id.is_empty() { tr.step_idx.insert(format!("id:{ext_id}"), idx); }
    }
}
