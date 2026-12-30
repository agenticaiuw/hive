//! Lazy Dev-Mode Glass-Box Inspector (`GET /api/tasks/:id/inspector`), bookkeeping-free
//! outcome step normalization, and historical task/commit diff slicing for `/api/file-preview`.
use super::s;
use crate::{args, hive::catchup_view::{count_unified_diff_lines, git_diff_for_file_at}, hive::{model_routing::{classify_routing_tier, RoutingTier}, Hive}, http::Res, ops};
use hive_protocol::short;
use serde_json::{json, Value};
use std::path::Path;

fn is_bookkeeping(who: &str, tool: &str, label: &str, text: &str) -> bool {
    if matches!(who, "context" | "influence") { return true; }
    let (tl, ll, tx) = (tool.trim().to_ascii_lowercase(), label.trim().to_ascii_lowercase(), text.trim().to_ascii_lowercase());
    const TOOLS: &[&str] = &["add_tasks", "start_tasks", "end_tasks", "task_status", "report_progress", "context", "influence", "update_steps", "update_focus"];
    let hit = |v: &str| TOOLS.iter().any(|k| v == *k || ['_', ':', '.', '/'].iter().any(|sep| v.ends_with(&format!("{sep}{k}"))));
    hit(&tl) || hit(ll.split([' ', '(']).next().unwrap_or(""))
        || (who == "progress" && ["[ready]", "[unblocked]", "[done]", "[working]", "created task:", "started #", "working on "].iter().any(|p| tx.starts_with(p)))
        || ["add_tasks", "start_tasks", "end_tasks", "task_status", "report_progress"].iter().any(|p| ll.starts_with(p) || tx.starts_with(p))
}
fn pick_arg(obj: &Value, keys: &[&str]) -> String {
    for src in [Some(obj), obj.get("arguments"), obj.get("args"), obj.get("parameters")].into_iter().flatten() {
        if let Some(v) = keys.iter().filter_map(|k| src[*k].as_str()).map(str::trim).find(|x| !x.is_empty()) { return v.into(); }
    }
    String::new()
}
pub(super) fn normalize_outcome_steps(steps: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(steps.len());
    for st in steps {
        let (who, raw) = (s(&st["who"]).trim().to_ascii_lowercase(), s(&st["text"]));
        let pv = raw.trim_start().starts_with('{').then(|| serde_json::from_str::<Value>(&raw).ok()).flatten();
        let pv_ref = pv.as_ref().unwrap_or(&Value::Null);
        let tool = [s(&st["tool"]), s(&pv_ref["tool"]), s(&pv_ref["name"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
        let raw_lbl = [s(&st["label"]), s(&pv_ref["label"]), s(&pv_ref["command"])].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
        if is_bookkeeping(&who, &tool, &raw_lbl, &raw) { continue; }
        let tl = tool.trim().to_ascii_lowercase();
        let leaf = tl.rsplit([':', '/', '.']).next().unwrap_or(&tl);
        let fp = { let f = s(&st["file_path"]); if !f.is_empty() { f } else { pick_arg(pv_ref, &["file_path", "path", "Path", "TargetFile", "AbsolutePath", "DirectoryPath", "file"]) } };
        let (kind, verb, target_type, label, path) = if matches!(who.as_str(), "gate" | "check") { ("gate", "Checked", "gate", short(raw.trim(), 160), String::new()) }
        else if who == "subagent" || matches!(leaf, "spawn_subagent" | "invoke_subagent" | "task" | "agent") { ("subagent", "Delegated", "subagent", short(&[s(&pv_ref["name"]), pick_arg(pv_ref, &["title", "Role", "role", "name"]), raw_lbl].into_iter().find(|x| !x.is_empty()).unwrap_or_else(|| "Subagent".into()), 160), String::new()) }
        else if who == "files" || matches!(leaf, "edit_file" | "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "edit" | "write" | "multiedit" | "notebookedit" | "apply_patch" | "file_change") { ("edit", if leaf.starts_with("write") || s(&pv_ref["kind"]).eq_ignore_ascii_case("create") { "Created" } else { "Edited" }, "file", if !fp.is_empty() { fp.clone() } else if !raw_lbl.is_empty() { raw_lbl } else { short(raw.trim(), 120) }, fp) }
        else if matches!(leaf, "read_file" | "view_file" | "read" | "view_file_outline" | "view_code_item" | "list_dir" | "find_by_name" | "glob") { ("read", "Read", "file", if !fp.is_empty() { fp.clone() } else if !raw_lbl.is_empty() { raw_lbl } else { tool }, fp) }
        else if matches!(leaf, "grep" | "grep_search" | "search" | "ripgrep" | "search_web" | "web_search" | "find_files" | "memory") { let q = pick_arg(pv_ref, &["query", "Query", "pattern", "Pattern", "q"]); ("search", "Searched", "query", short(if !q.is_empty() { &q } else if !raw_lbl.is_empty() { &raw_lbl } else { &tool }, 160), String::new()) }
        else if leaf.starts_with("browser_") || matches!(leaf, "web_fetch" | "read_url" | "read_url_content") { let u = pick_arg(pv_ref, &["url", "Url"]); ("browser", "Browsed", "url", short(if !u.is_empty() { &u } else if !raw_lbl.is_empty() { &raw_lbl } else { &tool }, 160), String::new()) }
        else if who == "command" || matches!(leaf, "command" | "commandexecution" | "run_command" | "bash" | "shell" | "exec" | "terminal") { let c = pick_arg(pv_ref, &["command", "CommandLine", "cmd"]); ("command", "Ran", "command", short(if !c.is_empty() { &c } else if !raw_lbl.is_empty() { &raw_lbl } else { raw.trim() }, 160), String::new()) }
        else { ("other", "Ran", "tool", if !raw_lbl.is_empty() { raw_lbl } else if !tool.is_empty() { tool } else { short(raw.trim(), 120) }, fp) };
        let st_low = s(&pv_ref["status"]).trim().to_ascii_lowercase();
        let status = if matches!(st_low.as_str(), "inprogress" | "in_progress" | "running" | "pending" | "started" | "working") { "running" } else if who == "error" || matches!(st_low.as_str(), "error" | "failed" | "blocked") || (who == "check" && raw.trim().to_ascii_lowercase().starts_with("fail")) || pv_ref["exit_code"].as_i64().is_some_and(|c| c != 0) { "error" } else { "ok" };
        let preview = short(["output", "result", "summary"].iter().map(|k| s(&pv_ref[*k])).find(|x| !x.trim().is_empty()).unwrap_or_default().trim(), 240);
        let mut item = json!({"id": st["id"].as_i64().unwrap_or(0), "verb": verb, "kind": kind, "label": label, "target": label, "path": path, "target_type": target_type, "status": status, "output_preview": preview, "at": st["at"].as_i64().unwrap_or(0)});
        if !path.is_empty() { item["file_path"] = json!(path); }
        let (a, r) = (st["added"].as_u64().unwrap_or(0), st["removed"].as_u64().unwrap_or(0));
        if a > 0 || r > 0 { item["added"] = json!(a); item["removed"] = json!(r); }
        if !s(&st["diff"]).is_empty() { item["diff"] = st["diff"].clone(); }
        if let Some(d) = pv_ref["duration_ms"].as_i64().filter(|&n| n > 0) { item["duration_ms"] = json!(d); }
        if st["subagent_task_id"].as_i64().unwrap_or(0) > 0 { item["subagent_id"] = json!(format!("task-{}", st["subagent_task_id"])); }
        else if !s(&pv_ref["subagent_id"]).is_empty() { item["subagent_id"] = pv_ref["subagent_id"].clone(); }
        if !s(&st["subagent_name"]).is_empty() { item["subagent_name"] = st["subagent_name"].clone(); }
        else if !s(&pv_ref["subagent_name"]).is_empty() { item["subagent_name"] = pv_ref["subagent_name"].clone(); }
        out.push(item);
    }
    out
}
fn norm_diff_path(raw: &str) -> String { raw.trim().trim_matches('"').trim_start_matches("a/").trim_start_matches("b/").trim_start_matches("./").replace('\\', "/") }
fn slice_unified_diff_for_path(full_diff: &str, target: &str) -> Option<String> {
    let tgt = norm_diff_path(target);
    if tgt.is_empty() || full_diff.trim().is_empty() { return None; }
    let mut secs: Vec<Vec<&str>> = Vec::new();
    for line in full_diff.lines() {
        let starts = line.starts_with("diff --git ") || (line.starts_with("--- ") && secs.last().is_none_or(|x| !x.iter().rev().take(4).any(|l| l.starts_with("diff --git "))));
        if starts || secs.is_empty() { secs.push(vec![line]); } else { secs.last_mut().unwrap().push(line); }
    }
    let matched: Vec<String> = secs.into_iter().filter(|sec| sec.iter().take(6).any(|l| {
        let cs: Vec<String> = if let Some(rest) = l.strip_prefix("diff --git ") { rest.split_whitespace().map(norm_diff_path).collect() } else if let Some(p) = l.strip_prefix("+++ ").or_else(|| l.strip_prefix("--- ")) { vec![norm_diff_path(p)] } else { vec![] };
        cs.into_iter().filter(|c| !c.is_empty() && c != "/dev/null").any(|c| c == tgt || tgt.ends_with(&format!("/{c}")) || c.ends_with(&format!("/{tgt}")))
    })).map(|x| x.join("\n")).collect();
    (!matched.is_empty()).then(|| matched.join("\n"))
}
pub(super) fn resolve_historical_diff(hive: &Hive, base_dir: Option<&Path>, raw_path: &str, raw_commit: &str, task_id: i64) -> Option<(String, usize, usize)> {
    if !raw_commit.trim().is_empty() { if let Some(hit) = git_diff_for_file_at(base_dir, raw_path, Some(raw_commit.trim()), None) { return Some(hit); } }
    let mut trunc_fallback: Option<(String, usize, usize)> = None;
    if task_id > 0 {
        if let Some(row) = hive.db.get("select coalesce(outcome_diff,'') as d, coalesce(outcome,'') as o from tasks where id=?", args!(task_id)) {
            if let Some(sl) = slice_unified_diff_for_path(&s(&row["d"]), raw_path) {
                let (a, r) = count_unified_diff_lines(&sl);
                if !sl.contains("... (file diff truncated:") && !sl.contains("... (diff truncated") {
                    return Some((sl, a, r));
                }
                trunc_fallback = Some((sl, a, r));
            }
            let fpb = { let f = hive.task_folder(task_id); (!f.trim().is_empty()).then(|| std::path::PathBuf::from(f)) };
            let eff = base_dir.or(fpb.as_deref()).or(hive.repo.as_deref());
            for tok in s(&row["o"]).split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| (7..=40).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_hexdigit()) && t.bytes().any(|b| matches!(b, b'a'..=b'f'))) {
                if let Some(hit) = git_diff_for_file_at(eff, raw_path, Some(tok), None) { return Some(hit); }
            }
        }
    }
    git_diff_for_file_at(base_dir, raw_path, None, None).or(trunc_fallback)
}
pub(super) fn handle_task_inspector(hive: &Hive, tid: i64) -> Res {
    let Some(t) = hive.db.get("select t.id, coalesce(t.agent_id,0) as agent_id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.quote,'') as quote, coalesce(t.mode,'worker') as mode, coalesce(t.provider,'') as t_provider, coalesce(t.model,'') as t_model, coalesce(t.effort,'') as t_effort, coalesce(a.kind,'') as a_provider, coalesce(a.model,'') as a_model, coalesce(a.effort,'') as a_effort, coalesce(a.role,'') as agent_role, coalesce(json_extract(r.context,'$.folder'),'') as folder, coalesce(r.context,'{}') as req_ctx from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id where t.id=?", args!(tid)) else { return Res::err(404, "No such task."); };
    let (aid, project, mut folder) = (t["agent_id"].as_i64().unwrap_or(0), s(&t["project"]), s(&t["folder"]));
    if folder.trim().is_empty() { folder = hive.task_folder(tid); }
    let context_brief = crate::hive::brief::compile_context_brief(hive, &folder, &project, None);
    let usage = (aid > 0).then(|| hive.db.usage_for(aid)).flatten().unwrap_or_else(|| json!({"total":0,"input":0,"output":0,"cached":0}));
    let token_usage = json!({"total": usage["total"].as_i64().unwrap_or(0), "input": usage["input"].as_i64().unwrap_or(0), "output": usage["output"].as_i64().unwrap_or(0), "cached": usage["cached"].as_i64().unwrap_or(0), "active_thread": if aid > 0 { hive.db.active_thread_tokens(aid) } else { 0 }, "brief_tokens": context_brief["token_estimate"].as_i64().unwrap_or(0)});
    let (mut guards, mut fallbacks) = (Vec::new(), Vec::new());
    for lr in hive.db.all("select id, at, who, text from log where task_id=? and who in ('gate','check','hive') order by id asc limit 80", args!(tid)) {
        let (who, txt, at) = (s(&lr["who"]), s(&lr["text"]), lr["at"].as_i64().unwrap_or(0));
        let low = txt.trim().to_ascii_lowercase();
        if who == "hive" { if ["auto-switched", "switched to ", "fallback", "failover", "escalat", "rate limit", "quota"].iter().any(|p| low.contains(p)) { fallbacks.push(json!({"at": at, "message": short(txt.trim(), 240)})); } continue; }
        let st = if who == "check" { if low.starts_with("pass") { "passed" } else if low.starts_with("warn") { "warn" } else { "blocked" } } else if low.contains("overrid") { "overridden" } else if low.starts_with("pass") { "passed" } else { "blocked" };
        let (lbl, det) = txt.split_once(':').map_or_else(|| (short(txt.trim(), 96), String::new()), |(a, b)| (short(a.trim(), 96), short(b.trim(), 200)));
        guards.push(json!({"id": lr["id"].as_i64().unwrap_or(0), "kind": who, "status": st, "label": lbl, "detail": det, "at": at}));
    }
    for ar in hive.db.all("select id, at, tool, action, summary, status from approvals where task_id=? order by at asc limit 20", args!(tid)) {
        let raw_st = s(&ar["status"]);
        let st = match raw_st.as_str() { "approved" | "used" => "passed", "denied" | "rejected" | "pending" => "blocked", o => o };
        guards.push(json!({"id": s(&ar["id"]), "kind": "approval", "status": st, "label": format!("{} {}", s(&ar["tool"]), s(&ar["action"])).trim().to_string(), "detail": short(&s(&ar["summary"]), 200), "at": ar["at"].as_i64().unwrap_or(0)}));
    }
    let provider = [s(&t["t_provider"]), s(&t["a_provider"]), hive.engine_name().into()].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default();
    let (cat_m, cat_e) = hive.catalog_default(&provider).unwrap_or_default();
    let (model, effort) = ([s(&t["t_model"]), s(&t["a_model"]), cat_m].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default(), [s(&t["t_effort"]), s(&t["a_effort"]), cat_e].into_iter().find(|x| !x.trim().is_empty()).unwrap_or_default());
    let req_ctx: Value = serde_json::from_str(&s(&t["req_ctx"])).unwrap_or_else(|_| json!({}));
    let is_sub = s(&t["agent_role"]) == "subagent" || s(&t["mode"]) == "subagent" || req_ctx["parent_task_id"].as_i64().unwrap_or(0) > 0;
    let reason = if !s(&t["t_model"]).trim().is_empty() || !s(&t["t_provider"]).trim().is_empty() { "explicit task override" } else { match classify_routing_tier(&json!({"title": s(&t["title"]), "prompt": s(&t["quote"]), "mode": s(&t["mode"]), "writes": req_ctx["writes"], "read_only": req_ctx["read_only"]}), is_sub) { RoutingTier::FullRigor => "full rigor (default)", RoutingTier::FastReadOnlyScan => "bounded read-only scan -> fast tier", RoutingTier::FastDeviceControl => "interactive device/GUI control -> fast tier", RoutingTier::FastBulkScrape => "bulk extraction -> fast tier", RoutingTier::FastBoundedUiWrite => "simple bounded UI/CSS/copy tweak -> fast tier" } };
    Res::json(&json!({"ok": true, "task_id": tid, "context_brief": context_brief, "token_usage": token_usage, "guards": guards, "routing": {"provider": provider, "model": model, "effort": effort, "reason": reason, "fallbacks": fallbacks, "quotas": super::provider_quotas(hive, false)}, "autonomy": {"autonomy_mode": ops::autonomy_mode(hive), "approval_policies": ops::approval_policies(hive)}}))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::{handle, new_token, tests::{req, test_hive}}, db::now, hive::catchup_view::record_influences};
    #[test]
    fn outcome_influences_normalized_steps_subagent_cursor_historical_diff_and_inspector() {
        let (hive, dir) = test_hive("inspector-8a", true);
        let auth = format!("Bearer {}", new_token(&hive, "test"));
        let get_j = |p: &str, q: &[(&str, &str)]| -> Value { let r = handle(&hive, req("GET", p, q, &[("authorization", &auth)], &[], "127.0.0.1")); assert_eq!(r.status, 200, "GET {p}: {}", String::from_utf8_lossy(&r.body)); serde_json::from_slice(&r.body).unwrap() };
        let ts = now();
        let rid = ops::add_rule(&hive, "Keep responses concise", "concise", "project:demo").unwrap();
        hive.db.run("update rules set when_json=? where id=?", args!(r#"{"namespace":"style/concise"}"#, rid));
        let _ = crate::memory::save_profile(&hive.db, "editor.theme", "Dark slate").unwrap();
        let mid = hive.db.get("select id from memory where key='editor.theme'", &[]).unwrap()["id"].as_i64().unwrap();
        let aid = hive.db.run("insert into agents(name,role,kind,status,model,effort,at,updated) values('w1','worker','codex','working','gpt-5','high',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,outcome,outcome_diff,at,updated) values('demo','Ship inspector','Ship inspector','done',?,'direct','Done','--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n--- a/src/b.rs\n+++ b/src/b.rs\n@@ -1 +1 @@\n-x\n+y\n',?,?)", args!(aid, ts, ts));
        hive.db.save_usage("th-1", aid, &json!({"totalTokens": 1200, "inputTokens": 900, "outputTokens": 300, "cachedInputTokens": 400}));
        record_influences(&hive, aid, tid, "end_task", &[json!({"kind":"rule","id":rid,"default_action":"Verbose wall","changed_to":"Two-line summary"}), json!({"kind":"memory","id":mid,"default_action":"Light theme","changed_to":"Dark slate"})]);
        for (who, txt) in [("tool-item", json!({"id":"b1","tool":"add_tasks","status":"completed","output":"ok"}).to_string()), ("tool-item", json!({"id":"b2","tool":"end_tasks","status":"completed","output":"ok"}).to_string()), ("tool-item", json!({"id":"b3","tool":"report_progress","status":"completed","output":"ok"}).to_string()), ("context", r#"{"rule_ids":[1]}"#.into()), ("tool-item", json!({"id":"r1","tool":"read_file","arguments":{"path":"src/a.rs"},"status":"completed","output":"fn main() {}"}).to_string()), ("gate", "diff-check: passed cleanly".into()), ("check", "pass: unit tests".into()), ("hive", "Auto-switched provider from Codex to Antigravity after rate limit.".into())] { hive.log(aid, tid, 0, who, &txt); }
        let out = get_j(&format!("/api/tasks/{tid}/outcome"), &[]);
        let infs = out["influences"].as_array().unwrap();
        assert_eq!((infs.len(), &out["recalled"]), (2, &out["influences"]));
        let (r_inf, m_inf) = (infs.iter().find(|i| s(&i["kind"]) == "rule").unwrap(), infs.iter().find(|i| s(&i["kind"]) == "memory").unwrap());
        assert_eq!((s(&r_inf["scope"]).as_str(), r_inf["active"].as_bool(), s(&r_inf["namespace"]).as_str(), s(&m_inf["tier"]).as_str(), m_inf["active"].as_bool()), ("project:demo", Some(true), "style/concise", "profile", Some(true)));
        let norm = out["normalized_steps"].as_array().unwrap();
        assert!(norm.iter().all(|st| !["add_tasks", "end_tasks", "report_progress", "context", "influence"].iter().any(|b| s(&st["label"]).contains(b))) && norm.iter().any(|st| s(&st["verb"]) == "Read" && s(&st["kind"]) == "read" && s(&st["path"]) == "src/a.rs" && s(&st["target_type"]) == "file" && s(&st["status"]) == "ok"));
        let sub_aid = hive.db.run("insert into agents(name,role,kind,status,at,updated) values('sub1','subagent','codex','working',?,?)", args!(ts, ts));
        let sub_tid = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,at,updated) values('demo','Child','Run scan','working',?,'subagent',?,?)", args!(sub_aid, ts, ts));
        hive.log(sub_aid, sub_tid, 0, "agent", "Step one"); hive.log(sub_aid, sub_tid, 0, "agent", "Step two");
        let s1 = get_j(&format!("/api/tasks/{tid}/subagent/task-{sub_tid}"), &[]);
        let c1 = s1["cursor"].as_i64().unwrap();
        assert!(c1 > 0 && s1["has_more"] == false && s1["log"].as_array().unwrap().len() >= 2);
        let s0 = get_j(&format!("/api/tasks/{tid}/subagent/task-{sub_tid}"), &[("after", &c1.to_string())]);
        assert_eq!((s0["log"].as_array().unwrap().len(), s0["cursor"].as_i64()), (0, Some(c1)));
        hive.log(sub_aid, sub_tid, 0, "agent", "Step three");
        let s2 = get_j(&format!("/api/tasks/{tid}/subagent/task-{sub_tid}"), &[("after", &c1.to_string())]);
        assert!(s2["log"].as_array().unwrap().len() == 1 && s2["cursor"].as_i64().unwrap() > c1 && s(&s2["log"][0]["text"]) == "Step three");
        let repo = dir.join("repo"); std::fs::create_dir_all(repo.join("src")).unwrap();
        let git = |a: &[&str]| { let o = std::process::Command::new("git").args(["-C", &repo.to_string_lossy()]).args(a).output().unwrap(); assert!(o.status.success()); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        git(&["init"]); git(&["config", "user.email", "t@example.com"]); git(&["config", "user.name", "T"]);
        std::fs::write(repo.join("src/a.rs"), "fn main() { let v = 1; }\n").unwrap(); git(&["add", "."]); git(&["commit", "-m", "c1"]);
        std::fs::write(repo.join("src/a.rs"), "fn main() { let v = 2; }\n").unwrap(); git(&["add", "."]); git(&["commit", "-m", "c2"]);
        let sha_c2 = git(&["rev-parse", "--short=12", "HEAD"]);
        std::fs::write(repo.join("src/a.rs"), "fn main() { let v = 3; }\n").unwrap(); git(&["add", "."]); git(&["commit", "-m", "c3"]);
        assert!(s(&get_j("/api/file-preview", &[("path", "src/a.rs"), ("base_dir", &repo.to_string_lossy()), ("diff", "1"), ("commit", &sha_c2)])["diff"]).contains("let v = 2"));
        let fp_t = get_j("/api/file-preview", &[("path", "src/a.rs"), ("base_dir", &repo.to_string_lossy()), ("diff", "1"), ("task_id", &tid.to_string())]);
        assert!(s(&fp_t["diff"]).contains("+new") && !s(&fp_t["diff"]).contains("+y"));
        let tid_trunc = hive.db.run("insert into tasks(project,title,quote,status,agent_id,mode,outcome,outcome_diff,at,updated) values('demo','Trunc','Trunc','done',?,'direct',?,?,?,?)", args!(aid, format!("Landed {sha_c2}"), "diff --git a/src/a.rs b/src/a.rs\n... (file diff truncated: +1/-1 lines total)\n", ts, ts));
        let fp_tr = get_j("/api/file-preview", &[("path", "src/a.rs"), ("base_dir", &repo.to_string_lossy()), ("diff", "1"), ("task_id", &tid_trunc.to_string())]);
        assert!(s(&fp_tr["diff"]).contains("let v = 2"));
        let insp = get_j(&format!("/api/tasks/{tid}/inspector"), &[]);
        assert_eq!((insp["ok"].as_bool(), insp["task_id"].as_i64(), insp["token_usage"]["total"].as_i64(), insp["token_usage"]["cached"].as_i64()), (Some(true), Some(tid), Some(1200), Some(400)));
        assert!(insp["context_brief"].is_object() && insp["guards"].as_array().unwrap().len() >= 2 && insp["routing"]["provider"] == "codex" && insp["routing"]["model"] == "gpt-5" && insp["routing"]["fallbacks"].as_array().unwrap().len() == 1 && insp["routing"]["quotas"]["providers"].is_object() && insp["autonomy"]["autonomy_mode"].is_string() && insp["autonomy"]["approval_policies"].is_array());
        std::fs::remove_dir_all(dir).ok();
    }
}
