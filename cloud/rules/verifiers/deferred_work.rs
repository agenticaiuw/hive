use super::outcome_hygiene::strip_markdown_code;

pub(super) fn cites_task_id(s: &str) -> bool {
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

fn expand_braces(p: &str, budget: &mut usize) -> Vec<String> {
    let Some((l, r)) = (*budget > 0).then(|| p.find('{').zip(p.find('}')).filter(|(l, r)| l < r)).flatten() else { return vec![p.into()]; };
    let mut out = Vec::new();
    for alt in p[l + 1..r].split(',') { if *budget == 0 { break; } *budget -= 1; for rest in expand_braces(&format!("{}{}{}", &p[..l], alt.trim(), &p[r + 1..]), budget) { if !out.contains(&rest) { out.push(rest); } } }
    if out.is_empty() { vec![p.into()] } else { out }
}

fn is_colon_resource_tag(s: &str) -> bool {
    let Some((prefix, rest)) = s.split_once(':') else { return false };
    prefix.len() >= 2 && !prefix.contains(['/', '\\', '*', '?']) && !rest.is_empty() && !rest.starts_with(['/', '\\'])
}

fn footprints_overlap_atom(a: &str, b: &str) -> bool {
    let pfx = |d: &str, c: &str| c.strip_prefix(d).is_some_and(|r| r.starts_with('/') || r.starts_with(':'));
    if a.is_empty() || b.is_empty() { return false; }
    if a == b { return true; }
    if is_colon_resource_tag(a) != is_colon_resource_tag(b) { return pfx(a, b) || pfx(b, a); }
    if matches!(a, "." | "*" | "**") || matches!(b, "." | "*" | "**") || pfx(a, b) || pfx(b, a) { return true; }
    let (ga, gb) = (a.contains(['*', '?']), b.contains(['*', '?']));
    fn base_of(p: &str) -> &str { p.split(['*', '?']).next().unwrap_or("").trim_end_matches(&['/', ':'][..]) }
    let is_dir = |p: &str| !p.contains(':') && !p.rsplit('/').next().unwrap_or("").contains('.');
    fn ext_of(p: &str) -> Option<&str> { p.rsplit('/').next().unwrap_or(p).rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && !e.contains(['*', '?'])) }
    if ga != gb { let (g, lit) = if ga { (a, b) } else { (b, a) }; let base = base_of(g); return crate::rules::glob_matches(g, lit) || (!base.is_empty() && (base == lit || pfx(lit, base) || (is_dir(lit) && pfx(base, lit)))); }
    if ga && gb { let (ba, bb) = (base_of(a), base_of(b)); return crate::rules::glob_matches(a, b) || crate::rules::glob_matches(b, a) || (!ba.is_empty() && !bb.is_empty() && (ext_of(a).is_none() || ext_of(b).is_none() || ext_of(a) == ext_of(b)) && (ba == bb || pfx(ba, bb) || pfx(bb, ba))); }
    false
}

/// Returns true when two normalized file, directory, glob, or symbolic resource footprints overlap.
pub fn footprints_overlap(a: &str, b: &str) -> bool {
    if !a.contains('{') && !b.contains('{') { return footprints_overlap_atom(a, b); }
    let (mut ba, mut bb) = (16usize, 16usize);
    expand_braces(a, &mut ba).iter().any(|x| expand_braces(b, &mut bb).iter().any(|y| footprints_overlap_atom(x, y)))
}
