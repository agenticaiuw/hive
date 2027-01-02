//! Independent read-only diff and contract-at-spawn acceptance verification,
//! plus exception-only / wave-complete Lead wakeup coordination.

use super::{runner, Hive};
use crate::args;
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, process::Command, sync::Arc};

pub(crate) struct AcceptanceVerifyReq<'a> {
    pub agent: i64, pub task: i64, pub target_tid: i64, pub cwd: &'a Path, pub base_ref: &'a str,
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

    pub(crate) fn collect_verifier_logs(&self, agent: i64, task: i64, target_tid: i64) -> String {
        if agent <= 0 && task <= 0 && target_tid <= 0 { return String::new(); }
        let prio_sql = "select id, who, text from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2) or (?3>0 and task_id=?3)) and (who in ('command','files','diff','check') or (who='tool-item' and (instr(text,'\"tool\":\"run_command\"')>0 or instr(text,'\"tool\":\"exec_command\"')>0 or instr(text,'\"tool\":\"mac_shell\"')>0 or instr(text,'\"tool\":\"vm_shell\"')>0 or instr(text,'\"tool\":\"windows_shell\"')>0) and not (instr(text,'\"status\":\"inProgress\"')>0 or instr(text,'\"status\": \"inProgress\"')>0))) order by id desc limit 20";
        let prio = self.db.all(prio_sql, args!(agent, task, target_tid));
        let rem_slots = 20usize.saturating_sub(prio.len()) as i64;
        let extra = if rem_slots > 0 {
            let sec_sql = "select id, who, text from log where ((?1>0 and agent_id=?1) or (?2>0 and task_id=?2) or (?3>0 and task_id=?3)) and who='tool-item' and not (instr(text,'\"status\":\"inProgress\"')>0 or instr(text,'\"status\": \"inProgress\"')>0) and not (instr(text,'\"tool\":\"run_command\"')>0 or instr(text,'\"tool\":\"exec_command\"')>0 or instr(text,'\"tool\":\"mac_shell\"')>0 or instr(text,'\"tool\":\"vm_shell\"')>0 or instr(text,'\"tool\":\"windows_shell\"')>0) order by id desc limit ?4";
            self.db.all(sec_sql, args!(agent, task, target_tid, rem_slots))
        } else { Vec::new() };
        let (mut kept, mut used) = (Vec::<(i64, String)>::new(), 0usize);
        for r in prio.into_iter().chain(extra) {
            let (id, who, txt) = (r["id"].as_i64().unwrap_or(0), s(&r["who"]), s(&r["text"]));
            let is_cmd = who == "command" || (who == "tool-item" && ["\"tool\":\"run_command\"", "\"tool\":\"exec_command\"", "\"tool\":\"mac_shell\"", "\"tool\":\"vm_shell\"", "\"tool\":\"windows_shell\""].iter().any(|k| txt.contains(k)));
            let line = format!("- [{who}] {}\n", short(txt.trim(), if is_cmd { 1200 } else { 600 }));
            if used + line.len() > 10_000 { continue; }
            used += line.len();
            kept.push((id, line));
        }
        kept.sort_by_key(|(id, _)| *id);
        kept.into_iter().map(|(_, line)| line).collect()
    }

    fn collect_recent_task_commits_bundle(&self, cwd: &Path, task: i64, target_tid: i64, scoped: &[String]) -> (String, String) {
        let since_ms = self.db.get(
            "select coalesce(nullif(started_at,0), at, 0) as since_ms from tasks where id in (?1,?2) and coalesce(nullif(started_at,0), at, 0)>0 order by case when id=?1 then 0 else 1 end limit 1",
            args!(task, target_tid),
        ).and_then(|r| r["since_ms"].as_i64()).unwrap_or(0);
        if since_ms <= 0 { return (String::new(), String::new()); }
        let since_arg = format!("--since=@{}", since_ms / 1000);
        let cwd_s = cwd.to_string_lossy();
        let (mut stat_args, mut patch_args) = (
            vec!["-C", &cwd_s, "log", &since_arg, "--oneline", "--stat", "-n", "10"],
            vec!["-C", &cwd_s, "log", &since_arg, "-p", "-n", "5"],
        );
        if !scoped.is_empty() { stat_args.push("--"); patch_args.push("--"); for p in scoped { stat_args.push(p); patch_args.push(p); } }
        let stat = Command::new("git").args(&stat_args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if stat.trim().is_empty() { return (String::new(), String::new()); }
        let patch = Command::new("git").args(&patch_args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        (stat, patch)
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
        } else {
            let (commit_stat, commit_patch) = if req.is_git && req.cwd.is_dir() && ref_arg == "HEAD" {
                self.collect_recent_task_commits_bundle(req.cwd, req.task, req.target_tid, req.scoped_files)
            } else { (String::new(), String::new()) };
            if !commit_stat.trim().is_empty() || !commit_patch.trim().is_empty() {
                out += &format!("\nRepository diff evidence (working tree clean; recent commits since task start):\n{}\n", Self::format_verifier_input("recent task commits", req.title, req.quote, &commit_stat, &commit_patch, &[], Self::VERIFIER_INLINE_DIFF_BUDGET));
            } else {
                let stored_diff = if req.outcome_diff.trim().is_empty() && (req.task > 0 || req.target_tid > 0) {
                    self.db.get("select coalesce(outcome_diff,'') as od from tasks where id in (?1,?2) and trim(coalesce(outcome_diff,''))!='' order by case when id=?1 then 0 else 1 end limit 1", args!(req.task, req.target_tid))
                        .map(|r| s(&r["od"])).unwrap_or_default()
                } else { String::new() };
                if !stored_diff.trim().is_empty() {
                    out += &format!("\nRepository diff evidence (working tree clean; stored task outcome_diff):\n{}\n", short(stored_diff.trim(), 8_000));
                } else if !req.outcome_diff.trim().is_empty() {
                    out += "\nRepository diff evidence: (working tree clean; see claimed outcome_diff above and execution logs.)\n";
                } else {
                    out += "\nRepository diff evidence: (empty — no repository edits; inspect files in cwd via read_file and verify against outcome and execution logs.)\n";
                }
            }
        }
        let logs = self.collect_verifier_logs(req.agent, req.task, req.target_tid);
        if !logs.is_empty() { out += &format!("\nRecent execution/check logs:\n{logs}"); }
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
        let vreq = AcceptanceVerifyReq { agent: eff_aid, task: eff_tid, target_tid, cwd: &cwd, base_ref, title: &s(&eff_row["title"]), quote: &s(&eff_row["quote"]), criteria: &criteria, outcome, outcome_diff, outcome_html, scoped_files: &scoped, is_git, also_review_diff };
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
#[path = "verifier_tests.rs"]
mod tests;
