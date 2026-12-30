use super::outcome_hygiene::{
    contains_embedded_image, is_hollow_meta_stub, is_research_or_audit_task, strip_markdown_code,
};
use crate::rules::outcome_verifiers::{
    check_before_after_screenshots, is_ui_visual_task, requests_before_after_visual,
};

pub(in crate::rules) fn strip_quoted_examples(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '"' | '“') {
            let end_ch = if c == '“' { '”' } else { '"' };
            out.push(' ');
            while let Some(nx) = chars.next() {
                if nx == '\\' { let _ = chars.next(); continue; }
                if nx == end_ch || nx == '\n' { break; }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn has_direct_visual_phrase(low: &str) -> bool {
    const P: &[&str] = &[
        "capture screenshot", "capture a screenshot", "capture screenshots", "capture the screenshot",
        "take screenshot", "take a screenshot", "take screenshots", "take the screenshot",
        "attach screenshot", "attach a screenshot", "attach screenshots", "show screenshot", "show a screenshot",
        "show screenshots", "include screenshot", "include a screenshot", "include screenshots",
        "with screenshot", "with screenshots", "send screenshot", "send a screenshot", "share screenshot",
        "share screenshots", "ui screenshot", "ui screenshots", "mobile screenshot", "desktop screenshot",
        "viewport screenshot", "live screenshot", "before/after screenshot", "before and after screenshot",
        "record video", "record a video", "screen recording", "screen capture", "visual proof",
        "render preview", "render a preview", "screenshot proof", "screenshots in the outcome",
        "screenshots in outcome", "visual verification", "visually verify", "verify visually",
        "visual qa", "visual inspection", "visual check", "screenshot verification",
    ];
    let toks: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    P.iter().any(|p| low.contains(p))
        || toks.iter().enumerate().any(|(i, &w)| {
            matches!(w, "capture" | "take" | "attach" | "include" | "grab" | "record" | "render" | "show" | "send" | "share" | "provide" | "embed")
                && toks[i + 1..(i + 5).min(toks.len())].iter().any(|&n| matches!(n, "screenshot" | "screenshots" | "screencast" | "recording"))
        })
}

pub(in crate::rules) fn strip_attachment_wrappers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let t = line.trim_start();
        let tl = t.to_ascii_lowercase();
        if tl.starts_with("attachment:") { continue; }
        let mut rest = line;
        while let Some(pos) = rest.find('[') {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + 1..];
            let alow = after.to_ascii_lowercase();
            let is_wrap = alow.starts_with("image ") || alow.starts_with("attachment:") || alow.starts_with("file:");
            if is_wrap {
                if let Some(close) = after.find(']') {
                    out.push(' ');
                    rest = &after[close + 1..];
                    continue;
                }
            }
            out.push('[');
            rest = after;
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

fn requests_visual_deliverable(title: &str, quote: &str) -> bool {
    let clean_title = strip_attachment_wrappers(title);
    let clean_quote = strip_attachment_wrappers(quote);
    let title_low = strip_markdown_code(&clean_title).to_ascii_lowercase();
    let raw_quote = strip_markdown_code(&clean_quote);
    let raw_quote_low = raw_quote.to_ascii_lowercase();
    let has_frontend_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/"]
        .iter().any(|p| raw_quote_low.contains(p));
    if !has_frontend_path
        && ["end_tasks", "end_turn", "gates.rs", "verifiers.rs", "outcome_verifiers", "rules.json", "completion gate", "verifier gate"]
            .iter().any(|k| title_low.contains(k) || raw_quote_low.contains(k))
        && ["enforce", "deterministically", "reject ", "block ", "gate ", "gates ", "verifier"]
            .iter().any(|k| title_low.contains(k))
    {
        return false;
    }
    if has_direct_visual_phrase(&title_low) { return true; }
    const UI_CHANGE: &[&str] = &[
        "redesign", "ui cleanup", "visual cleanup", "visual redesign", "visual change", "visual polish",
        "layout redesign", "layout cleanup", "restyle", "styling", "stylesheet", "css", "sidebar",
        "navbar", "modal", "dialog", "card", "dashboard", "header", "footer", "button", "spacing",
        "alignment", "responsive", "theme", "typography", "component", "page layout", "ui layout",
        "frontend", "webview", "swiftui", "web ui", "mac ui", "ios ui", "mockup", "wireframe",
    ];
    const UI_VERIFY: &[&str] = &[
        "screenshot", "screenshots", "before/after", "before and after", "before & after", "rendered ui", "rendered view",
        "rendered page", "rendered layout", "live preview", "visual review", "visual audit",
        "visual diff", "visually", "390px", "mobile and desktop", "desktop and mobile",
    ];
    const BACKEND_TITLE: &[&str] = &[
        "rust", ".rs", "server", "backend", "verifier", "verifiers", "scheduler", "orchestrator",
        "worker", "workers", "harness", "hook", "planner", "habit miner", "preference detection",
        "model routing", "model selection", "database", "sqlite", "sql", "migration", "schema",
        "endpoint", "rest api", "graphql", "cli", "unit test", "cargo", "clippy", "rule engine",
        "parser", "detector", "classifier", "prompt", "prompts", "rules.json", "mcp",
    ];
    let title_has_ui = UI_CHANGE.iter().any(|k| title_low.contains(k))
        || ["screenshot", "video", "screencast", "visual", "preview", "ui ", " ui"].iter().any(|k| title_low.contains(k));
    let quote_no_examples = strip_quoted_examples(&raw_quote);
    let quote_lines_clean: String = quote_no_examples.lines().filter(|line| {
        let l = line.trim().to_ascii_lowercase();
        !l.starts_with("rules (") && !l.starts_with("- r") && !l.starts_with("context:")
            && !l.starts_with("project summary:") && !l.starts_with("subagent tracking")
            && !l.contains("e.g.") && !l.contains("for example") && !l.contains("false positive")
            && !l.contains("never hide") && !l.contains("do not hide") && !l.contains("visual proof check")
            && !l.contains("requests_visual_deliverable")
    }).collect::<Vec<_>>().join(" ");
    let quote_low = quote_lines_clean.to_ascii_lowercase();
    let is_backend_only = !title_has_ui && !has_frontend_path && (
        BACKEND_TITLE.iter().any(|k| title_low.contains(k))
        || [".rs", "cloud/server/", "cloud/rules/", "cargo test", "cargo clippy"].iter().any(|k| raw_quote.to_ascii_lowercase().contains(k))
    );
    if is_backend_only { return false; }
    let spec_low = format!("{title_low} {quote_low}");
    if has_direct_visual_phrase(&spec_low) { return true; }
    const BACKEND_ONLY: &[&str] = &["endpoint", "rest api", "graphql", "migration", "database", "sql", "schema", "verifier", "unit test", "cli flag"];
    let has_ui = title_has_ui || UI_CHANGE.iter().any(|k| spec_low.contains(k));
    let has_verify = UI_VERIFY.iter().any(|k| spec_low.contains(k));
    has_ui && has_verify && !BACKEND_ONLY.iter().any(|k| spec_low.contains(k))
}

fn requires_substantive_outcome(title: &str, quote: &str) -> bool {
    let raw = format!(" {} {} ", title.trim(), quote.trim());
    if raw.contains('?') { return true; }
    let low = raw.to_ascii_lowercase();
    const PHRASES: &[&str] = &[
        "why ", "how ", "what ", "which ", "when ", "where ", "does ", "is it ", "can we ", "should we ",
        "explain", "investigate", "research", "audit", "analyze", "analyse", "compare", "benchmark",
        "measure", "find out", "figure out", "root cause", "diagnose", "diagnosis", "status of",
        "report on", "summarize", "summary of", "check ", "design ", "redesign", "propose", "proposal",
        "plan ", "architect", "architecture", "spec ", "draft", "review ", "recommend", "tradeoff",
        "trade-off", "options for", "rfc", "mockup", "wireframe",
        "fix ", "fixed ", "fixing ", "bug", "broken", "crash", "error", "fail", "regression",
        "latency", "issue", "defect", "stuck", "hang", "freeze", "leak", "wrong", "dropped",
        "false positive", "debug", "troubleshoot",
    ];
    PHRASES.iter().any(|p| low.contains(p))
}

fn outcome_has_visual_deliverable(outcome: &str, outcome_html: &str) -> bool {
    !outcome_html.trim().is_empty() || { let st = strip_markdown_code(outcome); contains_embedded_image(&st) || { let l = st.to_ascii_lowercase(); l.contains("<video") || l.contains("/api/files/") } }
}

fn distinctive_subject_tokens(text: &str) -> Vec<String> {
    const GEN: &[&str] = &["about", "above", "actually", "after", "again", "already", "also", "always", "around", "asked", "away", "back", "because", "been", "before", "being", "below", "best", "better", "between", "both", "build", "change", "changes", "check", "checked", "clean", "cleanly", "come", "coming", "complete", "completed", "confirm", "could", "create", "current", "currently", "does", "doing", "done", "down", "during", "each", "edit", "edited", "else", "ensure", "even", "ever", "every", "everything", "feel", "feels", "file", "files", "find", "fine", "finish", "finished", "first", "fixed", "fixing", "fixes", "from", "gave", "give", "given", "going", "good", "great", "handle", "have", "help", "helped", "here", "hers", "implement", "implemented", "improve", "into", "issue", "issues", "item", "items", "just", "keep", "kept", "knew", "know", "large", "last", "like", "little", "look", "looks", "made", "make", "making", "many", "maybe", "might", "mine", "more", "most", "much", "must", "need", "needed", "needs", "never", "next", "nice", "note", "only", "onto", "open", "other", "ours", "over", "part", "pass", "patch", "please", "pretty", "probably", "problem", "properly", "quite", "really", "remove", "removed", "report", "review", "right", "said", "same", "save", "says", "seem", "seems", "send", "should", "show", "showing", "since", "small", "some", "start", "started", "still", "stop", "stopped", "such", "sure", "take", "task", "tasks", "tell", "test", "testing", "tests", "than", "that", "their", "them", "then", "there", "these", "they", "thing", "things", "think", "this", "those", "thought", "through", "time", "told", "took", "tried", "trying", "turn", "under", "until", "update", "updated", "updating", "used", "using", "verify", "verified", "very", "want", "wanted", "well", "went", "were", "what", "when", "where", "which", "while", "whom", "whose", "will", "with", "within", "without", "work", "working", "works", "worse", "would", "write", "your"];
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|t| t.chars().count() >= 4 && !GEN.contains(t)).fold(Vec::new(), |mut out, t| { if !out.iter().any(|x| x == t) { out.push(t.to_string()); } out })
}

fn token_stem_matches(a: &str, b: &str) -> bool {
    if a == b { return true; }
    let (la, lb) = (a.chars().count(), b.chars().count());
    let min_l = la.min(lb);
    min_l >= 4 && (a.starts_with(b) || b.starts_with(a) || (la >= 6 && a.contains(b)) || (lb >= 6 && b.contains(a)) || { let sh = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count(); sh >= 5 || (sh >= 4 && min_l <= 6) })
}

/// Enforces generalized task-to-outcome alignment, plus opt-in Before & After UI screenshot enforcement when
/// `require_before_after_ui` is true (or always when the task explicitly requests before & after visual proof).
pub fn check_task_outcome_alignment_with_policy(title: &str, quote: &str, outcome: &str, outcome_html: &str, outcome_diff: &str, require_before_after_ui: bool) -> Option<String> {
    if requests_before_after_visual(title, quote) || (require_before_after_ui && is_ui_visual_task(title, quote, outcome_diff)) {
        if let Some(err) = check_before_after_screenshots(outcome, outcome_html) { return Some(err); }
    }
    let (spec, has_html, has_diff, has_visual) = (strip_attachment_wrappers(&format!("{title} {quote}")), !outcome_html.trim().is_empty(), !outcome_diff.trim().is_empty(), outcome_has_visual_deliverable(outcome, outcome_html));
    if requests_visual_deliverable(title, quote) && !has_visual { return Some("Task explicitly requested visual proof/screenshots, but the outcome contains no embedded image, video, `/api/files/...` link, or `outcome_html` preview. Capture and attach the visual deliverable (e.g. `![caption](/path/to/shot.png)`) or pause with `done=false` if visual capture is blocked.".into()); }
    if is_hollow_meta_stub(outcome) { return Some("Hollow meta-stub outcome rejected: write the verified findings, root cause, or concrete changes directly instead of a pointer like 'submitted via end_turn'.".into()); }
    if has_html || has_diff || has_visual { return None; }
    let out_trim = outcome.trim();
    if out_trim.is_empty() { return Some("Task outcome is empty; provide a concrete verified deliverable addressing what was specified in this task.".into()); }
    const FILLER: &[&str] = &["all", "applied", "addressed", "been", "bug", "changes", "checked", "clean", "cleanly", "complete", "completed", "done", "everything", "finished", "fixed", "go", "good", "handled", "has", "is", "issue", "it", "looks", "made", "now", "ready", "resolved", "set", "sorted", "successfully", "task", "the", "this", "to", "updated", "up", "was", "work", "working", "works", "wrapped"];
    let (out_words, spec_toks): (Vec<String>, Vec<String>) = (out_trim.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect(), distinctive_subject_tokens(&spec));
    let has_ref = out_trim.contains("```") || out_trim.contains("http://") || out_trim.contains("https://") || out_trim.contains("hive://");
    let short_qa = out_words.len() <= 10 && out_words.first().is_some_and(|w| matches!(w.as_str(), "yes" | "no" | "confirmed" | "correct" | "true" | "false"));
    if !has_ref && !spec_toks.is_empty() && requires_substantive_outcome(title, quote) {
        if out_words.len() < 4 && out_words.iter().all(|w| FILLER.contains(&w.as_str())) { return Some("Task outcome is generic filler without concrete details. State the verified result that addresses what was specified in this task.".into()); }
        let non_trivial = quote.split_whitespace().count() >= 8 || is_research_or_audit_task(title, quote) || [" why ", "diagnose", "diagnosis", "root cause", "explain "].iter().any(|k| format!(" {} ", title.to_ascii_lowercase()).contains(k));
        if non_trivial && spec_toks.len() >= 3 && !short_qa && out_words.len() < 6 { return Some("Task outcome is too sparse (< 6 real words) for a non-trivial task. State the concrete findings, root cause, or verified changes.".into()); }
    }
    if spec_toks.len() >= 3 && out_words.len() >= 6 && !short_qa && !spec_toks.iter().any(|st| out_words.iter().any(|ow| token_stem_matches(st, ow))) { return Some("Task outcome does not appear to address what was specified in this task (missing expected deliverable or subject match). Verify you are closing the right task with the requested deliverable.".into()); }
    None
}

/// Enforces generalized task-to-outcome alignment (default: `require_before_after_ui = false`).
pub fn check_task_outcome_alignment(title: &str, quote: &str, outcome: &str, outcome_html: &str, outcome_diff: &str) -> Option<String> {
    check_task_outcome_alignment_with_policy(title, quote, outcome, outcome_html, outcome_diff, false)
}

/// Detects single-instance defects and classifies them into a generalization category (`upstream_generator`, `algorithmic_rule`, `data_or_model_eval`, `shared_ui_surface`).
pub fn detect_single_instance_defect(title: &str, quote: &str) -> Option<&'static str> {
    let low = format!(" {} {} ", title.to_ascii_lowercase(), quote.to_ascii_lowercase());
    let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    const DW: &[&str] = &["fix", "fixing", "fixed", "bug", "defect", "wrong", "broken", "glitch", "incorrect", "misaligned", "mispronounced", "misparsed", "garbled", "corrupt", "corrupted", "clipped", "truncated", "overlapping", "overlap", "ugly", "blurry", "illegible", "unreadable", "missing", "stale", "outdated", "weird", "fails", "failing", "failed", "mismatch", "mismatched", "inconsistent", "hallucinated", "hallucinating", "nonsense", "awkward", "badly", "rejects", "falsely", "breaks", "drops", "dropped", "leaks", "leaking", "crash", "crashes", "flicker", "flickering", "desync", "race", "stuck"];
    const DP: &[&str] = &["not working", "doesn't match", "doesnt match", "looks wrong", "sounds wrong", "renders wrong", "false positive", "false negative", "bad description", "bad audio", "bad pronunciation", "bad glyph", "bad layout", "bad output"];
    if !words.iter().any(|w| DW.contains(w)) && !DP.iter().any(|p| low.contains(p)) { return None; }
    let hit = |ts: &[&str], ps: &[&str]| words.iter().any(|w| ts.contains(w)) || ps.iter().any(|p| low.contains(p));
    if hit(&["description", "descriptions", "summary", "summaries", "caption", "captions", "pronunciation", "phoneme", "phonemes", "tts", "audio", "voice", "speech", "translation", "translations", "generated", "generator", "pipeline", "synthesis", "synthesized", "etymology", "definition", "definitions", "glossary", "transcript", "metadata", "blurb", "template"], &["email template", "notification text", "markdown output", "pdf output", "generated description"]) { return Some("upstream_generator"); }
    if hit(&["filter", "filtering", "validation", "validator", "validate", "parser", "parsing", "parse", "matcher", "matching", "ranking", "ranker", "sorting", "routing", "router", "scoring", "score", "tokenizer", "tokenization", "formatter", "formatting", "normalizer", "normalization", "regex", "heuristic", "classifier", "classification", "dedup", "deduplication", "rule", "rules", "algorithm", "scheduler", "scheduling", "backoff", "throttle", "throttling", "verifier", "threshold", "cutoff"], &["state machine", "rate limit", "validation rule", "filter rule"]) { return Some("algorithmic_rule"); }
    if hit(&["record", "records", "entity", "entities", "entry", "entries", "dataset", "label", "labels", "annotation", "embedding", "embeddings", "prediction", "predictions", "inference", "eval", "evaluation", "benchmark", "corpus", "ingest", "ingestion", "backfill", "fixture"], &["model output", "seed data", "row #", "item #", "record #", "entry #"]) { return Some("data_or_model_eval"); }
    if hit(&["page", "modal", "dialog", "card", "banner", "tooltip", "popover", "sidebar", "navbar", "header", "footer", "table", "grid", "button", "badge", "pill", "dropdown", "menu", "form", "input", "view", "screen", "panel", "layout", "css", "style", "styling", "font", "glyph", "character", "icon", "svg", "chart", "preview", "component", "rendering", "render", "renders", "overflow", "clipping", "clipped", "truncation", "truncated", "legibility", "illegible", "spacing", "padding", "alignment", "misaligned", "contrast", "ui"], &["dark mode", "list item", "z-index"]) { return Some("shared_ui_surface"); }
    None
}

/// Flags blatant single-ID/single-item special-case conditionals added in non-test code files of a unified diff.
pub fn check_single_item_hardcode_diff(diff: &str) -> Option<String> {
    if diff.trim().is_empty() { return None; }
    const EXTS: &[&str] = &["rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "swift", "kt", "java", "svelte", "vue", "rb", "php", "c", "cpp", "cs"];
    const SKIP: &[&str] = &["test", "tests", "spec", "__tests__", "fixture", "mock", "bench", "config"];
    const KEYS: &[&str] = &["id", "item_id", "entity_id", "record_id", "entry_id", "user_id", "page_id", "slug", "glyph", "codepoint", "sku", "word", "entry", "record", "entity", "item"];
    const SAFE: &[&str] = &["", "0", "1", "-1", "default", "none", "null", "open", "done", "working", "needs", "queued", "idle", "dropped", "admin", "owner", "agent", "global", "error", "ok", "true", "false", "unknown", "other", "all"];
    let (mut cur_file, mut is_code) = (String::new(), false);
    for line in diff.lines() {
        if let Some(p) = line.strip_prefix("+++ b/") {
            cur_file = p.trim().into();
            let lp = cur_file.to_ascii_lowercase();
            is_code = cur_file.rsplit_once('.').is_some_and(|(_, e)| EXTS.contains(&e.to_ascii_lowercase().as_str())) && !lp.split(['/', '_', '.', '-']).any(|seg| SKIP.contains(&seg));
            continue;
        }
        let Some(added) = (is_code && !line.starts_with("+++")).then(|| line.strip_prefix('+').map(str::trim)).flatten() else { continue };
        if added.is_empty() || added.starts_with("//") || added.starts_with('#') || added.starts_with("/*") || added.starts_with('*') { continue; }
        let low = added.to_ascii_lowercase();
        let Some(ep) = ["if ", "if(", "elif ", "else if ", "case ", "when "].iter().any(|k| low.contains(k)).then(|| low.find("===").or_else(|| low.find("=="))).flatten() else { continue };
        let lhs = low[..ep].trim_end().rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or("");
        if !(KEYS.contains(&lhs) || lhs.ends_with("_id") || lhs.ends_with("_slug")) { continue; }
        let rhs = added[ep..].trim_start_matches('=').trim_start();
        let val = if let Some(q) = rhs.chars().next().filter(|&c| c == '"' || c == '\'') { rhs[1..].find(q).map(|e| rhs[1..1 + e].to_string()) } else { let n: String = rhs.chars().take_while(|c| c.is_ascii_digit()).collect(); (n.len() >= 2).then_some(n) };
        if val.is_some_and(|v| !SAFE.contains(&v.trim().to_ascii_lowercase().as_str())) {
            let snip: String = added.chars().take(90).collect();
            return Some(format!("Possible single-item special-case hardcode detected in `{cur_file}` (`{snip}`): verify whether this defect should be fixed upstream in the generator, template, or shared rule across the full population instead of patching one item."));
        }
    }
    None
}
