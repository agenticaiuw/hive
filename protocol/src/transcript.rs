//! Unified JSONL transcript parser for Claude Code, Antigravity, and Codex sessions.
//! Shared across desktop hooks and session mirroring so every harness speaks one clean `{role, content}` format
//! while filtering out private reasoning and recursive hook echoes.
use serde_json::{json, Value};

/// Bound exported conversation context so long sessions stay compact and fast for the orchestrator.
pub const CONTEXT_CHARS: usize = 200_000;
pub const MESSAGE_CHARS: usize = 20_000;

pub fn extract_user_request(raw: &str) -> String {
    if let Some(start) = raw.find("<USER_REQUEST>") {
        let rest = &raw[start + "<USER_REQUEST>".len()..];
        let body = rest.split("</USER_REQUEST>").next().unwrap_or(rest);
        return body.trim().to_string();
    }
    raw.split("<ADDITIONAL_METADATA>").next().unwrap_or(raw).trim().to_string()
}

pub fn text_content(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            b["text"]
                .as_str()
                .or(b["input_text"].as_str())
                .or(b["output_text"].as_str())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses Claude Code, Antigravity, or Codex JSONL into a bounded JSON array of `{role, content}` messages.
pub fn parse_conversation(raw: &str) -> Value {
    let mut messages = Vec::new();
    for line in raw.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kind = row["type"].as_str().unwrap_or("");
        if kind == "system" && row["subtype"] == "compact_boundary" {
            messages.clear();
            continue;
        }
        if kind == "CHECKPOINT" {
            messages.clear();
            let text = row["content"].as_str().unwrap_or("").trim();
            if !text.is_empty() {
                messages.push(json!({ "role": "user", "content": text }));
            }
            continue;
        }
        if matches!(kind, "user" | "assistant") && row["message"].is_object() {
            messages.push(row["message"].clone());
            continue;
        }
        if kind == "USER_INPUT" {
            let text = extract_user_request(row["content"].as_str().unwrap_or(""));
            if !text.is_empty() {
                messages.push(json!({ "role": "user", "content": text }));
            }
            continue;
        }
        if kind == "PLANNER_RESPONSE" {
            let text = row["content"].as_str().unwrap_or("").trim();
            if !text.is_empty() {
                messages.push(json!({ "role": "assistant", "content": text }));
            }
            continue;
        }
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
        let m = if text.len() <= MESSAGE_CHARS {
            m.clone()
        } else {
            let mut end = MESSAGE_CHARS;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            json!({ "role": m["role"], "content": format!("{}… (cut)", &text[..end]) })
        };
        used += text.len().min(MESSAGE_CHARS);
        if used > CONTEXT_CHARS {
            break;
        }
        kept.push(m);
    }
    if kept.len() < messages.len() {
        kept.push(json!({
            "role": "user",
            "content": format!("({} earlier messages left out)", messages.len() - kept.len())
        }));
    }
    kept.reverse();
    json!(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_three_harness_formats() {
        let raw = [
            json!({"type":"USER_INPUT","content":"<USER_REQUEST>\nhello agy\n</USER_REQUEST>"}),
            json!({"type":"SYSTEM_MESSAGE","content":"echo"}),
            json!({"type":"PLANNER_RESPONSE","content":"hi from agy"}),
            json!({"type":"response_item","payload":{"type":"reasoning","text":"hidden"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello codex"}]}}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let parsed = parse_conversation(&raw);
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["content"], "hello agy");
        assert_eq!(arr[1]["content"], "hi from agy");
        assert_eq!(arr[2]["content"], "hello codex");
    }
}
