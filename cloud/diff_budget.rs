//! Shared per-file budgeted unified diff assembly and wildcard file-hint scoping for harness + server.

pub const MAX_DIFF_BYTES: usize = 120_000;
pub const MAX_UNHINTED_COMMIT_FILES: usize = 80;
pub const LOCKFILES: &[&str] = &["Cargo.lock", "package-lock.json", "yarn.lock", "pnpm-lock.yaml"];
const FILE_EXTS: &[&str] = &[
    ".swift", ".rs", ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".svelte", ".css", ".scss", ".html",
    ".py", ".sh", ".ps1", ".json", ".jsonl", ".toml", ".md", ".yml", ".yaml", ".sql", ".txt", ".c", ".cc",
    ".cpp", ".h", ".hpp", ".go", ".cs", ".kt", ".java", ".rb", ".xml", ".plist", ".svg", ".vue", ".lock",
];

pub fn split_diff_sections(raw: &str) -> Vec<String> {
    let mut secs: Vec<Vec<&str>> = Vec::new();
    for line in raw.lines() {
        let starts = line.starts_with("diff --git ")
            || (line.starts_with("--- ") && secs.last().is_none_or(|x| !x.iter().rev().take(4).any(|l| l.starts_with("diff --git "))));
        if starts || secs.is_empty() { secs.push(vec![line]); } else { secs.last_mut().unwrap().push(line); }
    }
    secs.into_iter().filter_map(|s| {
        let mut t = s.join("\n");
        (!t.trim().is_empty()).then(|| { if !t.ends_with('\n') { t.push('\n'); } t })
    }).collect()
}

fn parse_truncated_totals(line: &str) -> Option<(usize, usize)> {
    let rest = line.trim().strip_prefix("... (file diff truncated: +")?;
    let (a_str, tail) = rest.split_once("/-")?;
    let r_str = tail.split_whitespace().next()?;
    Some((a_str.parse().ok()?, r_str.parse().ok()?))
}

pub fn count_section_lines(sec: &str) -> (usize, usize) {
    let (mut add, mut rem) = (0usize, 0usize);
    for l in sec.lines() {
        if let Some((ta, tr)) = parse_truncated_totals(l) {
            add = add.max(ta);
            rem = rem.max(tr);
        } else if l.starts_with('+') && !l.starts_with("+++") {
            add += 1;
        } else if l.starts_with('-') && !l.starts_with("---") {
            rem += 1;
        }
    }
    (add, rem)
}

fn section_header_line(sec: &str) -> String {
    if let Some(l) = sec.lines().find(|l| l.starts_with("diff --git ")) { return l.to_string(); }
    for (pref, trim) in [("+++ ", "b/"), ("--- ", "a/")] {
        for l in sec.lines().take(4) {
            if let Some(p) = l.strip_prefix(pref).map(str::trim).filter(|p| !p.is_empty() && *p != "/dev/null") {
                let clean = p.trim_start_matches(trim).trim_start_matches("./");
                return format!("diff --git a/{clean} b/{clean}");
            }
        }
    }
    sec.lines().next().unwrap_or("diff --git a/file b/file").to_string()
}

fn compact_section_entry(sec: &str) -> String {
    let (add, rem) = count_section_lines(sec);
    format!("{}\n... (file diff truncated: +{add}/-{rem} lines total)\n", section_header_line(sec))
}

fn trim_section_to_budget(sec: &str, max_bytes: usize) -> String {
    if sec.len() <= max_bytes { return sec.to_string(); }
    let (add, rem) = count_section_lines(sec);
    let note = format!("... (file diff truncated: +{add}/-{rem} lines total)\n");
    let body_cap = max_bytes.saturating_sub(note.len());
    let (mut out, mut saw_chg) = (String::new(), false);
    for l in sec.lines() {
        let is_hdr = ["diff --git ", "new file mode ", "deleted file mode ", "old mode ", "new mode ", "similarity index ", "rename from ", "rename to ", "index ", "--- ", "+++ ", "@@ "].iter().any(|p| l.starts_with(p));
        let is_chg = (l.starts_with('+') && !l.starts_with("+++")) || (l.starts_with('-') && !l.starts_with("---"));
        if out.len() + l.len() + 1 > body_cap {
            if !is_hdr && !saw_chg && is_chg && body_cap > out.len() + 2 {
                let mut k = (body_cap - out.len() - 1).min(l.len());
                while k > 1 && !l.is_char_boundary(k) { k -= 1; }
                if k > 1 { out.push_str(&l[..k]); out.push('\n'); saw_chg = true; }
            }
            break;
        }
        out.push_str(l); out.push('\n');
        if is_chg { saw_chg = true; }
    }
    if !saw_chg || out.len() + note.len() > max_bytes { return compact_section_entry(sec); }
    out.push_str(&note);
    out
}

pub fn assemble_budgeted_diff(sections: Vec<String>) -> String {
    if sections.is_empty() { return String::new(); }
    let total: usize = sections.iter().map(String::len).sum();
    if total <= MAX_DIFF_BYTES { return sections.concat(); }
    if sections.len() == 1 { return trim_section_to_budget(&sections[0], MAX_DIFF_BYTES); }
    let compacts: Vec<String> = sections.iter().map(|s| compact_section_entry(s)).collect();
    let min_bytes: Vec<usize> = sections.iter().zip(&compacts).map(|(s, c)| s.len().min(c.len())).collect();
    let total_min: usize = min_bytes.iter().sum();
    if total_min > MAX_DIFF_BYTES { return compacts.concat(); }
    let mut allocated = min_bytes;
    let mut need: Vec<usize> = sections.iter().enumerate().map(|(i, s)| s.len().saturating_sub(allocated[i])).collect();
    let mut extra = MAX_DIFF_BYTES - total_min;
    while extra > 0 {
        let active = need.iter().filter(|&&n| n > 0).count();
        let share = if active > 0 { extra / active } else { 0 };
        if share == 0 { break; }
        let mut settled = false;
        for i in 0..sections.len() {
            if need[i] > 0 && need[i] <= share { allocated[i] += need[i]; extra -= need[i]; need[i] = 0; settled = true; }
        }
        if !settled {
            for i in 0..sections.len() { if need[i] > 0 { allocated[i] += share; extra -= share; need[i] -= share; } }
            break;
        }
    }
    sections.iter().enumerate().map(|(i, s)| if s.len() <= allocated[i] { s.clone() } else { trim_section_to_budget(s, allocated[i]) }).collect()
}

fn trim_hint_token(raw: &str) -> String {
    let mut s = raw.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '_' | '~')).trim_start_matches('*').replace('\\', "/");
    while s.ends_with('*') && !s.ends_with("/*") { s.pop(); }
    s
}

pub fn wildcard_match(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.as_bytes(), text.as_bytes());
    let (mut pi, mut ti, mut star_p, mut star_t) = (0usize, 0usize, None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi].eq_ignore_ascii_case(&t[ti]) { pi += 1; ti += 1; }
        else if pi < p.len() && p[pi] == b'*' { star_p = Some(pi); pi += 1; star_t = ti; }
        else if let Some(sp) = star_p { pi = sp + 1; star_t += 1; ti = star_t; }
        else { return false; }
    }
    while pi < p.len() && p[pi] == b'*' { pi += 1; }
    pi == p.len()
}

pub fn extract_file_hints(outcome: &str) -> Vec<String> {
    let mut hints = Vec::new();
    for raw in outcome.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | ',' | ';')) {
        let mut s = trim_hint_token(raw);
        if let Some(rest) = s.strip_prefix("file://") { s = rest.to_string(); }
        if let Some((before_hash, _)) = s.split_once('#') { s = before_hash.to_string(); }
        loop {
            let Some((h, t)) = s.rsplit_once(':') else { break };
            if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit() || b == b'-') && t.bytes().any(|b| b.is_ascii_digit()) { s = h.to_string(); } else { break; }
        }
        let cleaned = trim_hint_token(&s);
        let clean = cleaned.trim_start_matches("./");
        let check = clean.trim_start_matches('/');
        if check.is_empty() || check.starts_with("http://") || check.starts_with("https://") || check.starts_with("api/files/") || check.contains("..") { continue; }
        let is_dir_glob = check.contains('/') && check.ends_with("/*") && check.len() > 2;
        if (is_dir_glob || FILE_EXTS.iter().any(|ext| check.to_ascii_lowercase().ends_with(ext))) && !hints.iter().any(|h| h == clean) {
            hints.push(clean.to_string());
        }
    }
    hints
}

pub fn candidate_matches_hint(candidate: &str, hint: &str) -> bool {
    let rel = candidate.replace('\\', "/");
    let h = hint.trim_start_matches("./").trim_start_matches('/');
    if h.is_empty() { return false; }
    if h.contains('*') {
        if h.contains('/') { wildcard_match(h, &rel) || wildcard_match(&format!("*/{h}"), &rel) }
        else { wildcard_match(h, rel.rsplit('/').next().unwrap_or(rel.as_str())) }
    } else {
        rel.eq_ignore_ascii_case(h)
            || (rel.len() > h.len() && rel.as_bytes()[rel.len() - h.len() - 1] == b'/' && rel[rel.len() - h.len()..].eq_ignore_ascii_case(h))
    }
}
