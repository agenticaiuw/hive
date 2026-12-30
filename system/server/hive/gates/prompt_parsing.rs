//! Completion gate checks, owner follow-up prompt parsing, session-state summary, and background task detection.
use super::super::{Hive, TurnEvidence};
use crate::ops;
use hive_protocol::{short, str_val as s};
use serde_json::Value;

pub(in crate::hive) fn gate_completion(end: &Value, ev: &TurnEvidence) -> Option<(&'static str, String)> {
    if end["done"] != true {
        return gate_untracked_pause(end, ev, false);
    }
    if s(&end["outcome"]).trim().is_empty() {
        return Some((
            "done:true empty outcome",
            "You ended with done=true and an empty outcome. Verify the deliverable and state the exact verified outcome.".into(),
        ));
    }
    if let Some(err) = &ev.last_failed {
        return Some((
            "done:true unrecovered failure",
            format!("Last action failed ({err}) with no verifying step afterward. Verify recovery, then end again."),
        ));
    }
    if ev.edited {
        return Some((
            "done:true unverified edit",
            "Files were edited without a verifying command/check afterward. Verify it, then end again.".into(),
        ));
    }
    if let Some(prompt) = &ev.needs_add_task {
        return Some((
            "done:true untracked prompt",
            format!("You ended with done=true without recording the owner's latest request via `add_tasks` (\"{prompt}\"). Record it with `add_tasks`, verify/close it via `end_tasks`, then end again."),
        ));
    }
    None
}

pub(super) fn strip_owner_rule_header(text: &str) -> &str {
    let mut body = text.trim();
    loop {
        let prev = body;
        for header in ["[Active owner rules you MUST obey on this turn:", "[Relevant owner rules for this follow-up:"] {
            if body.starts_with(header) {
                if let Some((_, rest)) = body.split_once("\n]\n") {
                    body = rest.trim();
                }
            }
        }
        if [
            "[Owner device time: ",
            "[Durable rule cue detected ",
            "[Recurring workflow preference noticed ",
            "[Recurring owner workflow directive noticed ",
            "[URGENT LIVE OWNER MESSAGE",
        ]
        .iter()
        .any(|p| body.starts_with(p))
        {
            if let Some((_, rest)) = body.split_once("]\n") {
                body = rest.trim();
            }
        }
        if body.starts_with("Context rolled over cleanly") {
            if let Some((_, rest)) = body.split_once("\n\n").or_else(|| body.split_once('\n')) {
                body = rest.trim();
            }
        }
        if body == prev {
            break;
        }
    }
    body
}

pub(super) fn gate_untracked_pause(end: &Value, ev: &TurnEvidence, pausing_older: bool) -> Option<(&'static str, String)> {
    if end["done"] == true || end["handled_by_ask_owner"] == true {
        return None;
    }
    let prompt = ev.needs_add_task.as_deref()?;
    let older = pausing_older || end["already_paused_checklist"].as_i64().is_some_and(|n| n > 0);
    if !older && Hive::is_structured_clarification(end) {
        return None;
    }
    Some((
        "done:false untracked prompt",
        format!("You paused with done=false without recording the owner's latest request via `add_tasks` (\"{prompt}\"). Record it with `add_tasks`, verify/close it via `end_tasks` (or call `ask_owner` if genuinely ambiguous), then end again."),
    ))
}

pub(super) fn unwrap_owner_body(raw: &str, require_prefix: bool) -> Option<&str> {
    let mut body = strip_owner_rule_header(raw);
    let prefixed = ["Message from owner", "From owner"]
        .into_iter()
        .find_map(|p| {
            let r = body.strip_prefix(p)?.trim_start();
            if let Some(m) = r.strip_prefix(':') {
                return Some(m.trim());
            }
            let d_rest = r.strip_prefix("about task #")?;
            let d = d_rest.bytes().take_while(u8::is_ascii_digit).count();
            (d > 0)
                .then(|| d_rest[d..].trim_start().strip_prefix(':').map(str::trim))
                .flatten()
        })
        .or_else(|| body.strip_prefix("Owner follow-up:").map(str::trim));
    if let Some(rest) = prefixed {
        body = rest;
    } else if require_prefix {
        return None;
    }
    if let Some((head, _)) = body.split_once("\n\n[Active/interrupted session tasks") {
        body = head.trim_end();
    }
    loop {
        let t = body.trim_start();
        if let Some(rest) = t.strip_prefix("> Follow up on ").or_else(|| t.strip_prefix(">Follow up on ")) {
            let end = rest.find('\n');
            let first = end.map_or(rest, |i| &rest[..i]).trim_start();
            if let Some(after) = first
                .strip_prefix('“')
                .and_then(|s| s.split_once('”').map(|(_, r)| r))
                .or_else(|| first.strip_prefix('"').and_then(|s| s.split_once('"').map(|(_, r)| r)))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body = rest[after.as_ptr() as usize - rest.as_ptr() as usize..].trim_start();
                continue;
            }
            body = end.map_or("", |i| &rest[i + 1..]);
            continue;
        }
        let tl = t.to_ascii_lowercase();
        if (tl.starts_with("[image ") || tl.starts_with("[attachment:") || tl.starts_with("[file:")) && t.contains(']') {
            body = t[t.find(']').unwrap() + 1..].trim_start();
            continue;
        }
        body = t;
        break;
    }
    if let Some(after) = body.strip_prefix("Clarification selected:").map(str::trim) {
        body = after
            .split_once("\nAdditional owner note:")
            .map(|(_, r)| r)
            .or_else(|| after.strip_prefix("Additional owner note:"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| after.contains('?').then_some(after))?;
        while ["[image ", "[attachment:", "[file:"].iter().any(|p| body.to_ascii_lowercase().starts_with(p)) && body.contains(']') {
            body = body[body.find(']').unwrap() + 1..].trim_start();
        }
    }
    (!body.is_empty()).then_some(body)
}

pub(in crate::hive) fn is_owner_followup_turn(text: &str) -> bool {
    let b = strip_owner_rule_header(text);
    b.starts_with("Owner follow-up:")
        || ["Message from owner", "From owner"]
            .iter()
            .any(|p| b.strip_prefix(p).map(str::trim_start).is_some_and(|r| r.starts_with(':') || r.starts_with("about task #")))
}

pub(in crate::hive) fn extract_owner_prompt_body(raw: &str) -> Option<String> {
    let orig = raw.trim();
    unwrap_owner_body(orig, false).filter(|&b| b != orig).map(String::from)
}

pub(in crate::hive) fn extract_substantive_owner_prompt(text: &str, require_owner_prefix: bool) -> Option<String> {
    let body = unwrap_owner_body(text, require_owner_prefix)?;
    const SKIP: &[&str] = &[
        "You are a Hive worker", "Message from orchestrator:", "Orchestrator follow-up:", "Check-in on ",
        "Watchdog check-in", "Quick check-in:", "Approved & running ", "Owner APPROVED approval ",
        "Owner DENIED approval ", "Owner IGNORED approval ", "Owner COMPLETED ", "The task isn't finished",
        "Your previous provider turn", "Quota limit reset window reached", "Goal mode (/goal)",
        "Attack the Premise:", "Hive task tracker:", "Unfinished tracked tasks remain", "You ended with done=true",
        "You paused with done=false", "Last action failed", "Files were edited without", "Blocked:",
        "<SYSTEM_MESSAGE>", "<CONTEXT_SUMMARY>", "Wait — check your work",
    ];
    if SKIP.iter().any(|p| body.starts_with(p)) {
        return None;
    }
    let clean = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let is_q = clean.contains('?') && clean.split(|c: char| !c.is_alphanumeric()).any(|w| w.chars().count() >= 2);
    if !is_q && (clean.len() < 10 || clean.split_whitespace().count() < 2) {
        return None;
    }
    Some(short(&clean, 140))
}

pub(super) fn active_session_state(hive: &Hive, nodes: &[String], site: &str, app: &str, folder: &str, proj: &str) -> (usize, String) {
    let eff_proj = ops::resolve_project(hive, folder, proj);
    let objs: Vec<Value> = ops::list_objects(hive, "session_state", "", "", "", 20)
        .into_iter()
        .filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "archived" | "deleted"))
        .filter(|o| {
            let sc = s(&o["scope"]);
            sc.trim().is_empty() || crate::db::scope_applies(&sc, nodes, site, app, folder, &eff_proj)
        })
        .take(6)
        .collect();
    let mut out = String::new();
    for o in &objs {
        let d = if o["data"].as_object().is_none_or(|m| m.is_empty()) {
            String::new()
        } else {
            format!(": {}", short(&o["data"].to_string(), 240))
        };
        out += &format!("- {}{d}\n", s(&o["title"]));
    }
    (objs.len(), out)
}

pub(in crate::hive) fn is_bg_service_task(task: &Value, ctx: &Value) -> bool {
    let title_low = s(&task["title"]).trim().to_ascii_lowercase();
    title_low == "life coach"
        || title_low.starts_with("life coach lookup")
        || title_low.starts_with("life coach device check")
        || title_low.starts_with("index my life")
        || title_low.starts_with("learn about me")
        || !s(&ctx["personal_audit_mode"]).trim().is_empty()
        || !s(&ctx["personal_audit_depth"]).trim().is_empty()
}
