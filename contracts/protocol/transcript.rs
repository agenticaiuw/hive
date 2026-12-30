use crate::config::str_val;
use crate::edit_diff;
use crate::fs_util::short;
use serde_json::{json, Value};
use std::io::Read;

/// Compacts oversized `tool-item` JSON blobs in task log rows so full session histories transfer fast over HTTP/Edge.
pub fn compact_log_row(row: &mut Value) {
    if row["who"].as_str() != Some("tool-item") { return; }
    let Some(raw) = row["text"].as_str() else { return };
    if raw.len() <= 2_400 { return; }
    let Ok(mut v) = serde_json::from_str::<Value>(raw) else { return };
    let tool = v["tool"].as_str().unwrap_or("").to_ascii_lowercase();
    if edit_diff::is_edit_tool(&tool) && v["added"].as_u64().unwrap_or(0) == 0 && v["removed"].as_u64().unwrap_or(0) == 0 {
        let p = edit_diff::extract_edit_path(&v);
        let is_create = tool.starts_with("write") || tool.ends_with("_put_file") || tool == "create_file";
        let (diff, add, rem) = edit_diff::extract_edit_diff_and_counts(&p, &v, is_create, v["output"].as_str().unwrap_or(""));
        if add > 0 || rem > 0 { v["added"] = json!(add); v["removed"] = json!(rem); }
        if !diff.is_empty() && v["diff"].as_str().unwrap_or("").trim().is_empty() { v["diff"] = json!(diff); }
        if !p.is_empty() && v["path"].as_str().unwrap_or("").trim().is_empty() { v["path"] = json!(p); }
    }
    let preserve_full = edit_diff::is_edit_tool(&tool) || matches!(tool.as_str(), "read_file" | "view_file" | "run_command" | "mac_shell" | "windows_shell" | "bash" | "grep_search" | "find_by_name" | "list_dir");
    let (arg_cap, out_cap) = if preserve_full { (4_000usize, 12_000usize) } else { (600usize, 1_200usize) };
    if let Some(args) = v.get_mut("arguments").and_then(Value::as_object_mut) {
        for (k, val) in args.iter_mut() {
            let cap = if k == "html" || k == "outcome_html" { 600 } else { arg_cap };
            if let Some(s) = val.as_str() {
                if s.len() > cap { *val = json!(short(s, cap)); }
            } else {
                let txt = val.to_string();
                if txt.len() > cap { *val = json!(short(&txt, cap)); }
            }
        }
    }
    if let Some(out) = v.get("output").and_then(Value::as_str).map(String::from) {
        if out.len() > out_cap { v["output"] = json!(short(&out, out_cap)); }
    }
    row["text"] = json!(v.to_string());
}

fn unquote_str(v: &Value) -> String { let r = str_val(v); serde_json::from_str::<String>(&r).unwrap_or(r) }

fn compact_tool_json(name: &str, args: &Value) -> String {
    if edit_diff::is_edit_tool(name) {
        return edit_diff::compact_edit_tool_json(name, args);
    }
    let small: serde_json::Map<String, Value> = args.as_object().into_iter().flatten().take(6)
        .map(|(k, v)| (k.clone(), json!(short(unquote_str(v).trim(), if matches!(k.as_str(), "Message"|"message"|"Prompt"|"prompt") { 400 } else { 160 })))).collect();
    json!({"tool": name, "arguments": small}).to_string()
}

pub fn find_local_transcript(home: &std::path::Path, agent_name: &str) -> Option<(&'static str, std::path::PathBuf)> {
    let (kind, sid) = agent_name.split_once(':')?;
    let sid = sid.trim();
    if sid.is_empty() || sid.contains('/') || sid.contains('\\') || sid.contains("..") { return None; }
    match kind {
        "antigravity" | "agy" => [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"].into_iter()
            .flat_map(|root| ["transcript_full.jsonl", "transcript.jsonl"].into_iter().map(move |f| home.join(root).join(sid).join(".system_generated/logs").join(f)))
            .find(|p| p.is_file()).map(|p| ("antigravity", p)),
        "claude" => {
            let projs: Vec<_> = std::fs::read_dir(home.join(".claude/projects")).into_iter().flatten().flatten().map(|d| d.path()).collect();
            projs.iter().map(|d| d.join(format!("{sid}.jsonl"))).find(|p| p.is_file())
                .or_else(|| projs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).map(|s| s.path().join("subagents").join(format!("{sid}.jsonl"))).find(|p| p.is_file()))
                .map(|p| ("claude", p))
        }
        "codex" => {
            let (suf, mut st) = (format!("-{sid}.jsonl"), vec![home.join(".codex/sessions")]);
            while let Some(d) = st.pop() {
                for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
                    if p.is_dir() { st.push(p); } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&suf)) { return Some(("codex", p)); }
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_transcript_line(kind: &str, line: &str, seen_user: &mut bool, out: &mut Vec<(String, String)>) {
    let push = |out: &mut Vec<(String, String)>, who: &str, t: &str, cap: usize| { let s = t.trim(); if !s.is_empty() { out.push((who.into(), short(s, cap))); } };
    match kind {
        "antigravity" if line.contains("\"USER_INPUT\"") || line.contains("\"PLANNER_RESPONSE\"") || line.contains("\"SYSTEM_MESSAGE\"") || line.contains("\"ERROR_MESSAGE\"") => {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            match v["type"].as_str().unwrap_or("") {
                "USER_INPUT" => { *seen_user = true; let raw = v["content"].as_str().unwrap_or(""); push(out, "owner", raw.split("<USER_REQUEST>").nth(1).map(|s| s.split("</USER_REQUEST>").next().unwrap_or(s)).unwrap_or_else(|| if raw.trim_start().starts_with("<CONTEXT_SUMMARY>") { "" } else { raw }), 16_000); }
                "SYSTEM_MESSAGE" if !*seen_user => {
                    let raw = v["content"].as_str().unwrap_or("");
                    if raw.contains("[Message]") && raw.contains("sender=") && raw.contains(" content=") && !raw.split("sender=").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("/").contains('/') {
                        push(out, "owner", raw.split(" content=").nth(1).map(|r| r.split("</SYSTEM_MESSAGE>").next().unwrap_or(r)).unwrap_or(""), 16_000);
                    }
                }
                "PLANNER_RESPONSE" => {
                    push(out, "worker", v["content"].as_str().unwrap_or(""), 16_000);
                    for tc in v["tool_calls"].as_array().into_iter().flatten() {
                        if let Some(n) = tc["name"].as_str().filter(|s| !s.is_empty()) {
                            out.push(("tool".into(), compact_tool_json(n, &tc["args"])));
                            if !*seen_user && n == "send_message" { push(out, "worker", &["Message","message"].iter().map(|k| unquote_str(&tc["args"][*k])).find(|s| !s.trim().is_empty()).unwrap_or_default(), 16_000); }
                        }
                    }
                }
                "ERROR_MESSAGE" => push(out, "worker", v["content"].as_str().unwrap_or(""), 4_000),
                _ => {}
            }
        }
        "claude" if line.contains("\"user\"") || line.contains("\"assistant\"") => {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            if v["isMeta"].as_bool() == Some(true) { return; }
            let c = &v["message"]["content"];
            if v["type"] == "user" {
                let t = c.as_str().map(String::from).unwrap_or_else(|| c.as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"));
                push(out, "owner", &t, 12_000);
            } else if v["type"] == "assistant" {
                for b in c.as_array().into_iter().flatten() {
                    if b["type"] == "text" { push(out, "worker", b["text"].as_str().unwrap_or(""), 16_000); }
                    else if b["type"] == "tool_use" { if let Some(n) = b["name"].as_str() { out.push(("tool".into(), compact_tool_json(n, &b["input"]))); } }
                }
            }
        }
        "codex" if line.contains("\"message\"") || line.contains("\"function_call\"") || line.contains("\"custom_tool_call\"") => {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            let p = &v["payload"];
            if v["type"] == "response_item" && p["type"] == "message" {
                let t = p["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
                let role = p["role"].as_str().unwrap_or("");
                if role == "user" && !t.trim_start().starts_with("# AGENTS.md") && !t.trim_start().starts_with("<environment_context>") { push(out, "owner", &t, 12_000); }
                else if role == "assistant" { push(out, "worker", &t, 16_000); }
            } else if v["type"] == "response_item" && matches!(p["type"].as_str(), Some("function_call" | "custom_tool_call")) {
                if let Some(n) = p["name"].as_str() {
                    let raw = p["arguments"].as_str().or_else(|| p["input"].as_str()).unwrap_or("");
                    let a: Value = serde_json::from_str(raw).unwrap_or_else(|_| if raw.is_empty() { json!({}) } else if edit_diff::is_edit_tool(n) { json!({"input": raw}) } else { json!({"input": short(raw.trim(), 200)}) });
                    out.push(("tool".into(), compact_tool_json(n, &a)));
                }
            }
        }
        _ => {}
    }
}

/// Reads an entire local transcript JSONL file (`codex`, `claude`, or `antigravity`) into Hive log rows.
pub fn parse_transcript_file(kind: &str, path: &std::path::Path, task_id: i64, after: i64) -> Vec<Value> {
    use std::io::{BufRead, BufReader};
    let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
    let (mut r, mut line, mut parsed, mut rows, mut next_id, mut seen_user) = (BufReader::new(f), String::new(), Vec::new(), Vec::new(), 0i64, false);
    while r.read_line(&mut line).unwrap_or(0) > 0 {
        parsed.clear();
        parse_transcript_line(kind, &line, &mut seen_user, &mut parsed);
        for (who, text) in parsed.drain(..) { next_id += 1; if next_id > after { rows.push(json!({"id": next_id, "task_id": task_id, "who": who, "text": text})); } }
        line.clear();
    }
    rows
}

/// Incrementally reads new transcript rows from `byte_offset` with IDs starting at `start_id + 1`.
pub fn read_local_transcript_delta(home: &std::path::Path, agent_name: &str, task_id: i64, start_id: i64, byte_offset: u64) -> Option<(u64, Vec<Value>)> {
    use std::io::{BufRead, BufReader, Seek, SeekFrom};
    let (kind, path) = find_local_transcript(home, agent_name)?;
    let len = std::fs::metadata(&path).ok()?.len();
    let (mut off, mut next_id) = if len < byte_offset { (0, 0) } else { (byte_offset, start_id) };
    let tail_cap = off == 0 && len > 524_288;
    if tail_cap { off = len - 524_288; }
    let mut rows = Vec::new();
    if len > off {
        let mut f = std::fs::File::open(&path).ok()?;
        let mut seen_user = false;
        if off > 0 && kind == "antigravity" { let mut head = Vec::new(); let _ = (&f).take(16_384).read_to_end(&mut head); seen_user = String::from_utf8_lossy(&head).contains("\"USER_INPUT\""); }
        let _ = f.seek(SeekFrom::Start(off));
        let (mut r, mut line, mut parsed) = (BufReader::new(f), String::new(), Vec::new());
        if tail_cap { off += r.read_line(&mut line).unwrap_or(0) as u64; line.clear(); }
        while r.read_line(&mut line).unwrap_or(0) > 0 && line.ends_with('\n') {
            off += line.len() as u64;
            parsed.clear();
            parse_transcript_line(kind, &line, &mut seen_user, &mut parsed);
            for (who, text) in parsed.drain(..) { next_id += 1; rows.push(json!({"id": next_id, "task_id": task_id, "who": who, "text": text})); }
            line.clear();
        }
    }
    if tail_cap && rows.len() > 120 { rows.drain(..rows.len() - 120); }
    Some((off, rows))
}

pub fn local_session_transcript(home: &std::path::Path, agent_name: &str, task_id: i64, after: i64) -> Option<Vec<Value>> {
    use std::{collections::HashMap, sync::{Mutex, OnceLock}};
    type TranscriptCache = Mutex<HashMap<std::path::PathBuf, (u64, Vec<Value>)>>;
    static CACHE: OnceLock<TranscriptCache> = OnceLock::new();
    let (_, path) = find_local_transcript(home, agent_name)?;
    let len = std::fs::metadata(&path).ok()?.len();
    let mut g = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    let (prev, rows) = g.entry(path.clone()).or_insert_with(|| (0, Vec::new()));
    if len < *prev { *prev = 0; rows.clear(); }
    if len > *prev {
        let (new_off, mut delta) = read_local_transcript_delta(home, agent_name, task_id, rows.len() as i64, *prev)?;
        *prev = new_off;
        rows.append(&mut delta);
    }
    let (has_rows, slice) = (!rows.is_empty(), rows.iter().filter(|r| r["id"].as_i64().unwrap_or(0) > after).cloned().collect::<Vec<_>>());
    if g.len() > 16 { if let Some(k) = g.keys().find(|k| *k != &path).cloned() { g.remove(&k); } }
    has_rows.then_some(slice)
}
