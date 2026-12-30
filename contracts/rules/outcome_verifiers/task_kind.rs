//! UI/visual task classification, deliverable detection, and passive `Waiting on you` rejection.

use super::spec_clauses::{
    classify_before_after_clauses, clause_excludes_ui, clause_has_ui_surface, clause_tokens,
    clean_spec, is_deliverable_verb, is_screenshot_input_reference, is_unambiguous_ui_word,
    spec_explicitly_excludes_ui, BeforeAfterKind, CleanedSpec,
};
use super::visual::has_ascii_word_ci;

fn is_backend_only_word(w: &str) -> bool {
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    matches!(b, "rust" | "server" | "backend" | "verifier" | "scheduler" | "orchestrator" | "worker" | "harness" | "hook" | "planner" | "database" | "sqlite" | "sql" | "migration" | "schema" | "endpoint" | "graphql" | "cli" | "cargo" | "clippy" | "parser" | "detector" | "classifier" | "mcp" | "gate" | "deterministically" | "python" | "unittest" | "pytest" | "mypy" | "ruff" | "golang" | "daemon" | "webhook" | "cron" | "grpc" | "protobuf" | "serializer" | "deserializer" | "tokenizer" | "normalizer" | "phoneme" | "ipa" | "g2p" | "regex" | "algorithm" | "delivery" | "queued" | "latency" | "wakeup" | "polling" | "poll" | "retry" | "dispatch" | "timeout" | "deadlock" | "race" | "heartbeat" | "transport" | "protocol" | "backlog" | "ingestion")
}

fn is_strict_backend_noun(clause: &str, toks: &[String]) -> bool {
    toks.iter().any(|w| matches!(w.as_str(), "endpoint" | "endpoints" | "graphql" | "migration" | "migrations" | "database" | "sql" | "schema" | "verifier" | "verifiers" | "unittest" | "pytest"))
        || ["rest api", "unit test", "cli flag"].iter().any(|p| clause.contains(p))
}

fn has_backend_only_clause(clause: &str, toks: &[String]) -> bool {
    toks.iter().any(|w| is_backend_only_word(w))
        || [".rs", ".py", "end_tasks", "rules.json", "habit miner", "preference detection", "model routing", "model selection", "rest api", "unit test", "rule engine"].iter().any(|p| clause.contains(p))
}

fn is_backend_gate_meta_task(title_low: &str, raw_quote_low: &str, has_fe_path: bool) -> bool {
    if has_fe_path { return false; }
    let has_meta = [
        "end_tasks", "end_turn", "gates.rs", "verifiers.rs", "outcome_verifiers", "rules.json",
        "completion gate", "verifier gate", "visual-proof gate", "visual proof gate", "screenshot gate",
    ].iter().any(|k| title_low.contains(k) || raw_quote_low.contains(k));
    let has_verb = ["enforce", "deterministically", "reject ", "block ", "gate ", "gates ", "verifier", "false positive", "fix "].iter().any(|k| title_low.contains(k));
    has_meta && (has_verb || has_backend_only_clause(title_low, &clause_tokens(title_low)))
}

fn is_non_visual_qa_or_rule_task(title_low: &str) -> bool {
    let t = title_low.trim();
    let is_meta = ["save rule", "add rule", "record rule", "update rule", "save preference", "record preference", "answer ", "explain ", "clarify ", "confirm whether", "check whether", "advise on ", "deep audit ", "audit "].iter().any(|p| t.starts_with(p));
    let mutates_ui = ["implement ", "fix ", "redesign ", "build ", "polish ", "capture ", "mockup ", "render ", "visual", "screenshot"].iter().any(|k| t.contains(k));
    is_meta && !mutates_ui
}

fn has_positive_fe_path(spec: &CleanedSpec) -> bool {
    spec.path_clauses.iter().filter(|(_, t)| !clause_excludes_ui(t)).any(|(c, _)| {
        c.split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'' | '!' | '?' | '`'))
            .map(|tok| tok.trim_end_matches(['.', ':']))
            .any(|tok| {
                tok.contains("product-design/") || tok.contains("apps/ui/src/") || tok.contains("apps/ui/web/")
                    || [".html", ".htm", ".css", ".scss", ".less", ".svelte", ".tsx", ".jsx", ".vue", ".swift", ".xaml"]
                        .iter().any(|ext| tok.ends_with(ext) && tok.len() > ext.len() && tok.as_bytes()[tok.len() - ext.len() - 1].is_ascii_alphanumeric())
            })
    })
}

fn has_backend_quote_marker(spec: &CleanedSpec) -> bool {
    spec.path_clauses.iter().any(|(c, t)| {
        t.iter().any(|w| matches!(w.as_str(), "pytest" | "unittest"))
            || [".rs", ".py", "cloud/server/", "cloud/rules/", "system/server/", "contracts/rules/", "harness/cli/", "cargo test", "cargo clippy", "go test"].iter().any(|k| c.contains(k))
    })
}

fn clause_has_non_input_screenshot(toks: &[String]) -> bool {
    toks.iter().enumerate().any(|(i, w)| matches!(w.as_str(), "screenshot" | "screenshots") && !is_screenshot_input_reference(toks, i))
}

fn clause_has_direct_visual_deliverable(clause: &str, toks: &[String]) -> bool {
    let phrase_hit = [
        "visual proof", "screenshot proof", "visual verification", "visually verify", "verify visually",
        "visual qa", "visual inspection", "visual check", "screenshot verification", "screen recording",
        "screen capture", "record video", "record a video", "render preview", "render a preview",
        "screenshots in the outcome", "screenshots in outcome", "ui screenshot", "ui screenshots",
        "mobile screenshot", "desktop screenshot", "viewport screenshot", "live screenshot",
    ].iter().any(|p| clause.contains(p));
    phrase_hit || toks.iter().enumerate().any(|(i, w)| {
        is_deliverable_verb(w) && ((i + 1)..(i + 5).min(toks.len())).any(|j| {
            let n = toks[j].as_str();
            (matches!(n, "screenshot" | "screenshots") && !is_screenshot_input_reference(toks, j))
                || matches!(n, "screencast" | "recording")
                || (n == "preview" && matches!(w.as_str(), "render" | "show" | "attach" | "include" | "provide" | "embed"))
        })
    })
}

fn clauses_have_ui_or_visual_word(clauses: &[(String, Vec<String>)]) -> bool {
    clauses.iter().any(|(_, t)| t.iter().enumerate().any(|(i, w)| matches!(w.as_str(), "ui" | "visual" | "preview") || (matches!(w.as_str(), "screenshot" | "screenshots") && !is_screenshot_input_reference(t, i))))
}

/// True when `title`/`quote` explicitly asks for Before & After visual/UI/screenshot proof.
pub fn requests_before_after_visual(title: &str, quote: &str) -> bool {
    let spec = clean_spec(title, quote);
    let has_fe_path = has_positive_fe_path(&spec);
    if is_backend_gate_meta_task(&spec.title_low, &spec.raw_quote_low, has_fe_path) || is_non_visual_qa_or_rule_task(&spec.title_low) || spec_explicitly_excludes_ui(&spec) { return false; }
    let pos_title: Vec<(String, Vec<String>)> = spec.title_clauses.into_iter().filter(|(_, t)| !clause_excludes_ui(t)).collect();
    let mut pos_all = pos_title.clone();
    pos_all.extend(spec.quote_clauses.into_iter().filter(|(_, t)| !clause_excludes_ui(t)));
    let ba = classify_before_after_clauses(&pos_all);
    let (has_vis_ba, has_ambig_ba) = (ba.contains(&BeforeAfterKind::Visual), ba.contains(&BeforeAfterKind::Ambiguous));
    if !has_vis_ba && !has_ambig_ba { return false; }
    let title_backend = pos_title.iter().any(|(c, t)| has_backend_only_clause(c, t));
    let title_has_ui = pos_title.iter().any(|(_, t)| t.iter().any(|w| is_unambiguous_ui_word(w)))
        || (!title_backend && (pos_title.iter().any(|(c, t)| clause_has_ui_surface(c, t)) || clauses_have_ui_or_visual_word(&pos_title)));
    if has_vis_ba { return title_has_ui || has_fe_path || !title_backend; }
    let has_signal = has_fe_path || pos_all.iter().any(|(c, t)| clause_has_ui_surface(c, t) || clause_has_non_input_screenshot(t) || t.iter().any(|w| matches!(w.as_str(), "visual" | "preview" | "rendered" | "screen" | "screens" | "snapshot" | "ui" | "desktop" | "mobile")));
    has_signal && !pos_title.iter().any(|(c, t)| is_strict_backend_noun(c, t)) && (title_has_ui || has_fe_path || !title_backend)
}

/// True when `title`/`quote` explicitly requests visual/screenshot/preview deliverables in the outcome.
pub fn requests_visual_deliverable(title: &str, quote: &str) -> bool {
    let spec = clean_spec(title, quote);
    let has_fe_path = has_positive_fe_path(&spec);
    if is_backend_gate_meta_task(&spec.title_low, &spec.raw_quote_low, has_fe_path) || is_non_visual_qa_or_rule_task(&spec.title_low) || spec_explicitly_excludes_ui(&spec) { return false; }
    let pos_title: Vec<(String, Vec<String>)> = spec.title_clauses.iter().filter(|(_, t)| !clause_excludes_ui(t)).cloned().collect();
    let title_backend = pos_title.iter().any(|(c, t)| has_backend_only_clause(c, t));
    let title_has_ui = pos_title.iter().any(|(_, t)| t.iter().any(|w| is_unambiguous_ui_word(w)))
        || (!title_backend && (pos_title.iter().any(|(c, t)| clause_has_ui_surface(c, t)) || clauses_have_ui_or_visual_word(&pos_title)));
    if pos_title.iter().any(|(c, t)| clause_has_direct_visual_deliverable(c, t)) && !pos_title.iter().any(|(c, t)| is_strict_backend_noun(c, t)) { return true; }
    if !title_has_ui && !has_fe_path && (title_backend || has_backend_quote_marker(&spec)) { return false; }
    let mut pos_all = pos_title;
    pos_all.extend(spec.quote_clauses.iter().filter(|(_, t)| !clause_excludes_ui(t)).cloned());
    if pos_all.iter().any(|(c, t)| clause_has_direct_visual_deliverable(c, t)) { return true; }
    let ba = classify_before_after_clauses(&pos_all);
    if ba.contains(&BeforeAfterKind::Visual) { return true; }
    let has_ui = title_has_ui || has_fe_path || pos_all.iter().any(|(c, t)| clause_has_ui_surface(c, t));
    let has_verify = ba.contains(&BeforeAfterKind::Ambiguous)
        || pos_all.iter().any(|(c, t)| clause_has_non_input_screenshot(t) || ["rendered ui", "rendered view", "rendered page", "rendered layout", "live preview", "visual review", "visual audit", "visual diff", "visually", "390px", "mobile and desktop", "desktop and mobile"].iter().any(|k| c.contains(k)));
    has_ui && has_verify && !pos_all.iter().any(|(c, t)| is_strict_backend_noun(c, t))
}

fn is_frontend_ui_diff_path(rel: &str) -> bool {
    let low = rel.trim().to_ascii_lowercase();
    if low.is_empty() || [".test.", ".spec.", "_test.", "/tests/"].iter().any(|t| low.contains(t)) { return false; }
    [".css", ".scss", ".less", ".html", ".htm", ".svelte", ".tsx", ".jsx", ".vue", ".swift", ".xaml"].iter().any(|e| low.ends_with(e))
        || ((low.starts_with("product-design/web/") || low.starts_with("apps/ui/web/")) && low.ends_with(".js"))
}

/// True when the task changes a UI/layout/visual surface (via frontend UI files in `outcome_diff`/`touched_paths`
/// OR positive UI keywords in a non-backend-only, non-UI-excluded task spec).
pub fn is_ui_visual_task_with_touched(title: &str, quote: &str, outcome_diff: &str, touched_paths: &[String]) -> bool {
    let mut diff_files: Vec<&str> = outcome_diff.lines().filter_map(|l| l.strip_prefix("+++ b/").map(str::trim)).filter(|p| !p.is_empty()).collect();
    for p in touched_paths { let t = p.trim(); if !t.is_empty() { diff_files.push(t); } }
    let spec = clean_spec(title, quote);
    let has_fe_path = has_positive_fe_path(&spec);
    if is_backend_gate_meta_task(&spec.title_low, &spec.raw_quote_low, has_fe_path) || (diff_files.is_empty() && is_non_visual_qa_or_rule_task(&spec.title_low)) || spec_explicitly_excludes_ui(&spec) { return false; }
    let pos_title: Vec<(String, Vec<String>)> = spec.title_clauses.iter().filter(|(_, t)| !clause_excludes_ui(t)).cloned().collect();
    let pos_quote: Vec<(String, Vec<String>)> = spec.quote_clauses.iter().filter(|(_, t)| !clause_excludes_ui(t)).cloned().collect();
    let title_backend = pos_title.iter().any(|(c, t)| has_backend_only_clause(c, t));
    let title_has_ui = pos_title.iter().any(|(_, t)| t.iter().any(|w| is_unambiguous_ui_word(w)))
        || (!title_backend && (pos_title.iter().any(|(c, t)| clause_has_ui_surface(c, t)) || pos_title.iter().any(|(_, t)| t.iter().any(|w| matches!(w.as_str(), "ui" | "visual")))));
    if title_backend && !title_has_ui && !has_fe_path { return false; }
    if diff_files.iter().any(|p| is_frontend_ui_diff_path(p)) { return true; }
    if !diff_files.is_empty() && !title_has_ui && !has_fe_path { return false; }
    if !title_has_ui && !has_fe_path && (title_backend || has_backend_quote_marker(&spec)) { return false; }
    let has_ui = title_has_ui || has_fe_path || pos_quote.iter().any(|(c, t)| clause_has_ui_surface(c, t));
    has_ui && !pos_title.iter().any(|(c, t)| is_strict_backend_noun(c, t))
}

/// True when the task changes a UI/layout/visual surface (via UI keywords in non-backend-only spec OR frontend UI files in `outcome_diff`).
pub fn is_ui_visual_task(title: &str, quote: &str, outcome_diff: &str) -> bool {
    is_ui_visual_task_with_touched(title, quote, outcome_diff, &[])
}

fn has_any(hay: &str, needles: &[&str]) -> bool { needles.iter().any(|n| hay.contains(n)) }

/// Deterministically rejects passive/parked `Waiting on you` placeholders (<= 1 option and no real
/// interactive multi-choice/input `fields`) that park work, wait on shared compute/another project/time window,
/// or tell the owner to "click when ready" instead of asking for an active owner decision right now.
pub fn check_passive_waiting_placeholder(why: &str, need: &str, options: &[serde_json::Value], fields: &[serde_json::Value]) -> Option<String> {
    let personal = std::env::var("HIVE_PERSONAL_GATES").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let extra_kws = std::env::var("HIVE_EXTRA_COMPUTE_KEYWORDS").unwrap_or_default();
    check_passive_waiting_placeholder_with_config(why, need, options, fields, personal, &extra_kws)
}

pub(super) fn check_passive_waiting_placeholder_with_config(why: &str, need: &str, options: &[serde_json::Value], fields: &[serde_json::Value], personal: bool, extra_compute_keywords: &str) -> Option<String> {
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
    let extra_kw_hit = extra_compute_keywords.split(',').map(str::trim).filter(|k| !k.is_empty()).any(|k| {
        let kl = k.to_ascii_lowercase();
        if kl.contains(' ') { all_l.contains(&kl) } else { has_ascii_word_ci(&all_l, &kl) }
    });
    let personal_ml_hit = personal && ["colab", "h100", "a100", "l4", "t4", "g4", "epoch", "epochs", "checkpoint", "notebook"].iter().any(|w| has_ascii_word_ci(&all_l, w));
    let compute_or_window = personal_ml_hit || extra_kw_hit
        || ["gpu", "cluster", "tomorrow", "tonight"].iter().any(|w| has_ascii_word_ci(&all_l, w))
        || has_any(&all_l, &["compute unit", "training", "fine-tun", "finetun", "another project", "other project", "other run", "upstream", "background job", "run finish", "job finish", "quota reset", "credits reset", "replenish", "days of", "hours of", "weeks of", "next week", "for later", "capacity"]);
    let passive_cta = has_any(&need_l, &["click below", "click when", "click whenever", "click once", "click to resume", "click to start", "click to unpark", "resume when", "resume whenever", "resume once", "resume later", "start when", "start whenever", "start once", "kick off when", "kick off once", "let me know when", "ping me when", "tell me when", "reply when", "reply once", "confirm once ", "when ready to", "whenever you're ready", "whenever you are ready", "whenever ready"])
        || has_any(&opt_l, &["when ready", "whenever ready", "is free", "is ready", "are ready", "ready to resume", "ready to run", "ready to start", "snapshots ready", "gpu free", "resume later", "unpark", "start when", "resume once"])
        || (personal && opt_l.contains("colab free"))
        || (matches!(opt_l.trim(), "resume" | "resume now" | "ready") && passive_wait);
    if explicit_park || (!human_blocker && (passive_cta || (passive_wait && compute_or_window))) {
        return Some("Rejected passive Waiting-on-you placeholder: `Waiting on you` is strictly for active owner decisions or genuine human-only actions right now (never a parking lot or 'click when ready' reminder). Either park this task silently with `end_tasks(status=\"parked\", ...)` (sets `idle` with zero `Waiting on you` badge and zero owner notification), or declare a shared resource dependency (`writes: [\"gpu:<name>\"]` / `device:<name>`) / `depends_on` so Hive defers it in `waiting_on` and auto-wakes silently when the upstream task finishes.".into());
    }
    None
}
