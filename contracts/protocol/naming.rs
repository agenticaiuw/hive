use crate::fs_util::short;

pub fn is_noisy_question_title(raw: &str) -> bool {
    let l = raw.trim();
    l.is_empty() || l.contains("??") || (l.ends_with('?') && l.chars().count() < 24)
}

fn is_image_ext(low: &str) -> bool {
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".tiff"].iter().any(|e| low.ends_with(e))
}

fn strip_attachment_prefix(mut s: &str) -> (&str, Option<&'static str>) {
    let mut fallback: Option<&'static str> = None;
    loop {
        let t = s.trim_start();
        let Some(rest) = t.strip_prefix('[') else { break };
        let closed = rest.find(']');
        let inner = closed.map_or(rest, |e| &rest[..e]).trim();
        let low = inner.to_ascii_lowercase();
        let kind = ["image", "file", "attachment"].into_iter().find_map(|tag| {
            let after = low.strip_prefix(tag)?;
            if closed.is_none() && !after.contains(':') { return None; }
            let ok = if tag == "attachment" {
                after.is_empty() || after.starts_with([':', ' ', '#']) || after.starts_with(|c: char| c.is_ascii_digit())
            } else {
                let a = after.trim_start();
                let digits = a.trim_start_matches(|c: char| c.is_ascii_digit());
                a.is_empty() || a.starts_with(':') || (digits.len() < a.len() && (digits.is_empty() || digits.starts_with(':')))
            };
            ok.then_some(if tag == "image" || is_image_ext(&low) { "Image attachment" } else { "File attachment" })
        });
        let Some(k) = kind else { break };
        if fallback.is_none() || k == "Image attachment" { fallback = Some(k); }
        s = closed.map_or("", |e| rest[e + 1..].trim_start_matches([' ', '\t', '-', '—', '·', ':']));
    }
    (s.trim(), fallback)
}

pub fn derive_session_title(raw: &str, project: &str) -> String {
    let mut line = "";
    let mut att_fallback: Option<&'static str> = None;
    for raw_line in raw.lines() {
        let t = raw_line.trim();
        if t.is_empty() { continue; }
        if t.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("attachment:")) {
            let k = if is_image_ext(&t.to_ascii_lowercase()) { "Image attachment" } else { "File attachment" };
            if att_fallback.is_none() || k == "Image attachment" { att_fallback = Some(k); }
            continue;
        }
        let (cleaned, fb) = strip_attachment_prefix(t);
        if let Some(k) = fb { if att_fallback.is_none() || k == "Image attachment" { att_fallback = Some(k); } }
        if !cleaned.is_empty() { line = cleaned; break; }
    }
    let mut s = line.split_whitespace().collect::<Vec<_>>().join(" ");
    while let Some((cmd, tail)) = s.strip_prefix('/').and_then(|r| r.split_once(' ')) {
        if cmd.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) { s = tail.trim().into(); } else { break }
    }
    // Strip leading conversational/dictation fillers so titles start with the actual subject.
    const FILLERS: &[&str] = &[
        "oh so i was just thinking", "just for these things like in", "just for these things like", "just for these things",
        "we also need to make sure", "also at the same time", "and also at the same time",
        "i need to be able to", "i need a way to", "i need to", "i want to", "keep trying to",
        "help me", "and also", "also", "hey hive", "hey", "ok so", "okay so", "well", "actually",
        "just", "so", "um", "uh", "like", "please", "can you", "could you",
    ];
    for _ in 0..5 {
        let low = s.to_ascii_lowercase();
        let mut stripped = false;
        for f in FILLERS {
            if let Some(rest) = low.strip_prefix(f) {
                let tail = &s[f.len()..];
                let next_ok = rest.is_empty() || rest.starts_with([' ', ',', ':', ';', '-', '—']);
                if next_ok {
                    let clean = tail.trim_start_matches([' ', ',', ':', ';', '-', '—']);
                    if clean.chars().count() >= 10 {
                        s = clean.to_string();
                        stripped = true;
                        break;
                    }
                }
            }
        }
        if !stripped { break; }
    }
    // Collapse spoken hesitation fillers ("um", "uh") inside dictated prompts.
    let collapsed: Vec<&str> = s.split_whitespace().filter(|w| !matches!(w.trim_matches([',', '.', ';']).to_ascii_lowercase().as_str(), "um" | "uh")).collect();
    if !collapsed.is_empty() { s = collapsed.join(" "); }
    if let Some(p) = s.find('(') { if p >= 6 && (!s[p..].contains(')') || s.chars().count() > 44) { s = s[..p].trim().into(); } }
    s = s.trim_end_matches(['?', '!', '.', ',', ':', ';', '…', ' ']).trim().into();
    if s.chars().count() > 52 {
        let mut cut: String = s.chars().take(52).collect();
        if let Some(sp) = cut.rfind(' ') { if sp >= 18 { cut.truncate(sp); } }
        s = cut.trim().into();
    }
    // Trim dangling trailing connector words after truncation.
    const TRAIL: &[&str] = &["like", "and", "or", "the", "a", "an", "to", "for", "with", "of", "in", "on", "that", "this", "is", "are", "was", "be", "my", "our", "same"];
    loop {
        let t = s.trim_end_matches(['?', '!', '.', ',', ':', ';', '…', ' ']).trim();
        let Some((head, last)) = t.rsplit_once(' ') else { s = t.into(); break; };
        if head.chars().count() >= 14 && TRAIL.contains(&last.to_ascii_lowercase().as_str()) {
            s = head.trim().into();
        } else {
            s = t.into();
            break;
        }
    }
    if s.is_empty() {
        if let Some(fb) = att_fallback { return fb.into(); }
    }
    let named_project = !project.trim().is_empty() && !matches!(project.trim().to_ascii_lowercase().as_str(), "scratch" | "general" | "_general");
    if named_project && (s.is_empty() || is_noisy_question_title(line)) {
        let p = project.split(['_', '-']).filter(|w| !w.is_empty()).map(|w| { let mut c = w.chars(); c.next().map(|h| format!("{}{}", h.to_ascii_uppercase(), c.as_str())).unwrap_or_default() }).collect::<Vec<_>>().join(" ");
        if !p.is_empty() { return p; }
    }
    let mut c = s.chars();
    match c.next() { Some(h) if h.is_ascii_lowercase() => format!("{}{}", h.to_ascii_uppercase(), c.as_str()), _ => s }
}

pub fn strip_hive_apple_prefix(title: &str) -> &str {
    let t = title.trim();
    if t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("[hive]")) {
        return t[6..].trim_start_matches([' ', ':', '-', '—', '·']);
    }
    if t.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("hive:")) {
        return t[5..].trim();
    }
    t
}

pub fn tag_hive_apple_item(title: &str, notes: &str, source_quote: &str) -> (String, String) {
    let raw_t = title.trim();
    let tagged_title = if raw_t.is_empty() {
        String::new()
    } else if raw_t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("[hive]"))
        || raw_t.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("hive:"))
    {
        raw_t.to_string()
    } else {
        format!("[Hive] {raw_t}")
    };
    let raw_n = notes.trim();
    let low_n = raw_n.to_ascii_lowercase();
    let has_marker = low_n.contains("created by hive")
        || low_n.contains("hive assignment id:")
        || low_n.contains("hive exam id:");
    let quote = source_quote.trim();
    let stamp = if quote.is_empty() {
        "Created by Hive".to_string()
    } else {
        format!("Created by Hive · From: \"{}\"", short(quote, 140))
    };
    let tagged_notes = if has_marker {
        raw_n.to_string()
    } else if raw_n.is_empty() {
        stamp
    } else {
        format!("{raw_n}\n{stamp}")
    };
    (tagged_title, tagged_notes)
}

pub fn task_origin_label(source_node: &str) -> &'static str {
    let low = source_node.trim().to_ascii_lowercase();
    if low.is_empty() {
        return "";
    }
    if low.starts_with("phone")
        || low.contains("iphone")
        || low.contains("android")
        || low.contains("mobile")
        || low == "ios"
        || low.starts_with("ios:")
    {
        return "Mobile";
    }
    if low.contains("browser") {
        return "Browser";
    }
    ""
}
