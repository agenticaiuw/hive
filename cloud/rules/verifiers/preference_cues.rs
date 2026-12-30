use super::outcome_hygiene::{contains_word_phrase, strip_markdown_code};

fn extract_clean_owner_prompt(prompt: &str) -> Option<String> {
    let raw = prompt.trim();
    if raw.is_empty() { return None; }
    let rlow = raw.to_ascii_lowercase();
    const SYS_PFX: &[&str] = &[
        "<task-notification>", "<side-sessions-event>", "<ci-monitor-event>", "<cross-session-message",
        "<system_message", "<system-message", "<system-reminder", "<system_reminder", "<system-notice",
        "<system_notice", "<background-task-notification", "<subagent-notification", "<context_summary>",
        "[notice]", "[system notice]", "[system]", "[message] timestamp=", "message from orchestrator:",
        "orchestrator follow-up:", "watchdog check-in", "approved & running ", "context rolled over cleanly",
    ];
    if SYS_PFX.iter().any(|p| rlow.starts_with(p)) { return None; }
    let mut body = raw;
    for pfx in ["Message from owner:", "From owner:", "Owner follow-up:"] {
        if let Some(rest) = body.strip_prefix(pfx) { body = rest.trim_start(); break; }
    }
    if let Some(rest) = body.strip_prefix("Message from owner about task #").or_else(|| body.strip_prefix("From owner about task #")) {
        let d = rest.bytes().take_while(u8::is_ascii_digit).count();
        if d > 0 { if let Some(after) = rest[d..].trim_start().strip_prefix(':') { body = after.trim_start(); } }
    }
    loop {
        let t = body.trim_start();
        if let Some(rest) = t.strip_prefix("> Follow up on ").or_else(|| t.strip_prefix(">Follow up on ")) {
            if let Some(nl) = rest.find('\n') { body = rest[nl + 1..].trim_start(); continue; }
        }
        let tl = t.to_ascii_lowercase();
        if (tl.starts_with("[image ") || tl.starts_with("[attachment:") || tl.starts_with("[file:")) && t.contains(']') {
            body = t[t.find(']').unwrap() + 1..].trim_start();
            continue;
        }
        body = t;
        break;
    }
    let clean = strip_markdown_code(body).to_ascii_lowercase().replace('’', "'");
    let trimmed = clean.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn is_diagnostic_prompt(t: &str) -> bool {
    const DIAG: &[&str] = &["why does", "why is", "why did", "broken image", "failed to", "fail to load", "fails to", "error when", "doesn't load", "doesnt load", "not loading", "won't load", "wont load", "bug where", "issue where", "crash when", "crashes when", "stack trace", "exception when", "it never ", "it always ", "this never ", "this always ", "does it always", "is it always", "not always", "hardly ever", "never worked", "never fires", "never triggers", "never returns", "never loads", "never saves", "never runs", "never finishes", "never sends", "always crashes", "always fails", "always hangs", "always returns", "always throws", "where it always", "where it never"];
    DIAG.iter().any(|d| t.contains(d))
}

/// Detects clear standing preference / durable rule directives in an owner prompt (returns matched cue phrase).
pub fn detect_durable_rule_cue(prompt: &str) -> Option<&'static str> {
    let clean = extract_clean_owner_prompt(prompt)?;
    let t = clean.as_str();
    if t.contains("never mind") || t.contains("nevermind") { return None; }
    let is_q = t.ends_with('?');
    for ph in [
        "from now on", "make it a rule", "project rule", "standing rule", "stop doing",
        "don't ever", "dont ever", "do not ever", "should never", "should always", "never again",
    ] {
        if contains_word_phrase(t, ph) && !(is_q && matches!(ph, "should never" | "should always")) {
            return Some(ph);
        }
    }
    if is_q { return None; }
    for ph in ["default behavior", "by default", "going forward"] {
        if contains_word_phrase(t, ph) { return Some(ph); }
    }
    if t.find("make sure").is_some_and(|i| contains_word_phrase(t[i + 9..].split(['.', '\n']).next().unwrap_or(""), "always")) {
        return Some("make sure ... always");
    }
    if is_diagnostic_prompt(t) { return None; }
    ["every time", "always", "never"].into_iter().find(|ph| contains_word_phrase(t, ph))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImplicitPreferenceCue { pub kind: &'static str, pub label: &'static str, pub suggested_rule: &'static str }

fn clean_directive_prompt(prompt: &str) -> Option<String> {
    let t = extract_clean_owner_prompt(prompt)?;
    (t.len() >= 12 && !t.contains("never mind") && !t.contains("nevermind") && !is_diagnostic_prompt(&t)).then_some(t)
}

fn any_word_phrase(hay: &str, phrases: &[&str]) -> bool { phrases.iter().any(|p| contains_word_phrase(hay, p)) }

fn has_before_action(hay: &str, actions: &[&str]) -> bool {
    hay.find("before ").is_some_and(|i| any_word_phrase(&hay[i + 7..].split(['.', ',', ';', '\n']).next().unwrap_or("").chars().take(48).collect::<String>(), actions))
}

const IMPLICIT_CUES: &[ImplicitPreferenceCue] = &[
    ImplicitPreferenceCue { kind: "visual_preview_before_build", label: "visual preview before building", suggested_rule: "Show visual previews, mockups, or sample frames for review before building or rendering." },
    ImplicitPreferenceCue { kind: "plan_before_edit", label: "plan or options before editing", suggested_rule: "Present a concrete plan, proposal, or design options before editing or refactoring code." },
    ImplicitPreferenceCue { kind: "draft_before_send", label: "review drafts before sending or publishing", suggested_rule: "Share drafts or previews for review before sending, posting, publishing, or deploying." },
    ImplicitPreferenceCue { kind: "concise_structured_output", label: "concise structured summaries", suggested_rule: "Keep responses concise and structured with brief bullet points or a TL;DR first." },
    ImplicitPreferenceCue { kind: "verify_before_done", label: "verify with tests or checks before finishing", suggested_rule: "Run tests, lint, typecheck, or visual checks before marking work done or shipping." },
    ImplicitPreferenceCue { kind: "explain_tradeoffs", label: "compare alternatives and tradeoffs", suggested_rule: "Compare alternatives and explain tradeoffs or pros and cons before choosing an approach." },
];

/// Detects universal implicit workflow-preference intents even without explicit words like "always"/"never".
pub fn detect_implicit_workflow_preference(prompt: &str) -> Option<ImplicitPreferenceCue> {
    let clean = clean_directive_prompt(prompt)?; let t = clean.as_str();
    let seq = |n: &[&str], v: &[&str], a: &[&str]| any_word_phrase(t, n) && any_word_phrase(t, v) && has_before_action(t, a);
    let idx = if any_word_phrase(t, &["image", "images", "mockup", "mockups", "wireframe", "wireframes", "screenshot", "screenshots", "preview", "previews", "preview frame", "preview frames", "keyframe", "keyframes", "visual sample", "visual samples", "visual concept", "visual concepts", "visual options", "style frame", "style frames", "sample frame", "sample frames", "storyboard"]) && any_word_phrase(t, &["show", "see", "share", "give", "send", "render", "preview", "review", "approve", "look at"]) && (has_before_action(t, &["build", "building", "implement", "implementing", "code", "coding", "render", "rendering", "generate", "generating", "make", "making", "create", "creating", "animate", "animating", "start", "starting", "ship", "shipping", "edit", "editing"]) || (contains_word_phrase(t, "first") && any_word_phrase(t, &["then build", "then implement", "then code", "then render", "then make", "before we"]))) { Some(0) }
    else if seq(&["plan", "proposal", "architecture options", "options", "design", "approach", "outline", "spec"], &["plan", "proposal", "options", "design", "approach", "outline", "spec", "show", "give", "share", "propose", "walk through", "review"], &["edit", "editing", "implement", "implementing", "refactor", "refactoring", "change", "changing", "modify", "modifying", "touch", "touching", "code", "coding", "writing code"]) { Some(1) }
    else if seq(&["draft", "drafts", "message", "email", "post", "reply", "copy", "preview", "announcement", "pr", "release"], &["show", "share", "review", "see", "check", "approve", "preview", "let me"], &["send", "sending", "post", "posting", "publish", "publishing", "deploy", "deploying", "submit", "submitting", "email", "emailing", "push", "pushing", "ship", "shipping"]) { Some(2) }
    else if any_word_phrase(t, &["tl;dr first", "tldr first", "brief bullet points", "short bullet points", "concise bullet points", "bullet points only", "concise summary", "brief summary", "short summary", "no wall of text", "no walls of text", "without walls of text", "without a wall of text", "lead with tl;dr", "lead with tldr", "lead with the summary", "keep it brief", "keep it concise", "keep responses concise", "keep replies concise", "skip the fluff"]) { Some(3) }
    else if seq(&["test", "tests", "unit tests", "lint", "clippy", "typecheck", "type check", "visual check", "visual checks", "verification", "verify", "checks", "build check"], &["run", "pass", "check", "verify", "do", "make sure", "include"], &["done", "marking done", "closing", "finish", "finishing", "ship", "shipping", "commit", "committing", "push", "pushing", "merge", "merging", "deploy", "deploying", "wrapping up"]) { Some(4) }
    else if any_word_phrase(t, &["compare options", "compare alternatives", "compare approaches", "explain tradeoffs", "explain trade-offs", "weigh tradeoffs", "weigh trade-offs", "pros and cons", "pros & cons", "tradeoff analysis", "trade-off analysis", "with tradeoffs", "with trade-offs", "list tradeoffs", "list trade-offs"]) || (any_word_phrase(t, &["tradeoff", "tradeoffs", "trade-off", "trade-offs"]) && any_word_phrase(t, &["compare", "explain", "before choosing", "before picking", "before deciding"])) { Some(5) }
    else { None };
    idx.map(|i| IMPLICIT_CUES[i])
}

/// Extracts a normalized 2-5 content-word stem from general workflow-directive frames so novel
/// domain-specific preferences can be matched across sessions even outside the built-in archetypes.
pub fn extract_workflow_directive_stem(prompt: &str) -> Option<String> {
    let clean = clean_directive_prompt(prompt)?; let t = clean.as_str();
    let take_clause = |s: &str, n: usize| s[..s.find(['.', ',', ';', '\n']).unwrap_or(s.len())].split_whitespace().take(n).collect::<Vec<_>>().join(" ");
    let span = [("show me ", " first", 0), ("give me ", " first", 0), ("let me review ", " before", 2), ("let me see ", " before", 2), ("let me check ", " before", 2), ("prefer ", " over ", 3), ("use ", " instead of ", 3)].into_iter().find_map(|(a, b, tn)| {
        let after = &t[t.find(a)? + a.len()..]; let e = after.find(b)?;
        Some(if tn == 0 { after[..e].to_string() } else { format!("{} {}", &after[..e], take_clause(&after[e + b.len()..], tn)) })
    }).or_else(|| ["before building ", "before making ", "before rendering ", "before editing ", "before sending ", "before starting ", "before shipping ", "before deploying "].into_iter().find_map(|act| {
        let i = t.find(act)?;
        let pre = t[..i].rsplit(['.', ';', '\n']).next().unwrap_or("").split_whitespace().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" ");
        Some(format!("{pre} {} {}", act.trim_start_matches("before ").trim(), take_clause(&t[i + act.len()..], 3)))
    })).or_else(|| {
        let seg = &t[t.find("keep ")? + 5..]; let seg = &seg[..seg.find(['.', ';', '\n']).unwrap_or(seg.len())];
        seg.split(|c: char| !c.is_ascii_alphanumeric()).take(8).any(|w| matches!(w, "concise" | "minimal" | "clean" | "simple" | "brief" | "short")).then(|| seg.split_whitespace().take(6).collect::<Vec<_>>().join(" "))
    })?;
    const STOP: &[&str] = &["the", "and", "for", "with", "that", "this", "these", "those", "from", "into", "onto", "some", "any", "all", "our", "your", "their", "his", "her", "its", "you", "can", "could", "would", "will", "should", "must", "shall", "have", "has", "had", "been", "being", "are", "was", "were", "not", "but", "yet", "also", "just", "only", "very", "really", "please", "let", "show", "give", "send", "share", "see", "check", "review", "first", "then", "next", "before", "after", "over", "instead", "prefer", "use", "using", "keep", "make", "sure", "get", "got", "put", "run", "try", "want", "need", "like", "here", "there", "when", "what", "which", "while", "where", "how", "who", "more", "most", "less", "few", "each", "every", "both", "same", "other", "such", "about", "around", "through", "during", "between", "under", "out", "off", "back", "down", "now", "still", "even", "ever", "always", "never", "way", "thing", "things", "stuff", "bit", "lot", "new", "old", "one", "two"];
    let mut out = Vec::new();
    for raw in span.split_whitespace().filter(|r| !r.contains(['/', '\\', ':']) && !r.starts_with('.')) {
        let c: String = raw.chars().filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-').collect(); let tok = c.trim_matches('-');
        if tok.len() >= 3 && tok.chars().any(|ch| ch.is_ascii_alphabetic()) && !STOP.contains(&tok) && !out.iter().any(|x| x == tok) { out.push(tok.to_string()); if out.len() >= 5 { break; } }
    }
    (out.len() >= 2).then(|| out.join(" "))
}
