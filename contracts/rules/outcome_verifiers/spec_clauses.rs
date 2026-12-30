//! Clause-level grammatical primitives for distinguishing UI visual deliverables
//! from explicit UI exclusions, text/data before/after comparisons, and input screenshot references.

use super::super::verifiers::{strip_attachment_wrappers, strip_markdown_code, strip_quoted_examples};

pub(super) struct CleanedSpec {
    pub title_low: String,
    pub raw_quote_low: String,
    pub title_clauses: Vec<(String, Vec<String>)>,
    pub quote_clauses: Vec<(String, Vec<String>)>,
    pub path_clauses: Vec<(String, Vec<String>)>,
}

fn strip_fenced_code_only(text: &str) -> String {
    let (mut out, mut fence) = (String::with_capacity(text.len()), None::<char>);
    for raw in text.lines() {
        let t = raw.trim_start();
        if let Some(fc) = fence {
            if t.starts_with(fc) && t.chars().take_while(|&c| c == fc).count() >= 3 { fence = None; }
            out.push('\n');
            continue;
        }
        if let Some((fc, rest)) = t.strip_prefix("```").map(|r| ('`', r)).or_else(|| t.strip_prefix("~~~").map(|r| ('~', r))) {
            if !rest.contains(if fc == '`' { "```" } else { "~~~" }) { fence = Some(fc); }
            out.push('\n');
            continue;
        }
        out.push_str(&raw.replace('`', " "));
        out.push('\n');
    }
    out
}

fn is_boilerplate_line(l: &str) -> bool {
    l.starts_with("rules (") || l.starts_with("- r") || l.starts_with("context:")
        || l.starts_with("project summary:") || l.starts_with("subagent tracking")
        || l.contains("e.g.") || l.contains("for example") || l.contains("false positive")
        || l.contains("never hide") || l.contains("do not hide") || l.contains("visual proof check")
        || l.contains("requests_visual_deliverable")
}

fn split_clauses(text: &str) -> Vec<&str> {
    let (mut out, mut start) = (Vec::new(), 0usize);
    let mut iter = text.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        let dot_end = ch == '.' && iter.peek().is_none_or(|&(_, nx)| nx.is_whitespace())
            && !matches!(text[start..idx].rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '.').next().unwrap_or(""), "vs" | "eg" | "ie" | "e.g" | "i.e" | "etc");
        if matches!(ch, ';' | '\n' | '!' | '?' | ',' | '(' | ')' | ':' | '—' | '–') || dot_end {
            let part = text[start..idx].trim();
            if !part.is_empty() { out.push(part); }
            start = idx + ch.len_utf8();
        }
    }
    let tail = text[start..].trim();
    if !tail.is_empty() { out.push(tail); }
    out
}

pub(super) fn clause_tokens(clause: &str) -> Vec<String> {
    clause.split(|c: char| !c.is_ascii_alphanumeric() && c != '\'' && c != '\u{2019}')
        .map(|w| w.replace(['\'', '\u{2019}'], ""))
        .filter(|w| !w.is_empty())
        .collect()
}

fn tokenize_clauses(text: &str) -> Vec<(String, Vec<String>)> {
    split_clauses(text).into_iter().map(|c| (c.to_string(), clause_tokens(c))).filter(|(_, t)| !t.is_empty()).collect()
}

fn filter_lines(raw: &str) -> String {
    strip_quoted_examples(raw).lines().filter(|l| !is_boilerplate_line(&l.trim().to_ascii_lowercase())).collect::<Vec<_>>().join("\n").to_ascii_lowercase()
}

pub(super) fn clean_spec(title: &str, quote: &str) -> CleanedSpec {
    let (tu, qu) = (strip_attachment_wrappers(title), strip_attachment_wrappers(quote));
    let title_low = strip_markdown_code(&tu).to_ascii_lowercase();
    let raw_quote = strip_markdown_code(&qu);
    CleanedSpec {
        title_clauses: tokenize_clauses(&title_low),
        quote_clauses: tokenize_clauses(&filter_lines(&raw_quote)),
        path_clauses: tokenize_clauses(&filter_lines(&strip_fenced_code_only(&format!("{tu}\n{qu}")))),
        title_low,
        raw_quote_low: raw_quote.to_ascii_lowercase(),
    }
}

fn is_ui_exclusion_target(toks: &[String], idx: usize) -> bool {
    let Some(w) = toks.get(idx).map(String::as_str) else { return false; };
    if matches!(w, "ui" | "frontend" | "css" | "scss" | "html" | "svelte" | "swiftui" | "tsx" | "jsx" | "vue" | "dom" | "webview" | "styling" | "screenshot" | "screenshots") { return true; }
    if w == "front" && toks.get(idx + 1).is_some_and(|n| n == "end") { return true; }
    if w == "visual" {
        return matches!(toks.get(idx + 1).map(String::as_str), None | Some("change" | "changes" | "edit" | "edits" | "proof" | "deliverable" | "deliverables" | "work" | "update" | "updates" | "check" | "verification" | "diff" | "output" | "ui" | "layer" | "surface" | "file" | "files" | "polish" | "redesign"));
    }
    w == "layout" && matches!(toks.get(idx + 1).map(String::as_str), Some("change" | "changes" | "edit" | "edits" | "work" | "update" | "updates"))
}

pub(super) fn clause_excludes_ui(toks: &[String]) -> bool {
    for (i, tok) in toks.iter().enumerate() {
        let w = tok.as_str();
        if matches!(w, "no" | "non" | "zero" | "without") {
            let j = if toks.get(i + 1).is_some_and(|n| matches!(n.as_str(), "new" | "extra" | "any" | "other" | "additional" | "further" | "user")) { i + 2 } else { i + 1 };
            if is_ui_exclusion_target(toks, j) { return true; }
        }
        if matches!(w, "skip" | "avoid" | "exclude" | "excluding" | "omit" | "omitting" | "forbid" | "forbidding" | "ignore" | "ignoring") {
            for j in (i + 1)..(i + 5).min(toks.len()) {
                if matches!(toks[j].as_str(), "but" | "except" | "instead" | "only") { break; }
                if is_ui_exclusion_target(toks, j) { return true; }
            }
        }
        if matches!(w, "not" | "never" | "dont" | "without" | "mustnt" | "shouldnt") {
            let prev = i.checked_sub(1).and_then(|p| toks.get(p)).map(String::as_str);
            if w == "not" && matches!(prev, None | Some("is" | "are" | "its" | "this" | "task")) {
                let j = if toks.get(i + 1).is_some_and(|n| matches!(n.as_str(), "a" | "an")) { i + 2 } else { i + 1 };
                if is_ui_exclusion_target(toks, j) { return true; }
            }
            if !(w == "not" && matches!(prev, Some("does" | "did" | "is" | "are" | "was" | "were" | "can" | "could" | "will" | "would"))) {
                for v in (i + 1)..(i + 3).min(toks.len()) {
                    if matches!(toks[v].as_str(), "touch" | "touching" | "edit" | "editing" | "modify" | "modifying" | "change" | "changing" | "alter" | "altering" | "update" | "updating" | "include" | "including" | "attach" | "attaching" | "capture" | "capturing" | "take" | "taking" | "require" | "requiring" | "need" | "needing" | "add" | "adding" | "make" | "making" | "do" | "doing" | "involve" | "involving" | "affect" | "affecting") {
                        for j in (v + 1)..(v + 6).min(toks.len()) {
                            if matches!(toks[j].as_str(), "but" | "except" | "instead" | "only") { break; }
                            if is_ui_exclusion_target(toks, j) { return true; }
                        }
                    }
                }
            }
        }
        if is_ui_exclusion_target(toks, i) && toks[(i + 1)..(i + 5).min(toks.len())].iter().any(|n| matches!(n.as_str(), "untouched" | "unchanged" | "unmodified" | "excluded" | "skipped" | "unnecessary" | "exempt")) { return true; }
    }
    false
}

fn is_backend_scope_noun(w: &str) -> bool {
    matches!(w, "backend" | "server" | "python" | "rust" | "go" | "golang" | "cli" | "api" | "sql" | "database" | "db" | "logic" | "unittest" | "pytest" | "script" | "string" | "data" | "algorithm" | "ipa" | "text" | "bash" | "shell")
}

pub(super) fn spec_explicitly_excludes_ui(spec: &CleanedSpec) -> bool {
    spec.title_clauses.iter().chain(spec.quote_clauses.iter()).any(|(_, toks)| {
        clause_excludes_ui(toks) || toks.iter().enumerate().any(|(i, tok)| match tok.as_str() {
            "pure" => toks[(i + 1)..(i + 3).min(toks.len())].iter().any(|n| is_backend_scope_noun(n)),
            "only" => (i > 0 && is_backend_scope_noun(&toks[i - 1])) || toks.get(i + 1).is_some_and(|n| matches!(n.as_str(), "backend" | "server" | "python" | "rust" | "cli" | "sql" | "api" | "unittest" | "pytest")),
            _ => false,
        })
    })
}

pub(super) fn is_unambiguous_ui_word(w: &str) -> bool {
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    matches!(b, "styling" | "stylesheet" | "css" | "scss" | "sidebar" | "navbar" | "modal" | "dialog" | "button" | "responsive" | "typography" | "frontend" | "webview" | "swiftui" | "svelte" | "mockup" | "wireframe")
        || w.starts_with("redesign") || w.starts_with("restyle")
}

pub(super) fn token_is_ui_surface(toks: &[String], i: usize) -> bool {
    let w = toks[i].as_str();
    if is_unambiguous_ui_word(w) { return true; }
    let b = if w.ends_with("ss") { w } else { w.strip_suffix('s').unwrap_or(w) };
    let (prev, next) = (i.checked_sub(1).and_then(|p| toks.get(p)).map(String::as_str), toks.get(i + 1).map(String::as_str));
    match b {
        "header" => !matches!(prev, Some("http" | "https" | "request" | "response" | "auth" | "authorization" | "csv" | "tsv" | "table" | "file" | "packet" | "tcp" | "ip" | "jwt" | "cors" | "mime" | "email" | "mail" | "markdown" | "column" | "binary" | "cache" | "content" | "custom"))
            && !matches!(next, Some("file" | "files" | "parser" | "parsing" | "value" | "values" | "field" | "fields")),
        "layout" => !matches!(prev, Some("memory" | "struct" | "disk" | "directory" | "folder" | "repo" | "repository" | "package" | "module" | "schema" | "migration" | "binary" | "packet" | "buffer" | "keyboard")),
        "alignment" => !matches!(prev, Some("memory" | "byte" | "bit" | "struct" | "forced" | "phoneme" | "ipa" | "audio" | "speech" | "sequence" | "intent" | "outcome" | "task" | "data" | "time" | "timestamp")),
        "card" => !matches!(prev, Some("credit" | "debit" | "payment" | "gift" | "sim" | "sd" | "graphics" | "gpu" | "sound" | "network" | "loyalty" | "id")),
        "dashboard" | "footer" | "spacing" | "theme" | "component" => true,
        _ => false,
    }
}

pub(super) fn clause_has_ui_surface(clause: &str, toks: &[String]) -> bool {
    (0..toks.len()).any(|i| token_is_ui_surface(toks, i))
        || ["ui cleanup", "visual cleanup", "visual change", "visual polish", "visual redesign", "web ui", "mac ui", "ios ui", "page layout", "ui layout"].iter().any(|p| clause.contains(p))
}

pub(super) fn is_deliverable_verb(w: &str) -> bool {
    matches!(w, "capture" | "take" | "attach" | "include" | "grab" | "record" | "render" | "show" | "send" | "share" | "provide" | "embed")
}

/// True when `toks[idx]` (`screenshot`/`screenshots`) is an input/reference mention, API route noun,
/// or attributive noun modifier (`4 screenshot utterances`, `from the screenshot`, `screenshot shows`).
pub(super) fn is_screenshot_input_reference(toks: &[String], idx: usize) -> bool {
    let (w, prev, next) = (toks[idx].as_str(), idx.checked_sub(1).and_then(|p| toks.get(p)).map(String::as_str), toks.get(idx + 1).map(String::as_str));
    if matches!(prev, Some("api")) || matches!(next, Some("endpoint" | "endpoints" | "route" | "routes" | "handler" | "handlers" | "api" | "upload" | "service" | "storage" | "bucket")) { return true; }
    if matches!(next, Some("shows" | "show" | "showed" | "showing" | "displays" | "display" | "contains" | "contain" | "has" | "have" | "depicts" | "depict" | "lists" | "list" | "mentions" | "mention" | "indicates" | "indicate" | "says" | "say" | "captures" | "captured")) { return true; }
    let mut back = idx;
    while back > 0 {
        back -= 1;
        let pw = toks[back].as_str();
        if matches!(pw, "the" | "this" | "that" | "these" | "those" | "a" | "an" | "my" | "our" | "your" | "their" | "all" | "both" | "attached" | "uploaded" | "provided" | "given" | "above" | "earlier" | "original" | "existing" | "reference" | "ref" | "owner" | "owners" | "user" | "users" | "bug" | "error" | "input" | "source") || pw.bytes().all(|b| b.is_ascii_digit()) { continue; }
        if matches!(pw, "from" | "in" | "inside" | "on" | "per" | "across" | "see" | "seen" | "shown" | "extracted" | "parsed" | "read" | "transcribed" | "matching") { return true; }
        break;
    }
    if !toks[..idx].iter().any(|t| is_deliverable_verb(t)) && matches!(prev, Some("attached" | "uploaded" | "provided" | "given" | "above" | "earlier" | "original" | "existing" | "reference" | "ref" | "owner" | "owners" | "user" | "users" | "bug" | "error" | "input" | "source")) { return true; }
    if let Some(nx) = next {
        if matches!(nx, "utterance" | "utterances" | "text" | "word" | "words" | "phrase" | "phrases" | "string" | "strings" | "sentence" | "sentences" | "line" | "lines" | "item" | "items" | "case" | "cases" | "example" | "examples" | "sample" | "samples" | "entry" | "entries" | "transcript" | "transcripts" | "pronunciation" | "pronunciations" | "ipa" | "ocr" | "data" | "input" | "inputs" | "output" | "outputs" | "error" | "errors" | "bug" | "bugs" | "issue" | "issues" | "typo" | "typos" | "record" | "records" | "row" | "rows" | "value" | "values" | "field" | "fields" | "query" | "queries" | "prompt" | "prompts" | "message" | "messages" | "finding" | "findings" | "content" | "contents" | "snippet" | "snippets" | "quote" | "quotes" | "label" | "labels" | "name" | "names" | "number" | "numbers" | "token" | "tokens" | "log" | "logs" | "parser" | "verifier" | "gate" | "rule" | "test" | "tests" | "fixture" | "fixtures" | "mock" | "mocks") { return true; }
        if w == "screenshot" {
            let quantified = prev.is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit()) || matches!(p, "these" | "those"));
            let deliv_or_prep = matches!(nx, "proof" | "verification" | "verify" | "check" | "checks" | "comparison" | "comparisons" | "diff" | "diffs" | "capture" | "captures" | "evidence" | "deliverable" | "deliverables" | "preview" | "previews" | "pair" | "pairs" | "gallery" | "view" | "views" | "audit" | "review" | "demo" | "snapshot" | "snapshots" | "image" | "images" | "file" | "files" | "url" | "urls" | "link" | "links" | "attachment" | "attachments" | "of" | "for" | "in" | "on" | "at" | "to" | "with" | "and" | "or" | "before" | "after" | "above" | "below" | "desktop" | "mobile" | "ui" | "page" | "screen") || is_unambiguous_ui_word(nx);
            if quantified && !deliv_or_prep { return true; }
        }
    }
    false
}

fn is_non_visual_comparison_noun(w: &str) -> bool {
    matches!(w, "table" | "tables" | "matrix" | "csv" | "markdown" | "list" | "rows" | "columns" | "metric" | "metrics" | "latency" | "latencies" | "benchmark" | "benchmarks" | "timing" | "timings" | "perf" | "performance" | "throughput" | "memory" | "cpu" | "size" | "sizes" | "count" | "counts" | "number" | "numbers" | "stat" | "stats" | "score" | "scores" | "rate" | "rates" | "ratio" | "ratios" | "accuracy" | "precision" | "recall" | "f1" | "wer" | "cer" | "loss" | "cost" | "bytes" | "ms" | "p50" | "p95" | "p99" | "ipa" | "phoneme" | "phonemes" | "pronunciation" | "pronunciations" | "utterance" | "utterances" | "transcript" | "transcripts" | "text" | "string" | "strings" | "word" | "words" | "output" | "outputs" | "result" | "results" | "value" | "values" | "json" | "yaml" | "xml" | "sql" | "query" | "queries" | "plan" | "plans" | "log" | "logs" | "trace" | "traces" | "dump" | "diff" | "diffs" | "ast" | "stdout" | "stderr" | "payload" | "payloads" | "response" | "responses" | "mapping" | "mappings" | "example" | "examples" | "sample" | "samples" | "case" | "cases" | "data" | "record" | "records" | "entry" | "entries" | "schema" | "code" | "snippet" | "snippets" | "token" | "tokens")
}

fn window_has_visual_noun(toks: &[String], lo: usize, hi: usize) -> bool {
    (lo..hi.min(toks.len())).any(|idx| {
        let w = toks[idx].as_str();
        (matches!(w, "screenshot" | "screenshots") && !is_screenshot_input_reference(toks, idx))
            || matches!(w, "visual" | "visuals" | "preview" | "previews" | "render" | "rendered" | "image" | "images" | "photo" | "photos" | "capture" | "captures" | "snapshot" | "snapshots" | "mockup" | "mockups" | "video" | "recording" | "screencast" | "viewport" | "ui" | "desktop" | "mobile" | "screen" | "screens" | "page" | "pages")
            || token_is_ui_surface(toks, idx)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BeforeAfterKind { Visual, Data, Ambiguous }

pub(super) fn classify_before_after_clauses(clauses: &[(String, Vec<String>)]) -> Vec<BeforeAfterKind> {
    let mut kinds = Vec::new();
    for (ci, (_, toks)) in clauses.iter().enumerate() {
        let mut i = 0usize;
        while i < toks.len() {
            let a_idx = if toks[i] == "before" && toks.get(i + 1).is_some_and(|n| n == "after") { Some(i + 1) }
                else if toks[i] == "before" && toks.get(i + 1).is_some_and(|n| matches!(n.as_str(), "and" | "vs" | "versus" | "to")) && toks.get(i + 2).is_some_and(|n| n == "after") { Some(i + 2) }
                else { None };
            let Some(a) = a_idx else { i += 1; continue; };
            let (ahi, plo) = ((a + 4).min(toks.len()), i.saturating_sub(4));
            let kind = if window_has_visual_noun(toks, a + 1, ahi) { BeforeAfterKind::Visual }
                else if toks[a + 1..ahi].iter().any(|w| is_non_visual_comparison_noun(w)) { BeforeAfterKind::Data }
                else if window_has_visual_noun(toks, plo, i) { BeforeAfterKind::Visual }
                else if toks[plo..i].iter().any(|w| is_non_visual_comparison_noun(w)) { BeforeAfterKind::Data }
                else if i == 0 && ci > 0 {
                    let pt = &clauses[ci - 1].1;
                    let p0 = pt.len().saturating_sub(4);
                    if window_has_visual_noun(pt, p0, pt.len()) { BeforeAfterKind::Visual }
                    else if pt[p0..].iter().any(|w| is_non_visual_comparison_noun(w)) { BeforeAfterKind::Data }
                    else { BeforeAfterKind::Ambiguous }
                } else { BeforeAfterKind::Ambiguous };
            kinds.push(kind);
            i = a + 1;
        }
    }
    kinds
}
