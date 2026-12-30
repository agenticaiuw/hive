use crate::api::s;
use crate::{args, db::now, hive::{quotas::codex_homes, Hive}};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Mutex, OnceLock}};

pub(super) fn is_generic_sub_summary(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "" | "completed" | "inprogress" | "in_progress" | "running" | "working" | "done" | "pending" | "closed")
}

pub(in crate::api) fn subagent_tail_activity(path: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let (len, mut buf) = (f.metadata().map(|m| m.len()).unwrap_or(0), Vec::new());
    if len == 0 || f.seek(SeekFrom::Start(len.saturating_sub(131_072))).is_err() || f.read_to_end(&mut buf).is_err() { return String::new(); }
    for line in String::from_utf8_lossy(&buf).lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let payload = if v["payload"].is_object() { &v["payload"] } else { &v };
        if payload["type"].as_str().is_some_and(|t| t == "agent_message" || (t == "message" && s(&payload["role"]) == "assistant")) {
            let msg = payload["message"].as_str().map(str::to_string).unwrap_or_else(|| payload["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join(" "));
            if let Some(clean) = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
        }
        if v["type"] == "assistant" { for b in v["message"]["content"].as_array().into_iter().flatten().rev().filter(|b| b["type"] == "text") { if let Some(clean) = s(&b["text"]).lines().map(str::trim).find(|l| !l.is_empty()) { return hive_protocol::short(clean, 140); } } }
        if v["type"] == "PLANNER_RESPONSE" {
            if let Some(clean) = s(&v["content"]).lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
            for tc in v["tool_calls"].as_array().into_iter().flatten().rev().filter(|tc| tc["name"] == "send_message") {
                let msg = ["Message", "message"].iter().map(|k| unquote_arg(&tc["args"][*k])).find(|x| !x.is_empty()).unwrap_or_default();
                if let Some(clean) = msg.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')) { return hive_protocol::short(clean, 140); }
            }
        }
    }
    String::new()
}

pub(crate) fn codex_subagents_in(codex_dir: &std::path::Path, parent: &str, device: &str, working: bool) -> Vec<(Value, PathBuf)> {
    let mut dbs: Vec<_> = std::fs::read_dir(codex_dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("state_") && n.ends_with(".sqlite"))).collect();
    dbs.sort();
    let Some(conn) = dbs.pop().and_then(|p| rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()) else { return vec![] };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(400));
    let Ok(mut stmt) = conn.prepare("WITH RECURSIVE sub(cid,d) AS (SELECT child_thread_id,1 FROM thread_spawn_edges WHERE parent_thread_id=?1 UNION SELECT e.child_thread_id,s.d+1 FROM thread_spawn_edges e JOIN sub s ON e.parent_thread_id=s.cid WHERE s.d<4) SELECT t.id,coalesce(t.agent_nickname,''),coalesce(t.agent_role,''),coalesce(t.title,''),coalesce(t.first_user_message,''),coalesce(t.preview,''),coalesce(t.model,''),coalesce(t.reasoning_effort,''),coalesce(t.updated_at_ms,t.updated_at*1000,0),coalesce(t.rollout_path,''),coalesce((SELECT status FROM thread_spawn_edges WHERE child_thread_id=t.id LIMIT 1),'') FROM threads t WHERE t.id IN (SELECT cid FROM sub) OR (t.id!=?1 AND instr(coalesce(t.source,''),?1)>0) ORDER BY coalesce(t.updated_at_ms,t.updated_at*1000,0) DESC LIMIT 32") else { return vec![] };
    let Ok(rows) = stmt.query_map([parent], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,i64>(8)?,r.get::<_,String>(9)?,r.get::<_,String>(10)?))) else { return vec![] };
    rows.flatten().map(|(id, nick, role, title, first, prev, model, eff, updated, rp, edge)| {
        let rc = if matches!(role.trim(), "" | "default") { "" } else { role.trim() };
        let name = if !nick.is_empty() && !rc.is_empty() { format!("{nick} ({rc})") } else if !nick.is_empty() { nick } else if !title.is_empty() { hive_protocol::short(&title, 72) } else if !first.is_empty() && !first.starts_with("You are a Hive worker") { hive_protocol::short(first.lines().next().unwrap_or(&first), 72) } else { format!("Subagent {}", hive_protocol::short(&id, 10)) };
        let (st, path) = (if !working || edge == "closed" || now() - updated >= 120_000 { "done" } else { "working" }, PathBuf::from(&rp));
        let live = if path.is_file() { subagent_tail_activity(&path) } else { String::new() };
        let sum = if !live.is_empty() { live.clone() } else if !is_generic_sub_summary(&prev) { hive_protocol::short(prev.trim(), 200) } else if !title.is_empty() && !title.starts_with("You are a Hive worker") { hive_protocol::short(title.trim(), 160) } else { String::new() };
        let prompt_clean = if first.trim().starts_with("You are a Hive worker") { String::new() } else { hive_protocol::short(first.trim(), 240) };
        (json!({"id":id,"kind":"inner","task_id":0,"name":name,"status":st,"model":model,"effort":eff,"has_history":!rp.is_empty() && path.is_file(),"prompt":prompt_clean,"summary":sum,"activity":live,"device":device,"updated":updated}), path)
    }).collect()
}

pub(super) fn claude_subagents_in(home: &std::path::Path, sid: &str, device: &str, working: bool) -> Vec<(Value, PathBuf)> {
    let mut out = vec![];
    for proj in std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten() {
        for ent in std::fs::read_dir(proj.path().join(sid).join("subagents")).into_iter().flatten().flatten() {
            let p = ent.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()).filter(|_| p.extension().and_then(|e| e.to_str()) == Some("jsonl")) else { continue };
            let updated = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = subagent_tail_activity(&p);
            out.push((json!({"id":stem,"kind":"inner","task_id":0,"name":stem,"status":if working && now()-updated<120_000 {"working"} else {"done"},"model":"","effort":"","has_history":true,"prompt":"","summary":live,"activity":live,"device":device,"updated":updated}), p));
        }
    }
    out
}

fn unquote_arg(v: &Value) -> String { let raw = s(v); serde_json::from_str::<String>(&raw).unwrap_or(raw).trim().to_string() }
fn agy_arg_triple(a: &Value) -> (String, String, String) {
    let pick = |ks: &[&str]| ks.iter().map(|k| unquote_arg(&a[*k])).find(|x| !x.is_empty()).unwrap_or_default();
    let m = pick(&["Model", "model"]);
    (pick(&["Role", "role", "TypeName"]), pick(&["Prompt", "prompt"]), if m.eq_ignore_ascii_case("inherit") { String::new() } else { m })
}
pub(super) fn agy_transcript_file(root: &std::path::Path, cid: &str) -> PathBuf {
    let logs = root.join(cid).join(".system_generated/logs");
    let full = logs.join("transcript_full.jsonl");
    if full.is_file() { full } else { logs.join("transcript.jsonl") }
}
fn canonical_unique_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new());
    for d in dirs { if let Ok(c) = std::fs::canonicalize(d) { if c.is_dir() && seen.insert(c.clone()) { out.push(c); } } }
    out
}
type AgySubCacheEntry = (u128, u64, i64, Vec<(Value, PathBuf)>);
static AGY_SUB_CACHE: OnceLock<Mutex<HashMap<PathBuf, AgySubCacheEntry>>> = OnceLock::new();

pub(in crate::api) fn agy_subagents_in_dirs(dirs: &[PathBuf], conv_id: &str, device: &str, working: bool) -> Vec<(Value, PathBuf)> {
    use std::io::{BufRead, BufReader};
    if conv_id.is_empty() { return vec![]; }
    let (unique_dirs, ts) = (canonical_unique_dirs(dirs), now());
    for root in &unique_dirs {
        let tx_path = agy_transcript_file(root, conv_id);
        let Ok(meta) = std::fs::metadata(&tx_path) else { continue };
        let (canon_tx, mtime_ns, file_len) = (std::fs::canonicalize(&tx_path).unwrap_or(tx_path), meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), meta.len());
        let cache = AGY_SUB_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some((_, _, cached_at, mut entries)) = cache.lock().ok().and_then(|g| g.get(&canon_tx).filter(|(mt, fl, _, _)| *mt == mtime_ns && *fl == file_len).cloned()) {
            let stale = ts.saturating_sub(cached_at) >= 3_000;
            for (entry, child_tx) in &mut entries {
                if stale {
                    let upd = child_tx.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                    let live = if child_tx.is_file() { subagent_tail_activity(child_tx) } else { String::new() };
                    entry["updated"] = json!(upd); entry["has_history"] = json!(child_tx.is_file()); entry["summary"] = json!(live.clone()); entry["activity"] = json!(live);
                }
                let upd = entry["updated"].as_i64().unwrap_or(0);
                entry["status"] = json!(if working && upd > 0 && ts - upd < 120_000 { "working" } else { "done" });
                entry["device"] = json!(device);
            }
            if stale { if let Ok(mut g) = cache.lock() { g.insert(canon_tx, (mtime_ns, file_len, ts, entries.clone())); } }
            return entries;
        }
        let Ok(f) = std::fs::File::open(&canon_tx) else { continue };
        let (mut out, mut seen) = (vec![], std::collections::HashSet::new());
        let mut push_sub = |cid: String, (role, prompt, model): (String, String, String)| {
            if cid.is_empty() || cid == conv_id || !seen.insert(cid.clone()) { return; }
            let (name, child_tx) = (if role.is_empty() { format!("Subagent {}", hive_protocol::short(&cid, 10)) } else { hive_protocol::short(&role, 72) }, agy_transcript_file(root, &cid));
            let updated = child_tx.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let live = if child_tx.is_file() { subagent_tail_activity(&child_tx) } else { String::new() };
            out.push((json!({"id":cid,"kind":"inner","task_id":0,"name":name,"status":if working && updated > 0 && ts - updated < 120_000 {"working"} else {"done"},"model":model,"effort":"","has_history":child_tx.is_file(),"prompt":hive_protocol::short(&prompt, 16_000),"summary":live,"activity":live,"device":device,"updated":updated}), child_tx));
        };
        let (mut r, mut line, mut pending) = (BufReader::new(f), String::new(), std::collections::VecDeque::<(String, String, String)>::new());
        while r.read_line(&mut line).unwrap_or(0) > 0 {
            if line.contains("invoke_subagent") {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if v["type"] == "PLANNER_RESPONSE" { pending.clear(); for tc in v["tool_calls"].as_array().into_iter().flatten().filter(|tc| tc["name"] == "invoke_subagent") { pending.push_back(agy_arg_triple(&tc["args"])); } }
                    else { let cid = ["conversation_id", "conversationId", "subagent_conversation_id"].iter().map(|k| s(&v[k])).chain(["conversation_id", "conversationId"].iter().map(|k| s(&v["result"][k]))).find(|x| !x.is_empty() && x != conv_id).unwrap_or_default(); push_sub(cid, agy_arg_triple(if v["arguments"].is_object() { &v["arguments"] } else if v["args"].is_object() { &v["args"] } else { &v })); }
                }
            } else if line.contains("Created the following subagent:") {
                if let Some(cid) = serde_json::from_str::<Value>(&line).ok().and_then(|v| s(&v["content"]).split("Created the following subagent:").nth(1).and_then(|a| a.find('{').and_then(|si| a[si..].find('}').and_then(|ei| serde_json::from_str::<Value>(&a[si..=si + ei]).ok()))).and_then(|o| ["conversationId", "conversation_id"].iter().map(|k| s(&o[*k])).find(|x| !x.is_empty()))) { push_sub(cid, pending.pop_front().unwrap_or_default()); }
            }
            line.clear();
        }
        if let Ok(mut g) = cache.lock() { if g.len() >= 64 { g.clear(); } g.insert(canon_tx, (mtime_ns, file_len, ts, out.clone())); }
        return out;
    }
    vec![]
}

pub(super) fn agy_brain_dirs(hive: &Hive) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let add = |dirs: &mut Vec<PathBuf>, base: &std::path::Path| for sub in [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"] { dirs.push(base.join(sub)); };
    if let Ok(h) = std::env::var("HOME") { add(&mut dirs, std::path::Path::new(&h)); }
    for ent in std::fs::read_dir(&hive.state).into_iter().flatten().flatten() { if ent.file_name().to_str().is_some_and(|n| n.starts_with("agy-home-")) { add(&mut dirs, &ent.path()); } }
    canonical_unique_dirs(&dirs)
}

pub(super) fn agy_subagents_in(hive: &Hive, conv_id: &str, device: &str, working: bool) -> Vec<(Value, PathBuf)> {
    agy_subagents_in_dirs(&agy_brain_dirs(hive), conv_id, device, working)
}

pub(super) fn transcript_subagents_for(hive: &Hive, kind: &str, thread: &str, provider: &str, device: &str, working: bool) -> Vec<(Value, PathBuf)> {
    if thread.is_empty() { return Vec::new(); }
    if kind == "codex" || provider == "codex" { codex_homes(hive).into_iter().flat_map(|d| codex_subagents_in(&d, thread, device, working)).collect() }
    else if kind == "claude" { std::env::var("HOME").ok().map(|h| claude_subagents_in(std::path::Path::new(&h), thread, device, working)).unwrap_or_default() }
    else if kind == "antigravity" || kind == "agy" || provider == "antigravity" { agy_subagents_in(hive, thread, device, working) }
    else { Vec::new() }
}

pub(crate) fn live_transcript_subagent_ids(hive: &Hive, aid: i64) -> Vec<String> {
    let Some(ag) = hive.db.get("select kind, name, thread, status from agents where id=?", args!(aid)) else { return Vec::new(); };
    if !hive.is_agent_running(aid) && s(&ag["status"]) != "working" { return Vec::new(); }
    let (kind, thread) = task_session_kind_thread(&json!({"agent_kind": ag["kind"], "agent_thread": ag["thread"], "agent_name": ag["name"]}));
    if thread.is_empty() { return Vec::new(); }
    let subs = match kind.as_str() {
        "codex" => codex_homes(hive).into_iter().flat_map(|d| codex_subagents_in(&d, &thread, "", true)).collect::<Vec<_>>(),
        "claude" => std::env::var("HOME").ok().map(|h| claude_subagents_in(std::path::Path::new(&h), &thread, "", true)).unwrap_or_default(),
        "antigravity" | "agy" => agy_subagents_in(hive, &thread, "", true),
        _ => Vec::new(),
    };
    subs.into_iter().filter_map(|(sub, _)| (s(&sub["status"]) == "working").then(|| s(&sub["id"])).filter(|id| !id.is_empty() && id != &thread)).collect()
}

pub(super) fn task_session_kind_thread(t: &Value) -> (String, String) {
    let (kind, thread, aname) = (s(&t["agent_kind"]), s(&t["agent_thread"]), s(&t["agent_name"]));
    if !thread.is_empty() { return (kind, thread); }
    aname.split_once(':').filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()).map_or((kind, thread), |(nk, nt)| (nk.trim().into(), nt.trim().into()))
}

pub(super) fn is_temp_sub_id(id: &str) -> bool { id.starts_with("toolu_") || id.starts_with("call_") || id.starts_with("sub-") }
pub(super) fn norm_sub_prompt(txt: &str) -> String { txt.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect() }
pub(super) fn should_replace_prompt(cur: &str, next: &str) -> bool { let (c, n) = (cur.trim(), next.trim()); !n.is_empty() && (c.is_empty() || n.chars().count() > c.chars().count() || (c.ends_with('…') && !n.ends_with('…'))) }
