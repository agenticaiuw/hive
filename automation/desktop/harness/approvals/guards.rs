//! Mac foreground window guards and staged anti-bloat approval verification helpers.
use super::super::{hook::{deny_pretool, PRETOOL_CACHE_TTL}, hook_state, mcp::Hive, urlencode};
use hive_protocol::rules::{
    bloat_report_staged_with_resolver, check_mac_apple_foreground, check_mac_background_window_cmd,
    check_mac_background_window_cmd_local, is_valid_approval_id,
};
use serde_json::Value;
use std::path::Path;

pub(super) fn check_mac_window_pretool(is_mac_host: bool, e: &Value, base_tool: &str, cmd: Option<&str>, holds_takeover: bool) -> Option<String> {
    if holds_takeover { return None; }
    let roots = [&e["tool_input"], &e["toolCall"]["args"], &e["input"], &e["arguments"], e];
    if base_tool == "device" {
        for r in roots {
            for o in [r, &r["Arguments"], &r["arguments"]] {
                if o["action"].as_str().unwrap_or("").eq_ignore_ascii_case("call") {
                    let dt = o["tool"].as_str().unwrap_or("").trim().to_ascii_lowercase();
                    let da = &o["args"];
                    if dt == "mac_shell" {
                        let c = da["command"].as_str().or(da["cmd"].as_str()).unwrap_or("");
                        if let Some(err) = check_mac_background_window_cmd(c) { return Some(err); }
                    } else if dt == "mac_apple" {
                        if let Some(err) = check_mac_apple_foreground(da) { return Some(err); }
                    }
                }
            }
        }
        return None;
    }
    if base_tool == "mac_shell" {
        return cmd.and_then(check_mac_background_window_cmd);
    }
    if base_tool == "mac_apple" {
        for r in roots {
            for o in [r, &r["Arguments"], &r["arguments"]] {
                if o.is_object() {
                    if let Some(err) = check_mac_apple_foreground(o) { return Some(err); }
                }
            }
        }
        return None;
    }
    if is_mac_host {
        return cmd.and_then(check_mac_background_window_cmd_local);
    }
    None
}

pub(in super::super) fn gate_mac_window_pretool(state_path: &Path, hive: Hive, agy: bool, e: &Value, base_tool: &str, cmd: Option<&str>) -> Option<Value> {
    let err = check_mac_window_pretool(crate::os::KIND == "mac", e, base_tool, cmd, false)?;
    let my_aid: i64 = std::env::var("HIVE_AGENT_ID").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if my_aid > 0 {
        let locks = hook_state::cached_get(state_path, "locks", PRETOOL_CACHE_TTL, || hive("GET", "/api/locks", None));
        if locks.as_array().into_iter().flatten().any(|l| l["agent"].as_i64() == Some(my_aid) && l["lock"].as_str().is_some_and(|k| k.ends_with(" input"))) {
            return None;
        }
    }
    Some(deny_pretool(agy, err))
}

pub(in super::super) fn extract_shell_env_var(cmd: &str, name: &str) -> Option<String> {
    let (pfx, bytes, mut i, mut q, mut esc) = (format!("{name}="), cmd.as_bytes(), 0usize, 0u8, false);
    while i < bytes.len() {
        let b = bytes[i];
        if esc { esc = false; i += 1; continue; }
        if q != 0 { if b == b'\\' && q == b'"' { esc = true; } else if b == q { q = 0; } i += 1; continue; }
        if b == b'\\' { esc = true; i += 1; continue; }
        if b == b'\'' || b == b'"' { q = b; i += 1; continue; }
        if (i == 0 || bytes[i - 1].is_ascii_whitespace() || matches!(bytes[i - 1], b';' | b'&' | b'|' | b'(')) && cmd[i..].starts_with(&pfx) {
            let (mut j, mut val, mut vq) = (i + pfx.len(), String::new(), 0u8);
            while j < bytes.len() {
                let c = cmd[j..].chars().next()?;
                if vq != 0 { if c as u32 == vq as u32 { vq = 0; } else { val.push(c); } j += c.len_utf8(); continue; }
                if c == '\'' || c == '"' { vq = c as u8; j += 1; continue; }
                if c.is_whitespace() || matches!(c, ';' | '&' | '|' | ')') { break; }
                val.push(c); j += c.len_utf8();
            }
            if !val.trim().is_empty() { return Some(val.trim().to_string()); }
        }
        i += 1;
    }
    None
}

pub fn check_bloat_staged_with_hive(hive: Hive, folder: &str, approval_id: Option<&str>) -> Option<String> {
    let raw_id = approval_id.map(str::trim).filter(|s| !s.is_empty());
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    bloat_report_staged_with_resolver(folder, now_ms, || {
        let aid = raw_id?;
        if !is_valid_approval_id(aid) { return Some(Err(format!("invalid approval id `{aid}`"))); }
        match hive("GET", &format!("/api/approvals/{}", urlencode(aid)), None) {
            Ok(v) if v.is_object() => Some(Ok((aid.to_string(), v))),
            Ok(_) => Some(Err("server did not return an approval object".into())),
            Err(e) => Some(Err(format!("could not verify approval with Hive server: {e}"))),
        }
    })
}

pub fn check_bloat_staged_cli(folder: &str) -> Option<String> {
    let aid = std::env::var("HIVE_BLOAT_APPROVAL").ok();
    check_bloat_staged_with_hive(&|m, p, b| super::super::mcp::call(m, p, b, 5), folder, aid.as_deref())
}

pub(in super::super) fn check_bloat_staged_for_cmd(hive: Hive, folder: &str, cmd: &str) -> Option<String> {
    let aid = extract_shell_env_var(cmd, "HIVE_BLOAT_APPROVAL").or_else(|| std::env::var("HIVE_BLOAT_APPROVAL").ok());
    check_bloat_staged_with_hive(hive, folder, aid.as_deref())
}
