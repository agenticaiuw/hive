//! Antigravity transcript inspection and subagent output/ID extraction helpers.
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) fn agy_home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

pub(crate) fn parse_agy_transcript_model(tail: &str) -> Option<(String, String)> {
    for line in tail.lines().rev().filter(|l| l.contains("PLANNER_RESPONSE")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"].as_str() != Some("PLANNER_RESPONSE") { continue; }
        let Some(raw) = v["model"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let low = raw.to_ascii_lowercase();
        for eff in ["xhigh", "high", "medium", "low", "max", "minimal", "none"] {
            if let Some(n) = low.strip_suffix(&format!("-{eff}")).map(str::len).filter(|&n| n > 0) {
                return Some((raw[..n].into(), eff.into()));
            }
        }
        return Some((raw.into(), String::new()));
    }
    None
}

fn agy_transcript_path(home: &Path, session: &str) -> Option<PathBuf> {
    let sid = session.trim();
    if sid.is_empty() || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) { return None; }
    [".gemini/antigravity/brain", ".gemini/antigravity-cli/brain"]
        .into_iter()
        .map(|d| home.join(d).join(sid).join(".system_generated/logs/transcript.jsonl"))
        .find(|p| p.is_file())
}

fn read_agy_transcript_slice(home: &Path, session: &str, from_end: bool, cap: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(agy_transcript_path(home, session)?).ok()?;
    let start = if from_end { f.metadata().ok()?.len().saturating_sub(cap) } else { 0 };
    if start > 0 { f.seek(SeekFrom::Start(start)).ok()?; }
    let mut buf = Vec::new();
    f.take(cap).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) fn detect_agy_subagent_origin(session: &str) -> Option<(String, String)> {
    let head = read_agy_transcript_slice(&agy_home()?, session, false, 8_192)?;
    head.lines().filter(|l| l.contains("sender=") && l.contains(" content=")).find_map(|line| {
        let c = serde_json::from_str::<Value>(line).ok()?["content"].as_str()?.to_string();
        let sender = c.split("sender=").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("").trim();
        let body = c.split(" content=").nth(1).map(|r| r.split("</SYSTEM_MESSAGE>").next().unwrap_or(r).trim()).unwrap_or("");
        (!sender.is_empty() || !body.is_empty()).then(|| (sender.into(), hive_protocol::short(body, 4000)))
    })
}

pub(crate) fn parse_latest_agy_reply(tail: &str) -> Option<(i64, String)> {
    tail.lines().rev().filter(|l| l.contains("PLANNER_RESPONSE")).find_map(|line| {
        let v = serde_json::from_str::<Value>(line).ok()?;
        (v["type"].as_str() == Some("PLANNER_RESPONSE"))
            .then(|| v["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|t| (v["step_index"].as_i64().unwrap_or(0), t.into())))
            .flatten()
    })
}

pub(crate) fn detect_agy_model_effort_in(home: &Path, session: &str) -> Option<(String, String)> {
    read_agy_transcript_slice(home, session, true, 65_536).and_then(|t| parse_agy_transcript_model(&t))
}

pub(crate) fn detect_agy_model_effort(session: &str) -> Option<(String, String)> {
    detect_agy_model_effort_in(&agy_home()?, session)
}

pub(crate) fn detect_agy_latest_reply(session: &str) -> Option<(i64, String)> {
    read_agy_transcript_slice(&agy_home()?, session, true, 65_536).and_then(|t| parse_latest_agy_reply(&t))
}

pub(crate) fn extract_subagent_cid(v: &Value, parent: &str) -> String {
    const KEYS: &[&str] = &["conversationId", "conversation_id", "subagent_conversation_id", "agentId", "agent_id", "thread_id", "threadId"];
    if let Some(id) = KEYS.iter().filter_map(|k| v[*k].as_str().map(str::trim)).find(|s| !s.is_empty() && *s != parent) { return id.into(); }
    let from_txt = |t: &str| {
        let s = t.find('{')?;
        let parse = |sl: &str| serde_json::from_str::<Value>(sl).ok().and_then(|o| KEYS.iter().filter_map(|k| o[*k].as_str().map(str::trim)).find(|x| !x.is_empty() && *x != parent).map(String::from));
        t[s..].find('}').and_then(|e| parse(&t[s..=s + e])).or_else(|| t[s..].rfind('}').and_then(|e| parse(&t[s..=s + e])))
    };
    if let Some(id) = v.as_str().and_then(from_txt) { return id; }
    for k in ["text", "content", "output", "response", "message"] {
        if let Some(id) = v[k].as_str().and_then(from_txt) { return id; }
        if let Some(id) = v[k].as_array().and_then(|a| a.iter().map(|i| extract_subagent_cid(i, parent)).find(|s| !s.is_empty())) { return id; }
    }
    String::new()
}

pub(crate) fn extract_subagent_summary(v: &Value) -> String {
    let clean = |raw: &str| {
        let t = raw.trim();
        (!t.is_empty() && !t.starts_with('{') && !t.contains("Created the following subagent:")).then(|| hive_protocol::short(t, 2000))
    };
    if let Some(s) = v.as_str().and_then(clean) { return s; }
    for k in ["summary", "message", "text", "output", "response", "content"] {
        if let Some(s) = v[k].as_str().and_then(clean).or_else(|| v[k].as_array().and_then(|a| a.iter().find_map(|i| i["text"].as_str().and_then(clean)))) {
            return s;
        }
    }
    String::new()
}
