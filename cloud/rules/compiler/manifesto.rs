//! Taste Manifesto budget compiler: ranks workspace pins and standing prose rules into a bounded prompt.

use super::super::{
    category_matches, consequence_weight_low, content_words, is_jit_when, rule_category,
    rule_when_obj, when_obj_matches, word_stem_eq,
};
use super::checks::compile_rule_status;
use super::prose::{canonical_scope_key, compact_rule_text, prose_tokens_overlap};
use super::TasteManifesto;
use serde_json::Value;
use std::collections::HashSet;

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
