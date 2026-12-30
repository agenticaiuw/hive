//! Rule-tag reference scanning, scope canonicalization, and diff review heuristics.
use super::*;

fn extract_rule_tags(line: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find(RULE_TAG) {
        rest = &rest[i + RULE_TAG.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let boundary_ok = !rest.as_bytes().get(digits.len()).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
        if !digits.is_empty() && boundary_ok {
            if let Some(id) = digits.parse::<i64>().ok().filter(|&n| n > 0) {
                out.push(id);
            }
            rest = &rest[digits.len()..];
        }
    }
    out
}

pub fn extract_rule_citations(text: &str) -> Vec<i64> {
    extract_bracket_ids(text, 'R')
}

/// Extract active Knowledge Base memory citations like `[M12]` or `[m44]`.
pub fn extract_memory_citations(text: &str) -> Vec<i64> {
    extract_bracket_ids(text, 'M')
}

fn extract_bracket_ids(text: &str, prefix: char) -> Vec<i64> {
    let (up, lo) = (format!("[{}", prefix.to_ascii_uppercase()), format!("[{}", prefix.to_ascii_lowercase()));
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = match (rest.find(&up), rest.find(&lo)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    } {
        rest = &rest[i + 2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && rest[digits.len()..].starts_with(']') {
            if let Some(id) = digits.parse::<i64>().ok().filter(|&n| n > 0) {
                if !out.contains(&id) { out.push(id); }
            }
            rest = &rest[digits.len() + 1..];
        }
    }
    out
}

fn scan_tracked(files: &[(String, String)], folder: &str, rules: &[Value]) -> (HashMap<i64, Vec<Value>>, Vec<Value>) {
    let mut refs_map: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut orphans = Vec::new();
    let active_ids: HashSet<i64> = rules.iter()
        .filter(|r| r["active"].as_i64().unwrap_or(1) != 0)
        .filter_map(|r| r["id"].as_i64().filter(|&id| id > 0))
        .collect();
    let inactive_ids: HashSet<i64> = rules.iter()
        .filter(|r| r["active"].as_i64() == Some(0))
        .filter_map(|r| r["id"].as_i64().filter(|&id| id > 0))
        .collect();
    let glob_rules: Vec<(i64, String)> = rules.iter()
        .filter(|r| r["active"].as_i64().unwrap_or(1) != 0)
        .filter_map(|r| {
            let id = r["id"].as_i64().filter(|&n| n > 0)?;
            let g = rule_when_obj(r)?.get("path_glob").and_then(Value::as_str).map(str::trim).filter(|g| !g.is_empty() && *g != "*")?.to_string();
            Some((id, g))
        })
        .collect();
    let mut glob_counts: HashMap<i64, usize> = HashMap::new();
    for (rel, txt) in files {
        if txt.contains(RULE_TAG) {
            for (idx, line) in txt.lines().enumerate() {
                for rid in extract_rule_tags(line) {
                    if active_ids.contains(&rid) {
                        refs_map.entry(rid).or_default().push(json!({"path": rel, "line": idx + 1, "kind": "tag"}));
                    } else {
                        let reason = if inactive_ids.contains(&rid) { "inactive rule" } else { "missing rule" };
                        orphans.push(json!({"rule_id": rid, "path": rel, "line": idx + 1, "reason": reason}));
                    }
                }
            }
        }
        for (rid, glob) in &glob_rules {
            let cnt = glob_counts.entry(*rid).or_insert(0);
            if *cnt < 8 && rule_glob_matches(glob, folder, rel) {
                refs_map.entry(*rid).or_default().push(json!({"path": rel, "line": 0, "kind": "glob"}));
                *cnt += 1;
            }
        }
    }
    (refs_map, orphans)
}

pub fn scan_rule_refs(folder: &str, rules: &[Value]) -> (HashMap<i64, Vec<Value>>, Vec<Value>) {
    let files = tracked_text_files(folder);
    scan_tracked(&files, folder, rules)
}

fn norm_slug_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Canonicalizes machine-specific project root paths (`/opt/<slug>`, `/var/lib/hive/work/<slug>`,
/// `/Users/*/<slug>`, `/home/*/<slug>`, or a registered project root path) into machine-agnostic `project:<slug>`.
pub fn canonical_project_scope_from_folder(raw_folder: &str, projects: &[(String, String)]) -> Option<String> {
    let trimmed = raw_folder.trim().trim_end_matches(&['/', '\\'][..]);
    if trimmed.is_empty() || hive_protocol::is_ephemeral_workspace_dir(trimmed) { return None; }
    let norm = hive_protocol::canonical_folder(trimmed).replace('\\', "/");
    let raw_norm = trimmed.replace('\\', "/");
    for (pslug, ppath) in projects {
        let cp = ppath.trim().trim_end_matches(&['/', '\\'][..]);
        if cp.is_empty() || pslug.trim().is_empty() { continue; }
        let cpn = hive_protocol::canonical_folder(cp).replace('\\', "/");
        if norm.eq_ignore_ascii_case(&cpn) || raw_norm.eq_ignore_ascii_case(&cp.replace('\\', "/")) {
            let sl = pslug.trim().to_ascii_lowercase();
            if !sl.is_empty() && !sl.contains('/') && !sl.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("project:{sl}"));
            }
        }
    }
    let check_slug = |seg: &str| -> Option<String> {
        let low = seg.trim().to_ascii_lowercase();
        let reserved = matches!(
            low.as_str(),
            "" | "." | ".." | "library" | "desktop" | "downloads" | "documents" | "applications"
                | "movies" | "music" | "pictures" | "public" | "tmp" | "temp" | "scratch" | "work" | "shared"
        );
        if reserved || low.starts_with('.') || low.chars().all(|c| c.is_ascii_digit()) { return None; }
        let matched = projects.iter().find(|(pslug, _)| norm_slug_key(pslug) == norm_slug_key(&low)).map(|(pslug, _)| pslug.trim().to_ascii_lowercase());
        Some(format!("project:{}", matched.unwrap_or(low)))
    };
    for cand in [&raw_norm, &norm] {
        let segs: Vec<&str> = cand.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() == 2 && segs[0].eq_ignore_ascii_case("opt") {
            if let Some(sc) = check_slug(segs[1]) { return Some(sc); }
        } else if segs.len() == 5
            && segs[0].eq_ignore_ascii_case("var")
            && segs[1].eq_ignore_ascii_case("lib")
            && segs[2].eq_ignore_ascii_case("hive")
            && segs[3].eq_ignore_ascii_case("work")
        {
            if let Some(sc) = check_slug(segs[4]) { return Some(sc); }
        } else if segs.len() == 3 && (segs[0].eq_ignore_ascii_case("users") || segs[0].eq_ignore_ascii_case("home")) {
            if let Some(sc) = check_slug(segs[2]) { return Some(sc); }
        }
    }
    None
}

/// Canonicalize a rule scope into machine-agnostic `project:<slug>` for project roots
/// (`/opt/<slug>`, `/var/lib/hive/work/<slug>`, `/Users/*/<slug>`, or registered project paths),
/// while preserving sub-folder `folder:<canonical_path>` and other scope kinds.
// @synthesis: machine-agnostic project:<slug> supersedes machine-specific folder:/Users/... roots so rules apply identically across Mac and VM.
pub fn canonical_scope_with_projects(raw: &str, projects: &[(String, String)], aliases: &[(String, String)]) -> Result<String, String> {
    let sc = raw.trim();
    if sc.is_empty() { return Ok(String::new()); }
    if !["project:", "node:", "site:", "app:", "folder:"].iter().any(|p| sc.starts_with(p)) {
        return Err("scope is project:<slug>, node:<kind>, site:<host>, app:<name>, folder:<path>, or empty".into());
    }
    if let Some(p) = sc.strip_prefix("project:") {
        let slug = p.trim().to_ascii_lowercase();
        let key = norm_slug_key(&slug);
        if !key.is_empty() {
            for (pslug, ppath) in projects {
                let base = Path::new(ppath.trim().trim_end_matches(&['/', '\\'][..])).file_name().and_then(|n| n.to_str()).unwrap_or("");
                if norm_slug_key(pslug) == key || (!base.is_empty() && norm_slug_key(base) == key) {
                    return Ok(format!("project:{}", pslug.trim().to_ascii_lowercase()));
                }
            }
        }
        return Ok(format!("project:{slug}"));
    }
    if let Some(f) = sc.strip_prefix("folder:") {
        let mut p = f.trim().trim_end_matches(&['/', '\\'][..]).to_string();
        for (old, new) in aliases {
            let o = old.trim().trim_end_matches(&['/', '\\'][..]);
            let n = new.trim().trim_end_matches(&['/', '\\'][..]);
            if !o.is_empty() && !n.is_empty() && (p == o || p.strip_prefix(o).is_some_and(|r| r.starts_with('/') || r.starts_with('\\'))) {
                p = format!("{n}{}", &p[o.len()..]);
                break;
            }
        }
        if let Some(proj_sc) = canonical_project_scope_from_folder(&p, projects) {
            return Ok(proj_sc);
        }
        let canon = hive_protocol::canonical_folder(&p);
        return Ok(format!("folder:{}", if canon.is_empty() { p } else { canon }));
    }
    Ok(sc.into())
}

pub fn diff_files_from(folder: &str, base_ref: &str) -> Vec<String> {
    let mut files = Vec::new();
    let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
    let out = Command::new("git").args(["-C", folder, "diff", "--name-only", ref_arg]).output()
        .ok().filter(|o| o.status.success());
    if let Some(o) = out {
        for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
            if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
        }
    } else {
        for sub in [["diff", "--cached", "--name-only"].as_slice(), ["diff", "--name-only"].as_slice()] {
            if let Ok(o) = Command::new("git").arg("-C").arg(folder).args(sub).output() {
                for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
                    if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
                }
            }
        }
    }
    if let Ok(o) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
        for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
            if !files.iter().any(|x| x == l) { files.push(l.to_string()); }
        }
    }
    files
}

pub fn diff_needs_review_from(folder: &str, base_ref: &str) -> (bool, String, Vec<String>) {
    diff_needs_review_scoped(folder, base_ref, &[])
}

pub fn diff_needs_review_scoped(folder: &str, base_ref: &str, scoped: &[String]) -> (bool, String, Vec<String>) {
    let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() };
    let Ok(o) = Command::new("git").args(["-C", folder, "diff", ref_arg, "--numstat"]).output() else { return (false, String::new(), vec![]); };
    let scope_set: Option<HashSet<String>> = (!scoped.is_empty()).then(|| {
        let nf = hive_protocol::normalize_rel_path(folder);
        let cf = hive_protocol::normalize_rel_path(&hive_protocol::canonical_folder(folder));
        let strip = |raw: &str| {
            let p = hive_protocol::normalize_rel_path(raw);
            for pref in [&nf, &cf] {
                if !pref.is_empty() {
                    if let Some(rest) = p.strip_prefix(&format!("{pref}/")) { return rest.to_string(); }
                }
            }
            p
        };
        scoped.iter().map(|s| strip(s)).filter(|s| !s.is_empty()).collect()
    });
    let in_scope = |f: &str| scope_set.as_ref().is_none_or(|s| s.contains(&hive_protocol::normalize_rel_path(f)));
    let (mut added, mut deleted, mut files, mut sensitive) = (0usize, 0usize, Vec::new(), false);
    let is_sens = |f: &str| {
        let low = f.to_ascii_lowercase();
        is_protected_path(f) || ["auth", "cred", "migration", ".github/workflows"].iter().any(|k| low.contains(k))
    };
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        let mut cols = line.split('\t');
        let a = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        let d = cols.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        let Some(f) = cols.next().filter(|s| !s.is_empty()) else { continue };
        if !in_scope(f) { continue; }
        added += a; deleted += d;
        if is_sens(f) { sensitive = true; }
        files.push(f.to_string());
    }
    if let Ok(u) = Command::new("git").args(["-C", folder, "ls-files", "--others", "--exclude-standard"]).output() {
        for f in String::from_utf8_lossy(&u.stdout).lines().map(str::trim).filter(|s| !s.is_empty()) {
            if !in_scope(f) || files.iter().any(|x| x == f) { continue; }
            let lines = std::fs::read_to_string(Path::new(folder).join(f)).map(|s| s.lines().count()).unwrap_or(0);
            added += lines;
            if is_sens(f) { sensitive = true; }
            files.push(f.to_string());
        }
    }
    if files.is_empty() { return (false, String::new(), files); }
    let stat = format!("+{} -{} across {} file{}", added, deleted, files.len(), if files.len() == 1 { "" } else { "s" });
    (sensitive || (added + deleted > 250 && files.len() >= 5), stat, files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canonical_scope_with_projects;

    #[test]
    fn extracts_citations_and_canonicalizes_project_scopes() {
        assert_eq!(extract_rule_citations("Applied [R12] and [r4] ([R12])"), vec![12, 4]);
        assert_eq!(extract_memory_citations("Used [M14] and [m3] ([M14])"), vec![14, 3]);
        let projs = vec![("hive".into(), "/Users/you/hive".into()), ("demo_codec".into(), "/Users/you/demo_codec".into())];
        let aliases = vec![("/Users/you/image_compression".into(), "/Users/you/demo_codec".into())];
        assert_eq!(canonical_scope_with_projects("project:hive", &projs, &aliases).unwrap(), "project:hive");
        assert_eq!(canonical_scope_with_projects("project:democodec", &projs, &aliases).unwrap(), "project:demo_codec");
        assert_eq!(canonical_scope_with_projects("folder:/opt/hive", &projs, &aliases).unwrap(), "project:hive");
        assert_eq!(canonical_scope_with_projects("folder:/var/lib/hive/work/demo-font", &projs, &aliases).unwrap(), "project:demo-font");
        assert_eq!(canonical_scope_with_projects("folder:/Users/you/hive/", &projs, &aliases).unwrap(), "project:hive");
        assert_eq!(canonical_scope_with_projects("folder:/Users/you/image_compression/sub/", &projs, &aliases).unwrap(), "folder:/Users/you/demo_codec/sub");
    }
}
