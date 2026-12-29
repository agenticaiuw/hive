//! Taste Manifesto compiler, semantic prose deduplicator, declarative rule-to-verifier auto-compiler,
//! native worker JIT matching, and pre-flight alignment guidance.
use super::verifiers::{compile_verifier_for_rule, git_added_lines, VerifierViolation};
use super::{category_matches, consequence_weight_low, content_words, glob_matches, is_jit_when, is_ui_file, match_jit_rules, rule_category, rule_when_obj, when_obj_matches, word_stem_eq, workspace_pins};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const DEFAULT_MANIFESTO_CHARS: usize = 1600;
const UI_GLOB: &str = "**/*.{css,html,htm,jsx,tsx,swift,vue,svelte}";
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledCheckKind {
    CmdGuard { deny_patterns: Vec<String> },
    DependencyBan { packages: Vec<String> },
    DiffBan { literals: Vec<String>, path_glob: String },
    RouteUnique { path_glob: String },
    DomAssert { forbidden_tags: Vec<String>, forbidden_css: Vec<String>, required_attr: Option<String>, path_glob: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledCheck { pub rule_id: i64, pub check_type: &'static str, pub kind: CompiledCheckKind, pub summary: String }
#[derive(Debug, Clone)]
pub struct TasteManifesto { pub text: String, pub rule_ids: Vec<i64>, pub deduped_count: usize, pub omitted_count: usize, pub compiled_checks: Vec<CompiledCheck> }

pub fn prose_tokens_overlap(a: &[String], b: &[String]) -> bool {
    let (inter, min_l) = (a.iter().filter(|wa| b.iter().any(|wb| word_stem_eq(wa, wb))).count(), a.len().min(b.len()));
    inter > 0 && min_l > 0 && ((min_l >= 3 && inter as f64 / (a.len() + b.len()).saturating_sub(inter).max(1) as f64 >= 0.55) || (min_l >= 4 && inter as f64 / min_l as f64 >= 0.78))
}
fn canonical_scope_key(sc: &str) -> String {
    let t = sc.trim();
    if let Some(f) = t.strip_prefix("folder:") {
        if let Some(ps) = super::canonical_project_scope_from_folder(f, &[]) {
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
pub fn is_compiled_rule(r: &Value) -> bool {
    let w = rule_when_obj(r);
    compile_rule_status(r, w.as_ref()).1
}

pub fn compile_taste_manifesto(rows: &[Value], event: &str, target_path: &str, prompt: &str, max_chars: usize) -> TasteManifesto {
    let (prompt_low, has_folder, rid) = (prompt.to_ascii_lowercase(), !target_path.trim().is_empty(), |r: &Value| r["id"].as_i64().unwrap_or(0));
    let (pwords, scope_w) = (content_words(&prompt_low), |sc: &str| match sc.trim().split(':').next().unwrap_or("") { "site" | "app" => 1.6, "folder" | "project" => 1.3, "node" => 1.0, _ => 0.45 });
    let (mut compiled_checks, mut compiled_ids) = (Vec::new(), HashSet::new());
    let (mut jit_hidden, mut pins, mut standing) = (0usize, Vec::new(), Vec::new());
    for r in rows {
        if r["noisy"] == true { continue; }
        let w = rule_when_obj(r);
        let (chk, is_comp) = compile_rule_status(r, w.as_ref());
        if let Some(c) = chk {
            if c.rule_id == 0 || compiled_ids.insert(c.rule_id) { compiled_checks.push(c); }
        }
        if !(r["code"].is_null() || r["code"].as_str().is_some_and(str::is_empty)) { continue; }
        // Retire rules from prose budget only when compile_rule_status() confirms full runtime enforcement.
        if is_comp { jit_hidden += 1; continue; }
        let low = r["text"].as_str().unwrap_or("").to_ascii_lowercase();
        if w.as_ref().is_some_and(is_jit_when) || !category_matches(rule_category(r, &low), w.as_ref().and_then(|o| o.get("category")).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()), target_path, &prompt_low, "") { jit_hidden += 1; continue; }
        if !w.as_ref().is_none_or(|o| when_obj_matches(o, event, target_path, &prompt_low)) { continue; }
        if has_folder && w.as_ref().is_some_and(|o| o.get("pin_workspace") == Some(&Value::Bool(true))) { pins.push((r, low)); } else { standing.push((r, low)); }
    }
    let calc_rels = |items: &[(&Value, String)]| -> Vec<f64> {
        if pwords.is_empty() || items.is_empty() { return vec![0.0; items.len()]; }
        let (n, has_w) = (items.len().max(4) as f64, |hay: &str, sc: &str, pw: &str| { let st = match pw.char_indices().nth(4) { Some((i, _)) => &pw[..i], None => pw }; (hay.contains(st) || sc.contains(st)) && hay.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').chain(sc.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')).any(|w| !w.is_empty() && word_stem_eq(w, pw)) });
        let idfs: Vec<f64> = pwords.iter().map(|pw| { let df = items.iter().filter(|(r, l)| has_w(l, r["scope"].as_str().unwrap_or(""), pw)).count() as f64; (1.0 + (n - df + 0.5).max(0.5) / (df + 0.5)).ln() }).collect();
        items.iter().map(|(r, l)| { let sc = r["scope"].as_str().unwrap_or(""); let s: f64 = pwords.iter().zip(&idfs).filter(|(pw, _)| has_w(l, sc, pw)).map(|(_, v)| *v).sum(); if s <= 0.0 { 0.0 } else { s / (s + 3.0) } }).collect()
    };
    let (pin_rels, stand_rels) = (calc_rels(&pins), calc_rels(&standing));
    let mut scored_pins: Vec<(i64, i64, &Value, String)> = pins.into_iter().zip(pin_rels).map(|((r, low), rel)| {
        let (exps, acks, ov) = (r["exposures"].as_f64().unwrap_or(0.0).max(r["hits"].as_f64().unwrap_or(0.0)), r["acks"].as_f64().unwrap_or(0.0), r["overrides"].as_f64().unwrap_or(0.0));
        let util = ((acks + 1.0) / (exps + 5.0)).clamp(0.001, 1.0) * (1.0 - (ov * 0.35).min(0.8));
        (((util + rel) * 1000.0) as i64, rid(r), r, low)
    }).collect();
    scored_pins.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut scored: Vec<(i64, i64, &Value, String)> = standing.into_iter().zip(stand_rels).map(|((r, low), rel)| {
        let (sc, exps, acks, ov) = (r["scope"].as_str().unwrap_or("").trim(), r["exposures"].as_f64().unwrap_or(0.0).max(r["hits"].as_f64().unwrap_or(0.0)), r["acks"].as_f64().unwrap_or(0.0), r["overrides"].as_f64().unwrap_or(0.0));
        let (util, cw) = (((acks + 1.0) / (exps + 5.0)).clamp(0.12, 1.0) * (1.0 - (ov * 0.35).min(0.8)), consequence_weight_low(&low, r["enforcement_mode"].as_str().unwrap_or("")));
        (((scope_w(sc) * 0.75 + cw * 0.55 + rel * 3.4 + util * 0.9) * 1000.0) as i64, rid(r), r, low)
    }).collect();
    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let cap = max_chars.max(200);
    let pin_cap = if !scored.is_empty() && cap >= 500 { (cap * 60 / 100).max(240) } else { cap };
    let (mut chosen, mut chosen_meta, mut ids, mut deduped_count, mut omitted, mut used, mut pin_used, mut pin_slots) =
        (Vec::<(&'static str, String)>::new(), Vec::<(String, Vec<String>)>::new(), Vec::new(), 0usize, jit_hidden, 0usize, 0usize, 0usize);
    let is_dup_chosen = |meta: &[(String, Vec<String>)], r: &Value, toks: &[String]| {
        let sc = canonical_scope_key(r["scope"].as_str().unwrap_or(""));
        meta.iter().any(|(ks, kt)| (ks == &sc || ks.is_empty() || sc.is_empty()) && prose_tokens_overlap(kt, toks))
    };
    let mut demoted = Vec::new();
    for (_, _, r, low) in scored_pins {
        let toks = content_words(&low);
        if is_dup_chosen(&chosen_meta, r, &toks) { deduped_count += 1; continue; }
        let sc = r["scope"].as_str().unwrap_or("").trim();
        let txt = compact_rule_text(r["text"].as_str().unwrap_or(""), 220);
        let line = if sc.is_empty() { format!("- R{} {txt}", r["id"]) } else { format!("- R{} [{sc}] {txt}", r["id"]) };
        let need = line.chars().count() + 1;
        if pin_slots < 12 && (pin_used + need <= pin_cap || chosen.is_empty()) && (used + need <= cap || chosen.is_empty()) {
            pin_slots += 1; pin_used += need; used += need;
            let id = rid(r); if id > 0 { ids.push(id); }
            let cw = consequence_weight_low(&low, r["enforcement_mode"].as_str().unwrap_or(""));
            chosen_meta.push((canonical_scope_key(sc), toks));
            chosen.push((if rule_category(r, &low) == "ui" { "UI" } else if cw >= 1.4 { "Guardrails" } else { "Workspace" }, line));
        } else {
            demoted.push((r, low, true));
        }
    }
    let demoted_tail = demoted.split_off(demoted.len().min(2));
    let stand_items: Vec<(&Value, String, bool)> = demoted.into_iter()
        .chain(scored.into_iter().map(|(_, _, r, l)| (r, l, false)))
        .chain(demoted_tail)
        .collect();
    for (r, low, was_pin) in stand_items {
        let (cw, sc) = (consequence_weight_low(&low, r["enforcement_mode"].as_str().unwrap_or("")), r["scope"].as_str().unwrap_or("").trim());
        let txt = compact_rule_text(r["text"].as_str().unwrap_or(""), if was_pin { 220 } else if cw >= 1.4 { 260 } else { 220 });
        let line = if sc.is_empty() { format!("- R{} {txt}", r["id"]) } else { format!("- R{} [{sc}] {txt}", r["id"]) };
        let need = line.chars().count() + 1;
        if used + need > cap && !chosen.is_empty() { omitted += 1; continue; }
        let toks = content_words(&low);
        if is_dup_chosen(&chosen_meta, r, &toks) { deduped_count += 1; continue; }
        used += need;
        let id = rid(r); if id > 0 { ids.push(id); }
        chosen_meta.push((canonical_scope_key(sc), toks));
        chosen.push((if rule_category(r, &low) == "ui" { "UI" } else if cw >= 1.4 { "Guardrails" } else if was_pin || !sc.is_empty() { "Workspace" } else { "Workflow" }, line));
    }
    let groups: Vec<&'static str> = ["Guardrails", "Workspace", "UI", "Workflow"].into_iter().filter(|g| chosen.iter().any(|(cg, _)| cg == g)).collect();
    let mut lines = Vec::new();
    if groups.len() >= 2 && cap >= 500 { for g in groups { lines.push(format!("[{g}]")); lines.extend(chosen.iter().filter(|(cg, _)| *cg == g).map(|(_, l)| l.clone())); } } else { lines.extend(chosen.into_iter().map(|(_, l)| l)); }
    if omitted > 0 || deduped_count > 0 {
        let ns: Vec<String> = [(omitted > 0).then(|| format!("+{omitted} JIT/extra rules fire on matching files/tools or via get_rules")), (deduped_count > 0).then(|| format!("{deduped_count} overlapping prose rule(s) deduplicated"))].into_iter().flatten().collect();
        lines.push(format!("({})", ns.join("; ")));
    }
    TasteManifesto { text: lines.join("\n"), rule_ids: ids, deduped_count, omitted_count: omitted, compiled_checks }
}
fn backtick_tokens(s: &str) -> Vec<String> {
    let (mut out, mut rest) = (Vec::new(), s);
    while let Some(a) = rest.find('`') { let after = &rest[a + 1..]; let Some(b) = after.find('`') else { break }; let tok = after[..b].trim(); if !tok.is_empty() && tok.len() <= 80 && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(tok)) { out.push(tok.into()); } rest = &after[b + 1..]; }
    out
}
fn str_arr(v: &Value, k: &str) -> Vec<String> { v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).or_else(|| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(|s| vec![s.into()])).unwrap_or_default() }
fn is_prohib(low: &str) -> bool { ["never ", "do not ", "don't ", "must not ", "must never ", "forbid", "prohibit", "ban ", "no "].iter().any(|p| low.contains(p)) }
fn has_ascii_word(hay: &str, word: &str) -> bool {
    let (b, mut pos) = (hay.as_bytes(), 0usize);
    while let Some(rel) = hay[pos..].find(word) { let (s, e) = (pos + rel, pos + rel + word.len()); if (s == 0 || !b[s - 1].is_ascii_alphanumeric()) && (e == b.len() || !b[e].is_ascii_alphanumeric()) { return true; } pos = s + 1; }
    false
}
fn dep_ban_pkgs(text: &str, low: &str) -> Vec<String> {
    if !is_prohib(low) || !["dependency", "dependencies", "package ", " crate", "npm install", "cargo add", "pip install", "external library", "external crate"].iter().any(|k| low.contains(k)) { return vec![]; }
    let mut pkgs: Vec<String> = backtick_tokens(text).into_iter().filter(|t| !t.contains(' ') && !t.ends_with(".sh") && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'@' | b'/' | b'.'))).collect();
    if pkgs.is_empty() {
        let ws: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '@' | '/' | '.')).filter(|w| !w.is_empty()).collect();
        for (i, w) in ws.iter().enumerate() { if matches!(*w, "crate" | "package" | "dependency" | "library") && i > 0 && ws[i - 1].len() >= 2 && !matches!(ws[i - 1], "external" | "new" | "any" | "a" | "the" | "no" | "third-party" | "heavy" | "extra" | "this" | "that" | "add" | "install" | "use") { pkgs.push(ws[i - 1].into()); } }
    }
    pkgs.sort(); pkgs.dedup(); pkgs
}
fn check_from_kind(rid: i64, summary: &str, pg: &str, kind: &str, cfg: &Value) -> Option<CompiledCheck> {
    let mk = |ct: &'static str, k: CompiledCheckKind| Some(CompiledCheck { rule_id: rid, check_type: ct, kind: k, summary: summary.into() });
    match kind {
        "cmd_guard" => { let d = [str_arr(cfg, "deny_patterns"), str_arr(cfg, "deny")].concat(); (!d.is_empty()).then(|| mk("cmd_guard", CompiledCheckKind::CmdGuard { deny_patterns: d })).flatten() }
        "dependency_ban" => { let p = [str_arr(cfg, "packages"), str_arr(cfg, "ban_dependency")].concat(); (!p.is_empty()).then(|| mk("dependency_ban", CompiledCheckKind::DependencyBan { packages: p })).flatten() }
        "diff_ban" => {
            let l = [str_arr(cfg, "added_literals"), str_arr(cfg, "literals")].concat();
            let g = cfg["path_glob"].as_str().or_else(|| cfg["diff_glob"].as_str()).unwrap_or(pg).into();
            (!l.is_empty()).then(|| mk("diff_ban", CompiledCheckKind::DiffBan { literals: l, path_glob: g })).flatten()
        }
        "route_unique" => mk("route_unique", CompiledCheckKind::RouteUnique { path_glob: cfg["path_glob"].as_str().unwrap_or(pg).into() }),
        "dom_assert" | "css_dark_mode" | "no_native_dropdown" => {
            let mut ft = str_arr(cfg, "forbidden_tags");
            if kind == "no_native_dropdown" {
                for p in str_arr(cfg, "patterns") {
                    if !ft.iter().any(|x| x.eq_ignore_ascii_case(&p)) { ft.push(p); }
                }
                if ft.is_empty() { ft.push("<select".into()); }
            }
            let mut fc = str_arr(cfg, "forbidden_css");
            if kind == "css_dark_mode" && fc.is_empty() { fc.extend(["prefers-color-scheme: light".into(), "prefers-color-scheme:light".into()]); }
            let req = cfg["required_attr"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
            (!ft.is_empty() || !fc.is_empty() || req.is_some()).then(|| mk("dom_assert", CompiledCheckKind::DomAssert { forbidden_tags: ft, forbidden_css: fc, required_attr: req, path_glob: cfg["path_glob"].as_str().unwrap_or(UI_GLOB).into() })).flatten()
        }
        _ => None,
    }
}
pub fn compile_verifier_metadata(text: &str) -> Option<(&'static str, Value)> {
    let low = text.to_ascii_lowercase();
    if low.contains("ask_owner") && low.contains("plain prose") && low.contains("decision") {
        return Some(("schema_eval", json!({"fn": "check_buried_decision_prose"})));
    }
    if (low.contains("raw internal") || low.contains("unexplained raw")) && (low.contains("task") || low.contains("rule") || low.contains("memory")) && low.contains("owner-facing") {
        return Some(("schema_eval", json!({"fn": "check_unexplained_internal_ids"})));
    }
    if (low.contains("hollow or empty outcome") || low.contains("nothing concrete to view") || low.contains("tangible, inspectable deliverables")) && low.contains("outcome") {
        return Some(("schema_eval", json!({"fn": "check_tangible_outcome_structure"})));
    }
    if has_ascii_word(&low, "utc") && (["local timezone", "local time zone", "device timezone", "device time zone", "instead of utc", "rather than raw utc", "rather than utc", "not in utc"].iter().any(|p| low.contains(p)) || (is_prohib(&low) && ["timestamp", "timeline", "eta", "time"].iter().any(|t| low.contains(t)))) {
        return Some(("schema_eval", json!({"fn": "check_raw_utc_timestamps"})));
    }
    let pkgs = dep_ban_pkgs(text, &low);
    if !pkgs.is_empty() { return Some(("dependency_ban", json!({"packages": pkgs}))); }
    if (low.contains("unique") || low.contains("no duplicate") || low.contains("never duplicate")) && (low.contains("route") || low.contains("endpoint")) { return Some(("route_unique", json!({}))); }
    if is_prohib(&low) {
        let bts = backtick_tokens(text);
        if !bts.is_empty() && ["never run ", "do not run ", "don't run ", "never execute ", "ban command "].iter().any(|p| low.find(p).is_some_and(|i| low[i + p.len()..].chars().take(24).any(|c| c == '`'))) { return Some(("cmd_guard", json!({"deny_patterns": bts}))); }
        if !bts.is_empty() && ["never use ", "do not use ", "don't use ", "never introduce ", "do not introduce ", "ban "].iter().any(|p| low.contains(p)) {
            let lits: Vec<String> = bts.into_iter().filter(|t| t.len() >= 3 && (t.contains(['(', '<', ':', '_', '-']) || t.chars().any(|c| c.is_ascii_uppercase()))).collect();
            if !lits.is_empty() { return Some(("diff_ban", json!({"literals": lits}))); }
        }
    }
    None
}
pub const IMPLEMENTED_VERIFIER_KINDS: &[&str] = &[
    "cmd_guard", "dependency_ban", "diff_ban",
    "route_unique", "dom_assert", "css_dark_mode", "no_native_dropdown",
    "schema_eval",
];
pub const IMPLEMENTED_SCHEMA_EVAL_FNS: &[&str] = &["check_buried_decision_prose", "check_unexplained_internal_ids", "check_tangible_outcome_structure", "check_raw_utc_timestamps"];

fn is_live_gate_verifier(kind: &str, cfg: &Value) -> bool {
    match kind.trim() {
        "schema_eval" => cfg["fn"].as_str().is_some_and(|f| IMPLEMENTED_SCHEMA_EVAL_FNS.contains(&f.trim())),
        _ => false,
    }
}

pub fn is_runtime_enforced_verifier(kind: &str, cfg: &Value) -> bool {
    let k = kind.trim();
    is_live_gate_verifier(k, cfg) || check_from_kind(0, "", "*", k, cfg).is_some()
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

fn check_fully_covers_prose(text: &str, kind: &str, cfg: &Value) -> bool {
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

fn compile_rule_status(r: &Value, w: Option<&serde_json::Map<String, Value>>) -> (Option<CompiledCheck>, bool) {
    if r["noisy"] == true { return (None, false); }
    let has_cmd = !r["check_cmd"].as_str().unwrap_or("").trim().is_empty();
    let exp_obj = w.and_then(|o| o.get("check")).and_then(Value::as_object);
    let exp_kind = exp_obj.and_then(|c| c.get("kind")).and_then(Value::as_str).or_else(|| r["verifier_kind"].as_str()).unwrap_or("").trim();
    let has_exp_kind = !matches!(exp_kind, "" | "rubric" | "guide" | "none");
    let (rid, text) = (r["id"].as_i64().unwrap_or(0), r["text"].as_str().unwrap_or("").trim());
    let pg = || w.and_then(|o| o.get("path_glob").or_else(|| o.get("diff_glob"))).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("*");
    if has_exp_kind {
        let cfg = if let Some(c) = exp_obj { Value::Object(c.clone()) } else if let Some(raw) = r["verifier_config"].as_str().filter(|s| !s.trim().is_empty()) { serde_json::from_str(raw).unwrap_or_else(|_| json!({})) } else { w.cloned().map(Value::Object).unwrap_or_else(|| json!({})) };
        let chk = check_from_kind(rid, &compact_rule_text(text, 140), pg(), exp_kind, &cfg);
        let enforced = chk.is_some() || is_live_gate_verifier(exp_kind, &cfg);
        let covers = has_cmd || (enforced && (exp_obj.is_some() || check_fully_covers_prose(text, exp_kind, &cfg)));
        return (chk, covers);
    }
    if let Some(o) = w {
        for (k, ck) in [("cmd_guard", "cmd_guard"), ("ban_dependency", "dependency_ban"), ("diff_ban", "diff_ban")] {
            if let Some(v) = o.get(k) {
                let arr: Vec<String> = v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).or_else(|| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| vec![s.into()])).unwrap_or_default();
                if !arr.is_empty() {
                    let chk = check_from_kind(rid, &compact_rule_text(text, 140), pg(), ck, &json!({"deny_patterns": arr, "packages": arr, "literals": arr}));
                    let ok = chk.is_some() || has_cmd;
                    return (chk, ok);
                }
            }
        }
        if o.get("route_unique") == Some(&Value::Bool(true)) {
            let chk = check_from_kind(rid, &compact_rule_text(text, 140), pg(), "route_unique", &json!({}));
            let ok = chk.is_some() || has_cmd;
            return (chk, ok);
        }
    }
    if !text.is_empty() {
        if let Some((k, c)) = compile_verifier_for_rule(text) {
            let chk = check_from_kind(rid, &compact_rule_text(text, 140), pg(), k, &c);
            let enforced = chk.is_some() || is_live_gate_verifier(k, &c);
            let covers = has_cmd || (enforced && check_fully_covers_prose(text, k, &c));
            return (chk, covers);
        }
    }
    (None, has_cmd)
}
pub fn compile_single_rule_check(r: &Value) -> Option<CompiledCheck> {
    if r["noisy"] == true { return None; }
    compile_rule_status(r, rule_when_obj(r).as_ref()).0
}
pub fn compile_rule_checks(rows: &[Value]) -> Vec<CompiledCheck> { let mut s = HashSet::new(); rows.iter().filter_map(compile_single_rule_check).filter(|c| c.rule_id == 0 || s.insert(c.rule_id)).collect() }

fn is_manifest(p: &str) -> bool { matches!(p.rsplit(['/', '\\']).next().unwrap_or(p).to_ascii_lowercase().as_str(), "cargo.toml" | "package.json" | "pyproject.toml" | "requirements.txt" | "go.mod" | "podfile") }
fn glob_hit(g: &str, p: &str) -> bool { g.trim().is_empty() || g.trim() == "*" || (!p.trim().is_empty() && (glob_matches(g, p) || g.strip_prefix("**/").is_some_and(|s| glob_matches(s, p)))) }
fn normalize_git_global_flags(toks: &[&str]) -> String {
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i].trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')'));
        if t == "git" || t.ends_with("/git") {
            out.push("git");
            i += 1;
            while i < toks.len() && toks[i].starts_with('-') {
                let fl = toks[i];
                if matches!(fl, "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env") { i += 2; } else { i += 1; }
            }
        } else {
            out.push(toks[i]);
            i += 1;
        }
    }
    out.join(" ")
}
fn cmd_hit(cmd_low: &str, pat: &str) -> bool {
    let pl = pat.trim().to_ascii_lowercase();
    if pl.is_empty() { return false; }
    let seg_matches = |s: &str| s == pl || s.starts_with(&format!("{pl} ")) || s.contains(&format!(" {pl} ")) || s.ends_with(&format!(" {pl}"));
    cmd_low.split([';', '\n', '|', '&']).any(|seg| {
        let toks: Vec<&str> = seg.split_whitespace().collect();
        if toks.is_empty() { return false; }
        let raw = toks.join(" ");
        seg_matches(&raw) || seg_matches(&normalize_git_global_flags(&toks))
    })
}
fn cmd_installs(cmd_low: &str, pkg: &str) -> bool {
    const INS: &[&str] = &["npm install ", "npm i ", "npm add ", "pnpm add ", "pnpm install ", "yarn add ", "bun add ", "cargo add ", "pip install ", "pip3 install ", "uv add ", "uv pip install ", "poetry add ", "go get "];
    let pl = pkg.trim().to_ascii_lowercase();
    !pl.is_empty() && cmd_low.split([';', '\n', '|', '&']).any(|seg| { let n = seg.split_whitespace().collect::<Vec<_>>().join(" "); INS.iter().any(|i| n.find(i).is_some_and(|p| n[p + i.len()..].split_whitespace().filter(|t| !t.starts_with('-')).any(|t| t == pl || t.split(['@', '=', '>', '<', '~', '^']).next() == Some(pl.as_str())))) })
}
fn manifest_adds(line: &str, pkg: &str) -> bool {
    let (low, pl) = (line.trim().to_ascii_lowercase(), pkg.trim().to_ascii_lowercase());
    !low.is_empty() && !pl.is_empty() && !low.starts_with('#') && !low.starts_with("//") && (low.starts_with(&format!("\"{pl}\"")) || low.starts_with(&format!("{pl} ")) || low.starts_with(&format!("{pl}=")) || low.starts_with(&format!("{pl}==")) || low.starts_with(&format!("{pl}>=")) || low.contains(&format!("\"{pl}\":")))
}
fn is_test_or_verifier_path(file: &str) -> bool {
    let low = file.to_ascii_lowercase();
    low.contains(".test.") || low.contains("_test.") || low.contains(".spec.") || low.contains("-verify.") || low.ends_with("style-pack-checks.mjs")
}
fn check_line_match(chk: &CompiledCheck, file: &str, ln: usize, line: &str) -> Option<VerifierViolation> {
    let (rid, low) = (format!("R{}", chk.rule_id), line.to_ascii_lowercase());
    if line.contains(&format!("@rule-exempt:{rid}")) { return None; }
    let mk = |msg: String| Some(VerifierViolation { rule_id: rid.clone(), file: file.into(), line: ln, message: msg });
    match &chk.kind {
        CompiledCheckKind::DependencyBan { packages } if is_manifest(file) => packages.iter().find(|p| manifest_adds(line, p)).and_then(|p| mk(format!("Compiled dependency_ban blocked `{p}` ({})", chk.summary))),
        CompiledCheckKind::DiffBan { literals, path_glob } if !is_test_or_verifier_path(file) && glob_hit(path_glob, file) => literals.iter().find(|l| low.contains(&l.to_ascii_lowercase())).and_then(|l| mk(format!("Compiled diff_ban matched `{l}` ({})", chk.summary))),
        CompiledCheckKind::DomAssert { forbidden_tags, forbidden_css, path_glob, .. } if glob_hit(path_glob, file) => forbidden_tags.iter().chain(forbidden_css.iter()).find(|x| low.contains(&x.to_ascii_lowercase())).and_then(|x| mk(format!("Compiled dom_assert blocked `{x}` ({})", chk.summary))),
        _ => None,
    }
}
pub fn evaluate_pretool_checks(checks: &[CompiledCheck], target_path: &str, _tool_name: &str, cmd: &str, added: &str) -> Option<VerifierViolation> {
    let cmd_low = cmd.trim().to_ascii_lowercase();
    for chk in checks {
        let rid = format!("R{}", chk.rule_id);
        match &chk.kind {
            CompiledCheckKind::CmdGuard { deny_patterns } if !cmd_low.is_empty() => {
                if let Some(p) = deny_patterns.iter().find(|p| cmd_hit(&cmd_low, p)) {
                    return Some(VerifierViolation { rule_id: rid, file: String::new(), line: 0, message: format!("Compiled cmd_guard blocked `{p}` ({})", chk.summary) });
                }
            }
            CompiledCheckKind::DependencyBan { packages } if !cmd_low.is_empty() => if let Some(p) = packages.iter().find(|p| cmd_installs(&cmd_low, p)) { return Some(VerifierViolation { rule_id: rid, file: String::new(), line: 0, message: format!("Compiled dependency_ban blocked installing `{p}` ({})", chk.summary) }); }
            _ => {}
        }
        if !added.is_empty() { for (i, line) in added.lines().enumerate() { if let Some(v) = check_line_match(chk, target_path, i + 1, line) { return Some(v); } } }
    }
    None
}
fn route_sig(line: &str) -> Option<String> {
    let t = line.trim();
    if t.starts_with("//") || t.starts_with('#') || t.starts_with('*') { return None; }
    for p in [".route(", "app.get(", "app.post(", "app.put(", "app.delete(", "router.get(", "router.post(", "router.put(", "router.delete("] {
        if let Some(i) = t.find(p) { let after = &t[i + p.len()..]; let q = after.chars().find(|c| matches!(c, '"' | '\''))?; let rest = &after[after.find(q)? + 1..]; let r = rest[..rest.find(q)?].trim(); if r.starts_with('/') { return Some(format!("{}:{r}", p.trim_end_matches('(').rsplit('.').next().unwrap_or("route"))); } }
    }
    None
}
pub fn evaluate_diff_checks(checks: &[CompiledCheck], repo_dir: &Path, base_ref: &str, scoped: &[String]) -> Vec<VerifierViolation> {
    if checks.is_empty() || (!repo_dir.is_dir() && scoped.is_empty()) { return vec![]; }
    let dir_s = repo_dir.to_string_lossy();
    let scope_set = (!scoped.is_empty()).then(|| { let (nf, cf) = (crate::normalize_rel_path(&dir_s), crate::normalize_rel_path(&crate::canonical_folder(&dir_s))); scoped.iter().map(|p| super::bloat::norm_scope_rel(&nf, &cf, p)).filter(|p| !p.is_empty()).collect::<HashSet<_>>() });
    let mut added: Vec<_> = if repo_dir.is_dir() { git_added_lines(repo_dir, base_ref).into_iter().filter(|(f, _, _)| scope_set.as_ref().is_none_or(|s| s.contains(&crate::normalize_rel_path(f)))).collect() } else { vec![] };
    let seen_git: HashSet<String> = added.iter().map(|(f, _, _)| crate::normalize_rel_path(f)).collect();
    for sp in scoped {
        let p = if Path::new(sp).is_absolute() { Path::new(sp).to_path_buf() } else { repo_dir.join(sp) };
        let norm = crate::normalize_rel_path(sp);
        if seen_git.contains(&norm) || !p.is_file() || std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > 262_144 { continue; }
        if let Ok(body) = std::fs::read_to_string(&p) { for (i, l) in body.lines().enumerate() { added.push((sp.clone(), i + 1, l.to_string())); } }
    }
    if added.is_empty() { return vec![]; }
    let mut viols = Vec::new();
    for chk in checks {
        let (rid, exempt) = (format!("R{}", chk.rule_id), format!("@rule-exempt:R{}", chk.rule_id));
        for (f, ln, txt) in &added { if let Some(v) = check_line_match(chk, f, *ln, txt) { viols.push(v); } }
        match &chk.kind {
            CompiledCheckKind::RouteUnique { path_glob } => for rel in added.iter().filter(|(f, _, _)| glob_hit(path_glob, f)).map(|(f, _, _)| f.as_str()).collect::<HashSet<_>>() {
                if let Ok(body) = std::fs::read_to_string(repo_dir.join(rel)) { let mut seen = HashMap::new(); for (i, l) in body.lines().enumerate() { if !l.contains(&exempt) { if let Some(sig) = route_sig(l) { if let Some(prev) = seen.insert(sig.clone(), i + 1) { viols.push(VerifierViolation { rule_id: rid.clone(), file: rel.into(), line: i + 1, message: format!("Duplicate route `{sig}` (line {prev}; {})", chk.summary) }); } } } } }
            },
            CompiledCheckKind::DomAssert { required_attr: Some(req), path_glob, .. } => for rel in added.iter().filter(|(f, _, _)| glob_hit(path_glob, f)).map(|(f, _, _)| f.as_str()).collect::<HashSet<_>>() {
                if let Ok(body) = std::fs::read_to_string(repo_dir.join(rel)) { if !body.contains(&exempt) && !body.contains(req.as_str()) { viols.push(VerifierViolation { rule_id: rid.clone(), file: rel.into(), line: 1, message: format!("Compiled dom_assert missing `{req}` ({})", chk.summary) }); } }
            },
            _ => {}
        }
    }
    viols
}
pub fn match_native_jit_rules(rows: &[Value], paths: &[String], tool_name: &str, cmd: &str, is_edit: bool, seen: &mut HashSet<i64>) -> Vec<Value> {
    let eff = if !tool_name.trim().is_empty() { tool_name } else if is_edit { "edit_file" } else { "run_command" };
    let mut out = Vec::new();
    for t in if paths.is_empty() { vec![""] } else { paths.iter().map(String::as_str).collect() } {
        for r in match_jit_rules(rows, t, eff, cmd, "") { let id = r["id"].as_i64().unwrap_or(0); if id > 0 && seen.insert(id) { out.push(r.clone()); } }
        if is_edit && (!t.is_empty() || is_ui_file(t)) { for r in workspace_pins(rows, t, "before_edit", "") { let id = r["id"].as_i64().unwrap_or(0); if id > 0 && seen.insert(id) { out.push(r.clone()); } } }
    }
    out
}
pub fn preflight_alignment_guidance(prompt: &str, in_workspace: bool) -> Option<&'static str> {
    let low = prompt.to_ascii_lowercase();
    if !in_workspace || low.trim().len() < 12 { return None; }
    const CUES: &[&str] = &["new page", "new route", "new view", "new screen", "new tab", "new dashboard", "redesign", "build a ui", "build ui", "create a page", "add a page", "choose a stack", "pick a stack", "which framework", "which database", "migrate to ", "rewrite in ", "switch database", "architecture for", "deploy to prod", "production deploy", "ship to prod", "publish to ", "release to prod", "drop table", "delete database", "migrate prod", "remove the ", "delete the ", "deprecate ", "rip out ", "sunset ", "remove feature", "delete feature"];
    CUES.iter().any(|k| low.contains(k)).then_some("Pre-flight alignment: this task touches a high-blast-radius or underspecified surface (new UI/route, stack choice, prod deploy, or feature removal). Ground in the repo first; if scope, UX, or tradeoffs are ambiguous, pause BEFORE coding with one concise `ask_owner(question, grounded_in, options=[...])` (or `fields=[...]`) pre-filled with your recommended default so the owner can align in 1 click.")
}

#[cfg(test)]
mod compiler_regression_tests {
    use super::*;
    #[test]
    fn raises_pin_cap_and_protects_guardrails_and_when_rules_from_exposure_starvation() {
        let mut pin_rules: Vec<Value> = vec![json!({"id": 10, "scope": "", "text": "Follow the Bitter Lesson: prefer scalable general solutions.", "when_json": r#"{"pin_workspace":true}"#})];
        pin_rules.extend((1..=9i64).map(|i| json!({"id": 20 + i, "scope": "", "text": format!("Distinct pinned principle #{i} covering alpha_{i} beta_{i}."), "when_json": r#"{"pin_workspace":true}"#})));
        pin_rules.push(json!({"id": 90, "scope": "", "text": "Standing baseline workflow guidance for general tasks."}));
        let m = compile_taste_manifesto(&pin_rules, "session_start", "/repo/app", "", DEFAULT_MANIFESTO_CHARS);
        assert!(m.rule_ids.contains(&10) && m.rule_ids.iter().filter(|id| **id != 90).count() >= 10, "pins={:?}", m.rule_ids);
        let starve_rules = vec![
            json!({"id": 1, "scope": "", "exposures": 40, "acks": 0, "text": "Prefer concise commit descriptions for chores."}),
            json!({"id": 2, "scope": "", "exposures": 40, "acks": 0, "enforcement_mode": "negative_guardrail", "text": "Verify rollback plans before altering storage layout."}),
            json!({"id": 3, "scope": "", "exposures": 40, "acks": 0, "text": "Keep workspace formatting consistent with local linter.", "when_json": r#"{"workspace_only":true}"#}),
            json!({"id": 4, "scope": "", "exposures": 40, "acks": 0, "text": "Never bypass authentication checks on internal routes."}),
        ];
        let ms = compile_taste_manifesto(&starve_rules, "session_start", "/repo/app", "", DEFAULT_MANIFESTO_CHARS);
        assert!(ms.rule_ids.contains(&1) && ms.rule_ids.contains(&2) && ms.rule_ids.contains(&3) && ms.rule_ids.contains(&4), "standing rules must never be starved out: ids={:?}", ms.rule_ids);
        let dir = std::env::temp_dir().join(format!("hive-mid-dot-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let stage = dir.join("stage.js");
        let _ = std::fs::write(&stage, "const label = '$0 Free · Open Source · Self-Hosted';\n");
        let (vk, vc) = super::super::verifiers::compile_verifier_for_rule("Never concatenate labels with middle-dot separators").unwrap();
        let checks = compile_rule_checks(&[json!({"id": 316, "text": "No middle dots", "verifier_kind": vk, "verifier_config": vc.to_string()})]);
        let viols = evaluate_diff_checks(&checks, &dir, "HEAD", &[stage.to_string_lossy().into_owned()]);
        assert!(!viols.is_empty(), "non-git visual render script with middle dot must be caught");
        assert!(evaluate_pretool_checks(&checks, "ui/foo.test.mjs", "edit_file", "", "const x = 'A · B';").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
