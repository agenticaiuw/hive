//! `hive hook`: deterministic lifecycle hook (SessionStart, UserPromptSubmit/PreInvocation, PostToolUse, PreCompact)
//! for Claude Code, Codex, and Antigravity. Shares Hive's scoped rules, Tier 1–2 memory pointer, tasks, and inbox,
//! deduplicates repeated prompt-turn invocations, and attaches recent conversation context from the active harness
//! transcript so the orchestrator understands references like "it", "these", or quoted messages.
use crate::mcp::{call, rules, Hive};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

pub fn run() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).ok();
    let e: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let hive = |method: &str, path: &str, body: Option<&Value>| call(method, path, body, if path.ends_with("wait=1") { 180 } else { 15 });
    let seen = hive_protocol::conf_path("hook-seen");
    if let Some(reply) = handle_with_seen(&e, &hive, Some(&seen)) {
        println!("{reply}");
    }
}

fn urlencode(v: &str) -> String {
    v.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn session_id(e: &Value) -> &str {
    e["session_id"].as_str()
        .or(e["sessionId"].as_str())
        .or(e["conversation_id"].as_str())
        .or(e["conversationId"].as_str())
        .unwrap_or("")
}

fn harness(e: &Value, transcript_path: &str) -> &'static str {
    let ev = e["hook_event_name"].as_str().or(e["event"].as_str()).unwrap_or("");
    let tp = transcript_path.to_ascii_lowercase();
    if tp.contains("antigravity") || ev == "PreInvocation" || e["conversation_id"].is_string() || e["conversationId"].is_string() {
        "antigravity"
    } else if tp.contains(".codex") || e["codex_session_id"].is_string() {
        "codex"
    } else {
        "claude"
    }
}

/// Checks whether `(session, prompt)` was already sent to `/api/requests` recently (e.g. Antigravity's PreInvocation
/// firing on every tool turn of the same user message). Returns true if already sent.
fn already_seen(path: &Path, key: &str) -> bool {
    let mut list: Vec<String> = std::fs::read(path).ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if list.iter().any(|k| k == key) {
        return true;
    }
    list.push(key.to_string());
    if list.len() > 64 {
        let drop = list.len() - 64;
        list.drain(0..drop);
    }
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).ok(); }
    if let Ok(bytes) = serde_json::to_vec(&list) {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, bytes).is_ok() { std::fs::rename(&tmp, path).ok(); }
    }
    false
}

pub fn handle(e: &Value, hive: Hive) -> Option<Value> {
    handle_with_seen(e, hive, None)
}

fn handle_with_seen(e: &Value, hive: Hive, seen_file: Option<&Path>) -> Option<Value> {
    let session = session_id(e);
    let event = e["hook_event_name"].as_str().or(e["event"].as_str()).unwrap_or("");
    let folder = e["cwd"].as_str().or(e["workspace"].as_str()).unwrap_or("");
    let mut out = String::new();

    if event == "SessionStart" {
        if let Ok(r) = hive("GET", &format!("/api/rules?folder={}&node={}", urlencode(folder), crate::os::KIND), None) {
            let rs = rules(&r);
            if !rs.is_empty() { out += &format!("The owner's Hive rules here (follow every one):\n{rs}\n"); }
        }
        if let Ok(m) = hive("GET", "/api/memory?tier=profile", None) {
            let keys: Vec<&str> = m["profile"].as_array().into_iter().flatten()
                .filter_map(|row| row["key"].as_str()).take(25).collect();
            if !keys.is_empty() {
                out += &format!("Hive Tier 1 profile keys available via `memory` MCP tool: {}.\n", keys.join(", "));
            }
        }
    } else if event == "PreCompact" {
        out += "Before compaction: save any newly confirmed owner preferences as a rule (`add_rule`) and confirmed personal facts/contacts/site playbooks via `memory` (never secrets). Keep raw transcripts local to this session.\n";
    } else {
        // External harnesses also deliver their own events (a background job finished, another session wrote) as prompts:
        // those aren't the owner's words, so they don't go to the orchestrator.
        let prompt = e["prompt"].as_str().unwrap_or("").trim();
        let from_owner = !prompt.is_empty()
            && !["<task-notification>", "<side-sessions-event>", "<ci-monitor-event>", "<cross-session-message", "<SYSTEM_MESSAGE>"]
                .iter().any(|t| prompt.starts_with(t));
        let is_prompt_event = matches!(event, "UserPromptSubmit" | "PreInvocation");
        if is_prompt_event && from_owner {
            let dedup_key = format!("{session}:{:016x}", fnv1a(prompt));
            let dup = seen_file.is_some_and(|p| already_seen(p, &dedup_key));
            if !dup {
                let body = request(e);
                if let Ok(r) = hive("POST", "/api/requests?wait=1", Some(&body)) {
                    out += &format!("Hive (the owner's orchestrator) saved this prompt as request #{id}. It says: {}\n\
                        You write this prompt's tasks and rules, not Hive, with Hive's MCP tools. New work: add_task with request {id}, a short \
                        title and the owner's exact words; none when it continues one of your tasks. A standing instruction (always, never, \
                        from now on, a preference): add_rule with scope \"folder:{folder}\", or \"\" only when they clearly mean everything \
                        they do. Use `memory` for shared profile/contacts/playbooks.\n", r["reply"].as_str().unwrap_or(""), id = r["id"]);
                    let rules = rules(&r["rules"]);
                    if !rules.is_empty() { out += &format!("The owner's rules here (follow every one):\n{rules}\n"); }
                }
            }
        }
        if !session.is_empty() {
            if let Ok(r) = hive("GET", &format!("/api/inbox?session={}", urlencode(session)), None) {
                for m in r["messages"].as_array().into_iter().flatten() { out += &format!("Message: {}\n", m["text"].as_str().unwrap_or("")); }
                if is_prompt_event {
                    let tasks: Vec<String> = r["tasks"].as_array().into_iter().flatten()
                        .map(|t| format!("- #{} [{}] {}", t["id"], t["status"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""))).collect();
                    if !tasks.is_empty() {
                        out += &format!("Your tasks in Hive:\n{}\nWhen one ends, call end_task: done with the outcome, or not done with exactly \
                            why you stopped and exactly what the owner must do.\n", tasks.join("\n"));
                    }
                }
            }
        }
    }
    if out.is_empty() { None }
    else { Some(json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": out.trim_end() } })) }
}

/// Resolves the active session transcript across Claude Code, Antigravity, and Codex when `transcript_path` is absent.
fn resolve_transcript_path(event: &Value, session: &str) -> Option<PathBuf> {
    if let Some(p) = event["transcript_path"].as_str().or(event["transcriptPath"].as_str()).filter(|s| !s.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.exists() { return Some(pb); }
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)?;
    if !session.is_empty() {
        // Antigravity: ~/.gemini/antigravity/brain/<conversation_id>/.system_generated/logs/transcript.jsonl
        let agy = home.join(".gemini/antigravity/brain").join(session).join(".system_generated/logs/transcript.jsonl");
        if agy.exists() { return Some(agy); }
        // Codex: $CODEX_HOME/sessions/**/rollout-...-<session_id>.jsonl
        let codex_root = std::env::var("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|_| home.join(".codex")).join("sessions");
        if let Some(found) = find_jsonl_matching(&codex_root, session, 4) { return Some(found); }
        // Claude Code: ~/.claude/projects/**/<session_id>.jsonl
        let claude_root = home.join(".claude/projects");
        if let Some(found) = find_jsonl_matching(&claude_root, session, 3) { return Some(found); }
    }
    None
}

fn find_jsonl_matching(dir: &Path, needle: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 || needle.is_empty() { return None; }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if entry.file_name() == "subagents" { continue; }
            if let Some(found) = find_jsonl_matching(&path, needle, depth - 1) { return Some(found); }
        } else if path.extension().is_some_and(|e| e == "jsonl")
            && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(needle))
        {
            return Some(path);
        }
    }
    None
}

/// The transcript belongs to this hook's session, not whichever project Hive last handled.
fn request(event: &Value) -> Value {
    let session = session_id(event);
    let folder = event["cwd"].as_str().or(event["workspace"].as_str()).unwrap_or("");
    let resolved = resolve_transcript_path(event, session);
    let path_str = resolved.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = harness(event, &path_str);
    let mut context = json!({ "folder": folder, "session": session, "harness": kind });
    match resolved.and_then(|p| std::fs::read_to_string(p).ok()) {
        Some(raw) => {
            let conv = conversation(&raw);
            if conv.as_array().is_some_and(|a| !a.is_empty()) {
                context["conversation"] = conv;
            } else {
                context["conversation_unavailable"] = json!(true);
            }
        }
        None => { context["conversation_unavailable"] = json!(true); }
    }
    json!({ "text": event["prompt"], "node": crate::os::KIND,
        "agent": format!("{kind}:{session}"), "context": context })
}

/// What of the session goes with a prompt: its newest messages, up to CONTEXT_CHARS in all, each cut to MESSAGE_CHARS (a
/// big tool result), so a long session never outgrows what the orchestrator can read (about a million characters).
const CONTEXT_CHARS: usize = 200_000;
const MESSAGE_CHARS: usize = 20_000;

fn extract_user_request(raw: &str) -> String {
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let rest = &raw[start + "<USER_REQUEST>".len()..];
        let body = rest.split("</USER_REQUEST>").next().unwrap_or(rest);
        return body.trim().to_string();
    }
    raw.split("<ADDITIONAL_METADATA>").next().unwrap_or(raw).trim().to_string()
}

fn text_content(v: &Value) -> String {
    if let Some(s) = v.as_str() { return s.to_string(); }
    v.as_array().into_iter().flatten()
        .filter_map(|b| b["text"].as_str().or(b["input_text"].as_str()).or(b["output_text"].as_str()))
        .collect::<Vec<_>>().join("\n")
}

/// Parses Claude Code, Antigravity, and Codex JSONL transcripts into a bounded list of recent `{role, content}` messages.
fn conversation(raw: &str) -> Value {
    let mut messages = Vec::new();
    for line in raw.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else { continue };
        let kind = row["type"].as_str().unwrap_or("");
        // Claude Code compaction boundary
        if kind == "system" && row["subtype"] == "compact_boundary" { messages.clear(); continue; }
        // Antigravity compaction checkpoint
        if kind == "CHECKPOINT" {
            messages.clear();
            let text = row["content"].as_str().unwrap_or("").trim();
            if !text.is_empty() { messages.push(json!({ "role": "user", "content": text })); }
            continue;
        }
        // Claude Code user/assistant rows
        if matches!(kind, "user" | "assistant") && row["message"].is_object() {
            messages.push(row["message"].clone());
            continue;
        }
        // Antigravity user/assistant rows (skip SYSTEM_MESSAGE hook echoes and private thinking)
        if kind == "USER_INPUT" {
            let text = extract_user_request(row["content"].as_str().unwrap_or(""));
            if !text.is_empty() { messages.push(json!({ "role": "user", "content": text })); }
            continue;
        }
        if kind == "PLANNER_RESPONSE" {
            let text = row["content"].as_str().unwrap_or("").trim();
            if !text.is_empty() { messages.push(json!({ "role": "assistant", "content": text })); }
            continue;
        }
        // Codex JSONL response_item messages (skip private reasoning)
        if kind == "response_item" && row["payload"]["type"] == "message" {
            if let Some(role @ ("user" | "assistant")) = row["payload"]["role"].as_str() {
                let text = text_content(&row["payload"]["content"]);
                if !text.trim().is_empty() {
                    messages.push(json!({ "role": role, "content": text.trim() }));
                }
            }
        }
    }
    let (mut kept, mut used) = (Vec::new(), 0);
    for m in messages.iter().rev() {
        let text = m.to_string();
        let m = if text.len() <= MESSAGE_CHARS { m.clone() } else {
            let mut end = MESSAGE_CHARS;
            while !text.is_char_boundary(end) { end -= 1; }
            json!({ "role": m["role"], "content": format!("{}… (cut)", &text[..end]) })
        };
        used += text.len().min(MESSAGE_CHARS);
        if used > CONTEXT_CHARS { break; }
        kept.push(m);
    }
    if kept.len() < messages.len() { kept.push(json!({ "role": "user", "content": format!("({} earlier messages left out)", messages.len() - kept.len()) })); }
    kept.reverse();
    json!(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn source_conversation_keeps_references_tools_and_compaction() {
        let raw = [
            json!({"type":"user","message":{"role":"user","content":"old"}}),
            json!({"type":"system","subtype":"compact_boundary"}),
            json!({"type":"user","message":{"role":"user","content":"Summary: cancel Workspace for the club"}}),
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Cancellation needs approval"}]}}),
            json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"plan details"}]}}),
        ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let messages = conversation(&(raw + "\ninvalid partial line"));
        assert_eq!(messages.as_array().unwrap().len(), 3);
        assert!(messages.to_string().contains("cancel Workspace"));
        assert!(messages.to_string().contains("plan details"));
        assert!(!messages.to_string().contains("old"));
        let r = request(&json!({"session_id":"source","cwd":"/club","prompt":"help me cancel it"}));
        assert_eq!(r["agent"], "claude:source");
        assert_eq!(r["text"], "help me cancel it");
        assert_eq!(r["context"]["conversation_unavailable"], true);
    }

    #[test]
    fn parses_antigravity_and_codex_transcripts_and_deduplicates_turns() {
        let agy_raw = [
            json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nold prompt\n</USER_REQUEST>"}),
            json!({"type":"CHECKPOINT","content":"Compacted summary: building AXUIElement"}),
            json!({"type":"SYSTEM_MESSAGE","content":"Hive saved this prompt as request #99"}),
            json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nyes build these\n</USER_REQUEST>\n<ADDITIONAL_METADATA>time</ADDITIONAL_METADATA>"}),
            json!({"type":"PLANNER_RESPONSE","thinking":"private","tool_calls":[{"name":"read_file"}]}),
            json!({"type":"PLANNER_RESPONSE","content":"Built AXUIElement support."}),
        ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let agy = conversation(&agy_raw);
        let arr = agy.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert!(arr[0]["content"].as_str().unwrap().contains("Compacted summary"));
        assert_eq!(arr[1]["content"], "yes build these");
        assert_eq!(arr[2]["content"], "Built AXUIElement support.");
        assert!(!agy.to_string().contains("request #99"));

        let codex_raw = [
            json!({"type":"response_item","payload":{"type":"reasoning","text":"secret thought"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix hook"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"On it."}]}}),
        ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let codex = conversation(&codex_raw);
        assert_eq!(codex.as_array().unwrap().len(), 2);
        assert!(!codex.to_string().contains("secret thought"));

        let seen = std::env::temp_dir().join(format!("hive-hook-dedup-{}.json", std::process::id()));
        std::fs::remove_file(&seen).ok();
        let posts = AtomicUsize::new(0);
        let hive = |method: &str, path: &str, _b: Option<&Value>| -> Result<Value, String> {
            if method == "POST" && path.starts_with("/api/requests") {
                posts.fetch_add(1, Ordering::SeqCst);
                return Ok(json!({"id": 77, "reply": "Got it", "rules": []}));
            }
            Ok(json!({"messages": [], "tasks": []}))
        };
        let ev = json!({"hook_event_name":"PreInvocation","conversation_id":"c-1","cwd":"/repo","prompt":"yes fix it"});
        let first = handle_with_seen(&ev, &hive, Some(&seen));
        let second = handle_with_seen(&ev, &hive, Some(&seen));
        assert!(first.is_some());
        assert!(second.is_none());
        assert_eq!(posts.load(Ordering::SeqCst), 1);
        std::fs::remove_file(&seen).ok();
    }

    #[test]
    fn a_long_session_sends_only_its_newest_messages() {
        let row = |i: usize, n: usize| json!({"type":"user","message":{"role":"user","content":format!("{i} {}", "é".repeat(n))}}).to_string();
        let raw: Vec<String> = (0..100).map(|i| row(i, 4_000)).chain([row(100, 60_000)]).collect();
        let m = conversation(&raw.join("\n"));
        let text = m.to_string();
        assert!(text.len() < CONTEXT_CHARS + 2_000, "{}", text.len());
        let m = m.as_array().unwrap();
        assert!(m[0]["content"].as_str().unwrap().ends_with("earlier messages left out)"));
        assert!(m.last().unwrap()["content"].as_str().unwrap().ends_with("… (cut)"));
        assert!(m[m.len() - 2]["content"].as_str().unwrap().starts_with("99 "));
    }

    #[test]
    fn session_start_and_pre_compact_inject_rules_and_memory_guidance() {
        let hive = |_m: &str, path: &str, _b: Option<&Value>| -> Result<Value, String> {
            Ok(match path {
                p if p.starts_with("/api/rules?") => json!([{ "id": 7, "text": "Keep diffs lean", "code": null }]),
                "/api/memory?tier=profile" => json!({ "profile": [{ "key": "school", "value": "UW" }] }),
                _ => json!({}),
            })
        };
        let start = handle(&json!({"hook_event_name":"SessionStart","cwd":"/repo/hive","session_id":"s1"}), &hive).unwrap();
        let ctx = start["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(ctx.contains("R7 Keep diffs lean") && ctx.contains("school"), "{ctx}");

        let compact = handle(&json!({"hook_event_name":"PreCompact","session_id":"s1"}), &hive).unwrap();
        let cctx = compact["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(cctx.contains("Before compaction") && cctx.contains("memory"), "{cctx}");
    }
}
