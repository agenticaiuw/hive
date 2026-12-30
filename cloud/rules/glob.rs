//! Glob matching, event normalization, and lightweight word/stem helpers.

fn glob_atom(glob: &str, path: &str) -> bool {
    let g: Vec<char> = glob.trim().replace('\\', "/").chars().collect();
    let p: Vec<char> = path.trim().replace('\\', "/").chars().collect();
    if g.is_empty() || (g.len() == 1 && g[0] == '*') { return true; }
    if p.is_empty() { return false; }
    let (mut gi, mut pi, mut star_g, mut star_p) = (0usize, 0usize, None, 0usize);
    while pi < p.len() {
        if gi < g.len() && (g[gi] == '?' || g[gi].eq_ignore_ascii_case(&p[pi])) {
            gi += 1; pi += 1;
        } else if gi < g.len() && g[gi] == '*' {
            while gi < g.len() && g[gi] == '*' { gi += 1; }
            star_g = Some(gi); star_p = pi;
        } else if let Some(sg) = star_g {
            star_p += 1; pi = star_p; gi = sg;
        } else { return false; }
    }
    while gi < g.len() && g[gi] == '*' { gi += 1; }
    gi == g.len()
}

fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0usize);
    for (i, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => { out.push(&s[start..i]); start = i + c.len_utf8(); }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn find_balanced_brace(s: &str) -> Option<(usize, usize)> {
    let (mut open, mut depth) = (None, 0usize);
    for (i, ch) in s.char_indices() {
        if ch == '{' {
            if depth == 0 { open = Some(i); }
            depth += 1;
        } else if ch == '}' && depth > 0 {
            depth -= 1;
            if depth == 0 { return open.map(|l| (l, i)); }
        }
    }
    None
}

fn glob_matches_bounded(glob: &str, path: &str, budget: &mut usize) -> bool {
    if *budget == 0 { return false; }
    let g = glob.trim();
    if g.is_empty() || g == "*" { return true; }
    if path.trim().is_empty() { return false; }
    for pipe_part in split_top_level(g, '|') {
        for part in split_top_level(pipe_part, ',') {
            if *budget == 0 { return false; }
            let part = part.trim();
            if part.is_empty() { continue; }
            if let Some((l, r)) = find_balanced_brace(part) {
                let (pre, inner, suf) = (&part[..l], &part[l + 1..r], &part[r + 1..]);
                for opt in split_top_level(inner, ',') {
                    for alt in split_top_level(opt, '|') {
                        if *budget == 0 { return false; }
                        *budget -= 1;
                        if glob_matches_bounded(&format!("{pre}{}{suf}", alt.trim()), path, budget) { return true; }
                    }
                }
            } else if glob_atom(part, path) {
                return true;
            }
        }
    }
    false
}

pub fn glob_matches(glob: &str, path: &str) -> bool {
    let mut budget = 64usize;
    glob_matches_bounded(glob, path, &mut budget)
}

pub(super) fn rule_glob_matches(glob: &str, folder: &str, rel: &str) -> bool {
    if glob_matches(glob, rel) { return true; }
    if let Some(stripped) = glob.strip_prefix("**/") {
        if glob_matches(stripped, rel) { return true; }
    }
    let abs = format!("{}/{}", folder.trim_end_matches(&['/', '\\'][..]), rel);
    glob_matches(glob, &abs)
}

pub(super) fn norm_event_eq(rule_ev: &str, cur_ev: &str) -> bool {
    let (a, b) = (rule_ev.trim().to_ascii_lowercase(), cur_ev.trim().to_ascii_lowercase());
    if a == b || a == "*" { return true; }
    fn canon(x: &str) -> &str {
        match x {
            "task_start" | "session_start" => "session_start",
            "pre_tool" | "pretooluse" | "before_edit" | "before_tool" => "before_edit",
            "user_prompt" | "on_prompt" => "on_prompt",
            _ => x,
        }
    }
    canon(&a) == canon(&b)
}

fn words_of(s: &str) -> Vec<String> {
    s.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|w| !w.is_empty()).map(String::from).collect()
}

pub(super) fn keyword_matches(prompt_low: &str, kw: &str) -> bool {
    let k = kw.trim().to_ascii_lowercase();
    if k.is_empty() || prompt_low.is_empty() { return false; }
    if k.contains(' ') { return prompt_low.contains(&k); }
    prompt_low.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').any(|w| w == k || (k.len() >= 5 && w.starts_with(&k)))
}

pub fn is_edit_tool(tool_name: &str) -> bool {
    let low = tool_name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "edit" | "write" | "multiedit" | "edit_file" | "write_file" | "write_to_file"
            | "replace_file_content" | "multi_replace_file_content" | "apply_patch"
            | "notebook_edit" | "mac_put_file" | "windows_put_file" | "put_file"
    )
}

pub fn is_ui_file(path: &str) -> bool {
    let low = path.trim().to_ascii_lowercase();
    [".svelte", ".css", ".scss", ".html", ".htm", ".swift", ".tsx", ".jsx", ".vue", ".storyboard", ".xib"]
        .iter()
        .any(|ext| low.ends_with(ext))
}

pub fn content_words(s: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "and", "for", "are", "but", "not", "you", "all", "can", "was", "one", "our", "out", "has", "his", "how", "its", "may", "now", "use", "way", "who", "any", "with", "that", "this", "from", "they", "will", "have", "been", "into", "your", "some", "them", "than", "then", "only", "also", "just", "like", "about", "through", "should", "would", "could"];
    let mut ws: Vec<String> = words_of(s).into_iter().filter(|w| w.len() >= 3 && !STOP.contains(&w.as_str())).collect();
    ws.sort(); ws.dedup(); ws
}

pub fn word_stem_eq(a: &str, b: &str) -> bool {
    a == b || { let (s, l) = if a.len() <= b.len() { (a, b) } else { (b, a) }; s.len() >= 4 && l.len() <= s.len() + 3 && l.starts_with(s) }
}
