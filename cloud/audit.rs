//! Codebase audit plans, rule-tag reference scanning, scope canonicalization, and diff review heuristics.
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

fn has_stale_marker(line: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| matches!(w, "TODO" | "FIXME"))
}

pub fn intent_audit(folder: &str, rules: &[Value]) -> Vec<Value> {
    let files = tracked_text_files(folder);
    let (_, orphans) = scan_tracked(&files, folder, rules);
    let mut findings: Vec<Value> = orphans.into_iter().map(|o| {
        let rid = o["rule_id"].as_i64().unwrap_or(0);
        let reason = crate::str_val(&o["reason"]);
        json!({
            "kind": "orphan_rule_tag",
            "severity": "warn",
            "path": o["path"],
            "line": o["line"],
            "rule_id": rid,
            "reason": reason,
            "detail": format!("Dangling {RULE_TAG}{rid} tag ({reason})"),
        })
    }).collect();
    for (rel, txt) in &files {
        let loc = txt.lines().count();
        if loc > 1500 {
            findings.push(json!({
                "kind": "monolith",
                "severity": "info",
                "path": rel,
                "line": 0,
                "loc": loc,
                "detail": format!("Large file ({loc} LOC > 1500) — review for modular split"),
            }));
        }
        let is_spec = Path::new(rel).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("SPECS.md") || n.eq_ignore_ascii_case("README.md"));
        for (idx, line) in txt.lines().enumerate() {
            if let Some(kind) = suppression_hack_kind(rel, line) {
                findings.push(json!({
                    "kind": "suppression_hack",
                    "severity": "warn",
                    "path": rel,
                    "line": idx + 1,
                    "detail": format!("Found {kind}; fix or delete unused code instead of suppressing"),
                }));
            }
            if is_spec && has_stale_marker(line) {
                findings.push(json!({
                    "kind": "stale_todo",
                    "severity": "info",
                    "path": rel,
                    "line": idx + 1,
                    "detail": format!("Stale marker in {rel}: {}", crate::short(line.trim(), 140)),
                }));
            }
        }
    }
    findings
}

const CODE_EXTS: &[&str] = &["rs", "swift", "cs", "ts", "tsx", "js", "jsx", "mjs", "svelte", "vue", "py", "go", "lean", "sql", "html", "css", "c", "cpp", "h", "java", "kt"];

pub fn audit_plan(folder: &str, rules: &[Value]) -> Value {
    let files = tracked_text_files(folder);
    let findings = intent_audit(folder, rules);
    let (mut code_files, mut total_loc, mut test_files) = (0usize, 0usize, 0usize);
    let (mut hotspots, mut style_spots): (Vec<(String, usize)>, Vec<(String, usize)>) = (Vec::new(), Vec::new());
    let mut dirs: std::collections::BTreeMap<String, (usize, usize)> = std::collections::BTreeMap::new();
    for (rel, txt) in &files {
        let low = rel.to_ascii_lowercase();
        let ext = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let is_code = CODE_EXTS.contains(&ext.as_str());
        let is_test = low.contains("test") || low.contains("spec.") || low.contains(".spec.");
        if is_code {
            let loc = txt.lines().count();
            code_files += 1;
            total_loc += loc;
            let top = rel.split('/').next().filter(|s| rel.contains('/') && !s.is_empty()).unwrap_or("(root)").to_string();
            let e = dirs.entry(top).or_default();
            e.0 += 1;
            e.1 += loc;
            let is_fixture = low.contains("/fixtures/") || low.contains("/generated/") || low.contains("/migrations/");
            if is_test { test_files += 1; } else if loc > 400 && !is_fixture {
                if ext == "css" || ext == "sql" || ext == "html" { style_spots.push((rel.clone(), loc)); } else { hotspots.push((rel.clone(), loc)); }
            }
        } else if is_test {
            test_files += 1;
        }
    }
    hotspots.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    style_spots.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if hotspots.len() < 5 { hotspots.extend(style_spots.into_iter().take(5 - hotspots.len())); }
    hotspots.truncate(5);
    let mut dir_list: Vec<(String, usize, usize)> = dirs.into_iter().map(|(d, (f, l))| (d, f, l)).collect();
    dir_list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    dir_list.truncate(6);
    let git_commits = Command::new("git").args(["-C", folder, "rev-list", "--count", "HEAD"]).output()
        .ok().filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<usize>().ok()).unwrap_or(0);
    let name = Path::new(folder).file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty()).unwrap_or("project").to_string();
    let spot_lbl = if hotspots.is_empty() { "No files over 400 LOC; scan for unused modules & duplicate helpers".into() }
        else { format!("Top hotspots: {}", hotspots.iter().take(3).map(|(p, l)| format!("{p} ({l} LOC)")).collect::<Vec<_>>().join(", ")) };
    let prop_lbl = format!("{git_commits} git commits, {test_files} test file{} — mine git history and expand invariant/property tests", if test_files == 1 { "" } else { "s" });
    let clean_lbl = if findings.is_empty() { "No dangling rule tags or suppression hacks detected".into() }
        else { format!("{} static finding{} (dangling rule tags, suppression hacks, or stale markers)", findings.len(), if findings.len() == 1 { "" } else { "s" }) };
    json!({
        "folder": folder, "name": name, "code_files": code_files, "total_loc": total_loc,
        "test_files": test_files, "git_commits": git_commits,
        "dirs": dir_list.iter().map(|(d, f, l)| json!({"dir": d, "files": f, "loc": l})).collect::<Vec<_>>(),
        "hotspots": hotspots.iter().map(|(p, l)| json!({"path": p, "loc": l})).collect::<Vec<_>>(),
        "findings_total": findings.len(),
        "findings": findings.into_iter().take(40).collect::<Vec<_>>(),
        "steps": [
            {"id": "security_invariants", "title": "Verify authorization, input validation & state invariants", "detail": "Review every backend & frontend handler for missing access checks, unescaped HTML rendering, unparameterized queries, untrusted URL/path handling, and broken state invariants (file:line repros)", "enabled": true},
            {"id": "property_tests", "title": "Mine git history & add randomized property tests", "detail": prop_lbl, "enabled": true},
            {"id": "perf_bottlenecks", "title": "Find hot-path performance & query bottlenecks", "detail": "Hunt N+1 loops, serial await waterfalls, unbounded scans, missing indexes, and heavy allocations across backend & frontend", "enabled": true},
            {"id": "dead_code", "title": "Purge AI slop, dead code, bloat & duplicate logic", "detail": spot_lbl, "enabled": true},
            {"id": "intent_cleanup", "title": "Clean suppressions, dangling rule tags & stale markers", "detail": clean_lbl, "enabled": true},
            {"id": "workspace", "title": "Publish interactive Audit Workspace", "detail": "Live defect catalog, property-test invariant coverage, perf fixes, and net LOC removed", "enabled": true},
        ]
    })
}

/// Authoritative multi-track codebase audit prompt (single source of truth across Mac, Windows, and Web).
pub fn audit_session_prompt(plan: &Value) -> String {
    let name = plan["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("project");
    let (cf, loc, tf, gc) = (plan["code_files"].as_u64().unwrap_or(0), plan["total_loc"].as_u64().unwrap_or(0), plan["test_files"].as_u64().unwrap_or(0), plan["git_commits"].as_u64().unwrap_or(0));
    let prop = if plan["has_property_tests"].as_bool().unwrap_or(false) { "present" } else { "MISSING (0 suites)" };
    let spots: Vec<String> = plan["hotspots"].as_array().into_iter().flatten().take(5).filter_map(|h| Some(format!("{} ({} LOC)", h["path"].as_str()?, h["loc"].as_u64()?))).collect();
    let dirs: Vec<String> = plan["dirs"].as_array().into_iter().flatten().take(6).filter_map(|d| Some(format!("{} ({} files, {} LOC)", d["dir"].as_str()?, d["files"].as_u64()?, d["loc"].as_u64()?))).collect();
    let enabled: Vec<&str> = plan["steps"].as_array().into_iter().flatten().filter(|s| s["enabled"].as_bool().unwrap_or(true)).filter_map(|s| s["id"].as_str()).collect();
    let has = |id: &str| enabled.is_empty() || enabled.contains(&id);
    let mut tracks = Vec::new();
    if has("security_invariants") {
        tracks.push("1) Correctness, Access-Control & Implicit-Invariant Reviewer — review EVERY backend & frontend handler in this repository for missing authorization/session checks, unescaped HTML rendering, unparameterized database queries, unvalidated URLs or file paths, and broken state-machine/data-integrity invariants. Report concrete file:line repros only.");
    }
    if has("property_tests") {
        tracks.push("2) Git-History Regression & Randomized Property-Test Designer — mine git log for recurring bug classes, cross-check existing tests, and design REAL seeded randomized property/invariant/state-machine tests (proptest / fast-check / deterministic seeded PRNG with PROP_SEED generating hundreds of random test cases per invariant — NEVER 1-5 static examples).");
    }
    if has("perf_bottlenecks") {
        tracks.push("3) Hot-Path Performance & Query Bottleneck Reviewer — locate N+1 DB/API loops, serial await waterfalls, unbounded queries/scans, missing indexes, and heavy hot-path allocations with exact file:line & expected speedup.");
    }
    if has("dead_code") || has("intent_cleanup") {
        tracks.push("4) Dead Code, AI Slop & Bloat Deletion Reviewer — measure baseline LOC per top-level directory, grep-verify unused files/routes/exports/CSS/helpers/suppressions, and list duplicated logic to collapse for major net-negative LOC.");
    }
    let hot = if spots.is_empty() { String::new() } else { format!("; code hotspots: {}", spots.join(", ")) };
    let subs = if dirs.is_empty() { String::new() } else { format!("\nSubsystems to cover: {}.", dirs.join(", ")) };
    format!(
        "Audit codebase: {name}\nFirst-party repository quality & formal-verification audit.\nBaseline: {cf} code files, {loc} LOC, {gc} git commits, {tf} test files, property tests: {prop}{hot}.{subs}\n\nPhase 1 — Parallel Deep Review (MANDATORY): Immediately spawn parallel subagents using the SAME model and reasoning effort — one per enabled track below — covering ALL subsystems above (never skip backend or frontend):\n{}\n\nPhase 2 — Fix, Property-Test & Delete (2 full passes):\n- Fix EVERY code-verified correctness, authorization, input-validation, and data-integrity defect (replace fragile regex/ad-hoc checks with proper parsers/state machines).\n- Add REAL seeded randomized property-based / state-machine test suites (`proptest` for Rust, `fast-check` or zero-dep seeded PRNG with `PROP_SEED` for TS/JS/Python), then run fresh random seeds (`PROP_SEED=$RANDOM`) to uncover and fix ADDITIONAL edge-case bugs.\n- Delete verified dead code, obsolete generators/styles, unused exports, and duplicated helpers (report real net LOC delta per directory).\n- Verify with full build, typecheck, unit + randomized property tests, and real runtime/browser checks.\n\nPhase 3 — Local Branch Only & Audit Workspace:\n- Keep all commits on a dedicated local audit branch (leave main/production and unrelated dirty edits untouched). NEVER run `git push` without explicit owner approval.\n- Publish & refresh the live interactive Audit Workspace showing every defect class & file:line fix, random seed & property-test coverage, perf wins, and net LOC removed.",
        tracks.join("\n")
    )
}

fn norm_slug_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Canonicalizes machine-specific project root paths (`/opt/<slug>`, `/var/lib/hive/work/<slug>`,
/// `/Users/*/<slug>`, `/home/*/<slug>`, or a registered project root path) into machine-agnostic `project:<slug>`.
pub fn canonical_project_scope_from_folder(raw_folder: &str, projects: &[(String, String)]) -> Option<String> {
    let trimmed = raw_folder.trim().trim_end_matches(&['/', '\\'][..]);
    if trimmed.is_empty() || crate::is_ephemeral_workspace_dir(trimmed) { return None; }
    let norm = crate::canonical_folder(trimmed).replace('\\', "/");
    let raw_norm = trimmed.replace('\\', "/");
    for (pslug, ppath) in projects {
        let cp = ppath.trim().trim_end_matches(&['/', '\\'][..]);
        if cp.is_empty() || pslug.trim().is_empty() { continue; }
        let cpn = crate::canonical_folder(cp).replace('\\', "/");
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
        let canon = crate::canonical_folder(&p);
        return Ok(format!("folder:{}", if canon.is_empty() { p } else { canon }));
    }
    Ok(sc.into())
}

fn html_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

/// Immediate interactive Audit Workspace HTML rendered from a scanned `audit_plan`.
pub fn render_audit_workspace_html(plan: &Value) -> String {
    let (name, cf, loc, tf, gc, fd) = (plan["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("project"), plan["code_files"].as_u64().unwrap_or(0), plan["total_loc"].as_u64().unwrap_or(0), plan["test_files"].as_u64().unwrap_or(0), plan["git_commits"].as_u64().unwrap_or(0), plan["findings_total"].as_u64().unwrap_or(0));
    let prop = if plan["has_property_tests"].as_bool().unwrap_or(false) { "Present" } else { "Missing" };
    let spots: Vec<Value> = plan["hotspots"].as_array().cloned().unwrap_or_default().into_iter().take(6).collect();
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default().into_iter().filter(|st| st["enabled"].as_bool().unwrap_or(true)).collect();
    let init = serde_json::to_string(&json!({"hotspots": spots, "steps": steps})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<div class="hive-kpis"><div class="hive-kpi"><b>{cf}</b><small>Code files</small></div><div class="hive-kpi"><b>{loc}</b><small>Total LOC</small></div><div class="hive-kpi"><b>{tf}</b><small>Tests ({prop} prop)</small></div><div class="hive-kpi"><b>{gc}</b><small>Git commits</small></div><div class="hive-kpi"><b>{fd}</b><small>Static findings</small></div></div>
<div class="hive-split" style="margin-top:12px"><div class="hive-stage"><div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:8px"><strong>Hotspots — {title}</strong><button class="btn" id="ar" type="button">Refresh</button></div><div id="ac"></div><div id="as" class="hive-matrix" style="margin-top:12px"></div></div><div class="hive-inspector" id="ai"><strong>Audit scan ready</strong><p style="font-size:12.5px;color:var(--muted);margin-top:6px">Click any hotspot or step to focus the agent. Updates live as bugs are fixed.</p></div></div>
<script>const P={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),I=document.getElementById('ai'),S=(t,d,a)=>{{I.innerHTML=`<strong>${{E(t)}}</strong><p style="font-size:12.5px;color:var(--muted);margin:8px 0 12px">${{E(d)}}</p><button class="btn primary" id="ag" type="button">Prioritize now</button>`;I.querySelector('#ag').onclick=()=>window.hive?.action?.(a);}};
if(P.hotspots.length&&window.hive?.viz?.chart)window.hive.viz.chart(document.getElementById('ac'),{{type:'bar',data:P.hotspots.map(h=>({{label:h.path.split('/').pop(),value:h.loc,full:h.path}})),onSelect:d=>S(d.full,`${{d.value}} LOC hotspot`,{{kind:'prioritize_hotspot',path:d.full,prompt:`Prioritize auditing and pruning ${{d.full}} (${{d.value}} LOC) and update the Audit Workspace.`}})}});
else{{document.getElementById('ac').innerHTML=P.hotspots.length?P.hotspots.map(h=>`<button class="btn" style="margin:3px" data-p="${{E(h.path)}}">${{E(h.path)}} · ${{h.loc}}</button>`).join(''):'<p style="color:var(--muted);font-size:12.5px">No files over 400 LOC.</p>';document.getElementById('ac').onclick=e=>{{const b=e.target.closest('button[data-p]');if(b)S(b.dataset.p,'Hotspot',{{kind:'prioritize_hotspot',path:b.dataset.p,prompt:`Prioritize auditing ${{b.dataset.p}} and update the Audit Workspace.`}});}};}}
const el=document.getElementById('as');el.innerHTML=P.steps.map((s,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(s.title)}}</span><small style="color:var(--honey)">Queued</small></button>`).join('');
el.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const s=P.steps[+b.dataset.i];S(s.title,s.detail,{{kind:'prioritize_step',step:s.id,prompt:`Prioritize audit step "${{s.title}}" and update the Audit Workspace.`}});}};
document.getElementById('ar').onclick=()=>window.hive?.action?.({{kind:'refresh_audit',prompt:'Update the Audit Workspace now with latest bug classes found, invariant/property-test coverage, and net LOC removed.'}});</script>"#,
        title = html_esc(name)
    )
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
        let nf = crate::normalize_rel_path(folder);
        let cf = crate::normalize_rel_path(&crate::canonical_folder(folder));
        let strip = |raw: &str| {
            let p = crate::normalize_rel_path(raw);
            for pref in [&nf, &cf] {
                if !pref.is_empty() {
                    if let Some(rest) = p.strip_prefix(&format!("{pref}/")) { return rest.to_string(); }
                }
            }
            p
        };
        scoped.iter().map(|s| strip(s)).filter(|s| !s.is_empty()).collect()
    });
    let in_scope = |f: &str| scope_set.as_ref().is_none_or(|s| s.contains(&crate::normalize_rel_path(f)));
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
    use crate::rules::canonical_scope_with_projects;

    #[test]
    fn audit_plan_reports_metrics_hotspots_and_property_test_gap() {
        let dir = std::env::temp_dir().join(format!("hive-audit-plan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let big = (0..450).map(|i| format!("pub fn f{i}() -> i32 {{ {i} }}\n")).collect::<String>();
        std::fs::write(dir.join("src/big.rs"), big).unwrap();
        std::fs::write(dir.join("src/app_test.rs"), "fn unit() {}\n").unwrap();
        std::fs::write(dir.join("src/styles.css"), (0..600).map(|i| format!(".c{i}{{color:red}}\n")).collect::<String>()).unwrap();
        std::fs::write(dir.join("courses.jsonl"), "{\"desc\":\"testing a scientific hypothesis\"}\n").unwrap();
        let _ = Command::new("git").args(["-C", &dir.to_string_lossy(), "init", "-q"]).status();
        let _ = Command::new("git").args(["-C", &dir.to_string_lossy(), "add", "."]).status();
        let _ = Command::new("git").args(["-C", &dir.to_string_lossy(), "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]).status();
        let plan = audit_plan(&dir.to_string_lossy(), &[]);
        assert_eq!(plan["code_files"].as_u64(), Some(3));
        assert_eq!(plan["test_files"].as_u64(), Some(1));
        assert_eq!(plan["git_commits"].as_u64(), Some(1));
        assert_eq!(plan["hotspots"][0]["path"].as_str(), Some("src/big.rs"));
        assert_eq!(plan["dirs"][0]["dir"].as_str(), Some("src"));
        assert_eq!(plan["steps"].as_array().map(Vec::len), Some(6));
        let p = audit_session_prompt(&plan);
        assert!(p.contains("Correctness, Access-Control & Implicit-Invariant Reviewer") && p.contains("PROP_SEED") && p.contains("Hot-Path Performance") && p.contains("Subsystems to cover: src") && p.contains("NEVER run `git push`"));
        let pa = personal_audit_plan_for("full");
        let pap = personal_audit_prompt(&pa);
        assert!(pap.contains("Index My Life") && pap.contains("action_default") && pap.contains("1-Sentence Delegation") && pap.contains("save_playbook") && pap.contains("type_password(kind=\"list\")") && pap.contains("NEVER limit yourself to a preset checklist") && pap.contains("Background-First") && pap.contains("mac_take_over") && pap.contains("spawn_subagent") && pap.contains("NEVER invent ad-hoc object kinds") && pap.contains("STRICTLY READ-ONLY") && pap.contains("Full index") && pap.contains("STRICT REDACTION") && !pap.contains("Layer 1") && !pap.contains("10,000x") && render_personal_audit_workspace_html(&pa).contains("Index My Life"));
        let pa_sync = json!({"mode": "sync", "since_ms": 1700000000000i64, "focus": "dining: missing usual order"});
        let pap_sync = personal_audit_prompt(&pa_sync);
        assert!(pap_sync.contains("Incremental sync") && pap_sync.contains("1700000000000ms") && pap_sync.contains("dining: missing usual order"));
        assert_eq!(extract_memory_citations("Used [M14] and [m3] ([M14])"), vec![14, 3]);
        let pa_excl = json!({"mode": "full", "exclude": ["photos", "public_web"]});
        let pap_excl = personal_audit_prompt(&pa_excl);
        assert!(pap_excl.contains("EXPLICIT OWNER EXCLUSIONS") && pap_excl.contains("photos, public_web") && pap_excl.contains("do NOT run open-web OSINT"));
        assert_eq!(personal_audit_mode("delta"), "sync");
        assert_eq!(personal_audit_mode("incremental"), "sync");
        assert_eq!(personal_audit_mode("deep"), "full");
        assert_eq!(personal_audit_mode(""), "full");
        let projs = vec![("hive".into(), "/Users/you/hive".into()), ("demo_codec".into(), "/Users/you/demo_codec".into())];
        let aliases = vec![("/Users/you/image_compression".into(), "/Users/you/demo_codec".into())];
        assert_eq!(canonical_scope_with_projects("project:hive", &projs, &aliases).unwrap(), "project:hive");
        assert_eq!(canonical_scope_with_projects("project:democodec", &projs, &aliases).unwrap(), "project:demo_codec");
        assert_eq!(canonical_scope_with_projects("folder:/opt/hive", &projs, &aliases).unwrap(), "project:hive");
        assert_eq!(canonical_scope_with_projects("folder:/var/lib/hive/work/sinosphere-sans", &projs, &aliases).unwrap(), "project:sinosphere-sans");
        assert_eq!(canonical_scope_with_projects("folder:/Users/you/hive/", &projs, &aliases).unwrap(), "project:hive");
        assert_eq!(canonical_scope_with_projects("folder:/Users/you/image_compression/sub/", &projs, &aliases).unwrap(), "folder:/Users/you/demo_codec/sub");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
