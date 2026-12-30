//! Principled agent session naming across Server, Mac, and Web.
//! Separates an Agent Session's persistent identity from individual imperative task titles.

use hive_protocol::{derive_session_title, short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;

const IMPERATIVE_VERBS: &[&str] = &[
    "fix", "add", "remove", "delete", "update", "switch", "explain", "study", "check",
    "root-cause", "investigate", "make", "run", "set", "write", "create", "build", "default",
    "rename", "verify", "audit", "design", "implement", "refactor", "clean", "migrate",
    "debug", "test", "deploy", "push", "enable", "disable", "enlarge", "keep", "ensure",
    "stop", "allow", "clear", "open", "direct", "fetch", "enrich", "produce", "analyze",
    "compare", "research", "draft", "send", "schedule", "move", "show", "hide", "try",
    "help", "sketch", "demo", "find", "list", "search", "read", "pull", "sync", "port",
    "wire", "bump", "upgrade", "downgrade", "reconcile", "resolve", "split", "merge",
    "trim", "drop", "pause", "resume", "restart", "reinstall", "launch", "spawn", "start",
    "close", "finish", "complete", "review", "polish", "tighten", "replace", "simplify",
    "convert", "extract", "inject", "expose", "route", "guard", "prevent", "restore",
    "preserve", "capture", "record", "measure", "benchmark", "profile", "optimize",
    "speed", "always", "never",
];

const CONVERSATIONAL_PREFIXES: &[&str] = &[
    "[image", "[file", "attachment:", "can you ", "could you ", "please ", "i need ",
    "i want ", "just ", "also ", "why ", "how ", "what ", "is there ", "are there ",
    "make sure ", "have our ",
];

const DANGLING_TAIL: &[&str] = &[
    "and", "or", "the", "a", "an", "to", "for", "with", "of", "in", "on", "at", "by",
    "from", "that", "this", "is", "are", "was", "be", "my", "our", "its", "their", "as",
    "into", "across", "using", "via", "when", "while", "instead", "like", "so", "but",
];

const STRIP_LEADING_ARTICLES: &[&str] = &[
    "a", "an", "the", "my", "our", "all", "this", "that", "these", "those", "local",
    "current", "existing", "missing", "stale", "nonsensical", "new", "out", "up", "on",
];

pub fn pretty_project_label(slug: &str, name: &str) -> String {
    let (sl, n) = (slug.trim(), name.trim());
    let anchor = if !sl.is_empty() { sl } else { n };
    if !super::project_lead::is_named_project(anchor) || hive_protocol::is_ephemeral_workspace_dir(anchor) {
        return String::new();
    }
    if !n.is_empty()
        && super::project_lead::is_named_project(n)
        && !hive_protocol::is_ephemeral_workspace_dir(n)
    {
        return n.to_string();
    }
    sl.split(['_', '-']).filter(|w| !w.is_empty()).map(|w| {
        let mut c = w.chars();
        c.next().map(|h| format!("{}{}", h.to_ascii_uppercase(), c.as_str())).unwrap_or_default()
    }).collect::<Vec<_>>().join(" ")
}

/// Returns true when `raw` looks like a single-task imperative sentence, raw spoken
/// prompt, or truncated fragment rather than a concise agent/session identity.
pub fn is_task_like_title(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return true;
    }
    let low = t.to_ascii_lowercase();
    if CONVERSATIONAL_PREFIXES.iter().any(|p| low.starts_with(p)) {
        return true;
    }
    if t.ends_with('?') || t.ends_with('…') || t.ends_with("...") {
        return true;
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.len() > 6 || t.chars().count() > 48 {
        return true;
    }
    if words.len() >= 3 {
        let first = words[0].trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-').to_ascii_lowercase();
        if IMPERATIVE_VERBS.contains(&first.as_str()) {
            return true;
        }
    }
    false
}

/// Validates and normalizes an agent- or owner-supplied session title candidate.
/// Rejects imperative single-task sentences when `strict` is true (agent self-naming).
pub fn validate_session_title(candidate: &str, strict: bool) -> Option<String> {
    let raw = candidate.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = short(raw.trim().trim_matches(['"', '\'', '.', '!', '?']), 72);
    if clean.chars().count() < 2 {
        return None;
    }
    let low = clean.to_ascii_lowercase();
    if CONVERSATIONAL_PREFIXES.iter().any(|p| low.starts_with(p)) {
        return None;
    }
    if strict && is_task_like_title(&clean) {
        return None;
    }
    Some(clean)
}

/// Extracts a concise 2–4 word noun-phrase topic from a task-like standalone title
/// when there is no named project to anchor the agent session name.
pub fn clean_agent_topic(raw: &str) -> String {
    let base = derive_session_title(raw, "");
    let mut words: Vec<&str> = base.split_whitespace().collect();
    if words.is_empty() {
        return "Agent Session".into();
    }
    // Strip leading imperative verb(s) + articles/prepositions to reach the noun subject.
    for _ in 0..3 {
        let Some(first) = words.first() else { break };
        let low = first.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-').to_ascii_lowercase();
        if (IMPERATIVE_VERBS.contains(&low.as_str()) || STRIP_LEADING_ARTICLES.contains(&low.as_str()))
            && words.len() >= 3
        {
            words.remove(0);
        } else {
            break;
        }
    }
    // Stop before secondary clauses ("and ...", "to ...", "from ...", "for ...", "across ...", "when ...").
    if let Some(cut) = words.iter().enumerate().skip(2).find_map(|(i, w)| {
        let l = w.trim_matches([',', ';', ':']).to_ascii_lowercase();
        matches!(l.as_str(), "and" | "to" | "from" | "across" | "when" | "while" | "instead" | "that" | "which" | "because" | "without").then_some(i)
    }) {
        words.truncate(cut);
    }
    if words.len() > 4 {
        words.truncate(4);
    }
    while words.len() > 1 {
        let last = words.last().unwrap().trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
        if DANGLING_TAIL.contains(&last.as_str()) {
            words.pop();
        } else {
            break;
        }
    }
    let joined = words.join(" ").trim_matches([',', ';', ':', '-', '—', '…', '.', ' ']).to_string();
    if joined.chars().count() < 3 {
        return if base.is_empty() { "Agent Session".into() } else { base };
    }
    let mut chars = joined.chars();
    match chars.next() {
        Some(h) if h.is_ascii_lowercase() => format!("{}{}", h.to_ascii_uppercase(), chars.as_str()),
        _ => joined,
    }
}

/// Resolves the display title for an Agent Session.
/// Priority:
/// 1. Explicit `agents.session_title` (set by owner rename or agent self-naming)
/// 2. Clean non-task founding title (preserves e.g. "Demo MDM", "Neural Network Codec")
/// 3. For named projects with task-like or sprawling multi-task founding titles: "<Project> Workspace"
/// 4. For standalone/scratch sessions with task-like titles: concise noun-phrase topic via `clean_agent_topic`
pub fn resolve_agent_session_title(
    explicit_session_title: &str,
    founding_task_title: &str,
    project_slug: &str,
    project_name: &str,
    task_count: i64,
) -> String {
    let exp = explicit_session_title.trim();
    if !exp.is_empty() {
        return short(exp, 72);
    }
    let proj_lbl = pretty_project_label(project_slug, project_name);
    let eff_slug = if proj_lbl.is_empty() { "" } else { project_slug };
    let cleaned = derive_session_title(founding_task_title, eff_slug);
    let task_like = is_task_like_title(&cleaned);
    let sprawling_project_session = !proj_lbl.is_empty() && task_count >= 12;

    if !cleaned.is_empty() && !task_like && (!sprawling_project_session || cleaned.eq_ignore_ascii_case(&proj_lbl)) {
        return cleaned;
    }
    if !proj_lbl.is_empty() {
        if task_count >= 3 || task_like {
            return proj_lbl;
        }
        return clean_agent_topic(&cleaned);
    }
    if !cleaned.is_empty() {
        return clean_agent_topic(&cleaned);
    }
    "Agent Session".into()
}

fn harness_tag(task: &Value) -> &'static str {
    let name = s(&task["agent_name"]).to_ascii_lowercase();
    let role = s(&task["agent_role"]).to_ascii_lowercase();
    let mode = s(&task["mode"]).to_ascii_lowercase();
    let is_ext = crate::domain::is_external_session_row(task["agent_id"].as_i64().unwrap_or(0), &role, &mode);
    if is_ext || (role != "worker" && name.contains(':')) {
        if name.starts_with("antigravity") { return "Antigravity"; }
        if name.starts_with("claude") { return "Claude Code"; }
        if name.starts_with("codex") { return "Codex"; }
        if name.starts_with("cursor") { return "Cursor"; }
        if name.starts_with("gemini") { return "Gemini CLI"; }
        if is_ext { return "External"; }
    }
    "Hive"
}

fn session_key(task: &Value) -> String {
    let role = s(&task["agent_role"]);
    let aname = s(&task["agent_name"]);
    if role == "external" && !aname.is_empty() {
        return format!("x:{aname}");
    }
    let aid = task["agent_id"].as_i64().unwrap_or(0);
    if aid > 0 {
        format!("a:{aid}")
    } else {
        format!("t:{}", task["id"].as_i64().unwrap_or(0))
    }
}

fn canonical_group_project(task: &Value) -> String {
    let p = s(&task["project"]).trim().to_ascii_lowercase();
    if super::project_lead::is_named_project(&p) && !hive_protocol::is_ephemeral_workspace_dir(&p) {
        p
    } else {
        String::new()
    }
}

/// Disambiguates colliding fallback session titles across distinct agents in the same project
/// (e.g., two unnamed agents in Glyph Studio become "Glyph Studio (Antigravity)" and "Glyph Studio (Hive)").
pub fn disambiguate_session_titles(tasks: &mut [Value]) {
    let mut sk_proj: HashMap<String, String> = HashMap::new();
    for t in tasks.iter() {
        let p = canonical_group_project(t);
        if !p.is_empty() { sk_proj.entry(session_key(t)).or_insert(p); }
    }
    let eff_proj = |t: &Value, sk: &str| sk_proj.get(sk).cloned().unwrap_or_else(|| canonical_group_project(t));
    // Collect unique agent sessions grouped by (canonical_project, current_title).
    // Value tuple: (session_key, harness, latest_updated)
    type SessionGroupEntry = (String, &'static str, i64);
    let mut by_group: HashMap<(String, String), Vec<SessionGroupEntry>> = HashMap::new();
    for t in tasks.iter() {
        if s(&t["status"]) == "dropped"
            || s(&t["assignee"]) == "owner"
            || t["parent_task_id"].as_i64().unwrap_or(0) > 0
            || !s(&t["handoff_from"]).trim().is_empty()
            || s(&t["agent_role"]) == "subagent"
            || s(&t["mode"]) == "subagent"
        {
            continue;
        }
        let st = s(&t["session_title"]);
        if st.is_empty() { continue; }
        let sk = session_key(t);
        let proj = eff_proj(t, &sk);
        let h = harness_tag(t);
        let upd = t["updated"].as_i64().or_else(|| t["at"].as_i64()).unwrap_or(0);
        let entry = by_group.entry((proj, st.to_ascii_lowercase())).or_default();
        if let Some(ex) = entry.iter_mut().find(|(k, _, _)| k == &sk) {
            if upd > ex.2 { ex.2 = upd; }
        } else {
            entry.push((sk, h, upd));
        }
    }

    let mut overrides: HashMap<(String, String, String), String> = HashMap::new();
    for ((proj, title_low), mut members) in by_group {
        if members.len() < 2 { continue; }
        // Sort newest first so the primary/most recent session stays clean (#1 or harness).
        members.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        let base_title = tasks.iter()
            .find(|t| {
                let sk = session_key(t);
                sk == members[0].0
                    && eff_proj(t, &sk) == proj
                    && s(&t["session_title"]).to_ascii_lowercase() == title_low
            })
            .map(|t| s(&t["session_title"]))
            .unwrap_or_default();
        if base_title.is_empty() { continue; }
        let stem = base_title.strip_suffix(" Workspace").unwrap_or(&base_title).trim();
        let mut harness_counts: HashMap<&str, usize> = HashMap::new();
        for (_, h, _) in &members { *harness_counts.entry(*h).or_insert(0) += 1; }
        let mut seen_harness: HashMap<&str, usize> = HashMap::new();
        for (sk, h, _) in &members {
            let tag = if h.eq_ignore_ascii_case(&proj) || h.eq_ignore_ascii_case(stem) {
                "Worker"
            } else {
                *h
            };
            let n = seen_harness.entry(tag).or_insert(0);
            *n += 1;
            let total_for_h = harness_counts.get(h).copied().unwrap_or(1);
            let label = if total_for_h == 1 || *n == 1 {
                format!("{stem} ({tag})")
            } else {
                format!("{stem} ({tag} {})", *n)
            };
            overrides.insert((sk.clone(), proj.clone(), title_low.clone()), label);
        }
    }

    if overrides.is_empty() { return; }
    for t in tasks.iter_mut() {
        let sk = session_key(t);
        let key = (sk.clone(), eff_proj(t, &sk), s(&t["session_title"]).to_ascii_lowercase());
        if let Some(lbl) = overrides.get(&key) {
            t["session_title"] = json!(lbl);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_task_like_vs_session_titles_and_disambiguates_project_agents() {
        assert!(is_task_like_title("Switch iPhone MDM from Demo MDM to Hive MDM"));
        assert!(is_task_like_title("Fix Google Search Console Dataset structured-data"));
        assert!(is_task_like_title("Explain B2B data 'sample' convention and evaluate"));
        assert!(is_task_like_title("Fix App Store Rejections"));
        assert!(!is_task_like_title("Demo MDM"));
        assert!(!is_task_like_title("Neural Network Codec"));
        assert!(!is_task_like_title("Hive Core"));
        assert!(!is_task_like_title("Verify proof"));
        assert!(!is_task_like_title("Learn About Me — Personal Audit"));
        assert!(!is_task_like_title("X Publishing Desk Queue"));

        assert_eq!(
            resolve_agent_session_title("", "Switch iPhone MDM from Demo MDM to Hive MDM", "hive", "Hive", 308),
            "Hive"
        );
        assert_eq!(
            resolve_agent_session_title("Hive Core", "Switch iPhone MDM from Demo MDM to Hive MDM", "hive", "Hive", 308),
            "Hive Core"
        );
        assert_eq!(
            resolve_agent_session_title("", "Neural Network Codec", "my-repo", "", 2),
            "Neural Network Codec"
        );
        assert_eq!(
            resolve_agent_session_title("", "Build camera-tracked Chinese Checkers game recorder and replay UI", "", "", 56),
            "Camera-tracked Chinese Checkers game"
        );

        let mut rows = vec![
            json!({"id": 1, "agent_id": 597, "agent_role": "external", "agent_name": "antigravity:abc", "project": "glyph-studio", "status": "working", "updated": 200, "session_title": "Glyph Studio Workspace"}),
            json!({"id": 2, "agent_id": 566, "agent_role": "worker", "agent_name": "antigravity:abc", "project": "glyph-studio", "status": "done", "updated": 100, "session_title": "Glyph Studio Workspace"}),
        ];
        disambiguate_session_titles(&mut rows);
        assert_eq!(rows[0]["session_title"].as_str(), Some("Glyph Studio (Antigravity)"));
        assert_eq!(rows[1]["session_title"].as_str(), Some("Glyph Studio (Hive)"));
    }

    #[test]
    fn scratch_projects_never_collapse_or_cross_contaminate_session_titles() {
        for (sl, nm) in [("scratch", "scratch"), ("scratch", "Scratch"), ("general", "General"), ("_general", "_general"), ("", "scratch")] {
            assert_eq!(pretty_project_label(sl, nm), "");
        }
        assert_eq!(resolve_agent_session_title("", "Build camera-tracked board game recorder and replay UI", "scratch", "scratch", 24), "Camera-tracked board game recorder");
        assert_eq!(resolve_agent_session_title("", "Local Model 30B", "scratch", "scratch", 8), "Local Model 30B");
        let mut rows = vec![
            json!({"id": 10, "agent_id": 595, "agent_role": "external", "agent_name": "antigravity:a595", "project": "", "status": "done", "updated": 500, "session_title": "Camera-tracked board game"}),
            json!({"id": 9, "agent_id": 595, "agent_role": "external", "agent_name": "antigravity:a595", "project": "scratch", "status": "done", "updated": 400, "session_title": "scratch"}),
            json!({"id": 8, "agent_id": 600, "agent_role": "external", "agent_name": "antigravity:a600", "project": "scratch", "status": "done", "updated": 300, "session_title": "scratch"}),
            json!({"id": 7, "agent_id": 601, "agent_role": "external", "agent_name": "antigravity:a601", "project": "scratch", "status": "done", "updated": 200, "session_title": "Local Model 30B"}),
        ];
        disambiguate_session_titles(&mut rows);
        assert_eq!(rows.iter().map(|r| s(&r["session_title"])).collect::<Vec<_>>(), vec!["Camera-tracked board game", "scratch (Antigravity)", "scratch (Antigravity 2)", "Local Model 30B"]);
        let mut mixed = vec![
            json!({"id": 20, "agent_id": 701, "agent_role": "external", "agent_name": "antigravity:m1", "project": "demo-app", "status": "done", "updated": 300, "session_title": "Demo App"}),
            json!({"id": 19, "agent_id": 701, "agent_role": "external", "agent_name": "antigravity:m1", "project": "scratch", "status": "done", "updated": 200, "session_title": "Demo App"}),
            json!({"id": 18, "agent_id": 702, "agent_role": "worker", "agent_name": "codex:m2", "project": "demo-app", "status": "done", "updated": 100, "session_title": "Demo App"}),
        ];
        disambiguate_session_titles(&mut mixed);
        assert_eq!(mixed.iter().map(|r| s(&r["session_title"])).collect::<Vec<_>>(), vec!["Demo App (Antigravity)", "Demo App (Antigravity)", "Demo App (Hive)"]);
    }
}
