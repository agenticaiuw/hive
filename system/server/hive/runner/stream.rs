use hive_protocol::str_val as s;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, PartialEq)]
pub enum Ev {
    Session(String),
    Usage(String, Value),
    Text(String),
    Command { text: String, failed: bool },
    Log(&'static str, String),
    Error(String),
}

pub(super) fn text_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

pub(super) fn usage_obj(u: &Value) -> Option<Value> {
    let o = u.as_object()?;
    let g = |k: &str| o.get(k).and_then(Value::as_i64).unwrap_or(0);
    let (i, out) = (g("input_tokens"), g("output_tokens"));
    let c = g("cached_input_tokens")
        + g("cache_read_tokens")
        + g("cache_read_input_tokens")
        + g("cache_creation_input_tokens");
    let tot = g("total_tokens").max(i + out + g("cache_read_input_tokens") + g("cache_creation_input_tokens"));
    (tot > 0).then(|| json!({"totalTokens": tot, "inputTokens": i, "outputTokens": out, "cachedInputTokens": c}))
}

#[derive(Default)]
pub struct StreamParser {
    pub(super) session: String,
    pub(super) bash: HashMap<String, String>,
    pub(super) subagents: HashMap<String, String>,
    pub(super) started_steps: HashSet<String>,
    pub(super) started_cmds: HashMap<String, String>,
    pub(super) step_seq: u64,
}

pub(super) fn file_change_summary(it: &Value) -> String {
    let tail = |p: &str| {
        let segs: Vec<&str> = p.split(['/', '\\']).filter(|x| !x.is_empty()).collect();
        if segs.len() >= 2 { format!("{}/{}", segs[segs.len() - 2], segs[segs.len() - 1]) } else { segs.last().copied().unwrap_or(p).into() }
    };
    if let Some(arr) = it["changes"].as_array().filter(|a| !a.is_empty()) {
        let mut parts = Vec::new();
        for ch in arr.iter().take(6) {
            let p = s(&ch["path"]);
            if p.is_empty() { continue; }
            let verb = match s(&ch["kind"]).to_ascii_lowercase().as_str() {
                "add" | "create" | "created" => "Created",
                "delete" | "remove" | "deleted" => "Deleted",
                "move" | "rename" | "renamed" => "Moved",
                _ => "Updated",
            };
            parts.push(format!("{verb} {}", tail(&p)));
        }
        if !parts.is_empty() {
            let more = if arr.len() > 6 { format!(" (+{} more)", arr.len() - 6) } else { String::new() };
            return format!("{}{more}", parts.join(", "));
        }
    }
    let p = ["path", "file_path", "filePath"].iter().map(|k| s(&it[*k])).find(|v| !v.is_empty()).unwrap_or_default();
    if p.is_empty() { String::new() } else { format!("Updated {}", tail(&p)) }
}

pub(super) fn enrich_live_files_log(cwd: &Path, raw: String) -> String {
    if raw.trim_start().starts_with('{') {
        if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
            if v["added"].as_u64().unwrap_or(0) == 0 && v["removed"].as_u64().unwrap_or(0) == 0 {
                let p = hive_protocol::edit_diff::extract_edit_path(&v);
                if let Some((gd, ga, gr)) = (!p.is_empty()).then(|| crate::hive::catchup_view::git_diff_for_file(Some(cwd), &p, None)).flatten() {
                    if ga > 0 || gr > 0 { v["added"] = json!(ga); v["removed"] = json!(gr); }
                    if v["diff"].as_str().unwrap_or("").trim().is_empty() && !gd.is_empty() { v["diff"] = json!(gd); }
                    return v.to_string();
                }
            }
        }
        return raw;
    }
    let l0 = raw.trim().lines().next().unwrap_or("").trim();
    let fp = ["Edited ", "Updated ", "Created ", "Wrote ", "Modified ", "Patched "].iter().find_map(|p| l0.strip_prefix(p)).and_then(|r| r.split(',').next().unwrap_or(r).trim().split_whitespace().next()).filter(|t| t.contains('/') || t.contains('.')).unwrap_or("");
    if let Some((gd, ga, gr)) = (!fp.is_empty()).then(|| crate::hive::catchup_view::git_diff_for_file(Some(cwd), fp, None)).flatten() {
        return json!({"path": fp, "file_path": fp, "kind": if l0.starts_with("Created ") || l0.starts_with("Wrote ") { "create" } else { "edit" }, "label": l0, "added": ga, "removed": gr, "diff": gd}).to_string();
    }
    raw
}

pub(super) fn subagent_status(raw: &str) -> &'static str {
    let low = raw.trim().to_ascii_lowercase();
    if matches!(low.as_str(), "completed" | "done" | "closed" | "shutdown" | "succeeded") { "done" }
    else if matches!(low.as_str(), "failed" | "errored" | "error" | "interrupted" | "not_found") { "error" }
    else if matches!(low.as_str(), "idle" | "waiting") { "idle" }
    else { "working" }
}

impl StreamParser {
    pub(super) fn session(&mut self, id: Option<&str>, out: &mut Vec<Ev>) {
        if let Some(id) = id {
            self.session = id.into();
            out.push(Ev::Session(id.into()));
        }
    }

    pub fn parse(&mut self, m: &Value) -> Vec<Ev> {
        let mut out = vec![];
        match m["type"].as_str().unwrap_or("") {
            "thread.started" => self.session(m["thread_id"].as_str(), &mut out),
            "item.started" | "item.updated" | "item.completed" => {
                self.parse_codex_item(&m["item"], m["type"] == "item.completed", &mut out);
            }
            "response_item" => {
                if m["payload"].is_object() {
                    self.parse_codex_item(&m["payload"], true, &mut out);
                }
            }
            "turn.completed" => {
                if !self.session.is_empty() {
                    if let Some(u) = usage_obj(&m["usage"]) {
                        out.push(Ev::Usage(self.session.clone(), u));
                    }
                }
            }
            "turn.failed" => {
                // Codex sometimes wraps the provider's JSON error in a string.
                // Surface its message instead of a payload hidden by task previews.
                let raw = s(&m["error"]["message"]);
                let message = serde_json::from_str::<Value>(&raw).ok()
                    .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
                    .filter(|msg| !msg.trim().is_empty());
                out.push(Ev::Error(message.unwrap_or(raw)));
            }
            "system" if m["subtype"] == "init" => self.session(m["session_id"].as_str(), &mut out),
            "assistant" | "user" => self.parse_claude_message(m, &mut out),
            "result" => {
                let sub = m["subtype"].as_str().unwrap_or("");
                if m["is_error"] == true || sub.starts_with("error") {
                    let r = text_of(&m["result"]);
                    out.push(Ev::Error(if r.is_empty() { sub.into() } else { r }));
                }
            }
            "" => self.parse_agy_event(m, &mut out),
            _ => {}
        }
        out
    }
}
