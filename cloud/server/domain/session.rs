//! Pure session, actor, and task-payload domain helpers.
use hive_protocol::{short, str_val as s};
use serde_json::Value;

pub const MAX_HANDOFF_HOPS: i64 = 2;
pub const MAX_HELP_PER_TASK: i64 = 2;
pub const SESSION_NAME_SQL: &str = "(a.name=?1 or a.name=?2 or (coalesce(a.thread,'')!='' and a.thread=?2) or (instr(a.name,':')>0 and substr(a.name,instr(a.name,':')+1)=?2))";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Orchestrator,
    Worker,
}

#[derive(Clone, Copy, Debug)]
pub struct Actor {
    pub role: Role,
    pub agent_id: i64,
    pub task_id: i64,
}

impl Actor {
    pub fn owner() -> Self { Self { role: Role::Owner, agent_id: 0, task_id: 0 } }
    pub fn orchestrator() -> Self { Self { role: Role::Orchestrator, agent_id: 0, task_id: 0 } }
    pub fn worker(agent_id: i64, task_id: i64) -> Self { Self { role: Role::Worker, agent_id, task_id } }
    pub fn is_control_plane(self) -> bool { matches!(self.role, Role::Owner | Role::Orchestrator) }
}

pub fn session_args(session: &str) -> (&str, &str) {
    let raw = session.trim();
    (raw, raw.split_once(':').map(|(_, r)| r).unwrap_or(raw))
}

/// Authoritative external-session check: once an agent has a non-empty role (`worker`, `subagent`, `orchestrator`),
/// its role overrides any legacy `tasks.mode='external'` row left behind before Transfer to Hive.
pub fn is_external_session_row(agent_id: i64, agent_role: &str, mode: &str) -> bool {
    let role = agent_role.trim();
    if agent_id > 0 && !role.is_empty() { role == "external" } else { mode.trim() == "external" }
}

pub fn list_values(v: &Value) -> Vec<Value> {
    match v {
        Value::String(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        o => o.clone(),
    }
    .as_array()
    .cloned()
    .unwrap_or_default()
}

pub fn list(v: &Value) -> Vec<String> {
    list_values(v).iter().filter_map(|x| x.as_str().map(String::from)).collect()
}

pub fn ended(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text.trim()).ok().filter(|v| v["done"].is_boolean())
}

pub fn split_trailing_end_turn(text: &str) -> (&str, Option<String>) {
    let trimmed = text.trim();
    if ended(trimmed).is_some() { return ("", Some(trimmed.into())); }
    if !trimmed.ends_with('}') { return (trimmed, None); }
    for (idx, _) in trimmed.rmatch_indices('{') {
        let tail = &trimmed[idx..];
        if !tail.contains("\"done\"") { continue; }
        if ended(tail).is_some() { return (trimmed[..idx].trim_end(), Some(tail.into())); }
    }
    (trimmed, None)
}

pub fn parse_depends_on(v: &Value) -> Vec<i64> {
    let mut out = Vec::new();
    let mut push = |n: i64| { if n > 0 && !out.contains(&n) { out.push(n); } };
    if let Some(n) = v.as_i64() {
        push(n);
    } else if let Some(arr) = v.as_array() {
        for item in arr { if let Some(n) = item.as_i64() { push(n); } }
    } else if let Some(raw) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
            for n in parse_depends_on(&parsed) { push(n); }
        } else {
            for tok in raw.split([',', ' ']) { if let Ok(n) = tok.trim().parse::<i64>() { push(n); } }
        }
    }
    out
}

/// Tool payloads (including truncated ones) belong in Activity, never in a task preview.
pub fn summary_text(text: &str) -> &str {
    let text = text.trim();
    if text.split('{').skip(1).any(|rest| rest.trim_start().starts_with('"')) { return ""; }
    text.strip_prefix("[working] ").unwrap_or(text)
}

/// Recursively unwraps erroneously double-quoted pure-numeric JSON keys (e.g. `"\"3982\""` -> `"3982"`)
/// emitted by some MCP tool serializers so live Workspace state maps never lose key lookup.
pub fn sanitize_quoted_numeric_keys(v: &Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter_map(|(k, val)| {
                    let unwrapped = k
                        .strip_prefix('"')
                        .and_then(|r| r.strip_suffix('"'))
                        .filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()));
                    if let Some(ck) = unwrapped {
                        (!map.contains_key(ck)).then(|| (ck.to_string(), sanitize_quoted_numeric_keys(val)))
                    } else {
                        Some((k.clone(), sanitize_quoted_numeric_keys(val)))
                    }
                })
                .collect(),
        ),
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_quoted_numeric_keys).collect()),
        _ => v.clone(),
    }
}

/// The steer an agent gets when the owner works a live view's controls: the exact action, then the view's current state.
pub fn action_text(view: &str, action: &Value, state: &Value) -> String {
    let mut action = action.clone();
    if let Some(a) = action.as_object_mut() { a.remove("state"); }
    let ask = s(&action["prompt"]);
    let lead = if ask.trim().is_empty() {
        format!("The owner used a control in {view}. Do exactly this with the underlying command or code, using these values, then refresh the view if anything changed.")
    } else {
        format!(
            "The owner pointed at `{}` in {view} and said: \"{}\". Make that change (or answer it), then refresh the view.",
            s(&action["selector"]),
            ask.trim()
        )
    };
    format!("{lead}\nAction: {action}\nView state: {}", short(&state.to_string(), 6000))
}

pub fn clean_ident(raw: &str, extra: &str, err: &str) -> Result<String, String> {
    let v: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || extra.contains(c) { c } else { '-' })
        .collect();
    let v = v.trim_matches('-').to_string();
    if v.is_empty() || v.len() > 64 { Err(err.into()) } else { Ok(v) }
}
