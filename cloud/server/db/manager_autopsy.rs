//! Live overrun autopsies (excluding human wait), cross-session prompt friction mining,
//! adaptation scorecard metrics, and shared active-vs-human-wait task JSON enrichment.
use crate::{db::{manager, now, timing_analytics::{self, TaskDuration}}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const FRICTION_THEMES: &[(&str, &str, &[&str], &str)] = &[
    ("missed_messages", "Missed or unreached messages", &["didn't receive", "did not receive", "never received", "never reached", "missed my message", "didn't get my message", "message got lost", "message dropped", "not delivered", "didn't see my reply", "ignored my message", "unreached message"], "Verify inbound replies and queue delivery before continuing or closing a task so owner messages are never missed."),
    ("cluttered_ui", "Dense or cluttered layout", &["cluttered", "too dense", "wall of text", "text wall", "too much text", "too cramped", "hard to scan", "too noisy", "too many buttons", "too wordy", "overwhelming ui"], "Keep interfaces calm and scannable with concise copy, clear hierarchy, and details collapsed instead of text walls."),
    ("build_ci_failures", "Repeated build or check failures", &["ci failed", "ci is failing", "ci keeps failing", "build failed", "build is failing", "build broken", "broken build", "tests failed", "tests keep failing", "still failing", "compile error", "won't compile", "check failed", "clippy failed"], "Run local build, lint, and test checks to clean green before reporting work done or pushing changes."),
    ("broken_media_preview", "Broken image or preview loading", &["broken image", "image broken", "image not loading", "images not loading", "image won't load", "preview broken", "preview not loading", "preview won't load", "blank preview", "failed to load image", "media not loading", "thumbnail broken", "preview is blank"], "Verify rendered images, media previews, and file paths load cleanly before finishing visual updates."),
    ("slow_latency", "Slow loading or sluggish response", &["too slow", "very slow", "takes forever", "taking forever", "slow to load", "loads slowly", "loading slowly", "high latency", "sluggish", "laggy", "keeps freezing", "unresponsive", "timed out", "keeps timing out"], "Profile and keep user-facing views and responses fast, deferring heavy work instead of blocking interaction."),
    ("duplicate_conflicting_actions", "Duplicate or conflicting actions", &["sent twice", "ran twice", "posted twice", "created two", "spawned two", "duplicate message", "duplicate task", "duplicate card", "duplicate prompt", "duplicate notification", "duplicated", "conflicting edits", "conflicting actions", "overwrote my", "clobbered", "stepped on"], "Check existing tasks, drafts, and active agents before acting so work is never duplicated or overwritten."),
];
fn rnd(v: f64, k: f64) -> f64 { (v * k).round() / k }
fn median(vals: &[f64]) -> f64 { if vals.is_empty() { return 1.0; } let mut v = vals.to_vec(); v.sort_by(|a, b| a.total_cmp(b)); let m = v.len() / 2; if v.len().is_multiple_of(2) { (v[m - 1] + v[m]) / 2.0 } else { v[m] } }

pub fn resolve_timing(row: &Value, dur: TaskDuration, now_ms: i64) -> (i64, i64, bool) {
    let st = s(&row["status"]);
    let paused = matches!(st.as_str(), "needs" | "waiting_on") || dur.in_human_wait;
    let (ca, cw, ph) = (row["active_ms"].as_i64().unwrap_or(0).max(0), row["human_wait_ms"].as_i64().unwrap_or(0).max(0), row["phase_changed_at"].as_i64().unwrap_or(0));
    let raw_t = if ph > 0 && now_ms > ph && !(ph < 1_000_000_000_000 && now_ms >= 1_000_000_000_000) { now_ms - ph } else { 0 };
    let tail = if dur.started_at > 0 { raw_t.min((dur.wall_ms - ca - cw).max(0)) } else { raw_t };
    let (da, dw) = (ca + if st == "working" { tail } else { 0 }, cw + if matches!(st.as_str(), "needs" | "waiting_on") { tail } else { 0 });
    let prefer_dur = st == "done" && dur.started_at > 0 && dur.active_ms > ca && (ca == 0 || (ca < 30_000 && dur.active_ms >= ca * 2));
    let (a, w) = if prefer_dur {
        if cw > dur.human_wait_ms { ((dur.wall_ms - cw).max(ca), cw) } else { (dur.active_ms, dur.human_wait_ms) }
    } else if (ca > 0 || cw > 0) && dw >= dur.human_wait_ms {
        (da, dw)
    } else if dur.started_at > 0 {
        (dur.active_ms, dur.human_wait_ms)
    } else {
        (da, dw)
    };
    (a.max(0), w.max(0), paused)
}
fn apply_timing(t: &mut Value, a: i64, w: i64, p: bool) { t["active_ms"] = json!(a); t["human_wait_ms"] = json!(w); t["active_mins"] = json!(rnd(a as f64 / 60_000.0, 100.0)); t["human_wait_mins"] = json!(rnd(w as f64 / 60_000.0, 100.0)); t["timing_paused"] = json!(p); }
pub fn enrich_tasks_timing(hive: &Hive, rows: &mut [Value], now_ms: i64) { let durs = timing_analytics::task_durations_batch(hive, rows, now_ms); for r in rows { let tid = r["id"].as_i64().unwrap_or(0); let (a, w, p) = resolve_timing(r, durs.get(&tid).copied().unwrap_or_default(), now_ms); apply_timing(r, a, w, p); } }
pub fn enrich_task_timing(hive: &Hive, row: &mut Value, now_ms: i64) { let (a, w, p) = resolve_timing(row, timing_analytics::task_duration(hive, row, now_ms), now_ms); apply_timing(row, a, w, p); }
pub fn enrich_target_from_task(hive: &Hive, task: &Value, target: &mut Value, now_ms: i64) { let (a, w, p) = resolve_timing(task, timing_analytics::task_duration(hive, task, now_ms), now_ms); apply_timing(target, a, w, p); }

fn infer_overrun_cause(hive: &Hive, tid: i64, progress: &str, now_ms: i64) -> (String, &'static str) {
    let logs = hive.db.all("select at, who, substr(coalesce(text,''),1,240) as text from log where task_id=? and who in ('tool-item','command','progress','check','error','gate','hook') order by id desc limit 24", args!(tid));
    let (mut fails, mut b_fails, mut slow, mut tools, mut ftools, latest_at) = (0usize, 0usize, 0usize, BTreeMap::<String, usize>::new(), BTreeMap::<String, usize>::new(), logs.first().and_then(|r| r["at"].as_i64()).unwrap_or(0));
    for r in &logs {
        let (who, raw) = (s(&r["who"]), s(&r["text"]));
        let (tool, low, bad) = if who == "tool-item" {
            if let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
                let (tl, st, out) = (s(&v["tool"]), s(&v["status"]).to_ascii_lowercase(), format!("{} {}", s(&v["output"]), s(&v["error"])).to_ascii_lowercase());
                (if tl.is_empty() { "tool".into() } else { tl }, format!("{st} {out}"), matches!(st.as_str(), "failed" | "error" | "denied" | "blocked") || ["failed", "error", "denied", "timed out", "timeout"].iter().any(|k| out.contains(k)))
            } else { let l = raw.to_ascii_lowercase(); ("tool".into(), l.clone(), ["failed", "error", "denied"].iter().any(|k| l.contains(k))) }
        } else {
            let l = raw.to_ascii_lowercase();
            let b = who == "error" || (who == "check" && (l.starts_with("fail") || l.contains("failed"))) || (matches!(who.as_str(), "gate" | "hook") && ["failed", "denied", "blocked", "error"].iter().any(|k| l.contains(k)));
            (who, l, b)
        };
        if !tool.is_empty() && tool != "progress" { *tools.entry(tool.clone()).or_default() += 1; }
        if ["timeout", "timed out", "rate limit", "429", "slow", "connection reset"].iter().any(|k| low.contains(k)) { slow += 1; }
        if bad { fails += 1; b_fails += usize::from(["cargo", "compile", "build", "test", "clippy", "lint", "tsc", "pytest"].iter().any(|k| low.contains(k))); if !tool.is_empty() { *ftools.entry(tool).or_default() += 1; } }
    }
    if b_fails >= 2 { return (format!("Repeated build or test failures ({b_fails} recent errors)"), "Run focused build and test checks before wider edits when tasks hit repeated check failures."); }
    if let Some((tl, &n)) = ftools.iter().max_by_key(|(_, &n)| n).filter(|(_, &n)| n >= 2) { return (format!("Repeated errors in {tl} ({n} failed steps)"), "Pause and inspect root cause after two consecutive tool errors instead of retrying blindly."); }
    if fails >= 2 { return (format!("Multiple failed steps ({fails} recent errors)"), "Pause and inspect root cause after two consecutive tool errors instead of retrying blindly."); }
    if slow >= 1 { return ("Slow or timing-out external requests".into(), "Add clear timeouts and incremental fallbacks for slow external requests."); }
    if let Some((tl, &n)) = tools.iter().max_by_key(|(_, &n)| n).filter(|(_, &n)| n >= 6) { return (format!("High step count repeating {tl} ({n} recent calls)"), "Batch or simplify repeated tool loops when active work passes the initial time estimate."); }
    if latest_at == 0 || now_ms.saturating_sub(latest_at) >= 5 * 60_000 { return ("No recent progress updates while running".into(), "Check in early or split work into smaller milestones when active time passes twice the estimate."); }
    let p = ops::summary_text(progress).trim();
    (if !p.is_empty() { format!("Still working on: {}", short(p, 90)) } else { "Active work has exceeded twice the estimate".into() }, "Check in early or split work into smaller milestones when active time passes twice the estimate.")
}

pub fn live_overrun_autopsies(hive: &Hive, now_ms: i64) -> Vec<Value> {
    let rows = hive.db.all("select t.id, coalesce(t.project,'') as project, coalesce(t.title,'') as title, coalesce(t.status,'working') as status, coalesce(t.progress,'') as progress, coalesce(t.estimated_mins,0) as estimated_mins, coalesce(t.started_at,0) as started_at, coalesce(t.completed_at,0) as completed_at, coalesce(t.updated,0) as updated, coalesce(t.active_ms,0) as active_ms, coalesce(t.human_wait_ms,0) as human_wait_ms, coalesce(t.phase_changed_at,0) as phase_changed_at from tasks t left join agents a on a.id=t.agent_id where t.status='working' and coalesce(a.status,'')!='idle' and coalesce(t.quote,'')!='Imported session' and coalesce(t.mode,'worker') not in ('background','system','service') and coalesce(t.estimated_mins,0)>0 and coalesce(t.started_at,0)>0 order by t.started_at asc limit 60", &[]);
    let durs = timing_analytics::task_durations_batch(hive, &rows, now_ms);
    let mut out = Vec::new();
    for r in &rows {
        let (tid, est) = (r["id"].as_i64().unwrap_or(0), r["estimated_mins"].as_i64().unwrap_or(0));
        let (act_ms, wait_ms, paused) = resolve_timing(r, durs.get(&tid).copied().unwrap_or_default(), now_ms);
        let active_mins = rnd(act_ms as f64 / 60_000.0, 100.0);
        if paused || !timing_analytics::is_overrun(est, active_mins, 5.0) { continue; }
        let (cause, rule) = infer_overrun_cause(hive, tid, &s(&r["progress"]), now_ms);
        out.push(json!({"task_id": tid, "title": short(&s(&r["title"]), 90), "project": s(&r["project"]), "estimated_mins": est, "active_mins": active_mins, "human_wait_mins": rnd(wait_ms as f64 / 60_000.0, 100.0), "ratio": rnd(active_mins / est as f64, 100.0), "likely_cause": cause, "suggested_rule": rule}));
    }
    out.sort_by(|a, b| b["ratio"].as_f64().unwrap_or(0.0).total_cmp(&a["ratio"].as_f64().unwrap_or(0.0)));
    out.truncate(12); out
}

pub fn mine_prompt_friction(hive: &Hive, now_ms: i64) -> Vec<Value> {
    let rows = hive.db.all("select l.id, l.at, l.task_id, coalesce(l.agent_id,0) as l_aid, coalesce(l.request_id,0) as req_id, substr(coalesce(l.text,''),1,400) as text, coalesce(t.agent_id,0) as t_aid, coalesce(t.project,'') as project from log l left join tasks t on t.id=l.task_id where l.who='owner' and l.at>=? order by l.id desc limit 600", args!(now_ms.saturating_sub(14 * 86_400_000)));
    let (mut acc, mut seen) = (BTreeMap::<usize, (usize, BTreeSet<String>, BTreeSet<String>, BTreeSet<i64>, Vec<String>, i64)>::new(), BTreeSet::<(usize, String, String)>::new());
    for r in &rows {
        let (raw, tid, lid, rid) = (s(&r["text"]), r["task_id"].as_i64().unwrap_or(0), r["id"].as_i64().unwrap_or(0), r["req_id"].as_i64().unwrap_or(0));
        let (trimmed, low) = (raw.trim(), raw.trim().to_ascii_lowercase());
        if trimmed.len() < 12 || ["approved", "auto-resolved approval", "completed directly"].iter().any(|p| low.starts_with(p)) { continue; }
        let aid = r["t_aid"].as_i64().filter(|&x| x > 0).or_else(|| r["l_aid"].as_i64().filter(|&x| x > 0)).unwrap_or(0);
        let sess = if aid > 0 { format!("a:{aid}") } else if tid > 0 { format!("t:{tid}") } else if rid > 0 { format!("r:{rid}") } else { format!("l:{lid}") };
        let (proj, at, h) = (s(&r["project"]).trim().to_string(), r["at"].as_i64().unwrap_or(0), Hive::norm_hash(trimmed));
        for (idx, (_, _, sigs, _)) in FRICTION_THEMES.iter().enumerate() {
            if sigs.iter().any(|k| low.contains(k)) && seen.insert((idx, sess.clone(), h.clone())) {
                let e = acc.entry(idx).or_default(); e.0 += 1; e.1.insert(sess.clone()); e.5 = e.5.max(at);
                (!proj.is_empty()).then(|| e.2.insert(proj.clone())); (tid > 0).then(|| e.3.insert(tid)); (e.4.len() < 3).then(|| e.4.push(short(trimmed, 120)));
            }
        }
    }
    let mut out: Vec<(usize, usize, i64, Value)> = acc.into_iter().filter(|(_, (c, ss, _, _, _, _))| ss.len() >= 2 || *c >= 3).map(|(i, (c, ss, ps, ts, sm, la))| { let (id, label, _, rule) = FRICTION_THEMES[i]; (ss.len(), c, la, json!({"theme": id, "label": label, "prompt_count": c, "session_count": ss.len(), "projects": ps.into_iter().collect::<Vec<_>>(), "task_ids": ts.into_iter().take(8).collect::<Vec<_>>(), "samples": sm, "latest_at": la, "suggested_rule": rule})) }).collect();
    out.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
    out.into_iter().map(|x| x.3).collect()
}

fn overrun_cause_bucket(rule: &str) -> (&'static str, &'static str) {
    let l = rule.to_ascii_lowercase();
    if l.contains("build and test") { ("build_test_failures", "Repeated build or test failures") }
    else if l.contains("two consecutive tool errors") { ("repeated_tool_errors", "Repeated tool errors") }
    else if l.contains("external requests") { ("external_timeouts", "Slow or timing-out external requests") }
    else if l.contains("repeated tool loops") { ("repeated_tool_loops", "High step-count tool loops") }
    else { ("estimation_drift", "Tasks running >2x over estimate") }
}

pub fn queue_autopsy_decisions(hive: &Hive) -> (usize, usize) {
    let (ts, projects, mut ov_q, mut fr_q, mut agg) = (now(), crate::db::project_paths(&hive.db), 0usize, 0usize, BTreeMap::<(String, String), (String, String, String, BTreeSet<i64>, Vec<f64>, Vec<String>)>::new());
    let mut record = |tid: i64, proj: &str, title: &str, ratio: f64, cause: &str, rule: &str| {
        if tid <= 0 || rule.is_empty() { return; }
        let (scope, (ckey, clabel)) = (manager::resolve_project_scope(proj, &projects), overrun_cause_bucket(rule));
        let e = agg.entry((scope.to_ascii_lowercase(), ckey.to_string())).or_insert_with(|| (scope, clabel.to_string(), rule.to_string(), BTreeSet::new(), Vec::new(), Vec::new()));
        if e.3.insert(tid) { e.4.push(ratio); if e.5.len() < 3 { e.5.push(format!("{} — {}", short(title, 64), short(cause, 64))); } }
    };
    for o in live_overrun_autopsies(hive, ts) { record(o["task_id"].as_i64().unwrap_or(0), &s(&o["project"]), &s(&o["title"]), o["ratio"].as_f64().unwrap_or(0.0), &s(&o["likely_cause"]), &s(&o["suggested_rule"])); }
    let recent_done = hive.db.all("select id, coalesce(project,'') as project, coalesce(title,'') as title, coalesce(status,'done') as status, coalesce(progress,'') as progress, coalesce(estimated_mins,0) as estimated_mins, coalesce(started_at,0) as started_at, coalesce(completed_at,0) as completed_at, coalesce(updated,0) as updated, coalesce(active_ms,0) as active_ms, coalesce(human_wait_ms,0) as human_wait_ms, coalesce(phase_changed_at,0) as phase_changed_at from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(mode,'worker') not in ('background','system','service') and coalesce(estimated_mins,0)>0 and coalesce(started_at,0)>0 and max(coalesce(completed_at,0), coalesce(updated,0))>=? order by id desc limit 120", args!(ts.saturating_sub(7 * 86_400_000)));
    let done_durs = timing_analytics::task_durations_batch(hive, &recent_done, ts);
    for r in &recent_done {
        let (tid, est) = (r["id"].as_i64().unwrap_or(0), r["estimated_mins"].as_i64().unwrap_or(0));
        let active_mins = rnd(resolve_timing(r, done_durs.get(&tid).copied().unwrap_or_default(), ts).0 as f64 / 60_000.0, 100.0);
        if timing_analytics::is_overrun(est, active_mins, 5.0) { let (cause, rule) = infer_overrun_cause(hive, tid, &s(&r["progress"]), ts); record(tid, &s(&r["project"]), &s(&r["title"]), rnd(active_mins / est as f64, 100.0), &cause, rule); }
    }
    for ((_, ckey), (scope, clabel, rule, tids, ratios, samples)) in agg {
        if tids.len() < 2 || manager::has_active_rule(hive, &scope, &rule) { continue; }
        let (lbl, med, dedup_key) = (if scope.is_empty() { String::new() } else { manager::scope_label(&scope) }, rnd(median(&ratios), 10.0), format!("overrun_pattern:{}:{ckey}", scope.to_ascii_lowercase()));
        let title = if lbl.is_empty() { format!("Recurring overruns: {clabel}") } else { format!("Recurring overruns ({lbl}): {clabel}") };
        if manager::upsert_decision(hive, &json!({"decision_kind":"proposed_rule","dedup_key":dedup_key,"scope":scope,"allow_global":scope.is_empty(),"title":short(&title, 110),"summary":format!("{} tasks ran a median {:.1}x over estimate ({}). Add reversible guardrail: \"{}\"", tids.len(), med, clabel.to_ascii_lowercase(), rule),"item_type":"rule","item_a_id":0,"item_b_id":0,"proposed_scope":scope,"proposed_text":rule,"rationale":format!("Aggregated overrun pattern ({} tasks, median {:.1}x est): {clabel}", tids.len(), med),"source_task_ids":tids.into_iter().take(12).collect::<Vec<_>>(),"sample_titles":samples,"recommendation":"approve","options":[{"choice":"approve","label":"Add guardrail (Recommended)","recommended":true},{"choice":"dismiss","label":"Not now","recommended":false}],"urgent":false})) { ov_q += 1; }
    }
    for f in mine_prompt_friction(hive, ts) {
        let (theme, label, rule, projs) = (s(&f["theme"]), s(&f["label"]), s(&f["suggested_rule"]), f["projects"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>());
        let scope = if projs.len() == 1 { manager::resolve_project_scope(&projs[0], &projects) } else { String::new() };
        if !rule.is_empty() && !manager::has_active_rule(hive, &scope, &rule) && manager::upsert_decision(hive, &json!({"decision_kind":"proposed_rule","dedup_key":format!("friction_theme:{}:{theme}", scope.to_ascii_lowercase()),"scope":scope,"allow_global":scope.is_empty(),"friction_theme":theme,"title":format!("Recurring friction: {label}"),"summary":format!("{} prompts across {} sessions flagged {}. Add reversible rule: \"{}\"", f["prompt_count"].as_u64().unwrap_or(0), f["session_count"].as_u64().unwrap_or(0), label.to_ascii_lowercase(), rule),"item_type":"rule","item_a_id":0,"item_b_id":0,"proposed_scope":scope,"proposed_text":rule,"rationale":format!("Cross-session prompt friction ({label}, 14d)"),"source_task_ids":f["task_ids"],"sample_titles":f["samples"],"recommendation":"approve","options":[{"choice":"approve","label":"Add rule (Recommended)","recommended":true},{"choice":"dismiss","label":"Not now","recommended":false}],"urgent":false})) { fr_q += 1; }
    }
    (ov_q, fr_q)
}

pub fn adaptation_scorecard(hive: &Hive, now_ms: i64, live_overruns: &[Value], friction_themes: &[Value]) -> Value {
    let rows = hive.db.all("select id, coalesce(status,'done') as status, coalesce(estimated_mins,0) as estimated_mins, coalesce(started_at,0) as started_at, coalesce(completed_at,0) as completed_at, coalesce(updated,0) as updated, coalesce(active_ms,0) as active_ms, coalesce(human_wait_ms,0) as human_wait_ms, coalesce(phase_changed_at,0) as phase_changed_at from tasks where coalesce(status,'')!='dropped' and coalesce(quote,'')!='Imported session' and coalesce(started_at,0)>0 and ((status='done' and max(coalesce(completed_at,0), coalesce(updated,0))>=?) or status in ('working','needs','waiting_on')) order by id desc limit 500", args!(now_ms.saturating_sub(30 * 86_400_000)));
    let (durs, mut ratios, mut on_budget, mut wait_ms) = (timing_analytics::task_durations_batch(hive, &rows, now_ms), Vec::new(), 0usize, 0i64);
    for r in &rows {
        let (tid, st, est) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]), r["estimated_mins"].as_i64().unwrap_or(0));
        let (act_ms, w_ms, _) = resolve_timing(r, durs.get(&tid).copied().unwrap_or_default(), now_ms);
        wait_ms += w_ms;
        if st == "done" && est > 0 && act_ms > 0 { let ratio = (act_ms as f64 / 60_000.0) / est as f64; if ratio <= 1.25 + 1e-9 { on_budget += 1; } ratios.push(ratio); }
    }
    let (cnt, n) = (|sql: &str| hive.db.get(sql, &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0), ratios.len());
    json!({"sample_count": n, "median_active_ratio": if n > 0 { json!(rnd(median(&ratios).clamp(0.1, 10.0), 100.0)) } else { Value::Null }, "on_budget_pct": if n > 0 { ((on_budget as f64 / n as f64) * 100.0).round() as i64 } else { 0 }, "live_overruns_count": live_overruns.len(), "human_wait_mins_excluded": rnd(wait_ms as f64 / 60_000.0, 10.0), "accepted_adaptations": cnt("select count(*) as n from objects where (kind='manager_decision' and status='resolved' and coalesce(json_extract(data_json,'$.choice'),'') not in ('','dismiss','ignore','auto_pruned')) or (kind='playbook' and status='open')"), "active_rules_acked": cnt("select count(*) as n from rules where active=1 and (code is null or code='') and coalesce(acks,0)>0"), "friction_themes_count": friction_themes.len()})
}
pub fn autopsy_bundle(hive: &Hive) -> (Vec<Value>, Vec<Value>, Value) { let ts = now(); let (ov, fr) = (live_overrun_autopsies(hive, ts), mine_prompt_friction(hive, ts)); let sc = adaptation_scorecard(hive, ts, &ov, &fr); (ov, fr, sc) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api, db::{catchup_view, kb_view, Db}, hive::Engine, http::Req};
    fn test_hive() -> std::sync::Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into()) }
    #[test]
    fn live_overrun_autopsies_exclude_human_wait_and_task_json_exposes_active_timing() {
        let (hive, ts, m) = (test_hive(), now(), 60_000i64);
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','external','codex:sess-autopsy','working',?,?)", args!(ts, ts));
        let t_a = hive.db.run("insert into tasks(project,title,status,agent_id,estimated_mins,started_at,at,updated) values('demo-app','Resumed after human wait','working',?,5,?,?,?)", args!(aid, ts - 42 * m, ts - 42 * m, ts - 42 * m));
        hive.db.run("update tasks set status='needs', updated=? where id=?", args!(ts - 37 * m, t_a));
        hive.db.run("update tasks set status='working', updated=? where id=?", args!(ts - m, t_a));
        let t_b = hive.db.run("insert into tasks(project,title,status,agent_id,estimated_mins,started_at,at,updated) values('demo-app','Waiting on owner choice','needs',?,5,?,?,?)", args!(aid, ts - 42 * m, ts - 42 * m, ts - 37 * m));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'needs you','Pick option')", args!(ts - 37 * m, aid, t_b));
        let t_c = hive.db.run("insert into tasks(project,title,status,agent_id,estimated_mins,started_at,at,updated) values('demo-app','Stuck test loop','working',?,5,?,?,?)", args!(aid, ts - 16 * m, ts - 16 * m, ts - m));
        for i in 0..2 { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'tool-item',?)", args!(ts - (3 - i) * m, aid, t_c, json!({"tool":"mac_shell","status":"failed","output":"cargo test failed: assertion mismatch"}).to_string())); }
        let ovs = live_overrun_autopsies(&hive, ts);
        assert_eq!((ovs.len(), ovs[0]["task_id"].as_i64(), ovs[0]["estimated_mins"].as_i64(), ovs[0]["human_wait_mins"].as_f64()), (1, Some(t_c), Some(5), Some(0.0)));
        assert!(ovs[0]["ratio"].as_f64().unwrap() >= 3.0 && s(&ovs[0]["likely_cause"]).contains("build or test failures"));
        let sess_rows = ops::session_tasks(&hive, "sess-autopsy", false);
        let (ra, rb) = (sess_rows.iter().find(|r| r["id"].as_i64() == Some(t_a)).unwrap(), sess_rows.iter().find(|r| r["id"].as_i64() == Some(t_b)).unwrap());
        assert!(ra["active_mins"].as_f64().unwrap() <= 6.5 && ra["human_wait_mins"].as_f64().unwrap() >= 35.5 && ra["timing_paused"] == json!(false));
        assert!(rb["active_mins"].as_f64().unwrap() <= 5.5 && rb["human_wait_mins"].as_f64().unwrap() >= 36.5 && rb["timing_paused"] == json!(true));
        let out_b = catchup_view::task_outcome_payload(&hive, t_b).unwrap();
        assert!(out_b["active_ms"].as_i64().unwrap() <= 330_000 && out_b["human_wait_ms"].as_i64().unwrap() >= 2_190_000 && out_b["timing_paused"] == json!(true));
        hive.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash("tok"), "t", ts));
        let st_res = api::handle(&hive, Req { method: "GET".into(), path: "/api/state".into(), query: Default::default(), headers: [("authorization".into(), "Bearer tok".into()), ("host".into(), "127.0.0.1:8790".into())].into(), body: vec![], peer: "127.0.0.1:1".into() });
        let st_a = serde_json::from_slice::<Value>(&st_res.body).unwrap()["tasks"].as_array().unwrap().iter().find(|r| r["id"].as_i64() == Some(t_a)).cloned().unwrap();
        assert!(st_a["active_mins"].as_f64().unwrap() < 10.0 && st_a["human_wait_mins"].as_f64().unwrap() >= 35.0 && st_a["timing_paused"] == json!(false));
    }
    #[test]
    fn friction_mining_clusters_across_sessions_queues_deduped_rules_and_builds_scorecard() {
        let (hive, ts, m, d) = (test_hive(), now(), 60_000i64, 86_400_000i64);
        let (a1, a2) = (hive.db.run("insert into agents(kind,name,status,at,updated) values('codex','s1','working',?,?)", args!(ts, ts)), hive.db.run("insert into agents(kind,name,status,at,updated) values('codex','s2','working',?,?)", args!(ts, ts)));
        let (t1, t2) = (hive.db.run("insert into tasks(project,title,status,agent_id,at,updated) values('demo-app','Chat relay','done',?,?,?)", args!(a1, ts - d, ts - d)), hive.db.run("insert into tasks(project,title,status,agent_id,at,updated) values('web-ui','Inbox view','done',?,?,?)", args!(a2, ts - d, ts - d)));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','The worker never received my follow up reply')", args!(ts - 2 * d, a1, t1));
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','My message got lost again after pausing')", args!(ts - d, a2, t2));
        for msg in ["This panel feels way too dense to read", "Stop dumping a wall of text in cards", "The sidebar looks cluttered with extra badges"] { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner',?)", args!(ts - d, a1, t1, msg)); }
        hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','There is a broken image on the card')", args!(ts - d, a1, t1));
        for a in [a1, a2] { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'owner','This page is way too slow to load')", args!(ts - 20 * d, a, t1)); }
        hive.db.run("insert into tasks(project,title,status,estimated_mins,started_at,completed_at,active_ms,human_wait_ms,at,updated) values('demo-app','Fast with wait','done',10,?,?,?,?,?,?)", args!(ts - 50 * m, ts - 3 * m, 10 * m, 37 * m, ts - 50 * m, ts - 3 * m));
        hive.db.run("insert into tasks(project,title,status,estimated_mins,started_at,completed_at,active_ms,human_wait_ms,at,updated) values('demo-app','Longer task','done',10,?,?,?,?,?,?)", args!(ts - 30 * m, ts - 10 * m, 20 * m, 0, ts - 30 * m, ts - 10 * m));
        hive.db.run("insert into rules(text,quote,scope,acks,at,active) values('Keep layouts clean','clean','',3,?,1)", args!(ts));
        let (h1, h2) = (manager::run_hygiene(&hive), manager::run_hygiene(&hive));
        assert_eq!((h1["friction_decisions_queued"].as_u64(), h2["friction_decisions_queued"].as_u64()), (Some(2), Some(0)));
        let miss_dec = manager::open_decisions(&hive, "").into_iter().find(|x| x["data"]["friction_theme"] == "missed_messages").unwrap();
        assert!(manager::resolve_decision(&hive, miss_dec["id"].as_i64().unwrap(), "approve").unwrap()["rule_id"].as_i64().unwrap_or(0) > 0);
        let rep = manager::health_report(&hive);
        let themes: Vec<String> = rep["friction_themes"].as_array().unwrap().iter().map(|t| s(&t["theme"])).collect();
        assert_eq!(themes, vec!["missed_messages".to_string(), "cluttered_ui".to_string()]);
        let sc = &rep["adaptation_scorecard"];
        assert_eq!((sc["median_active_ratio"].as_f64(), sc["on_budget_pct"].as_i64(), sc["live_overruns_count"].as_u64(), sc["accepted_adaptations"].as_i64(), sc["active_rules_acked"].as_i64(), sc["friction_themes_count"].as_u64()), (Some(1.5), Some(50), Some(0), Some(1), Some(1), Some(2)));
        assert!(sc["human_wait_mins_excluded"].as_f64().unwrap() >= 37.0 && rep["always_on_agents"][0]["adaptation_scorecard"] == *sc);
        let html = kb_view::render_html(&kb_view::snapshot(&hive), "agents");
        assert!(html.contains("Adaptation Scorecard") && html.contains("Live Overrun Autopsies") && html.contains("Recurring Friction Themes") && !html.contains("#fff"));
    }

    #[test]
    fn overrun_decisions_aggregate_systemic_patterns_without_one_off_overrun_check_cards() {
        let (hive, ts, m) = (test_hive(), now(), 60_000i64);
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',?,?)", args!(ts, ts));
        let mk = |title: &str| {
            let tid = hive.db.run("insert into tasks(project,title,status,agent_id,estimated_mins,started_at,at,updated) values('demo-app',?,'working',?,5,?,?,?)", args!(title, aid, ts - 20 * m, ts - 20 * m, ts - m));
            for i in 0..2 { hive.db.run("insert into log(at,agent_id,task_id,request_id,who,text) values(?,?,?,0,'tool-item',?)", args!(ts - (3 - i) * m, aid, tid, json!({"tool":"mac_shell","status":"failed","output":"cargo test failed"}).to_string())); }
        };
        mk("Single slow task");
        assert_eq!(queue_autopsy_decisions(&hive).0, 0);
        mk("Second slow task");
        assert_eq!((queue_autopsy_decisions(&hive).0, queue_autopsy_decisions(&hive).0), (1, 0));
        let decs = manager::open_decisions(&hive, "");
        assert!(decs.len() == 1 && s(&decs[0]["title"]).starts_with("Recurring overruns") && s(&decs[0]["data"]["dedup_key"]).starts_with("overrun_pattern:"));
    }

    #[test]
    fn resolve_timing_prefers_elapsed_duration_over_frozen_subsecond_ca_on_done_tasks() {
        let ts = now();
        let dur = TaskDuration { started_at: ts - 180_000, ended_at: ts, wall_ms: 180_000, human_wait_ms: 0, active_ms: 180_000, in_human_wait: false };
        // Frozen 990ms active_ms from prior demotion -> done recovers 180_000ms.
        let r_subsec = json!({"status": "done", "active_ms": 990, "human_wait_ms": 0, "phase_changed_at": ts});
        assert_eq!(resolve_timing(&r_subsec, dur, ts), (180_000, 0, false));
        // Frozen 0ms active_ms -> done recovers 180_000ms.
        let r_zero = json!({"status": "done", "active_ms": 0, "human_wait_ms": 0, "phase_changed_at": ts});
        assert_eq!(resolve_timing(&r_zero, dur, ts), (180_000, 0, false));
        // Non-done demoted open task keeps frozen active_ms unchanged.
        let r_open = json!({"status": "open", "active_ms": 990, "human_wait_ms": 0, "phase_changed_at": ts});
        assert_eq!(resolve_timing(&r_open, dur, ts), (990, 0, false));
        // Done task with genuine >=30s active_ms and explicit human wait keeps stored active_ms.
        let r_real = json!({"status": "done", "active_ms": 60_000, "human_wait_ms": 120_000, "phase_changed_at": ts});
        assert_eq!(resolve_timing(&r_real, dur, ts), (60_000, 120_000, false));
    }
}
