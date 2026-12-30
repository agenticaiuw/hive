//! Declarative rule-to-`CompiledCheck` auto-compiler and runtime enforcement checks.

use super::super::rule_when_obj;
use super::super::verifiers::compile_verifier_for_rule;
use super::prose::{check_fully_covers_prose, compact_rule_text, str_arr};
use super::{CompiledCheck, CompiledCheckKind, IMPLEMENTED_SCHEMA_EVAL_FNS};
use serde_json::{json, Value};
use std::collections::HashSet;

const UI_GLOB: &str = "**/*.{css,html,htm,jsx,tsx,swift,vue,svelte}";

pub(super) fn check_from_kind(rid: i64, summary: &str, pg: &str, kind: &str, cfg: &Value) -> Option<CompiledCheck> {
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

pub(super) fn compile_rule_status(r: &Value, w: Option<&serde_json::Map<String, Value>>) -> (Option<CompiledCheck>, bool) {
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

pub fn is_compiled_rule(r: &Value) -> bool {
    let w = rule_when_obj(r);
    compile_rule_status(r, w.as_ref()).1
}

pub fn compile_single_rule_check(r: &Value) -> Option<CompiledCheck> {
    if r["noisy"] == true { return None; }
    compile_rule_status(r, rule_when_obj(r).as_ref()).0
}

pub fn compile_rule_checks(rows: &[Value]) -> Vec<CompiledCheck> {
    let mut s = HashSet::new();
    rows.iter().filter_map(compile_single_rule_check).filter(|c| c.rule_id == 0 || s.insert(c.rule_id)).collect()
}
