//! Prose token deduplication, rule text compaction, clause splitting, and verifier coverage checks.

use super::super::{canonical_project_scope_from_folder, content_words, word_stem_eq};
use serde_json::Value;

pub fn prose_tokens_overlap(a: &[String], b: &[String]) -> bool {
    let (inter, min_l) = (a.iter().filter(|wa| b.iter().any(|wb| word_stem_eq(wa, wb))).count(), a.len().min(b.len()));
    inter > 0 && min_l > 0 && ((min_l >= 3 && inter as f64 / (a.len() + b.len()).saturating_sub(inter).max(1) as f64 >= 0.55) || (min_l >= 4 && inter as f64 / min_l as f64 >= 0.78))
}

pub(super) fn canonical_scope_key(sc: &str) -> String {
    let t = sc.trim();
    if let Some(f) = t.strip_prefix("folder:") {
        if let Some(ps) = canonical_project_scope_from_folder(f, &[]) {
            return ps.to_ascii_lowercase();
        }
    }
    t.to_ascii_lowercase()
}

pub fn deduplicate_prose_indices(items: &[(&Value, Vec<String>)]) -> (Vec<usize>, usize) {
    let (mut kept, mut meta, mut dup) = (Vec::with_capacity(items.len()), Vec::<(String, Vec<String>)>::with_capacity(items.len()), 0usize);
    for (i, (r, toks)) in items.iter().enumerate() {
        let sc = canonical_scope_key(r["scope"].as_str().unwrap_or(""));
        if meta.iter().any(|(ks, kt)| (ks == &sc || ks.is_empty() || sc.is_empty()) && prose_tokens_overlap(kt, toks)) { dup += 1; } else { kept.push(i); meta.push((sc, toks.clone())); }
    }
    (kept, dup)
}

pub fn compact_rule_text(raw: &str, max_chars: usize) -> String {
    let mut s = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max_chars { return s; }
    for m in [" (e.g.", " — e.g.", " - e.g.", "; e.g."] { if let Some(p) = s.to_ascii_lowercase().find(m).filter(|&p| p >= 48) { s = s[..p].trim_end_matches([',', ';', '—', '-', ' ']).into(); if s.chars().count() <= max_chars { return s; } } }
    let (mut cut, mut ws_cut) = (0usize, 0usize);
    for (n, (bi, ch)) in s.char_indices().enumerate() {
        if n + 1 >= max_chars { break; }
        if matches!(ch, '.' | ';' | '!' | '?') && n + 1 >= max_chars / 2 { cut = bi + ch.len_utf8(); }
        if ch.is_whitespace() && n >= max_chars / 2 { ws_cut = bi; }
    }
    if cut > 0 { s[..cut].trim().into() } else if ws_cut > 0 { format!("{}…", s[..ws_cut].trim_end()) } else { format!("{}…", s.chars().take(max_chars.saturating_sub(1)).collect::<String>()) }
}

pub(super) fn backtick_tokens(s: &str) -> Vec<String> {
    let (mut out, mut rest) = (Vec::new(), s);
    while let Some(a) = rest.find('`') { let after = &rest[a + 1..]; let Some(b) = after.find('`') else { break }; let tok = after[..b].trim(); if !tok.is_empty() && tok.len() <= 80 && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(tok)) { out.push(tok.into()); } rest = &after[b + 1..]; }
    out
}

pub(super) fn str_arr(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).or_else(|| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(|s| vec![s.into()])).unwrap_or_default()
}

pub(super) fn is_prohib(low: &str) -> bool {
    ["never ", "do not ", "don't ", "must not ", "must never ", "forbid", "prohibit", "ban ", "no "].iter().any(|p| low.contains(p))
}

pub(super) fn has_ascii_word(hay: &str, word: &str) -> bool {
    let (b, mut pos) = (hay.as_bytes(), 0usize);
    while let Some(rel) = hay[pos..].find(word) { let (s, e) = (pos + rel, pos + rel + word.len()); if (s == 0 || !b[s - 1].is_ascii_alphanumeric()) && (e == b.len() || !b[e].is_ascii_alphanumeric()) { return true; } pos = s + 1; }
    false
}

pub(super) fn dep_ban_pkgs(text: &str, low: &str) -> Vec<String> {
    if !is_prohib(low) || !["dependency", "dependencies", "package ", " crate", "npm install", "cargo add", "pip install", "external library", "external crate"].iter().any(|k| low.contains(k)) { return vec![]; }
    let mut pkgs: Vec<String> = backtick_tokens(text).into_iter().filter(|t| !t.contains(' ') && !t.ends_with(".sh") && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'@' | b'/' | b'.'))).collect();
    if pkgs.is_empty() {
        let ws: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '@' | '/' | '.')).filter(|w| !w.is_empty()).collect();
        for (i, w) in ws.iter().enumerate() { if matches!(*w, "crate" | "package" | "dependency" | "library") && i > 0 && ws[i - 1].len() >= 2 && !matches!(ws[i - 1], "external" | "new" | "any" | "a" | "the" | "no" | "third-party" | "heavy" | "extra" | "this" | "that" | "add" | "install" | "use") { pkgs.push(ws[i - 1].into()); } }
    }
    pkgs.sort(); pkgs.dedup(); pkgs
}

fn split_rule_clauses(text: &str) -> Vec<String> {
    let mut primary = Vec::new();
    let (mut cur, mut in_tick, b) = (String::new(), false, text.as_bytes());
    let mut i = 0usize;
    while i < b.len() {
        let ch = text[i..].chars().next().unwrap();
        let clen = ch.len_utf8();
        if ch == '`' {
            in_tick = !in_tick;
            cur.push(ch);
            i += clen;
            continue;
        }
        if !in_tick && matches!(ch, '\n' | ';' | '!' | '?') {
            if !cur.trim().is_empty() { primary.push(std::mem::take(&mut cur)); }
            i += clen;
            continue;
        }
        if !in_tick && ch == '.' {
            let next_ws = text[i + 1..].chars().next().is_some_and(char::is_whitespace);
            let tail = cur.trim_end().to_ascii_lowercase();
            let abbrev = ["e.g", "i.e", "etc", "vs"].iter().any(|a| tail.ends_with(a)) || tail.bytes().last().is_some_and(|c| c.is_ascii_digit());
            if next_ws && !abbrev {
                if !cur.trim().is_empty() { primary.push(std::mem::take(&mut cur)); }
                i += clen;
                continue;
            }
        }
        cur.push(ch);
        i += clen;
    }
    if !cur.trim().is_empty() { primary.push(cur); }
    let mut out = Vec::new();
    for seg in primary {
        let mut rest = seg;
        loop {
            let low = rest.to_ascii_lowercase();
            let mut split_at = None;
            let mut in_bt = false;
            for (pos, ch) in low.char_indices() {
                if ch == '`' { in_bt = !in_bt; continue; }
                if in_bt { continue; }
                let skip = if low[pos..].starts_with(", and ") {
                    Some(6usize)
                } else if let Some(after) = low[pos..].strip_prefix(" and ") {
                    let next_word = after.split_whitespace().next().unwrap_or("");
                    matches!(next_word, "always" | "never" | "avoid" | "do" | "don't" | "must" | "keep" | "ensure").then_some(5usize)
                } else { None };
                if let Some(sk) = skip {
                    let (lhs, rhs) = (&rest[..pos], &rest[pos + sk..]);
                    if content_words(&lhs.to_ascii_lowercase()).len() >= 3 && content_words(&rhs.to_ascii_lowercase()).len() >= 3 {
                        split_at = Some((pos, sk));
                        break;
                    }
                }
            }
            if let Some((pos, skip)) = split_at {
                out.push(rest[..pos].trim().to_string());
                rest = rest[pos + skip..].trim().to_string();
            } else {
                if !rest.trim().is_empty() { out.push(rest.trim().to_string()); }
                break;
            }
        }
    }
    out
}

pub(super) fn check_fully_covers_prose(text: &str, kind: &str, cfg: &Value) -> bool {
    let clauses = split_rule_clauses(text);
    let substantive: Vec<&String> = clauses.iter().filter(|c| content_words(&c.to_ascii_lowercase()).len() >= 3).collect();
    if substantive.len() <= 1 { return true; }
    let mut raw_lits = Vec::new();
    for k in ["deny_patterns", "deny", "packages", "ban_dependency", "added_literals", "literals", "forbidden_tags", "forbidden_css", "patterns", "nouns"] {
        raw_lits.extend(str_arr(cfg, k));
    }
    if let Some(r) = cfg["required_attr"].as_str().map(str::trim).filter(|s| !s.is_empty()) { raw_lits.push(r.into()); }
    if let Some(s) = cfg["separator"].as_str().map(str::trim).filter(|s| !s.is_empty()) { raw_lits.push(s.into()); }
    let mut cov: Vec<String> = raw_lits.iter().flat_map(|s| s.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2).map(String::from).collect::<Vec<_>>()).collect();
    let extra: &[&str] = match kind.trim() {
        "cmd_guard" => &["command", "shell", "checkout", "branch"],
        "dependency_ban" => &["dependenc", "package", "crate", "librar", "install", "import"],
        "route_unique" => &["route", "endpoint", "duplicate", "unique", "register", "path", "handler"],
        "dom_assert" => &["html", "dom", "css", "tag", "element", "attribute"],
        "css_dark_mode" => &["dark", "light", "mode", "theme", "luminance", "background", "surface", "color", "scheme", "contrast"],
        "no_native_dropdown" => &["select", "dropdown", "popover", "native", "default", "nspopupbutton", "menu", "picker", "custom", "sheet"],
        "schema_eval" => match cfg["fn"].as_str().unwrap_or("").trim() {
            "check_raw_utc_timestamps" => &["utc", "gmt", "zulu", "timezone", "time", "timestamp", "timeline", "eta", "local", "device", "clock", "date"],
            "check_unexplained_internal_ids" => &["internal", "raw", "task", "rule", "memory", "number", "link", "title", "label", "owner", "human", "cite", "citation"],
            "check_buried_decision_prose" => &["decision", "ask_owner", "option", "choice", "prose", "bur", "clickable", "surface", "question", "structured", "fork"],
            "check_tangible_outcome_structure" => &["outcome", "hollow", "empty", "tangible", "inspectable", "deliverable", "view", "concrete", "visible", "render", "close"],
            _ => &[],
        },
        _ => &[],
    };
    cov.extend(extra.iter().map(|s| (*s).to_string()));
    substantive.iter().all(|clause| {
        let clow = clause.to_ascii_lowercase();
        raw_lits.iter().any(|l| { let ll = l.to_ascii_lowercase(); !ll.is_empty() && clow.contains(&ll) })
            || content_words(&clow).iter().any(|w| cov.iter().any(|t| w == t || word_stem_eq(w, t) || (t.len() >= 4 && w.starts_with(t.as_str()))))
    })
}
