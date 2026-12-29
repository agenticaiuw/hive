//! Deterministic owner-facing copy & decision verifiers:
//! - Rejects unexplained raw internal task (`#1234`), rule (`R123`, `[R4]`), and memory (`M35`, `[M5]`) IDs.
//! - Rejects buried plain-prose decision forks instead of structured `ask_owner` / `end_tasks.follow_up` choices.

use super::verifiers::strip_markdown_code;

/// Strips markdown link destinations `[label](url)` -> `label` and bare URLs so visible-text verifiers
/// inspect only human-visible prose (allowing `[Wave 3B](hive://task/4308)` while still catching `[#4308](hive://task/4308)`).
pub fn strip_markdown_link_urls(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'[' {
            if let Some(rel_cb) = text[i + 1..].find("](") {
                let cb = i + 1 + rel_cb;
                if !text[i + 1..cb].contains('\n') {
                    let u_start = cb + 2;
                    let (mut j, mut depth, mut cp) = (u_start, 0usize, None);
                    while j < b.len() {
                        match b[j] {
                            b'\n' => break,
                            b'(' => depth += 1,
                            b')' if depth == 0 => { cp = Some(j); break; }
                            b')' => depth -= 1,
                            _ => {}
                        }
                        j += 1;
                    }
                    if let Some(end) = cp {
                        out.push(' ');
                        out.push_str(&text[i + 1..cb]);
                        out.push(' ');
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        if text[i..].starts_with("http://") || text[i..].starts_with("https://") || text[i..].starts_with("hive://") {
            let mut j = i;
            while j < b.len() && !b[j].is_ascii_whitespace() && !matches!(b[j], b')' | b']' | b'>' | b'"' | b'\'') { j += 1; }
            out.push(' ');
            i = j;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Deterministic verifier for owner-facing copy: rejects unexplained raw internal task (`#1234`),
/// rule (`R123`, `[R4]`), and memory (`M35`, `[M5]`) identifiers outside code blocks and markdown link URLs.
/// Allows human-readable markdown links `[Label](hive://task/1234)`, CSS hex colors, and explained domain numbers (`PR #12`, `entry #42`).
pub fn check_unexplained_internal_ids(text: &str) -> Option<String> {
    if text.trim().is_empty() { return None; }
    let vis = strip_markdown_link_urls(&strip_markdown_code(text));
    let b = vis.as_bytes();
    let prev_word = |pos: usize| -> String {
        let mut e = pos;
        while e > 0 && matches!(b[e - 1], b' ' | b'\t' | b'-' | b'(' | b'[' | b'"' | b'\'') { e -= 1; }
        let mut s = e;
        while s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_') { s -= 1; }
        vis[s..e].to_ascii_lowercase()
    };
    let mut hits: Vec<String> = Vec::new();
    let mut push_hit = |tok: &str| {
        if !hits.iter().any(|h| h == tok) && hits.len() < 4 { hits.push(tok.to_string()); }
    };
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'#' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            let left_ok = i == 0 || (!b[i - 1].is_ascii_alphanumeric() && !matches!(b[i - 1], b'_' | b'&' | b'$' | b'/'));
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            let right_ok = j == b.len() || (!b[j].is_ascii_alphanumeric() && b[j] != b'_');
            if left_ok && right_ok {
                let dlen = j - (i + 1);
                let pw = prev_word(i);
                let explicit_internal = matches!(pw.as_str(), "task" | "tasks" | "subagent" | "subagents" | "session" | "sessions" | "objective" | "worker" | "checklist");
                let explained_domain = matches!(pw.as_str(), "entry" | "record" | "item" | "step" | "pr" | "pull" | "issue" | "issues" | "slide" | "beat" | "row" | "col" | "column" | "option" | "draft" | "sample" | "run" | "attempt" | "line" | "case" | "test" | "part" | "track" | "phase" | "order" | "ticket" | "invoice" | "rank" | "priority" | "no" | "num" | "number" | "channel" | "port" | "slot" | "shard" | "gpu" | "cpu" | "core" | "node" | "v");
                let bracketed = (i > 0 && matches!(b[i - 1], b'[' | b'(')) && (j < b.len() && matches!(b[j], b']' | b')'));
                let css_hex = matches!(dlen, 3 | 6 | 8) && (i > 0 && matches!(b[i - 1], b':' | b' ') && matches!(pw.as_str(), "color" | "background" | "fill" | "stroke" | "hex" | "border"));
                if !css_hex && (explicit_internal || (!explained_domain && (dlen >= 3 || (dlen >= 2 && (bracketed || matches!(pw.as_str(), "on" | "from" | "for" | "closed" | "reopened" | "see" | "per" | "in")))))) {
                    push_hit(&vis[i..j]);
                }
                i = j;
                continue;
            }
        }
        if matches!(b[i], b'R' | b'M') && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            let left_ok = i == 0 || (!b[i - 1].is_ascii_alphanumeric() && !matches!(b[i - 1], b'_' | b'/' | b'-'));
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            let right_ok = j == b.len() || (!b[j].is_ascii_alphanumeric() && b[j] != b'_');
            if left_ok && right_ok {
                let dlen = j - (i + 1);
                let pw = prev_word(i);
                let bracketed = (i > 0 && matches!(b[i - 1], b'[' | b'(')) && (j < b.len() && matches!(b[j], b']' | b')'));
                let explicit = (b[i] == b'R' && matches!(pw.as_str(), "rule" | "rules")) || (b[i] == b'M' && matches!(pw.as_str(), "memory" | "memories" | "mem"));
                if dlen >= 2 || bracketed || explicit {
                    push_hit(&vis[i..j]);
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    (!hits.is_empty()).then(|| {
        format!(
            "Unexplained raw internal ID(s) ({}) found in owner-facing text: replace raw task numbers with human-readable titles or `[Label](hive://task/<id>)` links, and report rule/memory attribution via the structured `influences` array instead of raw `R<id>`/`M<id>` tokens.",
            hits.join(", ")
        )
    })
}

/// Catches plain-prose decision forks (a question followed by >= 2 option bullets/numbered items)
/// buried inside an outcome instead of structured `ask_owner` or `end_tasks.follow_up` choices.
pub fn check_buried_decision_prose(text: &str) -> Option<String> {
    let clean = strip_markdown_code(text);
    let lines: Vec<&str> = clean.lines().map(str::trim).collect();
    for (i, line) in lines.iter().enumerate() {
        if !line.ends_with('?') { continue; }
        let opts = lines[i + 1..].iter().take_while(|l| !l.is_empty()).filter(|l| {
            let t = l.trim_start();
            t.starts_with("- ") || t.starts_with("* ") || t.starts_with("1.") || t.starts_with("2.") || t.starts_with("Option ") || t.starts_with("**Option ")
        }).count();
        if opts >= 2 {
            return Some(format!("Buried prose decision fork detected (`{}`) with {opts} inline options; surface choices via `ask_owner` or `end_tasks(..., follow_up={{question, options}})` instead.", crate::short(line, 80)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unexplained_internal_ids_catches_raw_ids_and_allows_human_links_and_domain_numbers() {
        for bad in [
            "Shipped fix for #4308 cleanly.",
            "Enforced R554 across all workers.",
            "Updated based on M35 context.",
            "Applied [R4] and [M2] safely.",
            "Waiting on task #42 to complete.",
            "See [#4469](hive://task/4469) for details.",
            "Closed (#88) after verifying tests.",
            "Follow rule R625 when replying.",
        ] {
            assert!(check_unexplained_internal_ids(bad).is_some(), "expected rejection for {bad:?}");
        }
        for ok in [
            "Shipped [Wave 3B verifier upgrades](hive://task/4308) cleanly.",
            "Patched pronunciation audio synthesis for entry #42 and PR #19.",
            "Fixed issue #128 in the parser and verified on Apple M3 Pro.",
            "Stored artifacts in Cloudflare R2 bucket and tested DeepSeek R1.",
            "Verified accent color: #5b9bf8 and background: #0e0f12.",
            "Example code: `#4308` and `R554` and ```\nM35 #4469\n```.",
            "Links: https://github.com/org/repo/issues/1234 and hive://task/4469.",
        ] {
            assert!(check_unexplained_internal_ids(ok).is_none(), "false positive on {ok:?}: {:?}", check_unexplained_internal_ids(ok));
        }
    }

    #[test]
    fn buried_decision_prose_catches_inline_forks_and_passes_answers() {
        assert!(check_buried_decision_prose("Root cause fixed. Which layout would you prefer?\n- Option A: Compact\n- Option B: Detailed").is_some());
        assert!(check_buried_decision_prose("How should we scope this rule?\n1. Project-only\n2. Global").is_some());
        assert!(check_buried_decision_prose("Root cause: stale cache key.\n\nFix:\n- Updated key\n- Added test").is_none());
        assert!(check_buried_decision_prose("```md\nWhich option?\n- A\n- B\n```").is_none());
    }
}
