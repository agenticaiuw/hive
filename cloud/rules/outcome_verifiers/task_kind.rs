//! UI/visual task classification and passive `Waiting on you` placeholder rejection.

use super::super::verifiers::{strip_attachment_wrappers, strip_markdown_code, strip_quoted_examples};
use super::visual::has_ascii_word_ci;

fn clean_task_spec_parts(title: &str, quote: &str) -> (String, String, String) {
    let title_low = strip_markdown_code(&strip_attachment_wrappers(title)).to_ascii_lowercase();
    let raw_quote = strip_markdown_code(&strip_attachment_wrappers(quote));
    let quote_clean: String = strip_quoted_examples(&raw_quote).lines().filter(|line| {
        let l = line.trim().to_ascii_lowercase();
        !l.starts_with("rules (") && !l.starts_with("- r") && !l.starts_with("context:")
            && !l.starts_with("project summary:") && !l.starts_with("subagent tracking")
            && !l.contains("e.g.") && !l.contains("for example") && !l.contains("false positive")
            && !l.contains("never hide") && !l.contains("do not hide") && !l.contains("visual proof check")
            && !l.contains("requests_visual_deliverable")
    }).collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    (title_low, quote_clean, raw_quote.to_ascii_lowercase())
}

fn is_ui_surface_word(w: &str) -> bool {
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    matches!(b, "layout" | "styling" | "stylesheet" | "css" | "sidebar" | "navbar" | "modal" | "dialog" | "card" | "dashboard" | "header" | "footer" | "button" | "spacing" | "alignment" | "responsive" | "theme" | "typography" | "component" | "frontend" | "webview" | "swiftui" | "mockup" | "wireframe")
        || w.starts_with("redesign") || w.starts_with("restyle")
}

fn is_backend_only_word(w: &str) -> bool {
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    matches!(b, "rust" | "server" | "backend" | "verifier" | "scheduler" | "orchestrator" | "worker" | "harness" | "hook" | "planner" | "database" | "sqlite" | "sql" | "migration" | "schema" | "endpoint" | "graphql" | "cli" | "cargo" | "clippy" | "parser" | "detector" | "classifier" | "mcp" | "gate" | "deterministically")
}

fn is_backend_gate_meta_task(title_low: &str, raw_quote_low: &str) -> bool {
    let has_fe_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/"].iter().any(|p| raw_quote_low.contains(p));
    if has_fe_path { return false; }
    let has_meta_target = ["end_tasks", "end_turn", "gates.rs", "verifiers.rs", "outcome_verifiers", "rules.json", "completion gate", "verifier gate"].iter().any(|k| title_low.contains(k) || raw_quote_low.contains(k));
    let has_enforce_verb = ["enforce", "deterministically", "reject ", "block ", "gate ", "gates "].iter().any(|k| title_low.contains(k));
    has_meta_target && (has_enforce_verb || has_backend_only(title_low))
}

fn has_ui_surface(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(is_ui_surface_word) || s.contains("ui cleanup") || s.contains("visual cleanup") || s.contains("visual change") || s.contains("visual polish") || s.contains("web ui") || s.contains("mac ui") || s.contains("ios ui")
}

fn has_backend_only(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(is_backend_only_word) || s.contains(".rs") || s.contains("end_tasks") || s.contains("rules.json") || s.contains("habit miner") || s.contains("preference detection") || s.contains("model routing") || s.contains("model selection") || s.contains("rest api") || s.contains("unit test") || s.contains("rule engine")
}

fn is_non_visual_qa_or_rule_task(title_low: &str) -> bool {
    let t = title_low.trim();
    let is_meta = ["save rule", "add rule", "record rule", "update rule", "save preference", "record preference", "answer ", "explain ", "clarify ", "confirm whether", "check whether", "advise on "]
        .iter().any(|p| t.starts_with(p));
    let mutates_ui = ["implement ", "fix ", "redesign ", "build ", "polish ", "capture ", "mockup ", "render "].iter().any(|k| t.contains(k));
    is_meta && !mutates_ui
}

/// True when `title`/`quote` explicitly asks for Before & After visual/UI/screenshot proof.
pub fn requests_before_after_visual(title: &str, quote: &str) -> bool {
    let (title_low, quote_low, raw_quote_low) = clean_task_spec_parts(title, quote);
    if is_backend_gate_meta_task(&title_low, &raw_quote_low) || is_non_visual_qa_or_rule_task(&title_low) { return false; }
    let spec_low = format!("{title_low} {quote_low}");
    if !["before & after", "before and after", "before/after", "before-and-after", "before vs after", "before vs. after"].iter().any(|p| spec_low.contains(p)) { return false; }
    if !has_ui_surface(&spec_low) && !["screenshot", "screenshots", "visual", "preview", "rendered", "screen", "image", "images", "snapshot", "ui ", " ui", "desktop", "mobile"].iter().any(|k| spec_low.contains(k)) { return false; }
    let has_fe_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/"].iter().any(|p| raw_quote_low.contains(p));
    let title_has_ui = has_ui_surface(&title_low) || ["screenshot", "visual", "ui ", " ui"].iter().any(|k| title_low.contains(k));
    title_has_ui || has_fe_path || !has_backend_only(&title_low)
}

fn is_frontend_ui_diff_path(rel: &str) -> bool {
    let low = rel.trim().to_ascii_lowercase();
    if low.is_empty() || [".test.", ".spec.", "_test.", "/tests/"].iter().any(|t| low.contains(t)) { return false; }
    [".css", ".scss", ".less", ".html", ".htm", ".svelte", ".tsx", ".jsx", ".vue", ".swift"].iter().any(|e| low.ends_with(e))
        || (low.starts_with("product-design/web/") && low.ends_with(".js"))
}

/// True when the task changes a UI/layout/visual surface (via UI keywords in non-backend-only spec OR frontend UI files in `outcome_diff`).
pub fn is_ui_visual_task(title: &str, quote: &str, outcome_diff: &str) -> bool {
    let diff_files: Vec<&str> = outcome_diff.lines().filter_map(|l| l.strip_prefix("+++ b/").map(str::trim)).filter(|p| !p.is_empty()).collect();
    if diff_files.iter().any(|p| is_frontend_ui_diff_path(p)) { return true; }
    let (title_low, quote_low, raw_quote_low) = clean_task_spec_parts(title, quote);
    if diff_files.is_empty() && is_non_visual_qa_or_rule_task(&title_low) { return false; }
    let has_fe_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/web/"].iter().any(|p| raw_quote_low.contains(p));
    let title_backend = has_backend_only(&title_low);
    let title_has_ui = !title_backend && (has_ui_surface(&title_low) || ["ui ", " ui", "visual"].iter().any(|k| title_low.contains(k)));
    if !diff_files.is_empty() && !title_has_ui && !has_fe_path { return false; }
    let quote_backend = [".rs", "cloud/server/", "cloud/rules/", "cargo test", "cargo clippy"].iter().any(|k| raw_quote_low.contains(k));
    if !title_has_ui && !has_fe_path && (title_backend || quote_backend) { return false; }
    let has_ui = title_has_ui || has_fe_path || has_ui_surface(&format!("{title_low} {quote_low}"));
    has_ui && !["endpoint", "rest api", "graphql", "migration", "database", "sql", "schema", "verifier", "unit test", "cli flag"].iter().any(|k| title_low.contains(k))
}

fn has_any(hay: &str, needles: &[&str]) -> bool { needles.iter().any(|n| hay.contains(n)) }

/// Deterministically rejects passive/parked `Waiting on you` placeholders (<= 1 option and no real
/// interactive multi-choice/input `fields`) that park work, wait on shared compute/another project/time window,
/// or tell the owner to "click when ready" instead of asking for an active owner decision right now.
pub fn check_passive_waiting_placeholder(why: &str, need: &str, options: &[serde_json::Value], fields: &[serde_json::Value]) -> Option<String> {
    if options.len() >= 2
        || fields.len() >= 2
        || fields.iter().any(|f| {
            let k = f["kind"].as_str().unwrap_or("");
            matches!(k, "text" | "toggle") || (k == "choice" && f["options"].as_array().is_some_and(|a| a.len() >= 2))
        })
    {
        return None;
    }
    let (why_l, need_l) = (why.trim().to_ascii_lowercase(), need.trim().to_ascii_lowercase());
    let opt_l = options.first().map(|o| format!("{} {}", o.as_str().unwrap_or_else(|| o["label"].as_str().unwrap_or("")).trim(), o["detail"].as_str().unwrap_or("").trim()).trim().to_ascii_lowercase()).unwrap_or_default();
    let (prompt_l, all_l) = (format!("{why_l} {need_l}"), format!("{why_l} {need_l} {opt_l}"));
    let human_blocker = ["2fa", "mfa", "otp", "passkey", "captcha", "secret", "password", "credential", "login", "oauth", "payment", "billing", "usb", "cable", "biometric", "rollback", "deploy", "publish"].iter().any(|w| has_ascii_word_ci(&prompt_l, w))
        || has_any(&prompt_l, &["touch id", "face id", "api key", "sign in", "sign-in", "log in"]);
    let explicit_park = ["parked", "unpark", "placeholder", "shelved"].iter().any(|w| has_ascii_word_ci(&all_l, w))
        || has_any(&all_l, &["parking lot", "park this", "park for later", "on hold", "hold until", "holding until", "holding this", "defer until", "deferred until", "deferred for later", "saved for later", "paused for later", "no action needed", "nothing needed right now", "no action required right now", "just a reminder", "reminder card"]);
    let passive_wait = has_any(&all_l, &["waiting for", "waiting on", "wait for", "wait until", "pending completion", "whenever "])
        || (has_any(&all_l, &["when ", "once ", "until ", "after "]) && has_any(&all_l, &["finish", "complete", "free", "ready", "availab", "clear", "reset", "replenish", "collected", "done"]));
    let compute_or_window = ["colab", "gpu", "h100", "a100", "l4", "t4", "g4", "epoch", "epochs", "checkpoint", "notebook", "cluster", "tomorrow", "tonight"].iter().any(|w| has_ascii_word_ci(&all_l, w))
        || has_any(&all_l, &["compute unit", "training", "fine-tun", "finetun", "another project", "other project", "other run", "upstream", "background job", "run finish", "job finish", "quota reset", "credits reset", "replenish", "days of", "hours of", "weeks of", "next week", "for later", "capacity"]);
    let passive_cta = has_any(&need_l, &["click below", "click when", "click whenever", "click once", "click to resume", "click to start", "click to unpark", "resume when", "resume whenever", "resume once", "resume later", "start when", "start whenever", "start once", "kick off when", "kick off once", "let me know when", "ping me when", "tell me when", "reply when", "reply once", "confirm once ", "when ready to", "whenever you're ready", "whenever you are ready", "whenever ready"])
        || has_any(&opt_l, &["when ready", "whenever ready", "is free", "is ready", "are ready", "ready to resume", "ready to run", "ready to start", "snapshots ready", "colab free", "gpu free", "resume later", "unpark", "start when", "resume once"])
        || (matches!(opt_l.trim(), "resume" | "resume now" | "ready") && passive_wait);
    if explicit_park || (!human_blocker && (passive_cta || (passive_wait && compute_or_window))) {
        return Some("Rejected passive Waiting-on-you placeholder: `Waiting on you` is strictly for active owner decisions or genuine human-only actions right now (never a parking lot or 'click when ready' reminder). Either park this task silently with `end_tasks(status=\"parked\", ...)` (sets `idle` with zero `Waiting on you` badge and zero owner notification), or declare a shared resource dependency (`writes: [\"gpu:colab\"]`) / `depends_on` so Hive defers it in `waiting_on` and auto-wakes silently when the upstream task finishes.".into());
    }
    None
}
