//! Pure-Rust deterministic rule verifiers (zero external regex crates).
//! Enforces universal HTML safety hygiene, opt-in compiled visual/prose/command checks,
//! plain-English rule auto-compilation, and root `rules.json`.

use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

pub use super::outcome_verifiers::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifierViolation {
    pub rule_id: String,
    pub file: String,
    pub line: usize,
    pub message: String,
}

/// Deterministically detects `git [-C ...] worktree (add|move|repair)` across chained shell commands.
pub fn is_worktree_cmd(cmd: &str) -> Option<&'static str> {
    for seg in cmd.split([';', '\n', '|', '&']) {
        let toks: Vec<&str> = seg.split_whitespace().collect();
        for (i, tok) in toks.iter().enumerate() {
            let t = tok.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')'));
            if t != "git" && !t.ends_with("/git") { continue; }
            let mut j = i + 1;
            while j < toks.len() {
                let a = toks[j];
                if matches!(a, "-C" | "-c" | "--git-dir" | "--work-tree") { j += 2; continue; }
                if a.starts_with('-') { j += 1; continue; }
                if a == "worktree" && toks.get(j + 1).is_some_and(|sub| matches!(*sub, "add" | "move" | "repair")) {
                    return Some("git worktree creation/modification is banned; work directly in the existing checkout");
                }
                break;
            }
        }
    }
    None
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.trim().strip_prefix('#').filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    match h.len() {
        3 => Some((u8::from_str_radix(&h[0..1], 16).ok()? * 17, u8::from_str_radix(&h[1..2], 16).ok()? * 17, u8::from_str_radix(&h[2..3], 16).ok()? * 17)),
        6 | 8 => Some((u8::from_str_radix(&h[0..2], 16).ok()?, u8::from_str_radix(&h[2..4], 16).ok()?, u8::from_str_radix(&h[4..6], 16).ok()?)),
        _ => None,
    }
}

/// WCAG 2.1 relative luminance in `[0.0, 1.0]` for `#rgb` / `#rrggbb`.
pub fn hex_relative_luminance(hex: &str) -> Option<f64> {
    let (r, g, b) = parse_hex_rgb(hex)?;
    let lin = |c: u8| { let v = c as f64 / 255.0; if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
    Some(0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b))
}

/// True when a hex color falls in the banned warm-yellow accent band (HSL hue 36..=68, S>=0.35, L>=0.25).
pub fn hex_is_banned_yellow(hex: &str) -> bool {
    let Some((ri, gi, bi)) = parse_hex_rgb(hex) else { return false };
    let (r, g, b) = (ri as f64 / 255.0, gi as f64 / 255.0, bi as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d < 1e-6 { return false; }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if (max - r).abs() < 1e-6 { ((g - b) / d) % 6.0 } else if (max - g).abs() < 1e-6 { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 } * 60.0;
    if h < 0.0 { h += 360.0; }
    (36.0..=68.0).contains(&h) && s >= 0.35 && l >= 0.25
}

pub(super) fn scan_hex_tokens(s: &str) -> Vec<&str> {
    let (mut out, bytes, mut i) = (Vec::new(), s.as_bytes(), 0);
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() { i += 1; }
            if matches!(i - start - 1, 3 | 6 | 8) { out.push(&s[start..i]); }
        } else { i += 1; }
    }
    out
}

/// Opt-in visual/aesthetic surface checks derived from active user rules.
/// Default enforces universal structural/CSP/XSS hygiene only (zero forced visual taste).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HtmlSurfacePolicy { pub dark_mode_only: bool, pub no_yellow_accent: bool, pub no_native_dropdown: bool, pub no_middle_dot: bool }

impl HtmlSurfacePolicy {
    /// Derives opt-in HTML visual checks from active user rules.
    pub fn from_rules(rules: &[Value]) -> Self {
        let mut p = Self::default();
        for r in rules {
            if r["noisy"] == true || r["active"].as_i64() == Some(0) { continue; }
            let ek = super::rule_when_obj(r).and_then(|o| o.get("check").and_then(|c| c.get("kind")).and_then(Value::as_str).map(str::to_string)).or_else(|| r["verifier_kind"].as_str().map(str::to_string)).unwrap_or_default();
            let kind = if !matches!(ek.trim(), "" | "rubric" | "guide" | "none") { ek.trim().to_ascii_lowercase() } else { r["text"].as_str().and_then(compile_verifier_for_rule).map(|(k, _)| k.to_string()).unwrap_or_default() };
            match kind.as_str() { "css_dark_mode" => p.dark_mode_only = true, "no_yellow_accent" => p.no_yellow_accent = true, "no_native_dropdown" => p.no_native_dropdown = true, "no_middle_dot" => p.no_middle_dot = true, _ => {} }
            if let Some(chk) = super::compiler::compile_single_rule_check(r) {
                match chk.kind {
                    super::compiler::CompiledCheckKind::DiffBan { ref literals, ban_yellow_hex, .. } => {
                        if ban_yellow_hex { p.no_yellow_accent = true; }
                        if literals.iter().any(|l| l.contains('·')) { p.no_middle_dot = true; }
                    }
                    super::compiler::CompiledCheckKind::DomAssert { ref forbidden_tags, ref forbidden_css, .. } => {
                        if forbidden_tags.iter().any(|t| t.to_ascii_lowercase().contains("<select")) { p.no_native_dropdown = true; }
                        if forbidden_css.iter().any(|c| { let cl = c.to_ascii_lowercase(); cl.contains("prefers-color-scheme") && cl.contains("light") }) { p.dark_mode_only = true; }
                    }
                    _ => {}
                }
            }
        }
        p
    }
}

fn attr_has_unsafe_uri(tlow: &str) -> bool {
    for attr in ["href=", "src=", "action=", "formaction="] {
        let mut pos = 0;
        while let Some(rel) = tlow[pos..].find(attr) {
            let a = tlow[pos + rel + attr.len()..].trim_start().trim_start_matches(['"', '\'']).trim_start();
            if a.starts_with("javascript:") || a.starts_with("vbscript:") || a.starts_with("data:text/html") { return true; }
            pos += rel + attr.len();
        }
    }
    false
}

/// Universal HTML safety & hygiene verifier (default policy: CSP/XSS & structural safety only).
pub fn check_html_surface(html: &str) -> Vec<String> { check_html_surface_with_policy(html, HtmlSurfacePolicy::default()) }

/// Evaluates universal HTML safety hygiene plus any opt-in aesthetic checks enabled in `policy`.
pub fn check_html_surface_with_policy(html: &str, policy: HtmlSurfacePolicy) -> Vec<String> {
    if html.trim().is_empty() { return vec![]; }
    let (mut errs, low) = (Vec::new(), html.to_ascii_lowercase());
    if policy.dark_mode_only && (low.contains("prefers-color-scheme: light") || low.contains("prefers-color-scheme:light")) { errs.push("Light-mode media query (`prefers-color-scheme: light`) violates active dark-mode rule.".into()); }
    if policy.no_native_dropdown && low.contains("<select") && !low.contains("@rule-exempt:hive.no-native-dropdowns") { errs.push("Raw `<select>` dropdown detected; use a custom popover dropdown per active UI rule.".into()); }
    let allow_yellow = !policy.no_yellow_accent || html.contains("@rule-exempt:hive.no-yellow-accents");
    let (mut i, bytes, len) = (0usize, html.as_bytes(), html.len());
    let (mut in_style, mut in_script, mut in_code, mut yellow_hit, mut light_bg_hit, mut middot_hit, mut unsafe_uri, mut base_tag, mut ext_cdn) = (false, false, false, Option::<String>::None, Option::<String>::None, false, false, false, false);
    let check_css_chunk = |chunk: &str, yellow_hit: &mut Option<String>, light_bg_hit: &mut Option<String>| {
        if !allow_yellow && yellow_hit.is_none() { if let Some(hx) = scan_hex_tokens(chunk).into_iter().find(|h| hex_is_banned_yellow(h)) { *yellow_hit = Some(hx.to_string()); } }
        if policy.dark_mode_only && light_bg_hit.is_none() {
            let clow = chunk.to_ascii_lowercase();
            for prop in ["background:", "background-color:"] {
                let mut pos = 0;
                while let Some(idx) = clow[pos..].find(prop) {
                    let val = chunk[pos + idx + prop.len()..].split([';', '}']).next().unwrap_or("");
                    if let Some(hx) = scan_hex_tokens(val).into_iter().find(|h| hex_relative_luminance(h).is_some_and(|lum| lum > 0.35)) { *light_bg_hit = Some(hx.to_string()); break; }
                    pos += idx + prop.len();
                }
                if light_bg_hit.is_some() { break; }
            }
        }
    };
    while i < len {
        if bytes[i] == b'<' {
            if html[i..].starts_with("<!--") { if let Some(e) = html[i + 4..].find("-->") { i += e + 7; continue; } break; }
            if let Some(end) = html[i + 1..].find('>') {
                let raw_tag = &html[i + 1..i + 1 + end];
                let tlow = raw_tag.trim().to_ascii_lowercase();
                let (closing, rest) = tlow.strip_prefix('/').map_or((false, tlow.as_str()), |r| (true, r.trim_start()));
                let name = &rest[..rest.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(rest.len())];
                let sc = tlow.ends_with('/');
                if !closing && !in_script && !in_style {
                    if !unsafe_uri && attr_has_unsafe_uri(&tlow) { unsafe_uri = true; }
                    if name == "base" { base_tag = true; }
                    if !ext_cdn && ((name == "script" && (tlow.contains("src=\"http") || tlow.contains("src='http") || tlow.contains("src=\"//") || tlow.contains("src='//"))) || (name == "link" && (tlow.contains("href=\"http") || tlow.contains("href='http") || tlow.contains("href=\"//") || tlow.contains("href='//")))) { ext_cdn = true; }
                    if policy.dark_mode_only || !allow_yellow { if let Some(sp) = tlow.find("style=") { check_css_chunk(&raw_tag[sp..], &mut yellow_hit, &mut light_bg_hit); } }
                }
                match name { "style" if !sc => in_style = !closing, "script" if !sc => in_script = !closing, "code" | "pre" if !sc => in_code = !closing, _ => {} }
                i += end + 2; continue;
            }
        }
        let next = html[i..].find('<').map(|p| i + p).unwrap_or(len);
        let chunk = &html[i..next];
        if in_style && (policy.dark_mode_only || !allow_yellow) { check_css_chunk(chunk, &mut yellow_hit, &mut light_bg_hit); }
        else if policy.no_middle_dot && !in_script && !in_code && !middot_hit && chunk.contains(" · ") { middot_hit = true; }
        i = next;
    }
    if ext_cdn { errs.push("External CDN scripts/stylesheets are blocked by the offline sandbox (`default-src 'none'`). Use inline JS/CSS.".into()); }
    if unsafe_uri { errs.push("Unsafe inline URI protocol (`javascript:` / `vbscript:` / `data:text/html`) is blocked for XSS safety.".into()); }
    if base_tag { errs.push("`<base>` tags are blocked in sandboxed HTML surfaces.".into()); }
    if in_script { errs.push("Unclosed `<script>` tag detected; fix malformed HTML markup.".into()); }
    if in_style { errs.push("Unclosed `<style>` tag detected; fix malformed HTML markup.".into()); }
    if let Some(hx) = light_bg_hit { errs.push(format!("Light background color `{hx}` violates active dark-mode surface luminance rule.")); }
    if let Some(hx) = yellow_hit { errs.push(format!("Yellow accent `{hx}` violates active no-yellow-accent rule.")); }
    if middot_hit && !html.contains("@rule-exempt:hive.no-middle-dot-ui") { errs.push("Middle-dot (` · `) UI separator detected in visible text; separate distinct labels with spacing or grouping.".into()); }
    errs
}

/// Blocks arbitrary "N-layer / N-tier / N-pillar" framing and numbered taxonomy labels outside code/URLs.
pub fn check_n_layer_framing(text: &str) -> Option<String> { check_no_n_layer_prose(text) }

fn has_causal_explanation(visible_low: &str) -> bool {
    const CAUSAL: &[&str] = &[
        "because", "due to", "caused by", "root cause:", "root cause is", "root cause was",
        "reason:", "happened because", "occurred because", "triggered by", "stems from",
        "stemmed from", "resulted from", "since ", "as a result of", "lack of", "lacked ",
        "had no ", "was missing", "were missing", "never checked", "never validated",
        "did not check", "didn't check", "failed to", "wasn't ", "weren't ", "skipped ",
        "ignored ", "matched ", "falsely ", "overwrote", "double-counted", "instead of",
        "only checked", "without checking", "without stripping", "grace period", "lag",
        "race condition", "deadlock", "timeout", "mismatch", "truncated", "overflow",
        "stale ", "leak", "unbounded", "missing ", "never stripped", "was counting",
        "counted ", "blocked ", "rejected ", "instructed ", "told agents", "prompted ",
    ];
    CAUSAL.iter().any(|c| visible_low.contains(c))
}

fn is_vague_details_stub(above_low: &str, above_words: usize) -> bool {
    if above_words == 0 { return true; }
    const POINTERS: &[&str] = &[
        "see details", "details below", "see below", "expand details", "in the details",
        "in details below", "full answer below", "full explanation below", "summary below",
        "expanded below", "root cause below",
    ];
    if above_words < 25 && POINTERS.iter().any(|p| above_low.contains(p)) { return true; }
    if above_words >= 12 { return false; }
    const STUB: &[&str] = &[
        "all", "applied", "audited", "checked", "clean", "cleanly", "complete", "completed",
        "details", "diagnosed", "done", "enforced", "explained", "finished", "fixed", "found",
        "guarded", "handled", "implemented", "investigated", "issue", "issues", "it", "resolved",
        "reviewed", "root", "cause", "see", "summary", "task", "the", "this", "updated", "verified",
        "and", "for", "of", "in", "below", "above", "now", "are", "is", "was", "been",
    ];
    let toks: Vec<&str> = above_low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    !toks.is_empty() && toks.iter().all(|w| STUB.contains(w))
}

/// Rejects hollow pointer/stub outcomes like `"submitted via end_turn"` or `"recorded in end_turn"`.
pub fn is_hollow_meta_stub(outcome: &str) -> bool {
    let clean = strip_markdown_code(outcome); let low = clean.to_ascii_lowercase();
    let trimmed = low.trim().trim_end_matches(['.', '!', ' ', '\t']); let words = prose_word_count(&clean);
    if words <= 14 && (contains_word_phrase(&low, "end_turn") || contains_word_phrase(&low, "end_tasks"))
        && ["submitted", "recorded", "saved", "logged", "posted", "sent", "delivered", "passed", "completed", "via", "in", "above", "below", "see", "done"].iter().any(|k| contains_word_phrase(&low, k)) { return true; }
    words <= 8 && !clean.contains("```") && !low.contains("/api/files/") && !low.contains("http")
        && matches!(trimmed, "see above" | "see below" | "see outcome" | "see details" | "details below" | "delivered above" | "submitted above" | "recorded above" | "done above" | "completed above")
}
/// True when `title`/`quote` asks for a research, audit, analysis, investigation, report, or recommendation.
pub fn is_research_or_audit_task(title: &str, quote: &str) -> bool {
    let raw_q = strip_markdown_code(&strip_attachment_wrappers(quote));
    let qlines: String = raw_q.lines().filter(|l| !["rules (", "- r", "context:", "project summary:", "subagent tracking"].iter().any(|p| l.trim().to_ascii_lowercase().starts_with(p))).collect::<Vec<_>>().join(" ");
    let check = |s: &str| {
        let low = s.to_ascii_lowercase();
        let ws: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        ws.iter().enumerate().any(|(i, &w)| {
            let (next, prev) = (ws.get(i + 1).copied().unwrap_or(""), i.checked_sub(1).and_then(|k| ws.get(k)).copied().unwrap_or(""));
            match w {
                "research" | "audit" | "analyze" | "analyse" | "investigate" | "recommend" | "recommendation" | "recommendations" => !matches!(next, "log" | "logs" | "table" | "schema" | "endpoint" | "tab" | "view") && !matches!(prev, "fix" | "fixing"),
                "report" => matches!(next, "on" | "about" | "findings" | "results") || matches!(prev, "audit" | "research" | "findings" | "status" | "write" | "generate"),
                _ => false,
            }
        })
    };
    let focused_quote = !qlines.contains(',') && qlines.split_whitespace().count() <= 14;
    check(title) || (focused_quote && check(&qlines))
}
/// Rejects research/audit/report outcomes that bury findings in `<details>` or omit linked follow-ups / fix confirmation.
pub fn check_research_outcome_actionability(title: &str, quote: &str, outcome: &str, has_db_followup: bool) -> Option<String> {
    if !is_research_or_audit_task(title, quote) { return None; }
    let clean = strip_markdown_code(outcome); let low = clean.to_ascii_lowercase();
    let vis = match find_tag_ci(&clean, &low, 0, "<details") { Some((i, _)) => &clean[..i], None => clean.as_str() };
    let (vis_low, vis_words) = (vis.to_ascii_lowercase(), prose_word_count(vis));
    if vis_words < 12 || is_vague_details_stub(&vis_low, vis_words) { return Some("Research/audit/report outcome must state substantive findings visibly outside `<details>` (>= 12 words) before closing Done.".into()); }
    const CONFIRM: &[&str] = &["no action required", "no action needed", "no follow-up", "no followup", "no further action", "no changes needed", "no changes required", "no fix needed", "nothing to change", "already fixed", "already resolved", "already implemented", "fixed in", "fixed by", "patched in", "resolved in", "implemented in", "verified working", "works as intended", "no defect found", "no issues found"];
    if has_db_followup || cites_task_id(&clean) || CONFIRM.iter().any(|c| vis_low.contains(c)) { return None; }
    Some("Research/audit/recommendation outcome cannot end in an unlinked prose dead-end: register follow-up task(s) via `add_tasks` and link `[Task title](hive://task/<id>)`, or explicitly confirm `fixed in ...` / `no action required` / `no follow-up needed`.".into())
}
/// Rejects outcomes that hide screenshots/images/videos or primary answers/root causes inside `<details>`,
/// or invert `<details>` by putting a wall of prose above a shorter collapsed block.
pub fn check_outcome_hygiene(text: &str) -> Option<String> {
    if is_hollow_meta_stub(text) { return Some("Hollow meta-stub outcome rejected: write the verified findings, root cause, or concrete changes directly instead of a pointer like 'submitted via end_turn'.".into()); }
    let clean = strip_markdown_code(text); let low = clean.to_ascii_lowercase();
    let (first_open, _) = find_tag_ci(&clean, &low, 0, "<details")?;
    let (above, mut bodies, mut pos) = (&clean[..first_open], Vec::new(), first_open);
    while let Some((_, oe)) = find_tag_ci(&clean, &low, pos, "<details") {
        let (mut d, mut cur) = (1usize, oe);
        let be = loop { match (find_tag_ci(&clean, &low, cur, "<details"), find_tag_ci(&clean, &low, cur, "</details")) {
            (Some((os, o2)), Some((cs, _))) if os < cs => { d += 1; cur = o2; }
            (_, Some((cs, ce))) => { d -= 1; if d == 0 { pos = ce; break cs; } cur = ce; }
            _ => { pos = clean.len(); break clean.len(); }
        }};
        bodies.push(&clean[oe..be]);
    }
    if bodies.iter().any(|b| contains_embedded_image(b) || b.to_ascii_lowercase().contains("<video")) { return Some("Do not hide screenshots or images inside `<details>`: place screenshots (`![caption](/api/files/...)`), videos, and primary visuals directly visible above `<details>`.".into()); }
    let above_words = prose_word_count(above);
    let details_words: usize = bodies.iter().map(|b| {
        let (bl, mut s, mut p) = (b.to_ascii_lowercase(), String::with_capacity(b.len()), 0usize);
        while let Some((ss, se)) = find_tag_ci(b, &bl, p, "<summary") { s.push_str(&b[p..ss]); p = find_tag_ci(b, &bl, se, "</summary").map_or(se, |(_, ce)| ce); }
        s.push_str(&b[p..]); prose_word_count(&s)
    }).sum();
    let above_low = above.to_ascii_lowercase();
    let above_has_visual = contains_embedded_image(above) || above_low.contains("<video");
    if details_words >= 12 && !above_has_visual && is_vague_details_stub(&above_low, above_words) {
        return Some("Do not hide primary answers, root causes, or key takeaways inside `<details>`: state the direct answer, root cause, and key findings visibly at the top, and reserve `<details>` strictly for long secondary logs or reference dumps.".into());
    }
    const HIDDEN_PRIMARY: &[&str] = &[
        "root cause", "why it happened", "why this happened", "key findings", "key takeaways",
        "main answer", "primary answer", "answer:", "tl;dr", "tldr", "diagnosis:",
        "recommendation:", "verdict:", "conclusion:",
    ];
    let details_has_primary = bodies.iter().any(|b| {
        let bl = b.to_ascii_lowercase();
        HIDDEN_PRIMARY.iter().any(|k| bl.contains(k))
    });
    if details_has_primary && !above_has_visual && (above_words < 20 || !has_causal_explanation(&above_low)) {
        return Some("Do not hide primary answers, root causes, or key takeaways inside `<details>`: put the direct answer, root cause, and fix visibly at the top, and reserve `<details>` strictly for secondary logs or raw reference dumps.".into());
    }
    ((above_words >= 75 && above_words > details_words) || above_words > 120).then(|| "Outcome is inverted: keep the top visible takeaway to 1-3 short scannable lines (no wall of prose above `<details>`), keep screenshots/visuals visible above `<details>`, and only use `<details>` for genuinely longer secondary technical reference (omit `<details>` when already brief).".into())
}

/// Checks outcome hygiene plus task-specific substance & research actionability guards.
pub fn check_outcome_hygiene_for_task_db(title: &str, quote: &str, outcome: &str, has_db_followup: bool) -> Option<String> {
    if let Some(err) = check_outcome_hygiene(outcome) { return Some(err); }
    let clean = strip_markdown_code(outcome); let low = clean.to_ascii_lowercase();
    let visible = match find_tag_ci(&clean, &low, 0, "<details") { Some((i, _)) => &clean[..i], None => clean.as_str() };
    let (vis_low, vis_words) = (visible.to_ascii_lowercase(), prose_word_count(visible));
    let spec_low = format!(" {} {} ", title.to_ascii_lowercase(), quote.to_ascii_lowercase());
    let is_why_or_diag = [" why ", "diagnose", "diagnosis", "root cause", "explain why", "explain how", "what caused", "investigate why", "figure out why", "trace why", "explain "].iter().any(|k| spec_low.contains(k));
    let is_fix_task = spec_low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| matches!(w, "fix" | "fixed" | "fixing" | "bug" | "defect" | "debug" | "crash" | "broken"));
    let hollow_diag_claim = ["diagnosed ", "investigated ", "found the root cause", "identified the root cause", "traced the root cause", "explained "].iter().any(|p| vis_low.contains(p))
        && [" and enforced", " and fixed", " and added", " and updated", " and guarded", " and patched", " and resolved", " and implemented", " and cleaned", " cleanly", " successfully", " the issue", " the bug"].iter().any(|s| vis_low.contains(s));
    if hollow_diag_claim && vis_words < 28 && !has_causal_explanation(&vis_low) {
        return Some("Outcome states a hollow diagnosis/fix summary without the concrete root cause. State the specific cause/mechanism (e.g. `because ...` / `caused by ...` / `Root cause: ...`) and concrete fix visibly at the top.".into());
    }
    if is_why_or_diag && !has_causal_explanation(&vis_low) && !(vis_words >= 18 && (outcome.contains('`') || outcome.contains("->") || outcome.contains('→') || vis_low.contains("fix:") || vis_low.contains("cause:"))) {
        return Some("Diagnosis/explanation outcome is missing a concrete root cause or reason. Explain why it happened (e.g. `because ...` / `due to ...` / `Root cause: ...`) and what concrete fix or behavior applies visibly at the top.".into());
    }
    if is_fix_task && hollow_diag_claim && !has_causal_explanation(&vis_low) {
        return Some("Fix outcome claims a diagnosis without explaining the root cause. State what caused the defect (`because ...` / `Root cause: ...`) and the concrete fix visibly at the top.".into());
    }
    check_research_outcome_actionability(title, quote, outcome, has_db_followup)
}
pub fn check_outcome_hygiene_for_task(title: &str, quote: &str, outcome: &str) -> Option<String> { check_outcome_hygiene_for_task_db(title, quote, outcome, false) }

/// Rejects `done=true` outcomes that admit an unresolved secret, API key, env var, or manual dashboard setup step still required from the owner.
pub fn check_unmet_owner_prereq(text: &str) -> Option<String> {
    const CLI_CMDS: &[&str] = &["wrangler secret put", "fly secrets set", "flyctl secrets set", "vercel env add", "gh secret set", "heroku config:set", "railway variables set"];
    const NOUNS: &[&str] = &["secret", "api key", "api_key", "secret_key", "access_token", "client_secret", "signing key", "private key", "env var", "environment variable", "credential", "webhook secret", "dns record", "cname"];
    const UNMET: &[&str] = &[
        "not yet set", "not set yet", "not yet configured", "not configured yet", "not yet added", "not added yet",
        "still missing", "is missing", "are missing", "missing from", "until the secret", "until the key", "until secret",
        "until you add", "until you set", "until you configure", "until configured", "until added", "until set",
        "falling back to", "falls back to", "fallback until", "you need to add", "you must add", "you'll need to add",
        "you will need to add", "must be added", "must be set", "needs to be added", "needs to be set", "needs to be configured",
    ];
    const RESOLVED: &[&str] = &[
        "already set", "already added", "already configured", "now set", "now configured", "verified live",
        "after owner added", "after you added", "added by owner", "blocks done", "rejects done", "prevents agents",
        "verifier", "regression test", "unit test", "completion gate",
    ];
    let raw_low = text.to_ascii_lowercase();
    for seg in raw_low.split(['\n', ';']).flat_map(|l| l.split(". ")) {
        let s = seg.trim();
        if s.is_empty() || RESOLVED.iter().any(|r| s.contains(r)) { continue; }
        if let Some(cmd) = CLI_CMDS.iter().find(|c| s.contains(**c)) {
            if !["ran ", "executed ", "completed ", "tested "].iter().any(|p| s.contains(p)) {
                return Some(format!("Unresolved owner setup prerequisite (`{cmd}`) detected in a `done=true` outcome: never silently ship behind a fallback or bury a required key/secret inside a Done card — either pause with `done=false` (`why`, `need`, exact dashboard/CLI steps) or create an explicit `assignee=\"owner\"` task via `add_tasks` first and state the exact required action at the top of your reply."));
            }
        }
        if let (Some(noun), Some(cue)) = (NOUNS.iter().find(|n| s.contains(**n)), UNMET.iter().find(|u| s.contains(**u))) {
            return Some(format!("Unresolved owner prerequisite (`{noun}` / `{cue}`) detected in a `done=true` outcome: never close as `done=true` while a required key, secret, or env setup is still missing — either pause with `done=false` (`why`, `need`, exact dashboard/CLI steps) or create an explicit `assignee=\"owner\"` task via `add_tasks` first and state the required action at the top of your reply."));
        }
    }
    None
}

fn cites_task_id(s: &str) -> bool {
    if s.contains("hive://task/") {
        if let Some(i) = s.find("hive://task/") {
            if s[i + 12..].bytes().next().is_some_and(|b| b.is_ascii_digit()) { return true; }
        }
    }
    let (b, mut i) = (s.as_bytes(), 0);
    while i < b.len() {
        if b[i] == b'#' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            if (i == 0 || !b[i - 1].is_ascii_alphanumeric()) && (j == b.len() || !b[j].is_ascii_alphanumeric()) && j > i + 1 && s[i + 1..j].parse::<u64>().is_ok_and(|n| n > 0) { return true; }
            i = j;
        } else { i += 1; }
    }
    false
}
fn strip_list_prefix(s: &str) -> (bool, &str) {
    let t = s.trim_start();
    for p in ["- ", "* ", "• ", "– ", "— "] {
        if let Some(r) = t.strip_prefix(p).map(str::trim_start) {
            return (true, r.strip_prefix("[ ] ").or_else(|| r.strip_prefix("[x] ")).or_else(|| r.strip_prefix("[X] ")).unwrap_or(r).trim_start());
        }
    }
    let d = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=3).contains(&d) { if let Some(r) = t[d..].strip_prefix(". ").or_else(|| t[d..].strip_prefix(") ")) { return (true, r.trim_start()); } }
    (false, t)
}
fn is_negated_deferred(low: &str) -> bool {
    const NEG: &[&str] = &["no deferred", "nothing deferred", "none deferred", "zero deferred", "not deferred", "without deferred", "no remaining deferred", "no untracked deferred", "no items deferred", "no future roadmap", "nothing left for later", "nothing saved for later", "nothing noted for later", "nothing parked for later", "all deferred items are tracked", "all deferred work is tracked", "already tracked"];
    let t = low.trim().trim_end_matches(['.', '!', ';', ':']).trim();
    t.is_empty() || matches!(t, "none" | "n/a" | "na" | "nothing" | "nil" | "-" | "—") || NEG.iter().any(|p| t.contains(p))
}
fn is_meta_or_tech_deferred(low: &str, check_tech: bool) -> bool {
    const META: &[&str] = &["completion gate", "deferred-work", "deferred work gate", "deferred work check", "deferred work detector", "deferred work tracking", "blocks untracked", "rejects untracked", "blocks done", "rejects done", "prevents agents", "verifier", "regression test", "check_deferred", "extract_untracked", "untracked deferred", "fixed deferred", "fix deferred", "fixing deferred", "resolved deferred", "removed deferred", "eliminated deferred"];
    const TECH: &[&str] = &["deferred rendering", "deferred shading", "deferred lighting", "deferred loading", "deferred execution", "deferred initialization", "deferred init", "deferred evaluation", "deferred binding", "deferred promise", "deferred signal", "deferred script", "deferred hydration", "deferred query", "deferred commit", "deferred write", "deferred deletion", "deferred cleanup", "deferred resolution", "deferred callback", "deferred state", "deferred value", "deferred job", "deferred dispatch", "deferred bug", "deferred-load"];
    META.iter().any(|p| low.contains(p)) || (check_tech && TECH.iter().any(|p| low.contains(p)))
}
fn match_deferred_label<'a>(detect_low: &str, readable: &'a str) -> Option<&'a str> {
    const PFX: &[&str] = &["follow-ups later:", "follow-up later:", "followup later:", "noted for later:", "saved for later:", "left for later:", "parked for later:", "deferred follow-ups:", "deferred follow-up:", "deferred items:", "deferred work:", "deferred for later:", "deferred to later:", "deferred:", "future roadmap:", "future work:", "future:", "next phase:", "todo later:", "to-do later:", "later:"];
    if is_meta_or_tech_deferred(detect_low, false) { return None; }
    PFX.iter().find(|p| detect_low.starts_with(**p)).map(|p| readable.get(..p.len()).filter(|h| h.eq_ignore_ascii_case(p)).map(|_| &readable[p.len()..]).or_else(|| readable.split_once(':').map(|(_, r)| r)).unwrap_or("").trim())
}
fn is_deferred_header(detect_raw: &str, low: &str, is_heading: bool) -> bool {
    if is_negated_deferred(low) || is_meta_or_tech_deferred(low, true) { return false; }
    const STRONG: &[&str] = &["noted for later", "saved for later", "left for later", "parked for later", "kept for later", "postponed for later", "postponed to later", "pushed to later", "future roadmap", "saved roadmap", "deferred roadmap", "todo later", "to-do later", "follow-up for later", "follow-ups for later", "followup for later", "for a later pass", "for a later phase", "for a later pr", "for a future pass", "for a future phase", "next phase (deferred", "future work (deferred", "roadmap (deferred", "(deferred)", "deferred for later", "deferred to later", "deferred to a later", "deferred to future", "deferred to next", "deferred items", "deferred tasks", "deferred follow-up", "deferred follow-ups", "deferred scope", "deferred enhancements", "deferred improvements", "deferred ideas", "intentionally deferred", "explicitly deferred"];
    if STRONG.iter().any(|p| low.contains(p)) { return true; }
    let t = detect_raw.trim();
    if is_heading || t.starts_with("**") || t.starts_with("__") || low.trim_end_matches(['*', '_', ')']).ends_with(':') {
        const CUES: &[&str] = &["future work", "future improvements", "future enhancements", "future items", "future tasks", "future follow-ups", "future phases", "later work", "later improvements", "later pass", "later phase", "parked items", "saved for future"];
        return low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "deferred") || CUES.iter().any(|p| low.contains(p));
    }
    false
}
fn has_conditional_future_work(low: &str) -> bool {
    if is_negated_deferred(low) || is_meta_or_tech_deferred(low, true) { return false; }
    let toks: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').filter(|t| !t.is_empty()).collect();
    if toks.len() < 3 { return false; }
    const DONE_START: &[&str] = &["added", "built", "changed", "checked", "cleaned", "closed", "completed", "configured", "confirmed", "created", "deployed", "documented", "enabled", "ensured", "executed", "finished", "fixed", "handled", "implemented", "improved", "installed", "landed", "made", "migrated", "moved", "patched", "prevented", "proved", "ran", "recorded", "refactored", "removed", "renamed", "repaired", "replaced", "resolved", "restored", "returned", "rewrote", "saved", "set", "shipped", "solved", "switched", "tested", "updated", "upgraded", "validated", "verified", "wired", "wrote"];
    const SYS: &[&str] = &[" now ", "already ", "auto-", "automatically", "was fixed", "was verified", "was tested", "is triggered", "triggers ", "fires ", "unblocks ", "resumes ", "closes ", "refreshes ", "runs when", "runs after", "verified that", "confirmed that", "ensures ", "hook ", "callback", "listener", "handler", "state machine", "previously", "tests pass", "checks pass", "passes ", "succeeds "];
    if DONE_START.contains(&toks[0]) || SYS.iter().any(|p| format!(" {low} ").contains(p)) { return false; }
    const ONCE_V: &[&str] = &["accumulates", "accumulate", "finishes", "finish", "completes", "complete", "lands", "land", "ships", "ship"];
    const AFTER_V: &[&str] = &["finishes", "finish", "completes", "complete"];
    toks.iter().enumerate().any(|(i, &w)| match w { "once" => toks[i + 1..(i + 13).min(toks.len())].iter().any(|t| ONCE_V.contains(t)), "after" => toks[i + 1..(i + 13).min(toks.len())].iter().any(|t| AFTER_V.contains(t)), _ => false })
}
fn split_html_line(line: &str) -> Vec<(String, bool, bool)> {
    if !line.contains('<') { return vec![(line.to_string(), false, false)]; }
    const TAGS: &[&str] = &["details", "summary", "br", "p", "div", "li", "ul", "ol", "b", "strong", "i", "em", "span", "a", "h1", "h2", "h3", "h4", "h5", "h6", "hr"];
    let (mut out, mut cur, mut sum, b, mut i) = (Vec::new(), String::new(), false, line.as_bytes(), 0usize);
    let flush = |out: &mut Vec<(String, bool, bool)>, cur: &mut String, s: bool| { if !cur.trim().is_empty() { out.push((std::mem::take(cur), s, false)); } };
    while i < b.len() {
        if b[i] == b'<' {
            if let Some(rel) = line[i + 1..].find('>') {
                let tlow = line[i + 1..i + 1 + rel].trim().to_ascii_lowercase();
                let (closing, rest) = tlow.strip_prefix('/').map_or((false, tlow.as_str()), |r| (true, r.trim_start()));
                let name = &rest[..rest.find(|c: char| c.is_ascii_whitespace() || c == '/').unwrap_or(rest.len())];
                if TAGS.contains(&name) {
                    match (name, closing) {
                        ("details", true) => { flush(&mut out, &mut cur, sum); sum = false; out.push((String::new(), false, true)); }
                        ("summary", c) => { flush(&mut out, &mut cur, c || sum); sum = !c; }
                        ("li", false) => { flush(&mut out, &mut cur, sum); cur.push_str("- "); }
                        ("details" | "br" | "p" | "div" | "ul" | "ol" | "hr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) => flush(&mut out, &mut cur, sum),
                        _ => {}
                    }
                    i += rel + 2; continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap(); cur.push(ch); i += ch.len_utf8();
    }
    if !cur.trim().is_empty() || out.is_empty() { out.push((cur, sum, false)); }
    out
}

/// Extracts concrete deferred / "noted for later" / future-roadmap items from a `done=true` outcome
/// that do not already cite a tracked Hive task ID (`#\d+`), ignoring code blocks, inline backticks, and meta-prose.
pub fn extract_untracked_deferred_items(outcome: &str) -> Vec<String> {
    let strip_em = |s: &str| s.replace("**", "").replace("__", "").replace('`', "");
    let strip_bt = |s: &str| { let (mut o, mut tk) = (String::with_capacity(s.len()), false); for c in s.chars() { if c == '`' { tk = !tk; o.push(' '); } else if !tk { o.push(c); } } o };
    fn strip_hdr(s: &str) -> (bool, &str) { let t = s.trim_start(); let n = t.bytes().take_while(|&b| b == b'#').count(); if (1..=6).contains(&n) { if let Some(r) = t[n..].strip_prefix(' ') { return (true, r.trim()); } } (false, t) }
    let (mut items, mut fence, mut in_sec, mut hdr, mut saw_child, mut saw_blank) = (Vec::new(), None::<char>, false, None::<(String, bool)>, false, false);
    let mut push_unique = |txt: String| {
        let c = strip_em(&txt).split_whitespace().collect::<Vec<_>>().join(" ").trim_matches([' ', ':', '-', '–', '—']).trim().to_string();
        if !c.is_empty() && !is_negated_deferred(&c.to_ascii_lowercase()) && !items.contains(&c) { items.push(c); }
    };
    let close_sec = |in_s: &mut bool, h: &mut Option<(String, bool)>, sc: &mut bool, push: &mut dyn FnMut(String)| {
        if *in_s && !*sc { if let Some((t, cited)) = h.take() { if !cited { push(t); } } }
        *in_s = false; *h = None; *sc = false;
    };
    for raw_line in outcome.lines() {
        let t = raw_line.trim_start();
        if let Some(fc) = fence { if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 { fence = None; } continue; }
        if let Some((fc, rest)) = t.strip_prefix("```").map(|r| ('`', r)).or_else(|| t.strip_prefix("~~~").map(|r| ('~', r))) { if !rest.contains(if fc == '`' { "```" } else { "~~~" }) { fence = Some(fc); } continue; }
        for (seg_raw, is_summary, closes_details) in split_html_line(raw_line) {
            if closes_details { close_sec(&mut in_sec, &mut hdr, &mut saw_child, &mut push_unique); saw_blank = false; continue; }
            let raw = seg_raw.trim();
            if raw.is_empty() { if in_sec { saw_blank = true; } continue; }
            let detect = strip_bt(raw);
            let detect_trim = detect.trim();
            if detect_trim.is_empty() { continue; }
            let (cited, (is_md_h, dh), (_, rh)) = (cites_task_id(raw), strip_hdr(detect_trim), strip_hdr(raw));
            let is_heading = is_md_h || is_summary;
            let ((is_list, db), (_, rb)) = if is_heading { ((false, dh), (false, rh)) } else { (strip_list_prefix(detect_trim), strip_list_prefix(raw)) };
            let (dlow, rplain) = (strip_em(db).trim().to_ascii_lowercase(), strip_em(rb));
            let rtrim = rplain.trim();
            if in_sec {
                if is_heading || (!is_list && saw_blank) { close_sec(&mut in_sec, &mut hdr, &mut saw_child, &mut push_unique); saw_blank = false; }
                else {
                    saw_child = true; saw_blank = false;
                    if !cited {
                        if let Some(tail) = match_deferred_label(&dlow, rtrim) { if !tail.is_empty() { push_unique(tail.to_string()); } }
                        else if !is_negated_deferred(&dlow) { push_unique(rtrim.to_string()); }
                    }
                    continue;
                }
            }
            if let Some(tail) = match_deferred_label(&dlow, rtrim) {
                if tail.is_empty() { in_sec = true; hdr = Some((rtrim.to_string(), cited)); saw_child = false; saw_blank = false; } else if !cited { push_unique(tail.to_string()); }
                continue;
            }
            if is_deferred_header(db, &dlow, is_heading) { in_sec = true; hdr = Some((rtrim.to_string(), cited)); saw_child = false; saw_blank = false; continue; }
            if !cited && has_conditional_future_work(&dlow) { push_unique(rtrim.to_string()); }
        }
    }
    close_sec(&mut in_sec, &mut hdr, &mut saw_child, &mut push_unique);
    items
}

/// Rejects vague back-references to invisible prior turns/reports/messages in `outcome` or `prompt_text`
/// when no clickable `hive://task/` or `/api/files/` link or full inline reviewable outcome is present.
pub fn check_dangling_review_pointer(outcome: &str, prompt_text: &str, has_rich_attachment: bool) -> Option<String> {
    let is_meta = |low: &str| ["dangling review pointer", "dangling pointer", "blocks dangling", "rejects dangling", "check_dangling_review_pointer", "prepare_pause_outcome", "completion gate", "verifier", "regression test", "unit test", "blocks 'see", "rejects 'see", "blocks \"see", "rejects \"see", "rejects vague back-reference", "prevents agents"].iter().any(|m| low.contains(m));
    let has_link = |s: &str| s.contains("hive://task/") || s.contains("/api/files/");
    let strip_bt = |s: &str| { let (mut o, mut tk) = (String::with_capacity(s.len()), false); for c in s.chars() { if c == '`' { tk = !tk; o.push(' '); } else if !tk { o.push(c); } } o };
    fn words(s: &str) -> Vec<&str> { s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect() }
    const EXACT_A: &[&str] = &["see the prior report", "see prior report", "see the previous report", "see previous report", "see the earlier report", "see earlier report", "in my previous message", "in my earlier message", "in my prior message", "in the previous message", "in the earlier message", "in the prior message", "in the previous turn", "in the prior turn", "in an earlier turn", "above in chat", "in chat above", "in the chat above", "earlier in chat", "earlier in the chat", "posted earlier above", "shared earlier above"];
    const PRIOR_PREPS: &[&str] = &["in the prior ", "in the previous ", "in the earlier ", "from the prior ", "from the previous ", "from the earlier ", "in my prior ", "in my previous ", "in my earlier "];
    let raw_lines: Vec<&str> = outcome.lines().collect();
    let mut fence = None::<char>;
    for (idx, &raw) in raw_lines.iter().enumerate() {
        let t = raw.trim_start();
        if let Some(fc) = fence { if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 { fence = None; } continue; }
        if let Some((fc, rest)) = t.strip_prefix("```").map(|r| ('`', r)).or_else(|| t.strip_prefix("~~~").map(|r| ('~', r))) { if !rest.contains(if fc == '`' { "```" } else { "~~~" }) { fence = Some(fc); } continue; }
        if has_link(raw) || (raw.trim_end().ends_with(':') && raw_lines[idx + 1..].iter().find(|l| !l.trim().is_empty()).is_some_and(|l| has_link(l))) { continue; }
        let low = strip_bt(raw).to_ascii_lowercase();
        if low.trim().is_empty() || is_meta(&low) { continue; }
        let gap_hit = PRIOR_PREPS.iter().any(|prep| {
            let mut off = 0;
            while let Some(rel) = low[off..].find(prep) {
                let pos = off + rel;
                if words(&low[pos + prep.len()..]).into_iter().take(12).any(|w| w == "above") || words(&low[..pos]).into_iter().rev().take(18).any(|w| matches!(w, "see" | "refer" | "check" | "listed" | "posted" | "shared")) { return true; }
                off = pos + prep.len();
            }
            false
        });
        if gap_hit || EXACT_A.iter().any(|p| low.contains(p)) {
            return Some("Dangling back-reference to a prior message/report in `outcome`: Hive's Task Detail view renders ONLY this task's own current `outcome` (there is no prior chat or report above). Include the complete reviewable drafts/details inline in `outcome`, link directly with `[Label](hive://task/<id>)` or `/api/files/<id>`, or omit `outcome` to keep the existing saved outcome intact.".into());
        }
    }
    if has_rich_attachment || has_link(outcome) || strip_markdown_code(outcome).trim().chars().count() >= 240 { return None; }
    let plow = strip_markdown_code(prompt_text).to_ascii_lowercase();
    if plow.trim().is_empty() || is_meta(&plow) || has_link(prompt_text) { return None; }
    let pcheck = ["options below", "option below", "choices below", "choice below", "buttons below", "button below", "error above"].iter().fold(plow.clone(), |acc, pat| acc.replace(pat, " "));
    const ARTIFACTS: &[&str] = &["review", "approve", "approval", "draft", "drafts", "form", "forms", "proposal", "proposals", "plan", "email", "emails", "outreach", "message", "messages", "report", "application", "applications"];
    const PRIOR_PTRS: &[&str] = &["prior report", "previous report", "earlier report", "earlier message", "previous message", "prior message", "earlier draft", "previous draft", "prior draft", "prior turn", "previous turn", "in chat"];
    if words(&plow).iter().any(|w| ARTIFACTS.contains(w)) && (words(&pcheck).iter().any(|&w| matches!(w, "above" | "below")) || PRIOR_PTRS.iter().any(|p| pcheck.contains(p))) {
        return Some("Prompt asks the owner to review/approve drafts or details referenced as above/below/prior, but this task has no full reviewable `outcome` attached (<240 chars and no HTML/diff/task link). Pass the complete reviewable drafts/details inline in `outcome` so the owner can read every word they are approving.".into());
    }
    None
}
pub fn strip_markdown_code(text: &str) -> String {
    let (mut out, mut fence) = (String::with_capacity(text.len()), None::<char>);
    for raw in text.lines() {
        let t = raw.trim_start();
        if let Some(fc) = fence { if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 { fence = None; } out.push('\n'); continue; }
        if let Some((fc, rest)) = t.strip_prefix("```").map(|r| ('`', r)).or_else(|| t.strip_prefix("~~~").map(|r| ('~', r))) { if !rest.contains(if fc == '`' { "```" } else { "~~~" }) { fence = Some(fc); } out.push('\n'); continue; }
        let line = if let Some(p) = raw.find("```") { if raw.matches("```").count() % 2 == 1 { fence = Some('`'); } &raw[..p] } else { raw };
        let mut tick = false; for ch in line.chars() { if ch == '`' { tick = !tick; out.push(' '); } else if !tick { out.push(ch); } } out.push('\n');
    }
    out
}
fn find_tag_ci(hay: &str, low: &str, mut pos: usize, tag: &str) -> Option<(usize, usize)> {
    while let Some(rel) = low[pos..].find(tag) {
        let (start, after) = (pos + rel, pos + rel + tag.len());
        if low.as_bytes().get(after).is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')) { return hay[after..].find('>').map(|e| (start, after + e + 1)); }
        pos = after;
    }
    None
}
fn md_image_end(s: &str, at: usize) -> Option<usize> {
    let cb = s[at + 2..].find("](").filter(|&c| !s[at + 2..at + 2 + c].contains('\n'))?;
    let u = at + 2 + cb + 2; let cp = s[u..].find(')')?;
    let tgt = &s[u..u + cp]; (!tgt.trim().is_empty() && !tgt.contains('\n')).then_some(u + cp + 1)
}
fn contains_embedded_image(s: &str) -> bool {
    let (low, mut p, mut m) = (s.to_ascii_lowercase(), 0usize, 0usize);
    while let Some(rel) = low[p..].find("<img") { let a = p + rel + 4; if low.as_bytes().get(a).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) { return true; } p = a; }
    while let Some(rel) = s[m..].find("![") { if md_image_end(s, m + rel).is_some() { return true; } m += rel + 2; }
    false
}
fn prose_word_count(s: &str) -> usize {
    let (mut out, mut i, b) = (String::with_capacity(s.len()), 0usize, s.as_bytes());
    while i < b.len() {
        if b[i] == b'!' && b.get(i + 1) == Some(&b'[') { if let Some(e) = md_image_end(s, i) { out.push(' '); i = e; continue; } }
        if b[i] == b'<' { if let Some(end) = s[i + 1..].find('>') { out.push(' '); i += end + 2; continue; } }
        let ch = s[i..].chars().next().unwrap(); out.push(ch); i += ch.len_utf8();
    }
    out.split_whitespace().filter(|t| !t.trim_matches(|c: char| !c.is_alphanumeric()).is_empty() && !t.starts_with("http://") && !t.starts_with("https://") && !t.starts_with("/api/files/")).count()
}
fn expand_braces(p: &str, budget: &mut usize) -> Vec<String> {
    let Some((l, r)) = (*budget > 0).then(|| p.find('{').zip(p.find('}')).filter(|(l, r)| l < r)).flatten() else { return vec![p.into()]; };
    let mut out = Vec::new();
    for alt in p[l + 1..r].split(',') { if *budget == 0 { break; } *budget -= 1; for rest in expand_braces(&format!("{}{}{}", &p[..l], alt.trim(), &p[r + 1..]), budget) { if !out.contains(&rest) { out.push(rest); } } }
    if out.is_empty() { vec![p.into()] } else { out }
}
fn footprints_overlap_atom(a: &str, b: &str) -> bool {
    let pfx = |d: &str, c: &str| c.strip_prefix(d).is_some_and(|r| r.starts_with('/') || r.starts_with(':'));
    if a.is_empty() || b.is_empty() { return false; }
    if a == b || matches!(a, "." | "*" | "**") || matches!(b, "." | "*" | "**") || pfx(a, b) || pfx(b, a) { return true; }
    let (ga, gb) = (a.contains(['*', '?']), b.contains(['*', '?']));
    fn base_of(p: &str) -> &str { p.split(['*', '?']).next().unwrap_or("").trim_end_matches(&['/', ':'][..]) }
    let is_dir = |p: &str| !p.contains(':') && !p.rsplit('/').next().unwrap_or("").contains('.');
    fn ext_of(p: &str) -> Option<&str> { p.rsplit('/').next().unwrap_or(p).rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && !e.contains(['*', '?'])) }
    if ga != gb { let (g, lit) = if ga { (a, b) } else { (b, a) }; let base = base_of(g); return super::glob_matches(g, lit) || (!base.is_empty() && (base == lit || pfx(lit, base) || (is_dir(lit) && pfx(base, lit)))); }
    if ga && gb { let (ba, bb) = (base_of(a), base_of(b)); return super::glob_matches(a, b) || super::glob_matches(b, a) || (!ba.is_empty() && !bb.is_empty() && (ext_of(a).is_none() || ext_of(b).is_none() || ext_of(a) == ext_of(b)) && (ba == bb || pfx(ba, bb) || pfx(bb, ba))); }
    false
}
/// Returns true when two normalized file, directory, glob, or symbolic resource footprints overlap.
pub fn footprints_overlap(a: &str, b: &str) -> bool {
    if !a.contains('{') && !b.contains('{') { return footprints_overlap_atom(a, b); }
    let (mut ba, mut bb) = (16usize, 16usize);
    expand_braces(a, &mut ba).iter().any(|x| expand_braces(b, &mut bb).iter().any(|y| footprints_overlap_atom(x, y)))
}

/// Extracts normalized lowercase web hosts (`www.` stripped) from URLs and bare web domains in `text`,
/// ignoring email addresses and source code filenames (e.g. `verifiers.rs`, `App.swift`, `utils.ts`).
pub fn extract_url_hosts(text: &str) -> Vec<String> {
    const WEB_TLDS: &[&str] = &[
        "com", "org", "net", "io", "ai", "dev", "app", "edu", "gov", "co", "uk", "de", "fr", "jp",
        "cn", "kr", "ca", "au", "me", "gg", "xyz", "cloud", "site", "tech", "info", "us", "tv",
        "so", "to", "pages", "workers", "run", "sh", "cc", "ly", "in", "eu", "nl", "ch", "se",
    ];
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | '`' | ',' | ';' | '!' | '?' | '*')) {
        let tok = raw.trim_matches(['.', ':', '-', '—', '–']);
        if tok.is_empty() { continue; }
        let low = tok.to_ascii_lowercase();
        let (has_scheme, cand) = if let Some(r) = low.strip_prefix("https://").or_else(|| low.strip_prefix("http://")) {
            (true, r)
        } else {
            if low.contains('@') { continue; }
            (false, low.as_str())
        };
        let auth = cand.split(['/', '?', '#']).next().unwrap_or("");
        let host = auth.rsplit('@').next().unwrap_or(auth).split(':').next().unwrap_or("").trim_end_matches('.');
        let host = host.strip_prefix("www.").unwrap_or(host);
        if !host.contains('.') || !host.bytes().any(|b| b.is_ascii_alphabetic()) { continue; }
        let labels: Vec<&str> = host.split('.').collect();
        let valid = labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        if !valid { continue; }
        let tld = *labels.last().unwrap_or(&"");
        if !has_scheme && !WEB_TLDS.contains(&tld) { continue; }
        let h = host.to_string();
        if !out.contains(&h) { out.push(h); }
    }
    out
}

/// Detects social SSO buttons (Google/GitHub/Apple/Microsoft/SSO) in `browser_read` output or element labels.
pub fn extract_sso_buttons_from_elements(elements_text: &str) -> Vec<String> {
    const PROVIDERS: &[&str] = &["google", "github", "apple", "microsoft"];
    const AUTH_CUES: &[&str] = &["sign in", "signin", "log in", "login", "continue with", "register", "sign up", "signup", "connect with", "authenticate", "oauth", "sso", "with google", "with github", "with apple", "with microsoft"];
    let mut out = Vec::new();
    for raw in elements_text.lines() {
        let t = raw.trim();
        if t.is_empty() { continue; }
        let label = if let Some(rest) = t.strip_prefix('[') {
            let Some((_, after)) = rest.split_once(']') else { continue };
            let after = after.trim();
            let role = after.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            if matches!(role.as_str(), "heading" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p") { continue; }
            if let (Some(q1), Some(q2)) = (after.find('"'), after.rfind('"')) { if q2 > q1 { after[q1 + 1..q2].trim() } else { after } } else { after }
        } else { t };
        if label.is_empty() || label.len() > 80 { continue; }
        let norm: String = label.to_ascii_lowercase().chars().map(|c| if matches!(c, '/' | '-' | '_') { ' ' } else { c }).collect();
        let has_prov = PROVIDERS.iter().any(|p| norm.contains(p));
        let has_auth = AUTH_CUES.iter().any(|a| norm.contains(a));
        let is_sso = (has_prov && has_auth) || (norm.contains("sso") && ["sign in", "signin", "log in", "login", "continue", "single sign"].iter().any(|a| norm.contains(a)));
        if is_sso && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(label)) { out.push(label.to_string()); }
    }
    out
}

/// Returns true when a pause reason, owner need, or owner task punts web-dashboard/browser actions
/// back to the owner without citing a genuine human-only blocker. When `untried_sso_available` is true,
/// email/password CAPTCHA or missing vault credentials do NOT excuse punting before trying social SSO.
pub fn check_manual_browser_punt_with_sso(text: &str, untried_sso_available: bool) -> bool {
    let low = text.to_ascii_lowercase();
    if low.trim().is_empty() { return false; }
    const HARD_HUMAN: &[&str] = &[
        "2fa", "two-factor", "mfa", "totp", "passkey", "touch id", "face id", "biometric",
        "authenticator", "sms code", "one-time code", "verification code", "security key",
        "kyc", "ssn", "social security", "ein", "tax id", "bank account", "routing number",
        "identity verification", "passport", "driver's license", "drivers license",
        "approve purchase", "confirm payment", "billing approval", "credit card",
        "safari extension returned", "extension offline", "extension disconnected", "browser_open failed",
    ];
    if HARD_HUMAN.iter().any(|k| low.contains(k)) { return false; }
    const SOFT_GATE: &[&str] = &[
        "captcha", "recaptcha", "hcaptcha", "turnstile", "verify you are human",
        "not in vault", "no saved login", "vault has no", "login failed", "after trying", "attempted browser_open",
    ];
    if !untried_sso_available && SOFT_GATE.iter().any(|k| low.contains(k)) { return false; }
    let hosts = extract_url_hosts(text);
    let has_portal_host = hosts.iter().any(|h| h.starts_with("dashboard.") || h.starts_with("dash.") || h.starts_with("console.") || h.contains("appstoreconnect"));
    if has_portal_host || low.contains("/settings/payment_methods") {
        return true;
    }
    let is_deploy_review_pause = !untried_sso_available
        && ["deploy", "production", "promote", "ship to prod", "go live", "release", "staging", "preview"].iter().any(|k| low.contains(k))
        && ["approv", "confirm", "ready to", "sign off", "sign-off", "go ahead", "proceed"].iter().any(|k| low.contains(k))
        && !["sign in", "sign into", "signin", "log in", "log into", "login", "register", "create account", "dashboard", "admin console", "cloud console", "developer portal", "app store connect", "play console"].iter().any(|k| low.contains(k));
    if is_deploy_review_pause { return false; }
    const SURFACES: &[&str] = &[
        "in safari", "safari tab", "open safari", "in chrome", "chrome tab", "in your browser", "browser tab",
        "dashboard", "admin console", "cloud console", "developer portal", "web portal", "payment methods",
        "app store connect", "play console", "stripe settings", "cloudflare settings", "account settings",
    ];
    const ACTIONS: &[&str] = &[
        "toggle ", "enable ", "turn on ", "turn off ", "click ", "open ", "opened ", "go to ",
        "navigate to ", "visit ", "sign in", "sign into", "signin", "log in", "log into", "login",
        "register", "create account", "create an account", "paste ", "copy ", "add the key", "add key",
        "set up ", "configure ", "flip ", "do not have your", "don't have your", "no access to your",
        "cannot access your", "can't access your", "manually ", "requires owner", "submit the form",
    ];
    (!hosts.is_empty() || SURFACES.iter().any(|t| low.contains(t))) && ACTIONS.iter().any(|a| low.contains(a))
}

/// Returns true when a pause reason, owner need, or owner task punts web-dashboard/browser actions
/// back to the owner without citing a genuine human-only blocker (CAPTCHA, 2FA/Passkey, KYC/bank/SSN,
/// or a prior failed browser/vault attempt).
pub fn check_manual_browser_punt(text: &str) -> bool { check_manual_browser_punt_with_sso(text, false) }

fn is_prohib_rule(low: &str) -> bool {
    ["never ", "do not ", "don't ", "must not ", "must never ", "forbid", "prohibit", "ban ", "no ", "avoid ", "replace "].iter().any(|p| low.contains(p))
}

/// Auto-compiles plain-English owner rules into deterministic built-in verifier metadata when saved.
pub fn compile_verifier_for_rule(text: &str) -> Option<(&'static str, Value)> {
    let low = text.to_ascii_lowercase();
    let prohib = is_prohib_rule(&low);
    if prohib && (low.contains("git worktree") || low.contains("worktree")) { return Some(("cmd_guard", json!({"deny": "git worktree"}))); }
    if low.contains("dark-mode only") || low.contains("strictly dark mode") || (low.contains("dark mode") && (low.contains("no light") || low.contains("ban light") || low.contains("never shift between dark mode and light"))) { return Some(("css_dark_mode", json!({"max_bg_luminance": 0.055}))); }
    if prohib && low.contains("yellow") { return Some(("no_yellow_accent", json!({"h_min": 36, "h_max": 68, "s_min": 0.35, "l_min": 0.25}))); }
    if prohib && (low.contains("middle-dot") || low.contains("middle dot")) { return Some(("no_middle_dot", json!({"separator": "·"}))); }
    if prohib && (low.contains("<select") || low.contains("nspopupbutton") || (low.contains("dropdown") && low.contains("default os"))) {
        let mut pats = vec!["<select", "NSPopUpButton"];
        if low.contains(".sheet(") { pats.push(".sheet("); }
        return Some(("no_native_dropdown", json!({"patterns": pats})));
    }
    if prohib && (low.contains("n-layer") || low.contains("n-tier") || (low.contains("3-layer") && low.contains("4-layer")) || (low.contains("3-tier") && low.contains("4-tier"))) { return Some(("no_n_layer_prose", json!({"nouns": ["layer", "tier", "pillar"]}))); }
    super::compiler::compile_verifier_metadata(text)
}

/// Loads repo-level `rules.json` (falling back to `.hive-rules.json` wrapped as `{"rules": [...]}`).
pub fn load_rules_json(repo_dir: &Path) -> Option<Value> {
    if let Ok(v) = std::fs::read_to_string(repo_dir.join("rules.json")).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()).ok_or(()) {
        if v["rules"].is_array() { return Some(v); }
    }
    if let Some(Value::Array(arr)) = std::fs::read_to_string(repo_dir.join(".hive-rules.json")).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()) {
        return Some(json!({"version": 1, "rules": arr}));
    }
    None
}

pub(super) fn git_added_lines(repo_dir: &Path, base_ref: &str) -> Vec<(String, usize, String)> {
    let out = Command::new("git").args(["-C", &repo_dir.to_string_lossy(), "diff", "--unified=0", base_ref, "--"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let (mut file, mut line_no, mut rows) = (String::new(), 0usize, Vec::new());
    for l in out.lines() {
        if let Some(p) = l.strip_prefix("+++ b/") { file = p.to_string(); }
        else if let Some(rest) = l.strip_prefix("@@ ") {
            if let Some(plus) = rest.split_whitespace().find(|t| t.starts_with('+')) { line_no = plus.trim_start_matches('+').split(',').next().unwrap_or("0").parse().unwrap_or(0); }
        } else if let Some(added) = l.strip_prefix('+').filter(|_| !l.starts_with("+++") && !file.is_empty()) {
            rows.push((file.clone(), line_no, added.to_string())); line_no += 1;
        }
    }
    rows
}

/// Evaluates declarative rules in `<repo>/rules.json` (`path_guard`, `diff_ban`, `file_budget`) against the git diff.
pub fn check_repo_rules_json(repo_dir: &Path, base_ref: &str) -> Vec<VerifierViolation> {
    check_repo_rules_json_scoped(repo_dir, base_ref, &[])
}

/// Evaluates `<repo>/rules.json` rules scoped to `scoped` relative/absolute paths when non-empty,
/// so parallel subagents never fail on sibling files edited concurrently in the same checkout.
pub fn check_repo_rules_json_scoped(repo_dir: &Path, base_ref: &str, scoped: &[String]) -> Vec<VerifierViolation> {
    let Some(doc) = load_rules_json(repo_dir) else { return vec![] };
    let Some(rules) = doc["rules"].as_array() else { return vec![] };
    let dir_s = repo_dir.to_string_lossy();
    let scope_set = if scoped.is_empty() {
        None
    } else {
        let (nf, cf) = (crate::normalize_rel_path(&dir_s), crate::normalize_rel_path(&crate::canonical_folder(&dir_s)));
        Some(
            scoped
                .iter()
                .map(|p| super::bloat::norm_scope_rel(&nf, &cf, p))
                .filter(|p| !p.is_empty())
                .collect::<std::collections::HashSet<_>>(),
        )
    };
    let in_scope = |rel: &str| scope_set.as_ref().is_none_or(|s| s.contains(&crate::normalize_rel_path(rel)));
    let changed: Vec<String> = super::diff_files_from(&dir_s, base_ref).into_iter().filter(|f| in_scope(f)).collect();
    if changed.is_empty() {
        return vec![];
    }
    let added: Vec<(String, usize, String)> = git_added_lines(repo_dir, base_ref).into_iter().filter(|(f, _, _)| in_scope(f)).collect();
    let mut violations = Vec::new();
    for rule in rules {
        if rule["severity"].as_str().unwrap_or("block") != "block" {
            continue;
        }
        let evs: Vec<&str> = rule["when"]["events"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !evs.is_empty() && !evs.iter().any(|e| matches!(*e, "stop" | "pre_commit" | "ci")) {
            continue;
        }
        let id = rule["id"].as_str().unwrap_or("repo.rule").to_string();
        let summary = rule["summary"].as_str().unwrap_or("").to_string();
        let exempt_ok = rule["exempt_tag"].as_bool().unwrap_or(false);
        let diff_glob = rule["when"]["diff_glob"].as_str().unwrap_or("*");
        let check = &rule["check"];
        match check["kind"].as_str().unwrap_or("") {
            "path_guard" => {
                for g in check["deny_write_globs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    for f in &changed {
                        if super::glob_matches(g, f) || g.strip_prefix("**/").is_some_and(|s| super::glob_matches(s, f)) {
                            violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: 0, message: summary.clone() });
                        }
                    }
                }
            }
            "diff_ban" => {
                let lits: Vec<&str> = check["added_literals"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let ban_yellow = check["ban_yellow_hex"].as_bool().unwrap_or(false);
                for (f, ln, txt) in &added {
                    if !super::glob_matches(diff_glob, f) && !diff_glob.strip_prefix("**/").is_some_and(|s| super::glob_matches(s, f)) {
                        continue;
                    }
                    if exempt_ok && txt.contains(&format!("@rule-exempt:{id}")) {
                        continue;
                    }
                    let low = txt.to_ascii_lowercase();
                    if let Some(hit) = lits.iter().find(|lit| low.contains(&lit.to_ascii_lowercase())) {
                        violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: *ln, message: format!("{summary} (matched `{hit}`)") });
                    } else if ban_yellow {
                        if let Some(hx) = scan_hex_tokens(txt).into_iter().find(|h| hex_is_banned_yellow(h)) {
                            violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: *ln, message: format!("{summary} (banned yellow `{hx}`)") });
                        }
                    }
                }
            }
            "file_budget" => {
                let max_loc = check["max_file_loc"].as_u64().unwrap_or(1500) as usize;
                let sups: Vec<&str> = check["ban_suppressions"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                for f in &changed {
                    if !super::glob_matches(diff_glob, f) && !diff_glob.strip_prefix("**/").is_some_and(|s| super::glob_matches(s, f)) {
                        continue;
                    }
                    if let Ok(raw) = std::fs::read_to_string(repo_dir.join(f)) {
                        let loc = raw.lines().count();
                        if loc > max_loc && !raw.contains(&format!("@rule-exempt:{id}")) {
                            violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: loc, message: format!("{summary} ({loc} LOC > {max_loc})") });
                        }
                    }
                }
                for (f, ln, txt) in &added {
                    if !super::glob_matches(diff_glob, f) && !diff_glob.strip_prefix("**/").is_some_and(|s| super::glob_matches(s, f)) {
                        continue;
                    }
                    if exempt_ok && txt.contains(&format!("@rule-exempt:{id}")) { continue; }
                    if let Some(sup) = sups.iter().find(|s| txt.contains(**s)) {
                        violations.push(VerifierViolation { rule_id: id.clone(), file: f.clone(), line: *ln, message: format!("{summary} (lint suppression `{sup}`)") });
                    }
                }
            }
            _ => {}
        }
    }
    violations
}

pub(super) fn strip_quoted_examples(text: &str) -> String {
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

pub(super) fn strip_attachment_wrappers(text: &str) -> String {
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
    let raw_quote = strip_markdown_code(&clean_quote);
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
    let has_frontend_path = [".html", ".css", ".svelte", ".tsx", ".jsx", ".swift", "product-design/"]
        .iter().any(|p| raw_quote.to_ascii_lowercase().contains(p));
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

/// Counts uncommitted (modified, staged, untracked) files in a git repo via `git status --porcelain`.
pub fn git_dirty_file_count(dir: &Path) -> usize {
    if !dir.is_dir() { return 0; }
    Command::new("git")
        .args(["-C", &dir.to_string_lossy(), "status", "--porcelain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

/// Formats an atomic local git commit reminder when `dirty >= threshold`.
pub fn format_commit_reminder(dirty: usize, threshold: usize) -> Option<String> {
    (dirty >= threshold).then(|| {
        format!("{dirty} uncommitted files in workspace — run a focused atomic local git commit (no push needed) for this verified slice before starting unrelated work.")
    })
}

fn contains_word_phrase(hay: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = hay[from..].find(phrase) {
        let (start, end) = (from + rel, from + rel + phrase.len());
        let left_ok = start == 0 || !hay.as_bytes()[start - 1].is_ascii_alphanumeric();
        let right_ok = end == hay.len() || !hay.as_bytes()[end].is_ascii_alphanumeric();
        if left_ok && right_ok { return true; }
        from = start + 1;
    }
    false
}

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

pub use super::copy_verifiers::{check_buried_decision_prose, check_no_n_layer_prose, check_raw_utc_timestamps, check_unexplained_internal_ids, eval_schema_check};

/// Runs all pure-Rust repo verifiers (`rules.json` + anti-bloat guard) for `hive verify`.
pub fn run_cli_verify(repo_dir: &Path, base_ref: &str) -> Result<String, String> {
    let dir_s = repo_dir.to_string_lossy();
    let mut lines = Vec::new();
    for v in check_repo_rules_json(repo_dir, base_ref) {
        let loc = if v.line > 0 { format!("{}:{}", v.file, v.line) } else { v.file };
        lines.push(format!("[{}] {} — {}", v.rule_id, loc, v.message));
    }
    if let Some(bloat) = super::bloat_report_from(&dir_s, base_ref, &[]) {
        lines.push(format!("[anti-bloat] {bloat}"));
    }
    if lines.is_empty() {
        Ok(format!("hive verify passed ({})", repo_dir.display()))
    } else {
        Err(format!("hive verify failed ({} issue(s)):\n- {}", lines.len(), lines.join("\n- ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_cmd_guard_blocks_add_and_allows_status() {
        assert!(is_worktree_cmd("git worktree add ../wt main").is_some());
        assert!(is_worktree_cmd("cd /repo && git -C /repo worktree move a b").is_some());
        assert!(is_worktree_cmd("git worktree list").is_none());
        assert!(is_worktree_cmd("git status").is_none());
    }

    #[test]
    fn color_luminance_and_yellow_ban_work_accurately() {
        assert!(hex_relative_luminance("#0e0f12").unwrap() < 0.01);
        assert!(hex_relative_luminance("#ffffff").unwrap() > 0.99);
        assert!(hex_is_banned_yellow("#e6b450"));
        assert!(hex_is_banned_yellow("#f5c542"));
        assert!(hex_is_banned_yellow("#eab308"));
        assert!(!hex_is_banned_yellow("#3b82f6"));
        assert!(!hex_is_banned_yellow("#0e0f12"));
        assert!(!hex_is_banned_yellow("#e6e8ec"));
    }

    #[test]
    fn html_surface_defaults_to_universal_safety_and_gates_aesthetics_by_policy() {
        let dark_clean = r#"<style>body{background:#0e0f12;color:#e6e8ec}a{color:#3b82f6}</style><div><span>Done</span> <span>2 tasks</span></div>"#;
        let light_and_select = r#"<style>@media (prefers-color-scheme: light){} body{background:#ffffff;color:#f5c542}</style><select><option>A</option></select><p>Tasks · Active</p>"#;
        assert!(check_html_surface(dark_clean).is_empty() && check_html_surface(light_and_select).is_empty());
        assert!(!check_html_surface(r#"<a href="javascript:alert(1)">x</a>"#).is_empty() && !check_html_surface(r#"<script>x()"#).is_empty() && !check_html_surface(r#"<base href="https://evil.example/">"#).is_empty() && !check_html_surface(r#"<script src="https://cdn.example.com/x.js"></script>"#).is_empty());
        let rules = vec![json!({"id":1,"active":1,"text":"Maintain dark-mode only UI, no light mode"}), json!({"id":2,"active":1,"text":"No yellow accents anywhere"}), json!({"id":3,"active":1,"text":"Never use default OS dropdowns or <select>"}), json!({"id":4,"active":1,"text":"Never concatenate labels with middle-dot separators"})];
        let errs = check_html_surface_with_policy(light_and_select, HtmlSurfacePolicy::from_rules(&rules));
        assert_eq!(errs.len(), 5, "got {errs:?}");
        assert!(errs.iter().all(|e| !e.contains("obsidian") && !e.contains("#5B9BF8")));
    }

    #[test]
    fn n_layer_framing_catches_prose_and_ignores_code() {
        assert!(check_n_layer_framing("We propose a 3-layer architecture for this.").is_some());
        assert!(check_n_layer_framing("A four-tier design handles caching.").is_some());
        assert!(check_n_layer_framing("Direct concrete mechanisms: SQLite -> API -> UI.").is_none());
        assert!(check_n_layer_framing("Example regex in code: `3-layer` or ```\n4-tier\n```").is_none());
    }

    #[test]
    fn auto_compiler_compiles_common_rules() {
        assert_eq!(compile_verifier_for_rule("Never use git worktrees").unwrap().0, "cmd_guard");
        assert_eq!(compile_verifier_for_rule("Maintain dark-mode only UI, no light mode").unwrap().0, "css_dark_mode");
        assert_eq!(compile_verifier_for_rule("No yellow accents anywhere").unwrap().0, "no_yellow_accent");
        assert_eq!(compile_verifier_for_rule("Never concatenate labels with middle-dot separators").unwrap().0, "no_middle_dot");
        assert_eq!(compile_verifier_for_rule("Never use default OS dropdowns or <select>").unwrap().0, "no_native_dropdown");
    }

    #[test]
    fn outcome_hygiene_and_footprints_cover_hidden_images_inverted_details_and_globs() {
        assert!(check_outcome_hygiene("Installed font and opened sample.").is_none() && check_outcome_hygiene("Updated rules parser cleanly.\n<details><summary>Details</summary>Verified edge cases.</details>").is_none());
        let good = format!("Installed font and verified live render.\n\n![Live preview](/api/files/preview.png)\n\n<details><summary>Details</summary>\n{}\n</details>", "verified build artifact hash path line ".repeat(25));
        assert!(check_outcome_hygiene(&good).is_none());
        assert!(check_outcome_hygiene("Done.\n<details><summary>Details</summary>![Render](/api/files/preview.png)</details>").unwrap().contains("Do not hide screenshots or images"));
        assert!(check_outcome_hygiene("Done.\n<DETAILS><summary>Render</summary><img src=\"/api/files/preview.png\"></DETAILS>").unwrap().contains("Do not hide screenshots or images"));
        let inverted = format!("{}\n<details><summary>Details</summary>Four short bullets.</details>", "Verbose narrative setup sentence explaining every minor detail ".repeat(14));
        assert!(check_outcome_hygiene(&inverted).unwrap().contains("Outcome is inverted"));
        assert!(check_outcome_hygiene("Example:\n```md\n<details><summary>Ex</summary>![a](/api/files/x.png)</details>\n```").is_none());
        assert!(footprints_overlap("src/**/*.rs", "src/sub") && !footprints_overlap("cloud/server/api/*.rs", "cloud/server/api/readme.md") && footprints_overlap("src/api/{a,b}.ts", "src/api/{b,c}.ts") && !footprints_overlap("src/api/{a,b}.ts", "src/api/{c,d}.ts") && footprints_overlap("src/api/foo_*.rs", "src/api/*_test.rs") && !footprints_overlap("src/api/*.rs", "src/api/*.md"));
        assert!(!footprints_overlap("src/**/*.rs", "src/sub/*.md") && footprints_overlap("deploy", "deploy:prod") && footprints_overlap("deploy:*", "deploy:staging") && !footprints_overlap("deploy:staging", "deploy:prod") && footprints_overlap("schema", "schema:users") && !footprints_overlap("schema:tasks", "schema:users"));
        assert!(check_unmet_owner_prereq("Route supports STRIPE_SECRET_KEY (gracefully falling back to the $3 link until the secret is added).").is_some() && check_unmet_owner_prereq("STRIPE_SECRET_KEY is not yet set in Worker secrets — run `npx wrangler secret put STRIPE_SECRET_KEY`.").is_some() && check_unmet_owner_prereq("Built webhook handler; you will need to add WEBHOOK_SECRET in dashboard env vars.").is_some());
        assert!(check_unmet_owner_prereq("Verified live multi-currency checkout after owner added STRIPE_SECRET_KEY to the Worker.").is_none() && check_unmet_owner_prereq("Added completion gate verifier that blocks done=true when a secret is not yet set.").is_none() && check_unmet_owner_prereq("All unit tests pass and UI layout is verified.").is_none());
        assert!(check_manual_browser_punt("Toggle SEPA Debit and Apple Pay ON inside your Stripe Dashboard (`https://dashboard.stripe.com/settings/payment_methods`) — we do not have your Stripe login.") && check_manual_browser_punt("Clarify Stripe Payment Methods toggle requires owner Stripe Dashboard action") && check_manual_browser_punt("Please open Cloudflare Dashboard and configure the DNS record"));
        assert!(!check_manual_browser_punt("Attempted browser_open on dashboard.stripe.com — blocked by Stripe 2FA Passkey verification.") && !check_manual_browser_punt("Stripe Activate Payments needs your SSN last-4 and bank account routing number for KYC.") && !check_manual_browser_punt("Review Calm Rail v3 in Workspace and choose whether to implement it.") && !check_manual_browser_punt("Approve deploying staging build to production."));
    }

    #[test]
    fn extract_untracked_deferred_items_catches_roadmap_labels_and_conditionals() {
        let got = extract_untracked_deferred_items("Shipped ingestion and verified 48 tests.\n\n### Saved Future Roadmap (Deferred)\n1. Build Parquet export pipeline for nightly snapshots\n2. Train distilled reranker once 30 days of logs accumulate\n3. Add multi-region backup sync\n- **Later:** Publish benchmark report and dataset paper\n");
        assert_eq!(got.len(), 4, "got {got:?}");
        assert!(got[0].contains("Parquet export") && got[1].contains("distilled reranker") && got[2].contains("multi-region") && got[3].contains("benchmark report"));
        assert!(extract_untracked_deferred_items("Shipped.\n\n### Saved Future Roadmap (Deferred)\n1. Build Parquet export (#10)\n2. Train distilled reranker (#11)\n3. Add multi-region sync (#12)\n- **Later:** Publish paper (`#13`)\n").is_empty());
        assert_eq!(extract_untracked_deferred_items("Done.\n- **Later:** Export Parquet dataset + paper\n"), vec!["Export Parquet dataset + paper"]);
        assert!(extract_untracked_deferred_items("Done.\n- **Later:** Export Parquet dataset + paper (#14)\n").is_empty());
        assert_eq!(extract_untracked_deferred_items("Shipped.\n- Once nightly telemetry accumulates, train the ranking model.\n- After the backfill finishes, drop the legacy table.\n").len(), 2);
        assert!(extract_untracked_deferred_items("Shipped.\n- Once nightly telemetry accumulates, train the ranking model (#15).\n").is_empty());
        assert_eq!(extract_untracked_deferred_items("Noted for later: add dark-mode histogram overlay."), vec!["add dark-mode histogram overlay."]);
        assert_eq!(extract_untracked_deferred_items("Saved for a later pass — add dark-mode histogram overlay.").len(), 1);
        assert!(extract_untracked_deferred_items("Saved for a later pass (#16).").is_empty());
        assert_eq!(extract_untracked_deferred_items("<details><summary>Saved Future Roadmap (Deferred)</summary>\n1. Add streaming compression\n</details>\n- Verified all 48 tests\n"), vec!["Add streaming compression"]);
        assert_eq!(extract_untracked_deferred_items("### Deferred Items\n- Add webhook retries\n\n### Verification\n- Verified 12 tests\n"), vec!["Add webhook retries"]);
        for ok in ["Fixed bug, verified 48 tests.", "Added deferred-work completion gate that blocks untracked items.", "No deferred items remain.", "Nothing deferred.", "Fixed deferred bug in hydration.", "Implemented deferred loading for off-screen cards.", "Verified the banner auto-closes once the download finishes.", "Fixed race condition after worker finishes.", "Updated scheduler so waiting tasks unblock once upstream completes.", "### Deferred Items\nNone.\n", "Example:\n```md\n### Saved Future Roadmap (Deferred)\n1. Export Parquet dataset\n- **Later:** Publish paper\n```\n", "Docs mention `Later: Export Parquet dataset` and `Saved Future Roadmap (Deferred)` syntax.", "<details><summary>Details</summary>\n- Verified 48 tests\n</details>"] {
            assert!(extract_untracked_deferred_items(ok).is_empty(), "false positive on {ok:?}");
        }
    }

    #[test]
    fn dangling_review_pointer_catches_broken_backrefs_and_allows_inline_or_linked_drafts() {
        let stub = "1. First grant submitted. 2. Remaining items ready below. (See full Drafts A–C and Researcher Drafts 1–3 in the prior grant report above — ready to submit as soon as you approve.)";
        assert!(check_dangling_review_pointer(stub, "", false).unwrap().contains("Task Detail view renders ONLY"));
        assert!(check_dangling_review_pointer("See prior report for full text.", "", false).is_some() && check_dangling_review_pointer("Details are in my previous message.", "", false).is_some());
        assert!(check_dangling_review_pointer("", "Review the drafts above and confirm submission.", false).unwrap().contains("complete reviewable drafts/details inline"));
        assert!(check_dangling_review_pointer("Short summary.", "Approve the email draft below.", false).is_some());
        let full = format!("### Draft A\n{}\n\n### Draft B\n{}", "Complete grant narrative covering project scope, budget, and milestones. ".repeat(4), "Complete research proposal text ready for submission. ".repeat(3));
        assert!(check_dangling_review_pointer(&full, "Review the full drafts right above and confirm submission.", false).is_none());
        assert!(check_dangling_review_pointer("See [prior grant report](hive://task/42) for Drafts A–C.", "Review the prior report and approve.", false).is_none());
        assert!(check_dangling_review_pointer("Attached [draft PDF](/api/files/12).", "Review the draft report above.", false).is_none());
        for (out, prm) in [("", "Checked db.rs. Use SQLite or Postgres?"), ("", "Which layout do you prefer?"), ("", "Pick an option below to approve the plan."), ("Added verifier that blocks dangling review pointers like 'see prior report above'.", ""), ("```\nSee full Drafts A–C in the prior grant report above\n```", ""), ("Fixed a regression from the previous update.", "")] {
            assert!(check_dangling_review_pointer(out, prm, false).is_none(), "false positive on ({out:?}, {prm:?})");
        }
    }

    #[test]
    fn browser_punt_generalizes_domains_and_blocks_untried_sso_before_captcha_excuse() {
        assert_eq!(extract_url_hosts("Visit https://portal.example.org/acc/l or `dash.example.com`, ignore verifiers.rs and team@example.com"), vec!["portal.example.org", "dash.example.com"]);
        assert!(check_manual_browser_punt("Please sign into portal.example.org in Safari to complete setup."));
        let sso_punt = "I opened portal.example.org in Safari — sign in with Google SSO or password + reCAPTCHA.";
        assert!(check_manual_browser_punt_with_sso(sso_punt, true));
        assert!(!check_manual_browser_punt_with_sso(sso_punt, false));
        assert!(!check_manual_browser_punt_with_sso("Google SSO on portal.example.org hit Passkey / 2FA verification.", true));
        assert!(!check_manual_browser_punt_with_sso("Application on portal.example.org needs SSN and bank routing number for KYC.", true));
        assert!(!check_manual_browser_punt("Should we use https://portal.example.org as the staging endpoint?"));
        let els = "[1] input \"Email\"\n[2] button \"Submit\"\n[3] link \"Google Privacy Policy\"\n[6] button \"google signin\"\n[7] a \"Login/Register with Google\"\n[8] button \"Continue with GitHub\"\n[9] button \"Sign in with Apple\"\n";
        assert_eq!(extract_sso_buttons_from_elements(els), vec!["google signin", "Login/Register with Google", "Continue with GitHub", "Sign in with Apple"]);
    }

    #[test]
    fn repo_rules_json_scoped_filters_violations_to_subagent_files() {
        let dir = std::env::temp_dir().join(format!("hive-rules-scoped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&dir).args(a).status().unwrap().success(), "git {a:?} failed");
        git(&["init", "-q"]); git(&["config", "user.email", "test@example.com"]); git(&["config", "user.name", "Test"]);
        std::fs::write(dir.join("rules.json"), r#"{"version":1,"rules":[{"id":"demo.no-todo","severity":"block","summary":"No banned token","when":{"events":["stop"],"diff_glob":"**/*.rs"},"check":{"kind":"diff_ban","added_literals":["FORBIDDEN_TOKEN"]}}]}"#).unwrap();
        std::fs::write(dir.join("src/good.rs"), "pub fn ok() -> i32 { 1 }\n").unwrap();
        std::fs::write(dir.join("src/sibling.rs"), "pub fn sib() -> i32 { 2 }\n").unwrap();
        git(&["add", "."]); git(&["commit", "-q", "-m", "init"]);
        std::fs::write(dir.join("src/good.rs"), "pub fn ok() -> i32 { 42 }\n").unwrap();
        std::fs::write(dir.join("src/sibling.rs"), "pub fn sib() -> i32 { /* FORBIDDEN_TOKEN */ 2 }\n").unwrap();
        let unscoped = check_repo_rules_json(&dir, "HEAD");
        assert_eq!((unscoped.len(), unscoped[0].file.as_str()), (1, "src/sibling.rs"));
        assert!(check_repo_rules_json_scoped(&dir, "HEAD", &["src/good.rs".into()]).is_empty());
        let sib_only = check_repo_rules_json_scoped(&dir, "HEAD", &[dir.join("src/sibling.rs").to_string_lossy().into_owned()]);
        assert_eq!((sib_only.len(), sib_only[0].rule_id.as_str()), (1, "demo.no-todo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_outcome_alignment_and_single_instance_generalization_helpers() {
        assert!(check_task_outcome_alignment("Capture screenshots of settings modal", "capture screenshots of settings", "Updated settings modal and verified layout.", "", "").unwrap().contains("visual proof"));
        assert!(check_task_outcome_alignment("Capture screenshots of settings modal", "capture screenshots of settings", "Captured settings modal.\n\n![Settings](/api/files/42)", "", "").is_none());
        assert!(check_task_outcome_alignment("Render preview for billing card", "render preview", "Rendered preview widget.", "<div>card</div>", "").is_none());
        assert!(check_task_outcome_alignment("Capture screenshot", "take a screenshot", "Example: `![fake](/api/files/1)`", "", "").is_some());
        for bad in ["", "Done.", "Completed.", "Fixed.", "All set.", "Bug fixed cleanly."] { assert!(check_task_outcome_alignment("Fix query planner latency bug", "fix query planner latency bug", bad, "", "").is_some(), "expected rejection for {bad:?}"); }
        // Straightforward non-diagnostic/non-question/non-design tasks may close with crisp "Done" without repeating the title.
        for ok in ["Done", "Done.", "Updated.", "Renamed."] { assert!(check_task_outcome_alignment("Rename sidebar label to Sessions", "rename sidebar label to Sessions", ok, "", "").is_none(), "expected concise Done allowed for {ok:?}"); }
        assert!(check_task_outcome_alignment("Rename sidebar label to Sessions", "rename sidebar label to Sessions", "", "", "").is_some());
        assert!(check_task_outcome_alignment("Why did sync fail?", "why did sync fail?", "Done", "", "").unwrap().contains("generic filler"));
        assert!(check_task_outcome_alignment("Design caching layer", "design caching strategy", "Done.", "", "").unwrap().contains("generic filler"));
        assert!(check_task_outcome_alignment("Edit db", "edit", "ok", "", "").is_none() && check_task_outcome_alignment("Fix sidebar width", "fix sidebar width", "Fixed sidebar width.", "", "").is_none() && check_task_outcome_alignment("Is latency regression fixed?", "check latency regression across runs", "Yes — 42ms p99 across 3 runs.", "", "").is_none());
        assert!(check_task_outcome_alignment("Fix OAuth token refresh deadlock in mobile sync worker", "oauth token refresh deadlock", "Updated the footer color palette and deployed CSS changes to staging.", "", "").unwrap().contains("does not appear to address"));
        assert!(check_task_outcome_alignment("Fix OAuth token refresh deadlock in mobile sync worker", "oauth token refresh deadlock", "Resolved token refreshing lock contention in the mobile worker queue.", "", "").is_none() && check_task_outcome_alignment("Fix OAuth token refresh deadlock in mobile sync worker", "oauth token refresh deadlock", "Applied unified diff patch across affected modules.", "", "--- a/auth.rs\n+++ b/auth.rs\n").is_none());
        assert_eq!((detect_single_instance_defect("Fix wrong pronunciation audio for entry #42", "pronunciation sounds wrong"), detect_single_instance_defect("Generated description for product record is garbled", "bad generated description"), detect_single_instance_defect("Validation rule rejects valid phone number", "filter rule mismatch"), detect_single_instance_defect("Dataset record #19 has wrong entity label", "wrong entity label in eval"), detect_single_instance_defect("Glyph rendering clipped on card modal", "glyph clipped on modal"), detect_single_instance_defect("Summarize Q3 roadmap", "summarize milestones"), detect_single_instance_defect("Add dark mode toggle", "add toggle")), (Some("upstream_generator"), Some("upstream_generator"), Some("algorithmic_rule"), Some("data_or_model_eval"), Some("shared_ui_surface"), None, None));
        assert!(check_single_item_hardcode_diff("diff --git a/src/render.ts b/src/render.ts\n+++ b/src/render.ts\n@@ -10,0 +11,3 @@\n+if (entry.slug === \"record-42\") {\n+  return \"custom override\";\n+}\n").unwrap().contains("single-item special-case hardcode"));
        assert!(check_single_item_hardcode_diff("diff --git a/src/render.test.ts b/src/render.test.ts\n+++ b/src/render.test.ts\n@@ -1,0 +2,2 @@\n+if (entry.slug === \"record-42\") { assert(true); }\n").is_none() && check_single_item_hardcode_diff("diff --git a/src/render.ts b/src/render.ts\n+++ b/src/render.ts\n@@ -1,0 +2,2 @@\n+if (status === \"done\") { return true; }\n").is_none());
        // UI redesign/cleanup tasks explicitly asking for visual verification or UI screenshots require visual proof, while backend/API tasks do not.
        assert!(check_task_outcome_alignment("Redesign settings modal", "Redesign settings modal and visually verify on desktop and mobile", "Updated settings modal CSS and layout spacing.", "", "").unwrap().contains("visual proof"));
        assert!(check_task_outcome_alignment("UI cleanup for Home cards", "Clean up Home card spacing and include UI screenshots", "Cleaned up Home card padding and borders.", "", "").unwrap().contains("visual proof"));
        assert!(check_task_outcome_alignment("Visual cleanup of navbar", "Visual cleanup of navbar with before/after check", "Refined navbar spacing and divider styling.", "", "").unwrap().contains("visual proof"));
        assert!(check_task_outcome_alignment("Redesign settings modal", "Redesign settings modal and visually verify", "Redesigned settings modal.\n\n![Modal](/api/files/9)", "", "").is_none());
        assert!(check_task_outcome_alignment("Add /api/screenshots upload endpoint", "Build screenshot upload REST API endpoint and verify HTTP 200", "Added POST /api/screenshots handler and unit tests pass.", "", "").is_none());
        assert!(check_task_outcome_alignment("Refactor SQL migration schema", "Clean up database schema migration layout", "Refactored schema migration cleanly.", "", "").is_none());
        // Backend Rust/server tasks mentioning screenshot/visual phrases inside examples, rules, or briefs must NOT falsely require embedded screenshots.
        assert!(check_task_outcome_alignment(
            "Add Real-Time Implicit Preference Detection in Workers & Orchestrator",
            "Implement implicit workflow preference detection in cloud/rules/verifiers.rs and cloud/server/hive/planner.rs. Match prompts like \"show screenshots before building\", \"render a preview frame\", or \"run visual verification before shipping\". Run cargo test.",
            "Added implicit preference detection in verifiers.rs and planner.rs; all tests pass.",
            "", ""
        ).is_none());
        assert!(check_task_outcome_alignment(
            "Harden Rust scheduler verifier",
            "Fix requests_visual_deliverable false positives on visual proof check in cloud/rules/verifiers.rs.\nRules (cite [R<id>]):\n- R99 Include screenshots for UI changes",
            "Updated requests_visual_deliverable to ignore backend tasks and quoted examples.",
            "", ""
        ).is_none());
        // Reject hollow diagnosis/fix claims and hidden primary answers/root causes/videos inside <details>.
        assert!(check_outcome_hygiene("Done.\n<details><summary>Details</summary><video src=\"/api/files/demo.mp4\"></video></details>").unwrap().contains("Do not hide screenshots or images"));
        assert!(check_outcome_hygiene("Done. See details below.\n<details><summary>Details</summary>The scheduler skipped active checks because the grace period hid excess working tasks for three minutes.</details>").unwrap().contains("Do not hide primary answers"));
        assert!(check_outcome_hygiene("Updated scheduler.\n<details><summary>Root cause</summary>Root cause: grace period skipped excess working tasks.</details>").unwrap().contains("Do not hide primary answers"));
        assert!(check_outcome_hygiene_for_task("Diagnose why huge uncommitted trees accumulated and enforce atomic commits", "why did huge uncommitted trees keep accumulating?", "Diagnosed uncommitted trees and enforced atomic commits.").unwrap().contains("hollow diagnosis/fix"));
        assert!(check_outcome_hygiene_for_task("Why did subagent #42 drop?", "explain why #42 was dropped", "Updated the visual verifier and added a unit test.").unwrap().contains("missing a concrete root cause"));
        assert!(check_outcome_hygiene_for_task("Diagnose why huge uncommitted trees accumulated and enforce atomic commits", "why did huge uncommitted trees keep accumulating?", "Root cause: neither the harness nor server checked dirty file counts on stop/end_turn, so edits accumulated without checkpoints. Fix: added dirty-file commit guards (6/10/15 thresholds) in verifiers.rs, gates.rs, and hook_state.rs.").is_none());
    }

    #[test]
    fn durable_rule_cue_and_dirty_commit_reminder_helpers() {
        assert_eq!(detect_durable_rule_cue("From now on always use bun instead of npm"), Some("from now on"));
        assert_eq!(detect_durable_rule_cue("Message from owner: [Image 1: /tmp/a.png]\nMake it a rule: never ship unverified edits"), Some("make it a rule"));
        assert_eq!(detect_durable_rule_cue("Never push directly to main without asking"), Some("never"));
        assert_eq!(detect_durable_rule_cue("Make sure you always run clippy before closing"), Some("make sure ... always"));
        assert_eq!(detect_durable_rule_cue("Use dark mode by default"), Some("by default"));
        assert_eq!(detect_durable_rule_cue("Why does it always fail on cold start?"), None);
        assert_eq!(detect_durable_rule_cue("Bug where the hook never fires on retry"), None);
        assert_eq!(detect_durable_rule_cue("Never mind, keep the existing layout"), None);
        assert_eq!(detect_durable_rule_cue("<system_message>always check</system_message>"), None);
        assert_eq!(detect_durable_rule_cue("Check ```\nalways = true\n``` in config"), None);
        assert!(format_commit_reminder(5, 6).is_none());
        assert!(format_commit_reminder(6, 6).unwrap().contains("6 uncommitted files in workspace"));
        assert_eq!(git_dirty_file_count(Path::new("/nonexistent-hive-dir-xyz")), 0);
    }

    #[test]
    fn implicit_workflow_preference_archetypes_negatives_and_stems() {
        for (p, exp) in [("show me some images first before building", "visual_preview_before_build"), ("give me mockups before coding", "visual_preview_before_build"), ("let me see a preview frame before rendering", "visual_preview_before_build"), ("Message from owner: [Image 1: /tmp/a.png]\nCould you share a plan before editing the service?", "plan_before_edit"), ("show me architecture options before refactoring", "plan_before_edit"), ("let me review the draft before sending", "draft_before_send"), ("share a preview before publishing the release", "draft_before_send"), ("give me brief bullet points with a TL;DR first", "concise_structured_output"), ("keep responses concise without walls of text", "concise_structured_output"), ("run tests and lint before marking done", "verify_before_done"), ("do a visual check before shipping", "verify_before_done"), ("compare options and explain tradeoffs before choosing", "explain_tradeoffs"), ("list pros and cons for both approaches", "explain_tradeoffs")] { assert_eq!(detect_implicit_workflow_preference(p).map(|c| c.kind), Some(exp), "{p:?}"); }
        for neg in ["broken image on the dashboard", "why does preview fail to load?", "error when rendering thumbnail", "failed to load wireframe asset", "doesn't load mockup properly", "bug where screenshot hangs", "<system_message>show mockups before building</system_message>", "Check snippet:\n```\nshow mockups before building\n```", "short msg", "never mind, skip the preview"] { assert_eq!(detect_implicit_workflow_preference(neg), None, "false positive on {neg:?}"); }
        assert_eq!(extract_workflow_directive_stem("show me some color palettes first"), extract_workflow_directive_stem("give me color palettes first"));
        for (p, exp) in [("prefer compact tables over wide cards", Some("compact tables wide cards")), ("use parquet instead of csv for exports", Some("parquet csv exports")), ("keep summaries minimal and clean", Some("summaries minimal clean")), ("run benchmarks before rendering final animations", Some("benchmarks rendering final animations")), ("show me typography samples from /tmp/fonts/demo.ttf 123 first", Some("typography samples")), ("broken image on dashboard", None), ("<system_message>show me palettes first</system_message>", None)] { assert_eq!(extract_workflow_directive_stem(p).as_deref(), exp, "{p:?}"); }
    }
}
