//! Independent read-only diff and contract-at-spawn acceptance verification,
//! plus exception-only / wave-complete Lead wakeup coordination.

use super::{runner, Hive};
use crate::args;
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, process::Command, sync::Arc};

pub(crate) struct AcceptanceVerifyReq<'a> {
    pub agent: i64, pub task: i64, pub cwd: &'a Path, pub base_ref: &'a str,
    pub title: &'a str, pub quote: &'a str, pub criteria: &'a [String],
    pub outcome: &'a str, pub outcome_diff: &'a str, pub outcome_html: &'a str,
    pub scoped_files: &'a [String], pub is_git: bool, pub also_review_diff: bool,
}

impl Hive {
    pub(crate) const MAX_ACCEPTANCE_CRITERIA: usize = 12;
    pub(crate) const MAX_ACCEPTANCE_CRITERION_CHARS: usize = 300;
    const VERIFIER_INLINE_DIFF_BUDGET: usize = 24_000;
    pub(crate) const VERIFIER_PROMPT: &'static str = "Read-only independent code reviewer. NEVER invoke shell/terminal commands (`run_command`, `bash`, `sh`, etc.) and NEVER modify files. Check ONLY whether the diff satisfies the task safely without bugs, missing edge cases, or weakened tests. When the inline diff excerpt is truncated, use ONLY read-only file-read tools (`read_file`) to inspect the listed changed files directly in cwd if needed (otherwise judge directly from the diff stat and inline excerpt) and NEVER reject solely because the inline diff excerpt was truncated. Return JSON {approve, issues}.";
    pub(crate) const ACCEPTANCE_VERIFIER_PROMPT: &'static str = "Read-only independent acceptance verifier. NEVER invoke shell/terminal commands (`run_command`, `bash`, `sh`, etc.) and NEVER modify files. Inspect files via `read_file` in cwd when needed to verify claims directly. Check EVERY numbered acceptance criterion 1..=N against concrete evidence (git diff, files in cwd, claimed outcome/diff/html, and recent command/check/tool logs). Set `status` to \"pass\" ONLY when independently proven; use \"fail\" if contradicted or broken, and \"missing_proof\" if evidence is absent or unverifiable. Set `approve: true` ONLY when EVERY criterion 1..=N is \"pass\" (and, if sensitive diff review is requested, the diff is also free of bugs, missing edge cases, or weakened tests). Return strict JSON {approve, summary, results: [{index, criterion, status, evidence, issue}]}.";

    pub(crate) fn parse_acceptance_criteria(v: &Value) -> Result<Vec<String>, String> {
        if v.is_null() { return Ok(Vec::new()); }
        let Some(arr) = v.as_array() else { return Err("`acceptance` must be an array of concrete non-empty strings.".into()); };
        let mut out = Vec::new();
        for item in arr {
            let Some(raw) = item.as_str() else { return Err("Each `acceptance` item must be a non-empty string.".into()); };
            let trimmed = raw.trim();
            if trimmed.is_empty() { continue; }
            let capped: String = trimmed.chars().take(Self::MAX_ACCEPTANCE_CRITERION_CHARS).collect();
            if !out.iter().any(|x| x == &capped) { out.push(capped); }
            if out.len() >= Self::MAX_ACCEPTANCE_CRITERIA { break; }
        }
        if out.is_empty() { return Err("`acceptance` cannot be empty or all-blank; pass concrete verifiable criteria or omit `acceptance`.".into()); }
        Ok(out)
    }

    fn acceptance_for_single_task(&self, tid: i64) -> Vec<String> {
        let Some(row) = (tid > 0).then(|| self.db.get("select coalesce(t.acceptance_json,'') as aj, coalesce(r.context,'') as ctx from tasks t left join requests r on r.id=t.request_id where t.id=?", args!(tid))).flatten() else { return Vec::new(); };
        for raw in [s(&row["aj"]), s(&row["ctx"])] {
            if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
                let target = if v.is_array() { &v } else { &v["acceptance"] };
                if let Ok(list) = Self::parse_acceptance_criteria(target) { if !list.is_empty() { return list; } }
            }
        }
        Vec::new()
    }

    pub(crate) fn task_acceptance_criteria(&self, tid: i64, fallback_tid: i64) -> Vec<String> {
        let primary = self.acceptance_for_single_task(tid);
        if !primary.is_empty() || fallback_tid <= 0 || fallback_tid == tid { primary } else { self.acceptance_for_single_task(fallback_tid) }
    }

    pub(crate) fn format_acceptance_contract(criteria: &[String]) -> String {
        if criteria.is_empty() { return String::new(); }
        let numbered: Vec<String> = criteria.iter().enumerate().map(|(i, c)| format!("{}. {c}", i + 1)).collect();
        format!("[Acceptance contract (verified independently read-only before done): {}]", numbered.join(" "))
    }

    fn task_current_provider(&self, agent: i64, task: i64) -> String {
        let norm = |raw: &str| match raw.trim().to_ascii_lowercase().as_str() {
            "codex" => Some("codex"),
            "claude" | "claude-agent" | "claude-code" | "claude code" => Some("claude"),
            "antigravity" | "agy" => Some("antigravity"),
            _ => None,
        };
        (task > 0).then(|| self.db.get("select coalesce(provider,'') as p from tasks where id=?", args!(task)).and_then(|r| norm(&s(&r["p"])))).flatten()
            .or_else(|| (agent > 0).then(|| self.db.get("select coalesce(kind,'') as k from agents where id=?", args!(agent)).and_then(|r| norm(&s(&r["k"])))).flatten())
            .unwrap_or_else(|| self.engine_name())
            .to_string()
    }

    pub(crate) fn verifier_candidate_providers(&self, cur: &str) -> Vec<&'static str> {
        let (all, mut out) = (["claude", "codex", "antigravity"], Vec::with_capacity(3));
        let quotas = crate::hive::quotas::provider_quotas(self, false);
        let db_drops = super::router::recent_db_quota_drops(self);
        let healthy = |p: &str| super::model_routing::provider_has_available_verifier_model(self, p, &quotas, &db_drops);
        let signed_in = |p: &str| crate::setup::probe_account_swr(&self.state, p).1;
        for &p in &all { if p != cur && healthy(p) && signed_in(p) { out.push(p); } }
        if let Some(&c) = all.iter().find(|&&p| p == cur) { if healthy(c) && signed_in(c) { out.push(c); } }
        for &p in &all { if !out.contains(&p) && p != cur && healthy(p) { out.push(p); } }
        if let Some(&c) = all.iter().find(|&&p| p == cur) { if !out.contains(&c) && healthy(c) { out.push(c); } }
        out
    }

    pub(crate) fn format_verifier_input(ref_arg: &str, title: &str, quote: &str, diff_stat: &str, diff: &str, untracked: &[String], max_chars: usize) -> String {
        let is_low = |chunk: &str| {
            let hdr = chunk.lines().next().unwrap_or("").to_ascii_lowercase();
            ["cargo.lock", "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "podfile.lock", ".min.js", ".min.css", ".svg", ".csv", ".snap", ".pbxproj"].iter().any(|p| hdr.contains(p)) || (hdr.contains(".json") && chunk.len() > 20_000)
        };
        let ordered = if diff.chars().count() > max_chars && diff.contains("diff --git ") {
            let (mut chunks, mut start) = (Vec::new(), 0usize);
            for (idx, _) in diff.match_indices("\ndiff --git ") { if idx > start { chunks.push(&diff[start..idx]); } start = idx + 1; }
            if start < diff.len() { chunks.push(&diff[start..]); }
            let (mut primary, mut secondary): (Vec<&str>, Vec<&str>) = chunks.into_iter().partition(|c| !is_low(c));
            primary.append(&mut secondary);
            primary.join("\n")
        } else { diff.to_string() };
        let (total_bytes, total_chars) = (ordered.len(), ordered.chars().count());
        let mut out = format!("Task: {title}\nRequest: {}\n", short(quote, 500));
        if !diff_stat.trim().is_empty() { out += &format!("\nGit diff --stat ({ref_arg}):\n{}\n", diff_stat.trim()); }
        if !untracked.is_empty() { out += &format!("\nUntracked new files ({}): {}\n", untracked.len(), untracked.join(", ")); }
        if total_chars > max_chars {
            let shown = short(&ordered, max_chars);
            let sc = shown.chars().count();
            out += &format!("\n[Diff excerpt truncated: showing {sc} of {total_chars} chars ({total_bytes} bytes total; {} chars omitted; code files prioritized ahead of lock/data files). Inspect any listed changed files directly in cwd if needed — do NOT reject solely due to inline diff truncation.]\n\nGit diff excerpt ({ref_arg}):\n{shown}", total_chars.saturating_sub(sc));
        } else {
            out += &format!("\nGit diff ({ref_arg}, {total_chars} chars / {total_bytes} bytes):\n{ordered}");
        }
        out
    }

    fn collect_git_diff_bundle(cwd: &Path, base_ref: &str, scoped: &[String]) -> (String, String, String, Vec<String>) {
        let ref_arg = if base_ref.trim().is_empty() { "HEAD" } else { base_ref.trim() }.to_string();
        let cwd_s = cwd.to_string_lossy();
        let (mut stat_args, mut diff_args) = (vec!["-C", &cwd_s, "diff", "--stat", &ref_arg], vec!["-C", &cwd_s, "diff", &ref_arg]);
        if !scoped.is_empty() { stat_args.push("--"); diff_args.push("--"); for p in scoped { stat_args.push(p); diff_args.push(p); } }
        let diff_stat = Command::new("git").args(&stat_args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut diff = Command::new("git").args(&diff_args).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut untracked = Vec::new();
        if let Ok(u) = Command::new("git").args(["-C", &cwd_s, "ls-files", "--others", "--exclude-standard"]).output() {
            for rel in String::from_utf8_lossy(&u.stdout).lines().map(str::trim).filter(|l| !l.is_empty() && (scoped.is_empty() || scoped.iter().any(|p| p == l))).take(20) {
                untracked.push(rel.to_string());
                if untracked.len() <= 5 { if let Ok(body) = std::fs::read_to_string(cwd.join(rel)) { diff.push_str(&format!("\n--- /dev/null\n+++ b/{rel}\n{}\n", short(&body, 2_000))); } }
            }
        }
        (ref_arg, diff_stat, diff, untracked)
    }

    fn run_read_only_verifier<T>(&self, (cur_provider, cwd): (&str, &Path), prompt: &str, schema: &Value, input: &str, timeout_secs: u64, parse: impl Fn(&Value) -> Result<T, String>) -> Result<T, String> {
        let mut errors: Vec<String> = Vec::new();
        let engines: Vec<super::Engine> = if std::env::var("HIVE_TEST_SELF_VERIFIER").is_ok() { vec![self.engine.clone()] } else {
            let cands = self.verifier_candidate_providers(cur_provider);
            if cands.is_empty() { return Err("all verifier providers are cooling down, expired, or quota-exhausted".into()); }
            cands.into_iter().filter_map(|p| match self.resolve_engine(p) { Ok(e) => Some(e), Err(e) => { errors.push(format!("{p}: {e}")); None } }).collect()
        };
        if engines.is_empty() { return Err(if errors.is_empty() { "no verifier engine available".into() } else { errors.join("; ") }); }
        errors.clear();
        for eng in &engines {
            let eid = Self::engine_id(eng);
            let sel = match super::model_routing::select_fast_verifier_model(self, eng, "medium") { Ok(s) => s, Err(e) => { errors.push(format!("{eid}: {e}")); continue; } };
            match runner::plan(eng, cwd, &self.state, runner::PlanOpts { prompt, schema, input, mcp_url: None, selection: (sel.0.as_str(), sel.1.as_str()), timeout_secs, read_only: true }) {
                Ok((v, _)) => match parse(&v) {
                    Ok(parsed) => {
                        super::router::record_provider_healthy(self, eid);
                        let fam = super::model_routing::canonicalize_display_model(super::strip_effort_suffix(&sel.0)).to_ascii_lowercase();
                        if !fam.is_empty() { super::router::record_provider_healthy(self, &format!("{eid}:{fam}")); }
                        return Ok(parsed);
                    }
                    Err(err) => errors.push(format!("{eid} ({}): {err}", sel.0)),
                },
                Err(err) => { super::router::record_model_failure(self, eid, &sel.0, &err); errors.push(format!("{eid} ({}): {err}", sel.0)); }
            }
        }
        Err(if errors.is_empty() { "no verifier engine available".into() } else { errors.join("; ") })
    }

    pub(super) fn verify_diff_independently(&self, (agent, task): (i64, i64), cwd: &Path, base_ref: &str, title: &str, quote: &str, scoped: &[String]) -> Result<(bool, String), String> {
        if self.is_stub() { return Ok((true, "stub".into())); }
        let (ref_arg, diff_stat, diff, untracked) = Self::collect_git_diff_bundle(cwd, base_ref, scoped);
        if diff.trim().is_empty() { return Ok((true, "empty diff".into())); }
        let schema = json!({"type":"object","additionalProperties":false,"required":["approve","issues"],"properties":{"approve":{"type":"boolean"},"issues":{"type":"string"}}});
        let input = Self::format_verifier_input(&ref_arg, title, quote, &diff_stat, &diff, &untracked, Self::VERIFIER_INLINE_DIFF_BUDGET);
        let cur = self.task_current_provider(agent, task);
        self.run_read_only_verifier((&cur, cwd), Self::VERIFIER_PROMPT, &schema, &input, 90, |v| {
            Ok((v["approve"].as_bool().ok_or_else(|| "verifier omitted boolean `approve`".to_string())?, s(&v["issues"])))
        })
    }

    pub(crate) fn evaluate_acceptance_verdict(v: &Value, criteria: &[String]) -> Result<(bool, String), String> {
        let approve = v["approve"].as_bool().ok_or("acceptance verifier omitted boolean `approve`")?;
        let results = v["results"].as_array().ok_or("acceptance verifier omitted `results` array")?;
        let mut by_idx: HashMap<usize, &Value> = HashMap::new();
        for item in results {
            let Some(idx) = item["index"].as_u64().and_then(|n| usize::try_from(n).ok()).filter(|&i| i >= 1 && i <= criteria.len()) else { continue };
            if by_idx.get(&idx).is_none_or(|p| s(&p["status"]).trim().eq_ignore_ascii_case("pass") && !s(&item["status"]).trim().eq_ignore_ascii_case("pass")) { by_idx.insert(idx, item); }
        }
        let mut fails = Vec::new();
        for (i, crit) in criteria.iter().enumerate() {
            let idx = i + 1;
            let Some(item) = by_idx.get(&idx) else { fails.push(format!("[{idx}] MISSING_PROOF: verifier omitted result for \"{}\"", short(crit, 140))); continue; };
            let (st, issue, ev) = (s(&item["status"]).trim().to_ascii_lowercase(), s(&item["issue"]).trim().to_string(), s(&item["evidence"]).trim().to_string());
            let detail = if !issue.is_empty() { issue } else if !ev.is_empty() { ev } else { short(crit, 140) };
            match st.as_str() {
                "pass" => {}
                "fail" => fails.push(format!("[{idx}] FAIL: {detail}")),
                "missing_proof" => fails.push(format!("[{idx}] MISSING_PROOF: {detail}")),
                other => fails.push(format!("[{idx}] MISSING_PROOF: unrecognized status `{other}` for \"{}\"", short(crit, 140))),
            }
        }
        let summary = s(&v["summary"]).trim().to_string();
        if !fails.is_empty() { let j = fails.join("\n"); return Ok((false, if summary.is_empty() { j } else { format!("{summary}\n{j}") })); }
        if !approve { return Ok((false, if summary.is_empty() { "Independent verifier rejected completion.".into() } else { summary })); }
        Ok((true, summary))
    }

    pub(crate) fn verify_acceptance_independently(&self, req: &AcceptanceVerifyReq<'_>) -> Result<(bool, String), String> {
        if req.criteria.is_empty() { return Ok((true, "no acceptance criteria".into())); }
        if self.is_stub() { return Ok((true, "stub".into())); }
        let (ref_arg, diff_stat, diff, untracked) = if req.is_git && req.cwd.is_dir() { Self::collect_git_diff_bundle(req.cwd, req.base_ref, req.scoped_files) }
            else { (if req.base_ref.trim().is_empty() { "HEAD" } else { req.base_ref.trim() }.into(), String::new(), String::new(), Vec::new()) };
        let mut out = format!("Verification mode: {}\nTask #{}: {}\nRequest: {}\n\nAcceptance criteria (verify EVERY numbered item 1..=N independently):\n", if req.also_review_diff { "acceptance contract + sensitive diff code review" } else { "acceptance contract" }, req.task, req.title, short(req.quote, 500));
        for (i, c) in req.criteria.iter().enumerate() { out += &format!("{}. {c}\n", i + 1); }
        out += &format!("\nClaimed outcome:\n{}\n", short(req.outcome.trim(), 6_000));
        if !req.outcome_diff.trim().is_empty() { out += &format!("\nClaimed outcome_diff:\n{}\n", short(req.outcome_diff.trim(), 8_000)); }
        if !req.outcome_html.trim().is_empty() { out += &format!("\nClaimed outcome_html:\n{}\n", short(req.outcome_html.trim(), 4_000)); }
        if !diff.trim().is_empty() || !diff_stat.trim().is_empty() || !untracked.is_empty() {
            out += &format!("\nRepository diff evidence:\n{}\n", Self::format_verifier_input(&ref_arg, req.title, req.quote, &diff_stat, &diff, &untracked, Self::VERIFIER_INLINE_DIFF_BUDGET));
        } else { out += "\nRepository diff evidence: (empty — no repository edits; inspect files in cwd via read_file and verify against outcome and execution logs.)\n"; }
        if req.agent > 0 || req.task > 0 {
            let mut rows = self.db.all("select who, text from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2)) and who in ('command','check','tool-item') order by id desc limit 20", args!(req.agent, req.task));
            rows.reverse();
            let (mut logs, mut used) = (String::new(), 0usize);
            for r in rows { let line = format!("- [{}] {}\n", s(&r["who"]), short(s(&r["text"]).trim(), 600)); if used + line.len() > 8_000 { break; } used += line.len(); logs.push_str(&line); }
            if !logs.is_empty() { out += &format!("\nRecent execution/check logs:\n{logs}"); }
        }
        let schema = json!({"type":"object","additionalProperties":false,"required":["approve","summary","results"],"properties":{"approve":{"type":"boolean"},"summary":{"type":"string"},"results":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["index","criterion","status","evidence","issue"],"properties":{"index":{"type":"integer"},"criterion":{"type":"string"},"status":{"type":"string","enum":["pass","fail","missing_proof"]},"evidence":{"type":"string"},"issue":{"type":"string"}}}}}});
        let cur = self.task_current_provider(req.agent, req.task);
        self.run_read_only_verifier((&cur, req.cwd), Self::ACCEPTANCE_VERIFIER_PROMPT, &schema, &out, 90, |v| {
            Self::evaluate_acceptance_verdict(v, req.criteria)
        })
    }

    pub(crate) fn verify_subagent_acceptance_on_end_tasks(self: &Arc<Self>, (eff_aid, eff_tid, target_tid): (i64, i64, i64), target_row: &Value, (outcome, outcome_html, outcome_diff): (&str, &str, &str)) -> Result<(), String> {
        let criteria = self.task_acceptance_criteria(eff_tid, target_tid);
        if criteria.is_empty() { return Ok(()); }
        let ev = if eff_aid > 0 { self.current_evidence(eff_aid) } else { Default::default() };
        if ev.acceptance_verified { return Ok(()); }
        let eff_row = self.db.get("select * from tasks where id=?", args!(eff_tid)).unwrap_or_else(|| target_row.clone());
        let ctx: Value = self.db.get("select context from requests where id=?", args!(eff_row["request_id"].clone())).and_then(|r| serde_json::from_str(&s(&r["context"])).ok()).unwrap_or(json!({}));
        let ctx_folder = s(&ctx["folder"]);
        let cwd = if !ctx_folder.trim().is_empty() && Path::new(ctx_folder.trim()).is_dir() { Path::new(ctx_folder.trim()).to_path_buf() } else { self.cwd(&eff_row) };
        let cwd_str = cwd.to_string_lossy().into_owned();
        let is_git = cwd.is_dir() && Command::new("git").args(["-C", &cwd_str, "rev-parse", "--is-inside-work-tree"]).output().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
        let base_ref = ev.base_head.as_deref().unwrap_or("HEAD");
        let scoped: Vec<String> = ev.edited_files.iter().map(|p| Path::new(p).strip_prefix(&cwd).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone())).collect();
        let also_review_diff = is_git && (ev.ever_edited || ev.edited) && !ev.verifier_done && if !scoped.is_empty() { hive_rules::diff_needs_review_scoped(&cwd_str, base_ref, &scoped).0 } else { hive_rules::diff_needs_review_from(&cwd_str, base_ref).0 };
        let vreq = AcceptanceVerifyReq { agent: eff_aid, task: eff_tid, cwd: &cwd, base_ref, title: &s(&eff_row["title"]), quote: &s(&eff_row["quote"]), criteria: &criteria, outcome, outcome_diff, outcome_html, scoped_files: &scoped, is_git, also_review_diff };
        let detail = match self.verify_acceptance_independently(&vreq) {
            Ok((true, _)) => {
                if eff_aid > 0 { self.with_evidence_mut(eff_aid, |e| { e.acceptance_verified = true; if also_review_diff { e.verifier_done = true; } }); }
                self.log(eff_aid, eff_tid, 0, "check", if also_review_diff { "pass: acceptance+verifier" } else { "pass: acceptance verifier" });
                return Ok(());
            }
            Ok((false, issues)) => issues,
            Err(err) => {
                if eff_aid > 0 { self.with_evidence_mut(eff_aid, |e| { e.acceptance_verified = true; if also_review_diff { e.verifier_done = true; } }); }
                self.log(eff_aid, eff_tid, 0, "check", &format!("warn: acceptance verifier unavailable (provider/quota outage): {}", short(&err, 240)));
                return Ok(());
            }
        };
        let tag = "acceptance verifier failed";
        self.log(eff_aid, eff_tid, 0, "check", &format!("fail: {tag}: {}", short(&detail, 240)));
        self.log(eff_aid, eff_tid, 0, "gate", tag);
        let (rejections, same_twice) = if eff_aid > 0 {
            self.with_evidence_mut(eff_aid, |e| { e.gate_rejections = e.gate_rejections.saturating_add(1); let same = e.last_gate_tag == tag && e.gate_rejections >= 2; e.last_gate_tag = tag.into(); (e.gate_rejections, same) })
        } else { (1, false) };
        if rejections >= 3 {
            let summary = format!("Paused after 3 acceptance verification failures: {}", short(&detail, 420));
            let need = "Acceptance verification failed 3 times. Inspect the failing criteria, steer/reconfigure the subagent, or take over.";
            self.mark_needs_gate(eff_aid, eff_tid, &summary, need);
            if self.is_subagent_task(eff_aid, eff_tid) { self.log(eff_aid, eff_tid, 0, "handoff", &format!("Routed to lead agent (harness): {summary} {need}")); }
            else { self.log(eff_aid, eff_tid, 0, "needs you", &format!("{summary} {need}")); }
            if eff_aid > 0 { self.evidence.lock().unwrap().remove(&eff_aid); }
            self.bump();
            return Err(format!("Acceptance verification failed 3 times and escalated to Lead:\n{detail}"));
        }
        let esc_note = if rejections == 2 && self.is_subagent_task(eff_aid, eff_tid) { super::model_routing::escalate_subagent_on_double_rejection(self, eff_aid, eff_tid, tag) } else { String::new() };
        let premise = if same_twice { "Attack the Premise: two attempts failed acceptance verification — stop patching symptoms and challenge the underlying assumption.\n\n" } else { "" };
        Err(format!("{esc_note}{premise}Independent acceptance verifier rejected completion (attempt {rejections}/3):\n{detail}\nFix the failing criteria, verify with concrete proof, and call `end_tasks` again."))
    }

    pub(crate) fn remaining_sibling_subagent_count(&self, parent_task_id: i64, exclude_tid: i64) -> i64 {
        if parent_task_id <= 0 { return 0; }
        let parent_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(parent_task_id)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
        if parent_aid > 0 { self.db.get("select count(*) as n from tasks t join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) in (select id from tasks where id=?2 or agent_id=?3)", args!(exclude_tid, parent_task_id, parent_aid)) }
        else { self.db.get("select count(*) as n from tasks t join requests r on r.id=t.request_id where t.id!=?1 and t.status in ('open','working','queued','waiting_on') and coalesce(t.mode,'worker')!='checklist' and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=?2", args!(exclude_tid, parent_task_id)) }
            .and_then(|r| r["n"].as_i64()).unwrap_or(0)
    }

    pub(crate) fn is_child_subagent_of_agent_with_active_siblings(&self, completed_tid: i64, parent_aid: i64) -> bool {
        if completed_tid <= 0 || parent_aid <= 0 { return false; }
        let Some(pid) = self.db.get("select cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer) as pid from tasks t join requests r on r.id=t.request_id where t.id=? and coalesce(t.mode,'worker')!='checklist'", args!(completed_tid)).and_then(|r| r["pid"].as_i64()).filter(|&p| p > 0 && p != completed_tid) else { return false; };
        self.db.get("select 1 from tasks where id=? and agent_id=? limit 1", args!(pid, parent_aid)).is_some() && self.remaining_sibling_subagent_count(pid, completed_tid) > 0
    }

    pub(crate) fn notify_parent_subagent_finished(self: &Arc<Self>, pid: i64, task: i64, title: &str, handoff_out: &str, open_targets: &[String]) {
        let remaining = self.remaining_sibling_subagent_count(pid, task);
        if open_targets.is_empty() && remaining > 0 {
            let parent_aid = self.db.get("select coalesce(agent_id,0) as aid from tasks where id=?", args!(pid)).and_then(|r| r["aid"].as_i64()).unwrap_or(0);
            self.log(parent_aid, pid, 0, "handoff", &format!("[wave progress] Subagent #{task} ({}) finished ({remaining} sibling(s) still active): {}", short(title, 80), short(handoff_out, 300)));
            return;
        }
        if !open_targets.is_empty() {
            let _ = self.message_task(pid, 0, &format!("Subagent #{task} ({}) finished: {} (assigned target(s) still open: {})", short(title, 80), short(handoff_out, 400), open_targets.join(", ")), "handoff");
            return;
        }
        let since_at = self.db.get("select coalesce(max(at),0) as at from log where task_id=? and who in ('model input','owner','agent')", args!(pid)).and_then(|r| r["at"].as_i64()).unwrap_or(0);
        let mut quiet_ids: Vec<i64> = Vec::new();
        for ql in self.db.all("select text from log where task_id=? and who='handoff' and text like '[wave progress] Subagent #%' and at>=? order by id asc limit 12", args!(pid, since_at)) {
            if let Some(id) = s(&ql["text"]).strip_prefix("[wave progress] Subagent #").and_then(|r| r.split_whitespace().next()).and_then(|t| t.parse::<i64>().ok()) {
                if id > 0 && id != task && !quiet_ids.contains(&id) { quiet_ids.push(id); }
            }
        }
        if quiet_ids.is_empty() {
            let _ = self.message_task(pid, 0, &format!("Subagent #{task} ({}) finished: {}", short(title, 80), short(handoff_out, 400)), "handoff");
            return;
        }
        let mut lines: Vec<String> = quiet_ids.into_iter().filter_map(|qid| self.db.get("select title, coalesce(outcome,'') as outcome from tasks where id=?", args!(qid)).map(|r| format!("- Subagent #{qid} ({}): {}", short(&s(&r["title"]), 64), short(&s(&r["outcome"]), 160)))).collect();
        lines.push(format!("- Subagent #{task} ({}): {}", short(title, 64), short(handoff_out, 220)));
        let _ = self.message_task(pid, 0, &format!("Subagent wave complete ({} subagents finished; 0 active remaining):\n{}", lines.len(), lines.join("\n")), "handoff");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::{now, Db}, hive::Engine};
    use std::sync::Mutex;
    static ENV_GUARD: Mutex<()> = Mutex::new(());

    #[test]
    fn parse_acceptance_criteria_and_fail_closed_verdict_checks() {
        assert_eq!(Hive::parse_acceptance_criteria(&Value::Null).unwrap(), Vec::<String>::new());
        for bad in [json!("str"), json!(42), json!([]), json!(["", "  "]), json!([9])] { assert!(Hive::parse_acceptance_criteria(&bad).is_err()); }
        let many: Value = Value::Array((0..15).map(|i| json!(format!("  c{i}  "))).collect());
        assert_eq!(Hive::parse_acceptance_criteria(&many).unwrap().len(), 12);
        let cap = Hive::parse_acceptance_criteria(&json!([" ", "x".repeat(400), "dup", "dup"])).unwrap();
        assert_eq!((cap.len(), cap[0].chars().count(), cap[1].as_str()), (2, 300, "dup"));
        let crits = vec!["Unit tests pass".into(), "Clippy clean".into()];
        let mk = |app: bool, sum: &str, res: Value| json!({"approve": app, "summary": sum, "results": res});
        let r1 = json!({"index":1,"criterion":"Unit tests pass","status":"pass","evidence":"ok","issue":""});
        let r2 = json!({"index":2,"criterion":"Clippy clean","status":"pass","evidence":"ok","issue":""});
        assert!(Hive::evaluate_acceptance_verdict(&mk(true, "All good", json!([r1, r2])), &crits).unwrap().0);
        let (ok_m, msg_m) = Hive::evaluate_acceptance_verdict(&mk(true, "Missing", json!([r1])), &crits).unwrap();
        assert!(!ok_m && msg_m.contains("[2] MISSING_PROOF:"));
        let (ok_f, msg_f) = Hive::evaluate_acceptance_verdict(&mk(true, "Fail", json!([{"index":1,"criterion":"Unit tests pass","status":"fail","evidence":"","issue":"test_x failed"}, r2])), &crits).unwrap();
        assert!(!ok_f && msg_f.contains("[1] FAIL: test_x failed"));
        let (ok_d, msg_d) = Hive::evaluate_acceptance_verdict(&mk(false, "Diff regression", json!([r1, r2])), &crits).unwrap();
        assert!(!ok_d && msg_d.contains("Diff regression"));
    }

    #[cfg(unix)]
    #[test]
    fn empty_diff_readonly_subagent_runs_acceptance_verifier_and_caches_pass() {
        use std::os::unix::fs::PermissionsExt;
        let _g = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("hive-ro-acc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let (cli, cnt) = (dir.join("fake-claude.sh"), dir.join("cnt"));
        std::fs::write(&cli, format!("#!/bin/sh\necho \"$*\" | grep -q -- '--tools Read' || exit 2\necho \"$*\" | grep -q -- '--dangerously-skip-permissions' && exit 3\nn=0; [ -f \"{0}\" ] && n=$(cat \"{0}\"); n=$((n+1)); echo \"$n\" > \"{0}\"\nif [ \"$n\" = \"1\" ]; then echo '{{\"structured_output\":{{\"approve\":false,\"summary\":\"No citations\",\"results\":[{{\"index\":1,\"criterion\":\"Cite line numbers\",\"status\":\"missing_proof\",\"evidence\":\"\",\"issue\":\"No file:line citations\"}}]}}}}'; else echo '{{\"structured_output\":{{\"approve\":true,\"summary\":\"OK\",\"results\":[{{\"index\":1,\"criterion\":\"Cite line numbers\",\"status\":\"pass\",\"evidence\":\"api.rs:42\",\"issue\":\"\"}}]}}}}'; fi\n", cnt.display())).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("HIVE_TEST_SELF_VERIFIER", "1");
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Claude { cmd: cli.to_string_lossy().into_owned(), env: vec![] }, "t".into(), "http://127.0.0.1:1".into());
        let ts = now();
        let req = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'vm','','Audit',?,'direct')", args!(ts, json!({"folder":dir.to_string_lossy(),"subagent_mode":"readonly","acceptance":["Cite line numbers"]}).to_string()));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'claude-agent','subagent','RO','working',?,?)", args!(ts, ts));
        let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,acceptance_json,at,updated) values(?,'d','RO','Audit','[\"vm\"]','normal','working',?,'direct',?,?,?)", args!(req, aid, json!(["Cite line numbers"]).to_string(), ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(tid, aid));
        assert!(hive.instructions(&hive.db.get("select * from tasks where id=?", args!(tid)).unwrap()).contains("[Acceptance contract (verified independently read-only before done): 1. Cite line numbers]"));
        let (tag, msg) = hive.check_completion_gates(aid, tid, &json!({"done":true,"outcome":"Looks fine."})).unwrap_err();
        assert_eq!(tag, "acceptance verifier failed"); assert!(msg.contains("[1] MISSING_PROOF: No file:line citations"));
        hive.check_completion_gates(aid, tid, &json!({"done":true,"outcome":"Verified api.rs:42 enforces bearer auth on every protected endpoint with strict constant-time token checks, no action required."})).unwrap();
        assert_eq!((std::fs::read_to_string(&cnt).unwrap().trim(), hive.current_evidence(aid).acceptance_verified), ("2", true));
        hive.check_completion_gates(aid, tid, &json!({"done":true,"outcome":"Verified api.rs:42 enforces bearer auth on every protected endpoint with strict constant-time token checks, no action required."})).unwrap();
        assert_eq!(std::fs::read_to_string(&cnt).unwrap().trim(), "2");
        std::env::remove_var("HIVE_TEST_SELF_VERIFIER"); let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exception_only_lead_wakeup_silent_sibling_wave_complete_and_exception_escalation() {
        let dir = std::env::temp_dir().join(format!("hive-wave-wake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: String::new(), env: vec![] }, "t".into(), String::new());
        let ts = now();
        let lead_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','lead','Lead','idle',?,?)", args!(ts, ts));
        let lead_r = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','Wave','{\"project\":\"wp\"}','direct')", args!(ts));
        let lead_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','Lead','Wave','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_r, lead_a, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(lead_t, lead_a));
        let ck1 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','S1','q1','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
        let ck2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'wp','S2','q2','[\"vm\"]','normal','waiting_on',?,'checklist',?,?,?)", args!(lead_r, lead_a, ck1, ts, ts));
        let mk_sub = |nm: &str, st: &str, tgt: i64, dep: i64| -> (i64, i64) {
            let sa = if st == "working" { hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','subagent',?,'working',?,?)", args!(nm, ts, ts)) } else { 0 };
            let sr = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','',?,?,'direct')", args!(ts, nm, json!({"parent_task_id":lead_t,"target_tasks":[tgt],"backing_task_id":tgt}).to_string()));
            let tid = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,depends_on,at,updated) values(?,'wp',?,?,'[\"vm\"]','normal',?,?,'direct',?,?,?)", args!(sr, nm, nm, st, if sa > 0 { json!(sa) } else { Value::Null }, dep, ts, ts));
            if sa > 0 { hive.db.run("update agents set task_id=? where id=?", args!(tid, sa)); }
            (sa, tid)
        };
        let (s1_a, s1_t) = mk_sub("W1", "working", ck1, 0);
        let (_, s2_t) = mk_sub("W2", "waiting_on", ck2, s1_t);
        hive.tool_inner("end_tasks", &json!({"task":ck1,"done":true,"outcome":"Step 1 verified."}), s1_a, s1_t).unwrap();
        assert!(hive.finish(s1_a, s1_t, &json!({"done":true,"outcome":"Done step 1."})));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(s2_t)).unwrap()["status"]).as_str(), s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]).as_str()), ("working", "idle"));
        assert!(hive.db.get("select 1 from log where task_id=? and who='handoff' and text like '[wave progress]%'", args!(lead_t)).is_some());
        let s2_a = hive.db.get("select agent_id from tasks where id=?", args!(s2_t)).unwrap()["agent_id"].as_i64().unwrap();
        hive.tool_inner("end_tasks", &json!({"task":ck2,"done":true,"outcome":"Step 2 verified."}), s2_a, s2_t).unwrap();
        assert!(hive.finish(s2_a, s2_t, &json!({"done":true,"outcome":"Done step 2."})));
        assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]), "working");
        assert!(hive.db.get("select 1 from log where task_id=? and who='handoff' and text like 'Subagent wave complete (2 subagents finished%'", args!(lead_t)).is_some());
        hive.db.run("update agents set status='idle' where id=?", args!(lead_a));
        hive.db.run("update tasks set status='idle' where id=?", args!(lead_t));
        let ck3 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','S3','q3','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
        let ck4 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'wp','S4','q4','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
        let (s3_a, s3_t) = mk_sub("W3", "working", ck3, 0); let _ = mk_sub("W4", "working", ck4, 0);
        hive.mark_needs_gate(s3_a, s3_t, "Acceptance failed 3 times", "Inspect criteria");
        assert_eq!(s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]), "working");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn verifier_failover_antigravity_gemini_and_outage_vs_genuine_rejection() {
        use std::os::unix::fs::PermissionsExt;
        let _g = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("HIVE_TEST_SELF_VERIFIER");
        let dir = std::env::temp_dir().join(format!("hive-ver-failover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bin, cx_home) = (dir.join("bin"), dir.join("codex"));
        std::fs::create_dir_all(&bin).unwrap(); std::fs::create_dir_all(&cx_home).unwrap();
        std::fs::write(cx_home.join("auth.json"), "{\"access_token\":\"tok\"}").unwrap();
        let (codex_hits, agy_hits, mode_file) = (dir.join("codex_hits"), dir.join("agy_hits"), dir.join("mode"));
        let (fake_codex, fake_claude, fake_agy) = (bin.join("codex"), bin.join("claude"), bin.join("agy"));
        std::fs::write(&mode_file, "quota_err").unwrap();
        std::fs::write(&fake_codex, format!("#!/bin/sh\nif [ \"$1\" = \"--help\" ]; then exit 0; fi\necho 1 >> \"{0}\"\nm=$(cat \"{1}\")\nif [ \"$m\" = \"quota_err\" ]; then echo '{{\"type\":\"turn.failed\",\"error\":{{\"message\":\"You have hit your usage limit. Upgrade to Plus to continue using Codex.\"}}}}'; exit 1; fi\necho '{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"{{\\\"approve\\\":false,\\\"summary\\\":\\\"Unmet\\\",\\\"results\\\":[{{\\\"index\\\":1,\\\"criterion\\\":\\\"Unit test passes\\\",\\\"status\\\":\\\"fail\\\",\\\"evidence\\\":\\\"\\\",\\\"issue\\\":\\\"Missing edge test\\\"}}]}}\"}}}}'\n", codex_hits.display(), mode_file.display())).unwrap();
        std::fs::write(&fake_claude, "#!/bin/sh\necho '{\"loggedIn\":false}'\n").unwrap();
        std::fs::write(&fake_agy, format!("#!/bin/sh\nif [ \"$1\" = \"usage\" ]; then echo OK; exit 0; fi\nif [ \"$1\" = \"models\" ]; then printf 'gemini-helium-medium\\tGemini Helium (Medium)\\ngemini-4-neon-medium\\tGemini Neon (Medium)\\nclaude-opus-5-5-high\\tClaude Opus 5.5 (High)\\n'; exit 0; fi\nif [ \"$1\" = \"--help\" ]; then echo '--effort (low|medium|high)'; exit 0; fi\necho \"$*\" >> \"{}\"\nprintf '%s\\n' '{{\"conversation_id\":\"c1\",\"status\":\"SUCCESS\",\"response\":\"{{\\\"approve\\\":true,\\\"summary\\\":\\\"Verified on Gemini\\\",\\\"results\\\":[{{\\\"index\\\":1,\\\"criterion\\\":\\\"Unit test passes\\\",\\\"status\\\":\\\"pass\\\",\\\"evidence\\\":\\\"ok\\\",\\\"issue\\\":\\\"\\\"}}]}}\\n{{\\\"approve\\\": true, \\\"summary\\\": \\\"Verified on Gemini\\\", \\\"results\\\": [{{\\\"index\\\": 1, \\\"criterion\\\": \\\"Unit test passes\\\", \\\"status\\\": \\\"pass\\\", \\\"evidence\\\": \\\"ok\\\", \\\"issue\\\": \\\"\\\"}}]}}\\n\"}}'\n", agy_hits.display())).unwrap();
        for p in [&fake_codex, &fake_claude, &fake_agy] { std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let hive = Hive::new(Db::open(":memory:"), dir.clone(), None, Engine::Codex { cmd: fake_codex.to_string_lossy().into_owned(), env: vec![] }, "t".into(), "http://127.0.0.1:1".into());
        let ts = now();
        let lead_a = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','lead','Lead','idle',?,?)", args!(ts, ts));
        let lead_r = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','Ship',?,'direct')", args!(ts, json!({"project":"demo","folder":dir.to_string_lossy()}).to_string()));
        let lead_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Lead','Ship','[\"vm\"]','normal','idle',?,'direct',?,?)", args!(lead_r, lead_a, ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(lead_t, lead_a));
        let ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,at,updated) values(?,'demo','Check','check','[\"vm\"]','normal','working',?,'checklist',?,?)", args!(lead_r, lead_a, ts, ts));
        let sub_a = hive.db.run("insert into agents(task_id,kind,role,name,status,model,effort,at,updated) values(0,'agy','subagent','Sub','working','gemini-4-neon','medium',?,?)", args!(ts, ts));
        let sub_r = hive.db.run("insert into requests(at,node,agent,text,context,status) values(?,'direct','','Work',?,'direct')", args!(ts, json!({"parent_task_id":lead_t,"target_tasks":[ck],"folder":dir.to_string_lossy(),"acceptance":["Unit test passes"]}).to_string()));
        let sub_t = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,provider,model,effort,mode,acceptance_json,at,updated) values(?,'demo','Sub','Work','[\"vm\"]','normal','working',?,'antigravity','gemini-4-neon','medium','direct',?,?,?)", args!(sub_r, sub_a, json!(["Unit test passes"]).to_string(), ts, ts));
        hive.db.run("update agents set task_id=? where id=?", args!(sub_t, sub_a));
        // 1. Exhausted Codex + 0% Antigravity 3P -> skips Codex (0 hits) and succeeds via healthy Antigravity Gemini (parsing concatenated JSON turns).
        crate::hive::router::record_provider_failure(&hive, "codex", "You've hit your usage limit. Upgrade to Plus to continue using Codex.");
        let _ = crate::ops::put_object(&hive, &json!({"kind":"quota_snapshot","scope":"","status":"open","title":"Q","data":{"providers":{"antigravity":{"available":true,"buckets":[{"group":"Gemini","id":"gemini-5h","label":"Gemini 5h","remaining_pct":80,"reset_time":"3h"},{"group":"Claude and GPT","id":"3p-weekly","label":"Claude and GPT Weekly","remaining_pct":0,"reset_time":"4d"}]}}}}));
        let cands = hive.verifier_candidate_providers("antigravity");
        assert!(!cands.contains(&"codex") && cands.first().copied() == Some("antigravity"), "cands={cands:?}");
        let vreq = AcceptanceVerifyReq { agent: sub_a, task: sub_t, cwd: &dir, base_ref: "HEAD", title: "Sub", quote: "Work", criteria: &["Unit test passes".into()], outcome: "Verified.", outcome_diff: "", outcome_html: "", scoped_files: &[], is_git: false, also_review_diff: false };
        let (ok, sum) = hive.verify_acceptance_independently(&vreq).expect("healthy Antigravity Gemini must succeed");
        let ah = std::fs::read_to_string(&agy_hits).unwrap_or_default();
        assert!(ok && sum.contains("Verified on Gemini") && !codex_hits.exists() && ah.contains("gemini-helium-medium"), "ok={ok} sum={sum:?} codex={} agy_hits={ah:?}", codex_hits.exists());
        // Mid-call failover when Codex starts marked healthy, then 0%-quota bucket exclusion even with healthy provider_health.
        crate::hive::router::record_provider_healthy(&hive, "codex");
        let (ok2, sum2) = hive.verify_acceptance_independently(&vreq).expect("mid-call failover should succeed on Antigravity");
        assert!(ok2 && sum2.contains("Verified on Gemini") && codex_hits.exists() && !crate::hive::router::is_provider_available(&hive, "codex"));
        crate::hive::router::record_provider_healthy(&hive, "codex");
        let _ = crate::ops::put_object(&hive, &json!({"kind":"quota_snapshot","scope":"","status":"open","title":"Q2","data":{"providers":{"codex":{"available":true,"buckets":[{"group":"Codex","id":"codex-primary","label":"Codex Primary","remaining_pct":0,"reset_time":"4h"}]},"antigravity":{"available":true,"buckets":[{"group":"Gemini","id":"gemini-5h","label":"Gemini 5h","remaining_pct":80,"reset_time":"3h"}]}}}}));
        assert!(!hive.verifier_candidate_providers("antigravity").contains(&"codex"));
        // 2. ALL verifier providers error/exhausted -> degrades cleanly with warning; NEVER increments gate_rejections, escalates tier, or emits Attack the Premise.
        std::env::set_var("HIVE_TEST_SELF_VERIFIER", "1");
        hive.seed_agy_models(&["gemini-helium-low", "gemini-helium-medium", "gemini-4-carbon-medium", "gemini-4-carbon-high", "gemini-4-neon-medium", "gemini-4-neon-high"]);
        let ck_row = hive.db.get("select * from tasks where id=?", args!(ck)).unwrap();
        for _ in 0..3 {
            hive.with_evidence_mut(sub_a, |e| e.acceptance_verified = false);
            assert!(hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("Verified.", "", "")).is_ok());
            let sr = hive.db.get("select status, model, effort from tasks where id=?", args!(sub_t)).unwrap();
            assert_eq!((hive.current_evidence(sub_a).gate_rejections, s(&sr["status"]).as_str(), s(&sr["model"]).as_str(), s(&sr["effort"]).as_str()), (0, "working", "gemini-4-neon", "medium"));
        }
        assert!(hive.db.get("select 1 from log where task_id=? and who='check' and text like 'warn: acceptance verifier unavailable (provider/quota outage):%'", args!(sub_t)).is_some() && hive.db.get("select 1 from log where task_id=? and who='gate'", args!(sub_t)).is_none());
        hive.with_evidence_mut(sub_a, |e| e.acceptance_verified = false);
        hive.db.run("update tasks set status='done', outcome='Done.' where id=?", args!(ck));
        assert!(hive.check_completion_gates(sub_a, sub_t, &json!({"done":true,"outcome":"Verified and saved deliverable."})).is_ok() && hive.current_evidence(sub_a).gate_rejections == 0);
        // 3. Genuine verifier rejection (Ok((false, issues))) STILL increments gate_rejections, escalates + Attack the Premise on 2nd, pauses/wakes Lead on 3rd.
        hive.db.run("delete from objects where kind in ('provider_health','quota_snapshot')", &[]);
        std::fs::write(&mode_file, "genuine_reject").unwrap();
        hive.db.run("update tasks set status='working' where id=?", args!(ck));
        hive.db.run("update tasks set model='gemini-helium', effort='low' where id=?", args!(sub_t));
        hive.db.run("update agents set model='gemini-helium', effort='low' where id=?", args!(sub_a));
        hive.with_evidence_mut(sub_a, |e| { e.acceptance_verified = false; e.gate_rejections = 0; e.last_gate_tag.clear(); });
        let e1 = hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("A1.", "", "")).unwrap_err();
        assert!(e1.contains("attempt 1/3") && e1.contains("[1] FAIL: Missing edge test") && !e1.contains("Attack the Premise"));
        let e2 = hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("A2.", "", "")).unwrap_err();
        let a2 = hive.db.get("select status, model, effort from tasks where id=?", args!(sub_t)).unwrap();
        assert!(e2.contains("attempt 2/3") && e2.contains("Attack the Premise") && e2.contains("Auto-escalated") && (hive.current_evidence(sub_a).gate_rejections, s(&a2["model"]).as_str(), s(&a2["effort"]).as_str()) == (2, "gemini-4-carbon", "medium"));
        let e3 = hive.verify_subagent_acceptance_on_end_tasks((sub_a, sub_t, ck), &ck_row, ("A3.", "", "")).unwrap_err();
        let a3 = hive.db.get("select status, needs_kind from tasks where id=?", args!(sub_t)).unwrap();
        assert!(e3.contains("failed 3 times and escalated to Lead") && (s(&a3["status"]).as_str(), s(&a3["needs_kind"]).as_str(), s(&hive.db.get("select status from agents where id=?", args!(lead_a)).unwrap()["status"]).as_str()) == ("needs", "harness", "working"));
        std::env::remove_var("HIVE_TEST_SELF_VERIFIER"); let _ = std::fs::remove_dir_all(&dir);
    }
}
