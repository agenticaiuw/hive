//! Pattern validation, bug-fix classification, and scope/diff helper predicates for bug classes.

use crate::{args, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::Value;

impl Hive {
    pub(crate) fn augment_bug_class_schemas(tools: &mut [Value]) {
        hive_protocol::rules::augment_bug_class_schemas(tools);
    }

    pub(crate) fn validate_bug_class_pattern(raw: &str) -> Option<String> {
        let t = raw.trim();
        let body = t.strip_prefix("(?i)").unwrap_or(t).trim();
        if !(5..=240).contains(&t.len()) || body.len() < 5 || (body.chars().filter(|&c| c == ' ').count() >= 10 && !body.contains('|')) {
            return None;
        }
        let branches: Vec<&str> = body.split('|').filter(|b| !b.trim().is_empty()).collect();
        if branches.is_empty() || branches.len() > 12 {
            return None;
        }
        branches.iter().all(|b| {
            let st: String = b.chars().filter(|&x| !matches!(x, '*' | '?' | '^' | '$')).collect();
            st.trim().len() >= 4 && st.split(|x: char| !x.is_alphanumeric() && x != '_').any(|w| {
                w.len() >= 4 && !matches!(
                    w.to_ascii_lowercase().as_str(),
                    "error"|"errors"|"warning"|"todo"|"fixme"|"return"|"const"|"function"|"import"|"export"|"struct"|"class"|"async"|"await"|"true"|"false"|"null"|"none"|"self"|"this"|"string"
                )
            })
        }).then(|| t.into())
    }

    pub(crate) fn line_matches_bug_pattern(line: &str, pat: &str) -> bool {
        let (ci, body) = pat.strip_prefix("(?i)").map_or((false, pat), |r| (true, r));
        let hay = if ci { std::borrow::Cow::Owned(line.to_ascii_lowercase()) } else { std::borrow::Cow::Borrowed(line) };
        body.split('|').filter(|b| !b.is_empty()).any(|rb| {
            let b = if ci { std::borrow::Cow::Owned(rb.to_ascii_lowercase()) } else { std::borrow::Cow::Borrowed(rb) };
            if !b.contains('*') { return hay.contains(b.as_ref()); }
            let mut rest = hay.as_ref();
            b.split('*').filter(|p| !p.is_empty()).all(|p| rest.find(p).is_some_and(|i| { rest = &rest[i + p.len()..]; true }))
        })
    }

    pub(crate) fn is_bug_fix_task_text(title: &str, quote: &str, outcome: &str) -> bool {
        if hive_protocol::rules::verifiers::detect_single_instance_defect(title, quote).is_some() { return true; }
        let spec = format!("{title} {quote}").to_ascii_lowercase();
        let has_defect = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "bug"|"bugs"|"bugfix"|"hotfix"|"regression"|"crash"|"crashes"|"crashing"|"broken"|"flicker"|"flickering"|"bleed"|"bleeding"|"leak"|"leaking"|"race"|"deadlock"|"glitch"|"mismatch"|"desync"|"corrupt"|"corrupted"|"stuck"|"panic"|"panics"|"overflow"|"defect"|"defects"));
        let has_fix = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "fix"|"fixed"|"fixing"|"fixes"));
        if has_defect(&spec) || has_fix(title) || has_fix(quote) { return true; }
        let out_low = short(outcome, 240).to_ascii_lowercase();
        has_defect(&out_low) && has_fix(&out_low)
    }

    pub(crate) fn is_bug_fix_task_classification(title: &str, quote: &str, outcome: &str, item: &Value) -> bool {
        if matches!(s(&item["kind"]).trim().to_ascii_lowercase().as_str(), "bug_fix" | "bugfix" | "fix") || item["is_bug_fix"] == true {
            return true;
        }
        let tl = title.trim().to_ascii_lowercase();
        if (tl.starts_with("summarize ") || tl.starts_with("rename ") || tl.starts_with("explain ") || tl.starts_with("document "))
            && hive_protocol::rules::verifiers::detect_single_instance_defect(title, quote).is_none()
            && !tl.contains("fix ")
        {
            return false;
        }
        Self::is_bug_fix_task_text(title, quote, outcome)
    }

    pub(crate) fn validate_not_a_bug_class_reason(raw: &str) -> Result<String, String> {
        let (t, low) = (raw.trim(), raw.trim().to_ascii_lowercase());
        let wc = t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 2).count();
        if t.len() < 12 || wc < 3 || matches!(low.as_str(), "one-off"|"one off"|"n/a"|"na"|"none"|"not a bug"|"not a bug class"|"not applicable"|"no bug class") {
            return Err("`not_a_bug_class_reason` must give a concrete reason (>= 12 chars, >= 3 words) explaining why this edit is genuinely one-off or environmental (not a reusable bug class).".into());
        }
        Ok(short(t, 280))
    }

    pub(crate) fn validate_bug_class_completeness(data: &Value, check_cmd: &str) -> Result<(), String> {
        let inv = s(&data["invariant"]);
        if inv.trim().len() < 16 || inv.split_whitespace().count() < 3 {
            return Err("`bug_class.invariant` must state a concrete general invariant preventing recurrence (>= 16 chars, >= 3 words).".into());
        }
        let (cat, pat_raw) = (s(&data["category"]), s(&data["detection_pattern"]));
        let pat_ok = !pat_raw.trim().is_empty() && Self::validate_bug_class_pattern(&pat_raw).is_some();
        let audit_ok = !s(&data["population_audit_cmd"]).trim().is_empty() || !s(&data["upstream_source"]).trim().is_empty();
        let guard_ok = !s(&data["prevention_guard"]).trim().is_empty() || !check_cmd.trim().is_empty();
        if !pat_raw.trim().is_empty() && !pat_ok {
            return Err("`bug_class.detection_pattern` is too generic or malformed; provide a concrete identifier/wildcard pattern (`*`, `|`, optional `(?i)`) or use `population_audit_cmd`.".into());
        }
        if cat.trim().is_empty() {
            return Err("`bug_class` requires `category` (`code_pattern`, `upstream_generator`, `shared_ui_surface`, `algorithmic_rule`, or `data_or_model_eval`).".into());
        }
        if !pat_ok && !audit_ok {
            return Err("`bug_class` requires either a concrete `detection_pattern` or `population_audit_cmd` / `upstream_source` so siblings can be audited.".into());
        }
        if !guard_ok && s(&data["population_audit_cmd"]).trim().is_empty() {
            return Err("`bug_class` requires a concrete `prevention_guard` (or `check_cmd`) naming the regression test, static guard, or check preventing recurrence.".into());
        }
        Ok(())
    }

    pub(super) fn merge_str_lists(vals: &[&Value], max: usize, cap: usize, lower: bool) -> Vec<String> {
        let mut out = Vec::new();
        for v in vals {
            let mut push = |raw: &str| {
                let t = if lower { short(raw.trim(), cap).to_ascii_lowercase() } else { short(raw.trim(), cap) };
                if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&t)) && out.len() < max {
                    out.push(t);
                }
            };
            if let Some(a) = v.as_array() {
                for x in a { if let Some(r) = x.as_str() { push(r); } }
            } else if let Some(r) = v.as_str() {
                for p in r.split([',', '\n']) { push(p); }
            }
        }
        out
    }

    pub(crate) fn task_project_and_folder(&self, tid: i64) -> (String, String) {
        if tid <= 0 { return (String::new(), String::new()); }
        (
            self.db.get("select coalesce(project,'') as p from tasks where id=?", args!(tid)).map(|r| s(&r["p"])).unwrap_or_default(),
            self.task_folder(tid),
        )
    }

    pub(super) fn diff_has_regression_guard(diff: &str) -> bool {
        let mut in_test = false;
        for line in diff.lines() {
            if let Some(p) = line.strip_prefix("+++ b/") {
                in_test = p.trim().to_ascii_lowercase().split(['/', '_', '.', '-']).any(|seg| matches!(seg, "test"|"tests"|"spec"|"__tests__"));
                continue;
            }
            if let Some(a) = (!line.starts_with("+++")).then(|| line.strip_prefix('+').map(str::trim)).flatten() {
                if !a.is_empty() && !a.starts_with("//") && !a.starts_with('#')
                    && (in_test || a.starts_with("#[test]") || a.starts_with("fn test_") || a.starts_with("def test_") || a.starts_with("mod tests") || a.starts_with("it(") || a.starts_with("test("))
                {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn scope_explicitly_matches_project(sc: &str, proj: &str, folder: &str) -> bool {
        let (pl, fc) = (proj.trim().to_ascii_lowercase(), crate::db::canonical_folder(folder));
        (!pl.is_empty() && sc.eq_ignore_ascii_case(&format!("project:{pl}")))
            || (!fc.is_empty() && sc.strip_prefix("folder:").is_some_and(|v| crate::db::folder_matches(&fc, v) || (!pl.is_empty() && hive_protocol::infer_project(v).eq_ignore_ascii_case(&pl))))
    }
}
