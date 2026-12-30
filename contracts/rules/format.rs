//! Rule formatting and shared MCP tool schema augmentation for bug-class enforcement.

use super::provenance;
use serde_json::{json, Value};

pub fn format_rule_with_why(r: &Value) -> String {
    let text = hive_protocol::str_val(&r["text"]);
    let why = {
        let fm = hive_protocol::str_val(&r["failure_mode"]);
        if !fm.trim().is_empty() { fm } else { hive_protocol::str_val(&r["rationale"]) }
    };
    let src = {
        let sk = hive_protocol::str_val(&r["source_kind"]);
        let su = hive_protocol::str_val(&r["source_url"]);
        if sk.trim() == "external_reference" && !su.trim().is_empty() {
            format!(" [source: {}]", su.trim())
        } else {
            String::new()
        }
    };
    if why.trim().is_empty() {
        format!("- R{} {text}{src}", r["id"])
    } else {
        format!("- R{} {text}{src} (why: {})", r["id"], hive_protocol::short(why.trim(), 140))
    }
}

pub fn format_rules_organized(rows: &[Value]) -> String {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for r in rows {
        if !r["code"].is_null() && !hive_protocol::str_val(&r["code"]).trim().is_empty() { continue; }
        let sc = hive_protocol::str_val(&r["scope"]);
        let base = match sc.trim() { "" => "global".into(), v => v.to_string() };
        let ns = provenance::rule_namespace(r);
        let label = if ns.is_empty() { base } else { format!("{base} / {ns}") };
        let line = format_rule_with_why(r);
        if let Some((_, list)) = groups.iter_mut().find(|(k, _)| k == &label) { list.push(line); } else { groups.push((label, vec![line])); }
    }
    groups.into_iter().map(|(k, ls)| format!("[{k}]\n{}", ls.join("\n"))).collect::<Vec<_>>().join("\n")
}

/// Shared `bug_class`, `not_a_bug_class_reason`, and `project_lineage` schema augmentation
/// used identically by both native Hive (`cloud/server/hive/tools.rs`) and `hive connect`
/// external MCP (`automation/desktop/harness/mcp.rs`).
pub fn augment_bug_class_schemas(tools: &mut [Value]) {
    let bc = json!({
        "type": "object",
        "description": "Systemic bug-class record (`objects(kind='bug_class')`) — mechanically enforced on bug-fix `end_tasks(done=true)` with code/diff edits unless `not_a_bug_class_reason` is given. Requires non-trivial `title` + `invariant` + `category` + (`detection_pattern` or `population_audit_cmd` or `upstream_source`) + (`prevention_guard` or `check_cmd`). Supports literal/wildcard patterns (`*`, `|`, optional `(?i)`); global entries auto-sweep sibling projects across native and connected agents.",
        "properties": {
            "title": {"type": "string", "description": "Bug-class name"},
            "invariant": {"type": "string", "description": "General invariant preventing recurrence (>= 16 chars, >= 3 words)"},
            "category": {"type": "string", "enum": ["code_pattern", "upstream_generator", "shared_ui_surface", "algorithmic_rule", "data_or_model_eval"], "description": "Problem-class category"},
            "upstream_source": {"type": "string", "description": "Upstream generator, template, script, or pipeline path/identifier"},
            "population_audit_cmd": {"type": "string", "description": "Read-only command to audit the full affected population/siblings"},
            "affected_count": {"type": "integer", "description": "Count of affected items/instances found during population audit"},
            "detection_pattern": {"type": "string", "description": "Concrete literal/wildcard pattern (`*`, `|`, optional `(?i)`) to scan sibling projects"},
            "stack_layers": {"type": "array", "items": {"type": "string"}},
            "sibling_sweep": {"oneOf": [{"type": "string"}, {"items": {"type": "string"}, "type": "array"}]},
            "prevention_guard": {"type": "string", "description": "Regression test, static guard, or check_cmd"},
            "check_cmd": {"type": "string", "description": "Optional verification command"},
            "applies_globally": {"type": "boolean"}
        },
        "required": ["title", "invariant"]
    });
    let no_bc = json!({
        "type": "string",
        "description": "Explicit concrete reason (>= 12 chars, >= 3 words) why a bug-fix edit is genuinely one-off/environmental rather than a reusable bug class (bypasses the bug_class gate only when concrete)."
    });
    for t in tools.iter_mut() {
        let Some(d) = t["description"].as_str().map(String::from) else { continue };
        if t["name"] == "end_tasks" {
            if !d.contains("bug_class") {
                t["description"] = json!(format!(
                    "{d} On bug-fix tasks with code edits, `bug_class` ({{title, invariant, category, detection_pattern|population_audit_cmd|upstream_source, prevention_guard|check_cmd, applies_globally?}}) or concrete `not_a_bug_class_reason` is mechanically enforced so Hive deduplicates, sweeps sibling projects, and surfaces invariants to future agents."
                ));
            }
            if let Some(p) = t["inputSchema"]["properties"].as_object_mut() {
                p.insert("bug_class".into(), bc.clone());
                p.insert("not_a_bug_class_reason".into(), no_bc.clone());
                if let Some(ip) = p.get_mut("tasks").and_then(|v| v["items"]["properties"].as_object_mut()) {
                    ip.insert("bug_class".into(), bc.clone());
                    ip.insert("not_a_bug_class_reason".into(), no_bc.clone());
                }
            }
        } else if t["name"] == "objects" && !d.contains("bug_class") {
            t["description"] = json!(format!(
                "{d} Built-in `kind='bug_class'` records reusable bug-class invariants (code patterns, upstream generators, shared UI surfaces, algorithmic rules, data/model evals) and auto-sweeps sibling projects when global with `detection_pattern`; `kind='project_lineage'` maps generated surfaces to upstream generators and sibling surfaces ({{surface, upstream_generator, sibling_surfaces?, audit_cmd?}})."
            ));
        }
    }
}
