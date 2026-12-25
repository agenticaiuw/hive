//! Task timing estimate calibration, execution timeline, and dependency graph analytics.
use crate::{db::now, hive::Hive};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

const DAY_MS: i64 = 86_400_000;
const COLS: &str = "id,coalesce(project,'') as project,coalesce(title,'') as title,coalesce(status,'open') as status,coalesce(assignee,'agent') as assignee,coalesce(mode,'worker') as mode,coalesce(estimated_mins,0) as estimated_mins,coalesce(started_at,0) as started_at,coalesce(completed_at,0) as completed_at,coalesce(at,0) as at,coalesce(updated,0) as updated,coalesce(depends_on,0) as depends_on,coalesce(depends_on_json,'') as depends_on_json,coalesce(follows_up_id,0) as follows_up_id";

fn rnd(v: f64, k: f64) -> f64 { (v * k).round() / k }
fn role_of(raw: &str) -> &'static str { if raw.trim().eq_ignore_ascii_case("owner") { "owner" } else { "agent" } }
fn dur(m: f64) -> String { if m >= 60.0 { format!("{:.1}h", m / 60.0) } else if (m - m.round()).abs() < 0.05 { format!("{}m", m.round() as i64) } else { format!("{m:.1}m") } }
fn rel(ts: i64, now_ms: i64) -> String { let dm = (now_ms - ts).max(0) / 60_000; if dm < 2 { "now".into() } else if dm < 60 { format!("{dm}m ago") } else if dm < 1440 { format!("{}h ago", dm / 60) } else { format!("{}d ago", dm / 1440) } }
fn median(vals: &[f64]) -> f64 { if vals.is_empty() { return 1.0; } let mut v = vals.to_vec(); v.sort_by(|a, b| a.total_cmp(b)); let m = v.len() / 2; if v.len().is_multiple_of(2) { (v[m - 1] + v[m]) / 2.0 } else { v[m] } }
fn esc(raw: &str) -> String { raw.chars().fold(String::with_capacity(raw.len()), |mut o, c| { match c { '&' => o.push_str("&amp;"), '<' => o.push_str("&lt;"), '>' => o.push_str("&gt;"), '"' => o.push_str("&quot;"), '\'' => o.push_str("&#39;"), '\u{00B7}' => o.push('-'), _ => o.push(c) } o }) }
fn timing(r: &Value, ts: i64) -> (i64, i64, f64) { let (st, s0, d0) = (s(&r["status"]), r["started_at"].as_i64().unwrap_or(0), r["completed_at"].as_i64().unwrap_or(0)); if s0 <= 0 { return (0, 0, 0.0); } let end = if d0 > s0 { d0 } else if st == "done" { r["updated"].as_i64().unwrap_or(ts).max(s0) } else { ts.max(s0) }; (s0, end, rnd((end - s0).max(0) as f64 / 60_000.0, 100.0)) }
fn recent_ratios(hive: &Hive, project: &str) -> Vec<f64> {
    let (proj, mut all_r, mut proj_r) = (project.trim(), Vec::new(), Vec::new());
    for r in hive.db.all("select coalesce(project,'') as p,coalesce(estimated_mins,0) as e,coalesce(started_at,0) as s,coalesce(completed_at,0) as c from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(estimated_mins,0)>0 and coalesce(started_at,0)>0 and coalesce(completed_at,0)>coalesce(started_at,0) and coalesce(completed_at,0)>=? order by completed_at desc limit 1000", args!(now().saturating_sub(30 * DAY_MS))) {
        let (e, a) = (r["e"].as_i64().unwrap_or(0) as f64, (r["c"].as_i64().unwrap_or(0) - r["s"].as_i64().unwrap_or(0)) as f64 / 60_000.0);
        if e > 0.0 && a > 0.0 { all_r.push(a / e); if !proj.is_empty() && s(&r["p"]).trim().eq_ignore_ascii_case(proj) { proj_r.push(a / e); } }
    }
    if proj_r.len() >= 3 { proj_r } else { all_r }
}
fn hint_for(n: usize, med: f64) -> String { if n < 3 { String::new() } else if med >= 1.15 { format!("Recent tasks averaged {med:.2}x estimated duration — scale estimates up accordingly.") } else if med <= 0.85 { format!("Recent tasks averaged {med:.2}x estimated duration — tighten estimates accordingly.") } else { format!("Recent tasks averaged {med:.2}x estimated duration — current estimation pace is well calibrated.") } }

/// Returns the project's recent 30-day median completed task duration (clamped 3..=120 mins),
/// falling back to the global 30-day median, or 10 mins when no completed history exists.
pub fn default_estimate_mins(hive: &Hive, project: &str) -> i64 {
    let (proj, mut all_d, mut proj_d) = (project.trim(), Vec::new(), Vec::new());
    for r in hive.db.all("select coalesce(project,'') as p,coalesce(started_at,0) as s,coalesce(completed_at,0) as c from tasks where status='done' and coalesce(quote,'')!='Imported session' and coalesce(started_at,0)>0 and coalesce(completed_at,0)>coalesce(started_at,0) and coalesce(completed_at,0)>=? order by completed_at desc limit 1000", args!(now().saturating_sub(30 * DAY_MS))) {
        let mins = (r["c"].as_i64().unwrap_or(0) - r["s"].as_i64().unwrap_or(0)) as f64 / 60_000.0;
        if mins > 0.0 {
            all_d.push(mins);
            if !proj.is_empty() && s(&r["p"]).trim().eq_ignore_ascii_case(proj) { proj_d.push(mins); }
        }
    }
    let pick = if !proj_d.is_empty() { &proj_d } else { &all_d };
    if pick.is_empty() { 10 } else { (median(pick).round() as i64).clamp(3, 120) }
}
/// Applies project (or global fallback) median ratio when >= 3 samples exist, clamped to [0.5x, 3.0x] and >= 1 min.
pub fn calibrate_estimate_mins(hive: &Hive, project: &str, raw_est_mins: i64) -> i64 { if raw_est_mins <= 0 { return 0; } let r = recent_ratios(hive, project); if r.len() < 3 { raw_est_mins } else { ((raw_est_mins as f64) * median(&r).clamp(0.5, 3.0)).round().max(1.0) as i64 } }
/// Returns a calibration guidance hint when >= 3 completed estimated samples exist for this project or globally.
pub fn calibration_hint(hive: &Hive, project: &str) -> Option<String> { let r = recent_ratios(hive, project); let h = hint_for(r.len(), rnd(median(&r).clamp(0.25, 4.0), 100.0)); (!h.is_empty()).then_some(h) }

/// Builds estimate calibration, execution timeline, and task dependency DAG analytics.
pub fn build_analytics(hive: &Hive, days: i64, project_filter: &str) -> Value {
    let (ts, window_days, pf) = (now(), if days <= 0 { 30 } else { days.clamp(1, 365) }, project_filter.trim());
    let (cutoff, base) = (ts.saturating_sub(window_days.saturating_mul(DAY_MS)), format!("select {COLS} from tasks where coalesce(status,'')!='dropped' and coalesce(quote,'')!='Imported session'"));
    let rows = hive.db.all(&format!("{base} and (status!='done' or coalesce(completed_at,0)>=? or coalesce(updated,0)>=? or coalesce(started_at,0)>=?) and (?='' or lower(trim(coalesce(project,'')))=lower(?)) order by id asc limit 1000"), args!(cutoff, cutoff, cutoff, pf, pf));
    let (mut ratios, mut abs_err, mut w25) = (Vec::new(), 0.0f64, 0usize);
    let mut groups: BTreeMap<String, (String, Vec<f64>, f64, f64)> = BTreeMap::new();
    let (mut tl_rows, mut by_id, mut keep) = (Vec::new(), HashMap::new(), BTreeSet::new());
    for r in rows {
        let (tid, st, proj, est, s0, c0) = (r["id"].as_i64().unwrap_or(0), s(&r["status"]), s(&r["project"]).trim().to_string(), r["estimated_mins"].as_i64().unwrap_or(0), r["started_at"].as_i64().unwrap_or(0), r["completed_at"].as_i64().unwrap_or(0));
        if tid <= 0 { continue; }
        if st == "done" && est > 0 && s0 > 0 && c0 > s0 && c0 >= cutoff {
            let (ef, af) = (est as f64, (c0 - s0) as f64 / 60_000.0);
            ratios.push(af / ef); abs_err += (af - ef).abs(); if (af - ef).abs() <= ef * 0.25 + 1e-9 { w25 += 1; }
            let g = groups.entry(proj.to_ascii_lowercase()).or_insert_with(|| (proj.clone(), Vec::new(), 0.0, 0.0));
            g.1.push(af / ef); g.2 += ef; g.3 += af;
        }
        if s0 > 0 && (c0 >= cutoff || (c0 == 0 && (s0 >= cutoff || st != "done"))) {
            let (_, end, act) = timing(&r, ts);
            tl_rows.push((s0, tid, json!({"id": tid, "title": s(&r["title"]), "project": proj, "assignee": role_of(&s(&r["assignee"])), "status": st, "started_at": s0, "completed_at": end, "estimated_mins": est, "actual_mins": act, "ratio": if est > 0 { json!(rnd(act / est as f64, 100.0)) } else { Value::Null }})));
        }
        if st != "done" || c0 >= cutoff || r["updated"].as_i64().unwrap_or(0) >= cutoff { if st != "done" && role_of(&s(&r["assignee"])) == "owner" { keep.insert(tid); } by_id.insert(tid, r); }
    }
    let (n, med) = (ratios.len(), if !ratios.is_empty() { rnd(median(&ratios).clamp(0.25, 4.0), 100.0) } else { 1.0 });
    let mut by_project: Vec<Value> = groups.into_values().map(|(label, pr, es, ac)| { let c = pr.len(); json!({"project": label, "samples": c, "median_ratio": rnd(median(&pr).clamp(0.25, 4.0), 100.0), "avg_est_mins": rnd(es / c as f64, 10.0), "avg_actual_mins": rnd(ac / c as f64, 10.0)}) }).collect();
    by_project.sort_by(|a, b| b["samples"].as_u64().cmp(&a["samples"].as_u64()).then_with(|| s(&a["project"]).to_ascii_lowercase().cmp(&s(&b["project"]).to_ascii_lowercase())));
    tl_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let timeline: Vec<Value> = tl_rows.into_iter().take(80).map(|x| x.2).collect();
    let mut ids: Vec<i64> = by_id.keys().copied().collect(); ids.sort_unstable();
    let (mut seen, mut edges, mut missing) = (HashSet::new(), Vec::new(), Vec::new());
    for tid in ids {
        let Some(row) = by_id.get(&tid) else { continue };
        for dep in hive.task_deps(row) { if dep > 0 && dep != tid && seen.insert((dep, tid)) { if !by_id.contains_key(&dep) { missing.push(dep); } edges.push((dep, tid, "depends_on")); } }
        let fu = row["follows_up_id"].as_i64().unwrap_or(0);
        if fu > 0 && fu != tid && seen.insert((fu, tid)) { if !by_id.contains_key(&fu) { missing.push(fu); } edges.push((fu, tid, "follows_up")); }
    }
    for mid in missing { if let Entry::Vacant(e) = by_id.entry(mid) { if let Some(r) = hive.db.get(&format!("{base} and id=?"), args!(mid)) { e.insert(r); } } }
    edges.retain(|&(u, v, _)| by_id.contains_key(&u) && by_id.contains_key(&v)); edges.sort_unstable_by_key(|&(u, v, _)| (u, v));
    for &(u, v, _) in &edges { keep.insert(u); keep.insert(v); }
    let nodes: Vec<Value> = keep.into_iter().filter_map(|id| by_id.get(&id).map(|r| json!({"id": id, "title": s(&r["title"]), "project": s(&r["project"]), "status": s(&r["status"]), "assignee": role_of(&s(&r["assignee"])), "estimated_mins": r["estimated_mins"].as_i64().unwrap_or(0), "actual_mins": timing(r, ts).2}))).collect();
    json!({"window_days": window_days, "project_filter": pf, "generated_at": ts, "calibration": {"sample_count": n, "median_ratio": med, "mean_abs_error_mins": if n > 0 { rnd(abs_err / n as f64, 10.0) } else { 0.0 }, "within_25pct_rate": if n > 0 { rnd(w25 as f64 / n as f64, 1000.0) } else { 0.0 }, "by_project": by_project, "calibration_prompt_hint": hint_for(n, med)}, "timeline": timeline, "graph": {"nodes": nodes, "edges": edges.into_iter().map(|(from, to, kind)| json!({"from": from, "to": to, "kind": kind})).collect::<Vec<_>>()}})
}

fn push_bar(o: &mut String, tid: i64, title: &str, extra: &str, (est, act, mv, rat): (f64, f64, f64, f64)) {
    let (ew, aw, ac, did) = ((est / mv * 100.0).clamp(2.0, 100.0), (act / mv * 100.0).clamp(2.0, 100.0), if rat > 1.25 { "bo" } else if rat <= 1.05 { "bg" } else { "ba" }, if tid > 0 { format!(r#" data-id="{tid}""#) } else { String::new() });
    let _ = write!(o, r#"<div class="row"{did}><div class="rm"><b>{}</b>{extra}<i class="p a">{rat:.2}x</i></div><div class="bl"><span>Est</span><u><em class="be" style="width:{ew:.1}%"></em></u><b>{}</b></div><div class="bl"><span>Act</span><u><em class="{ac}" style="width:{aw:.1}%"></em></u><b>{}</b></div></div>"#, esc(title), dur(est), dur(act));
}
fn render_cal(cal: &Value, tl: &[Value], days: i64) -> String {
    let (n, med, mae, w25, hint) = (cal["sample_count"].as_u64().unwrap_or(0), cal["median_ratio"].as_f64().unwrap_or(1.0), cal["mean_abs_error_mins"].as_f64().unwrap_or(0.0), cal["within_25pct_rate"].as_f64().unwrap_or(0.0), s(&cal["calibration_prompt_hint"]));
    let (mt, wt, et, mc) = if n > 0 { (format!("{med:.2}x"), format!("{}%", (w25 * 100.0).round() as i64), format!("{mae:.1}m"), if med > 0.85 && med < 1.15 { "g" } else if med > 1.25 { "ov" } else { "ac" }) } else { ("--".into(), "--".into(), "--".into(), "") };
    let mut o = format!(r#"<div class="kpis"><div class="kpi"><span>Samples</span><strong>{n}</strong><small>Last {days}d</small></div><div class="kpi"><span>Median Ratio</span><strong class="{mc}">{mt}</strong><small>Actual / est</small></div><div class="kpi"><span>Within 25%</span><strong class="g">{wt}</strong><small>Accuracy</small></div><div class="kpi"><span>Mean Abs Error</span><strong>{et}</strong><small>Avg delta</small></div></div>"#);
    if !hint.trim().is_empty() { let _ = write!(o, r#"<div class="hint">{}</div>"#, esc(hint.trim())); }
    let projs = cal["by_project"].as_array().cloned().unwrap_or_default();
    if projs.is_empty() { o.push_str(r#"<div class="emp">Complete estimated tasks with timestamps to populate calibration bars.</div>"#); return o; }
    let rec: Vec<&Value> = tl.iter().filter(|t| s(&t["status"]) == "done" && t["estimated_mins"].as_i64().unwrap_or(0) > 0).take(6).collect();
    let mv = rec.iter().fold(projs.iter().fold(1.0f64, |m, p| m.max(p["avg_est_mins"].as_f64().unwrap_or(0.0)).max(p["avg_actual_mins"].as_f64().unwrap_or(0.0))), |m, t| m.max(t["estimated_mins"].as_i64().unwrap_or(0) as f64).max(t["actual_mins"].as_f64().unwrap_or(0.0)));
    o.push_str(r#"<div class="card"><div class="hd"><h3>Estimated vs Actual</h3><div class="leg"><span><i class="sw be"></i>Est</span><span><i class="sw ba"></i>Actual</span></div></div>"#);
    for p in &projs { let (l, c) = ({ let r = s(&p["project"]); if r.is_empty() { "General".into() } else { r } }, p["samples"].as_u64().unwrap_or(0)); push_bar(&mut o, 0, &short(&l, 28), &format!(r#"<i class="p">{c} task{}</i>"#, if c == 1 { "" } else { "s" }), (p["avg_est_mins"].as_f64().unwrap_or(0.0), p["avg_actual_mins"].as_f64().unwrap_or(0.0), mv, p["median_ratio"].as_f64().unwrap_or(1.0))); }
    for t in rec { let p = s(&t["project"]); let b = if p.is_empty() { String::new() } else { format!(r#"<i class="p">{}</i>"#, esc(&short(&p, 16))) }; push_bar(&mut o, t["id"].as_i64().unwrap_or(0), &short(s(&t["title"]).trim(), 34), &b, (t["estimated_mins"].as_i64().unwrap_or(0) as f64, t["actual_mins"].as_f64().unwrap_or(0.0), mv, t["ratio"].as_f64().unwrap_or(1.0))); }
    o.push_str("</div>"); o
}
fn render_tl(tl: &[Value], now_ms: i64) -> String {
    if tl.is_empty() { return r#"<div class="emp">No started or completed task runs recorded in this window.</div>"#.into(); }
    let s_min = tl.iter().filter_map(|t| t["started_at"].as_i64()).min().unwrap_or(now_ms);
    let e_max = tl.iter().filter_map(|t| t["completed_at"].as_i64()).max().unwrap_or(now_ms).max(s_min + 60_000);
    let (span, gap) = ((e_max - s_min).max(60_000) as f64, ((e_max - s_min).max(60_000) as f64 * 0.005) as i64);
    let mut o = format!(r#"<div class="card"><div class="hd"><h3>Execution Swimlanes</h3><div class="leg"><span><i class="sw ba"></i>Agent</span><span><i class="sw bg"></i>Owner</span></div></div><div class="ax"><span>{}</span><span>{}</span><span>{}</span></div>"#, esc(&rel(s_min, now_ms)), esc(&rel(s_min + (e_max - s_min) / 2, now_ms)), esc(&rel(e_max, now_ms)));
    for (lbl, role) in [("Agent Runs", "agent"), ("Owner Blocks", "owner")] {
        let mut items: Vec<&Value> = tl.iter().filter(|t| role_of(&s(&t["assignee"])) == role).collect();
        items.sort_by_key(|t| (t["started_at"].as_i64().unwrap_or(0), t["id"].as_i64().unwrap_or(0)));
        let mut tracks: Vec<(i64, Vec<&Value>)> = Vec::new();
        for it in &items { let (st, en) = (it["started_at"].as_i64().unwrap_or(s_min), it["completed_at"].as_i64().unwrap_or(e_max)); if let Some(tr) = tracks.iter_mut().find(|(e, _)| *e + gap <= st) { tr.0 = en; tr.1.push(*it); } else if tracks.len() < 10 { tracks.push((en, vec![*it])); } else if let Some(tr) = tracks.iter_mut().min_by_key(|(e, _)| *e) { tr.0 = tr.0.max(en); tr.1.push(*it); } }
        let _ = write!(o, r#"<div class="lane"><div class="lh"><span>{lbl}</span><i class="p">{}</i></div>"#, items.len());
        if tracks.is_empty() { o.push_str(r#"<div class="emp">No runs in window</div>"#); }
        for (_, tr) in tracks {
            o.push_str(r#"<div class="lt">"#);
            for it in tr {
                let (id, title, proj, st, est, act, sa, ca) = (it["id"].as_i64().unwrap_or(0), s(&it["title"]), s(&it["project"]), s(&it["status"]), it["estimated_mins"].as_i64().unwrap_or(0), it["actual_mins"].as_f64().unwrap_or(0.0), it["started_at"].as_i64().unwrap_or(s_min), it["completed_at"].as_i64().unwrap_or(e_max));
                let left = ((sa - s_min).max(0) as f64 / span * 100.0).clamp(0.0, 98.5); let width = ((ca - sa).max(0) as f64 / span * 100.0).clamp(1.5, 100.0).min(100.0 - left);
                let es = if est > 0 { format!("est {est}m ({:.2}x)", it["ratio"].as_f64().unwrap_or(act / est as f64)) } else { "unestimated".into() };
                let tip = esc(&format!("{} | {} | {role} ({st}) | actual {} | {es}", title.trim(), if proj.is_empty() { "General" } else { proj.as_str() }, dur(act)));
                let _ = write!(o, r#"<div class="blk {role}{}" data-id="{id}" style="left:{left:.2}%;width:{width:.2}%" data-tip="{tip}" title="{tip}">{}</div>"#, if st != "done" { " live" } else { "" }, if width >= 7.0 { esc(&short(title.trim(), 22)) } else { String::new() });
            }
            o.push_str("</div>");
        }
        o.push_str("</div>");
    }
    o.push_str("</div>"); o
}
fn render_dag(graph: &Value) -> String {
    let (nodes, edges) = (graph["nodes"].as_array().cloned().unwrap_or_default(), graph["edges"].as_array().cloned().unwrap_or_default());
    if nodes.is_empty() { return r#"<div class="emp">No active dependency chains or open owner tasks in this window.</div>"#.into(); }
    let (n, idx): (usize, HashMap<i64, usize>) = (nodes.len(), nodes.iter().enumerate().map(|(i, nd)| (nd["id"].as_i64().unwrap_or(0), i)).collect());
    let (mut oa, mut ia, mut deg, mut ve) = (vec![Vec::new(); n], vec![Vec::new(); n], vec![0usize; n], Vec::new());
    for e in &edges { let (Some(&u), Some(&v)) = (idx.get(&e["from"].as_i64().unwrap_or(0)), idx.get(&e["to"].as_i64().unwrap_or(0))) else { continue }; if u != v { oa[u].push(v); ia[v].push(u); deg[v] += 1; ve.push((u, v, if s(&e["kind"]) == "follows_up" { "follows_up" } else { "depends_on" })); } }
    let (mut depth, mut vis, mut q) = (vec![0usize; n], vec![false; n], (0..n).filter(|&i| deg[i] == 0).collect::<VecDeque<_>>());
    while let Some(u) = q.pop_front() { vis[u] = true; for &v in &oa[u] { depth[v] = depth[v].max(depth[u] + 1); deg[v] = deg[v].saturating_sub(1); if deg[v] == 0 { q.push_back(v); } } }
    let md = depth.iter().copied().max().unwrap_or(0); for (d, &v) in depth.iter_mut().zip(&vis) { if !v { *d = md + 1; } }
    let (nl, mut rpos) = (depth.iter().copied().max().unwrap_or(0) + 1, vec![0usize; n]);
    let mut layers = vec![Vec::new(); nl]; for (i, &d) in depth.iter().enumerate() { layers[d].push(i); }
    layers[0].sort_by_key(|&i| (role_of(&s(&nodes[i]["assignee"])) != "owner", nodes[i]["id"].as_i64().unwrap_or(0))); for (r, &i) in layers[0].iter().enumerate() { rpos[i] = r; }
    for (col, layer) in layers.iter_mut().enumerate().skip(1) {
        let mut sc: Vec<(f64, i64, usize)> = layer.iter().map(|&v| { let ps: Vec<usize> = ia[v].iter().copied().filter(|&p| depth[p] < col).map(|p| rpos[p]).collect(); (if ps.is_empty() { f64::MAX } else { ps.iter().sum::<usize>() as f64 / ps.len() as f64 }, nodes[v]["id"].as_i64().unwrap_or(0), v) }).collect();
        sc.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1))); *layer = sc.into_iter().map(|(_, _, i)| i).collect(); for (r, &i) in layer.iter().enumerate() { rpos[i] = r; }
    }
    const NW: usize = 186; const NH: usize = 68; const CG: usize = 56; const RG: usize = 20; const P: usize = 22;
    let th = (layers.iter().map(Vec::len).max().unwrap_or(1).max(1) * (NH + RG)).saturating_sub(RG);
    let (sw, sh, mut pos) = ((P * 2 + nl * NW + nl.saturating_sub(1) * CG).max(480), (P * 2 + th).max(140), vec![(0, 0); n]);
    for (col, lay) in layers.iter().enumerate() { let y0 = P + th.saturating_sub((lay.len() * (NH + RG)).saturating_sub(RG)) / 2; for (row, &i) in lay.iter().enumerate() { pos[i] = (P + col * (NW + CG), y0 + row * (NH + RG)); } }
    let mut svg = format!(r##"<div class="card"><div class="hd"><h3>Task Dependency Graph</h3><div class="leg"><span><i class="sw ba"></i>Agent</span><span><i class="sw bg"></i>Owner</span><span><i class="ln"></i>depends_on</span><span><i class="ln fu"></i>follows_up</span></div></div><div class="dw"><svg class="dag" width="{sw}" height="{sh}" viewBox="0 0 {sw} {sh}" role="img" aria-label="Task dependency DAG"><defs><marker id="ad" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0,1 L9,5 L0,9 z" fill="#5b9bf8"/></marker><marker id="af" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0,1 L9,5 L0,9 z" fill="#818cf8"/></marker></defs><g>"##);
    for &(u, v, k) in &ve {
        let ((x1, y1), (x2, y2)) = (pos[u], pos[v]); let (sx, sy, tx, ty) = (x1 + NW, y1 + NH / 2, x2, y2 + NH / 2);
        let d = if tx >= sx { let dx = (tx.abs_diff(sx) / 2).max(28); format!("M{sx},{sy} C{},{sy} {},{ty} {tx},{ty}", sx + dx, tx.saturating_sub(dx)) } else { let my = sy.max(ty) + NH / 2 + 16; format!("M{sx},{sy} C{},{my} {},{my} {tx},{ty}", sx + 28, tx.saturating_sub(28)) };
        let (cls, mk) = if k == "follows_up" { ("dag-edge fu", "af") } else { ("dag-edge dep", "ad") };
        let _ = write!(svg, r#"<path class="{cls}" data-kind="{k}" d="{d}" marker-end="url(#{mk})"><title>{} -&gt; {} ({k})</title></path>"#, esc(&short(s(&nodes[u]["title"]).trim(), 24)), esc(&short(s(&nodes[v]["title"]).trim(), 24)));
    }
    svg.push_str("</g><g>");
    for (i, nd) in nodes.iter().enumerate() {
        let ((x, y), own, tid, title, proj, st, est, act) = (pos[i], role_of(&s(&nd["assignee"])) == "owner", nd["id"].as_i64().unwrap_or(0), s(&nd["title"]), s(&nd["project"]), s(&nd["status"]), nd["estimated_mins"].as_i64().unwrap_or(0), nd["actual_mins"].as_f64().unwrap_or(0.0));
        let (rc, rl, sc, stc) = (if own { "own" } else { "agt" }, if own { "OWNER" } else { "AGENT" }, if own { "#34d399" } else { "#5b9bf8" }, match st.as_str() { "done" => "#34d399", "working" => "#5b9bf8", "needs" => "#f87171", _ => "#9aa4b5" });
        let mp: Vec<String> = [(!proj.is_empty()).then(|| short(&proj, 10)), (est > 0).then(|| format!("est {est}m")), (act > 0.0).then(|| format!("act {}", dur(act)))].into_iter().flatten().collect();
        let meta = if mp.is_empty() { "no timing yet".into() } else { mp.join(" / ") }; let tip = esc(&format!("{} | {} | {rl} ({st}) | {meta}", title.trim(), if proj.is_empty() { "General" } else { proj.as_str() }));
        let _ = write!(svg, r#"<g class="dag-node {rc}" data-id="{tid}" data-tip="{tip}"><title>{tip}</title><rect class="box" x="{x}" y="{y}" width="{NW}" height="{NH}" rx="10"/><rect x="{x}" y="{}" width="3.5" height="{}" rx="2" fill="{sc}"/><text x="{}" y="{}" class="tm">{rl}</text><text x="{}" y="{}" text-anchor="end" font-size="10" fill="{stc}">{}</text><text x="{}" y="{}" class="tt">{}</text><text x="{}" y="{}" class="tm">{}</text></g>"#, y + 7, NH - 14, x + 13, y + 19, x + NW - 12, y + 19, esc(&short(&st, 10)), x + 13, y + 39, esc(&short(title.trim(), 22)), x + 13, y + 56, esc(&short(&meta, 28)));
    }
    svg.push_str("</g></svg></div></div>"); svg
}

const STYLE: &str = r#"*{box-sizing:border-box}:root{color-scheme:dark;--bg:#0d0f13;--s:#15171c;--s2:#1b1f27;--ln:#262c38;--fg:#e6eaf2;--m:#9aa4b5;--a:#5b9bf8;--o:#34d399;--e:#818cf8;--ov:#f87171}html,body{margin:0;padding:0;background:var(--bg);color:var(--fg);font:13.5px/1.5 'Inter',-apple-system,sans-serif}.w{max-width:1080px;margin:0 auto;padding:18px 14px}.top,.hd{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;margin-bottom:12px}.top h1{margin:0;font-size:18px}.hd h3{margin:0;font-size:14px}.m{color:var(--m);font-size:12px}.tabs{display:inline-flex;gap:4px;background:var(--s);border:1px solid var(--ln);border-radius:10px;padding:4px}.tab{border:0;background:none;color:var(--m);font-family:inherit;font-size:12.5px;font-weight:500;padding:8px 12px;border-radius:7px;cursor:pointer}.tab:hover{color:var(--fg);background:var(--s2)}.tab.active,.tab.active:hover{background:var(--a);color:#0b1220;font-weight:600}.tab b{margin-left:4px;opacity:.85;font-variant-numeric:tabular-nums}.panel{display:none}.panel.active{display:block}.kpis{display:grid;grid-template-columns:repeat(auto-fit,minmax(145px,1fr));gap:10px;margin-bottom:12px}.kpi,.card{background:var(--s);border:1px solid var(--ln);border-radius:12px;padding:14px;margin-bottom:12px}.kpi{margin:0}.kpi span,.kpi small{display:block;font-size:11.5px;color:var(--m)}.kpi strong{display:block;font-size:22px;margin:2px 0;font-variant-numeric:tabular-nums}.g{color:var(--o)}.ac{color:var(--a)}.ov{color:var(--ov)}.hint{background:#121b2b;border:1px solid #263c5e;border-left:3px solid var(--a);border-radius:10px;padding:10px 14px;margin-bottom:12px}.leg{display:flex;gap:12px;flex-wrap:wrap;font-size:11.5px;color:var(--m)}.leg span{display:inline-flex;align-items:center;gap:5px}.sw{width:10px;height:10px;border-radius:3px}.ln{width:16px;border-top:2px solid var(--a)}.ln.fu{border-top-color:var(--e);border-top-style:dashed}.row{padding:8px 0;border-top:1px solid var(--ln)}.row:first-of-type{border:0}.rm{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:4px}.p{font-style:normal;font-size:11px;line-height:1.4;color:var(--m);background:var(--s2);border:1px solid var(--ln);border-radius:999px;padding:1px 8px}.p.a{color:#93c5fd;border-color:#263c5e;background:#121b2b}.bl{display:grid;grid-template-columns:28px 1fr 48px;align-items:center;gap:8px;font-size:11.5px;color:var(--m);margin-top:4px}.bl b{text-align:right;color:var(--fg);font-weight:500;font-variant-numeric:tabular-nums}.bl u{display:block;height:8px;border-radius:999px;background:var(--s2);overflow:hidden}.bl em{display:block;height:100%;border-radius:999px}.be{background:var(--e)}.ba{background:var(--a)}.bg{background:var(--o)}.bo{background:var(--ov)}.ax{display:flex;justify-content:space-between;font-size:11px;color:var(--m);padding-bottom:8px;border-bottom:1px solid var(--ln);margin-bottom:10px}.lane{margin-bottom:12px}.lh{display:flex;align-items:center;gap:8px;font-size:12.5px;font-weight:600;margin-bottom:6px}.lt{position:relative;height:30px;background:var(--s2);border:1px solid var(--ln);border-radius:8px;overflow:hidden;margin-bottom:6px}.emp{font-size:12.5px;color:var(--m);padding:14px;background:var(--s);border:1px dashed var(--ln);border-radius:10px;text-align:center}.blk{position:absolute;top:4px;bottom:4px;min-width:8px;border-radius:6px;padding:0 7px;font-size:11px;line-height:20px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;cursor:pointer}.blk.agent{background:#23467a;border:1px solid var(--a)}.blk.owner{background:#143d34;border:1px solid var(--o)}.blk.live{box-shadow:0 0 0 1px #93c5fd inset}.dw{overflow-x:auto;background:var(--bg);border:1px solid var(--ln);border-radius:10px;padding:6px}.dag{display:block;max-width:100%;height:auto;font-family:'Inter',sans-serif}.dag-edge{fill:none;stroke-width:1.8}.dag-edge.dep{stroke:var(--a)}.dag-edge.fu{stroke:var(--e);stroke-dasharray:5 4}.dag-node{cursor:pointer}.dag-node .box{stroke-width:1.2}.dag-node.agt .box{fill:var(--s);stroke:#2b3d5c}.dag-node.own .box{fill:#102422;stroke:#27534a}.dag-node .tt{font-size:12px;font-weight:600;fill:var(--fg)}.dag-node .tm{font-size:10px;fill:var(--m)}#tip{position:fixed;z-index:99;pointer-events:none;display:none;max-width:320px;background:var(--bg);color:var(--fg);border:1px solid #354054;border-radius:8px;padding:7px 10px;font-size:12px}@media(max-width:640px){.tabs{width:100%}.tab{flex:1}}"#;
const SCRIPT: &str = r#"(()=>{const T=[...document.querySelectorAll('.tab')],P=[...document.querySelectorAll('.panel')],E=document.getElementById('tip');T.forEach(b=>b.onclick=()=>{T.forEach(t=>{const on=t===b;t.classList.toggle('active',on);t.setAttribute('aria-selected',on?'true':'false');});P.forEach(p=>p.classList.toggle('active',p.dataset.panel===b.dataset.tab));});document.onmouseover=e=>{const x=e.target.closest('[data-tip]');if(x&&E){E.textContent=x.getAttribute('data-tip');E.style.display='block';}};document.onmousemove=e=>{if(E&&E.style.display==='block'){E.style.left=Math.min(innerWidth-336,e.clientX+14)+'px';E.style.top=Math.min(innerHeight-72,e.clientY+14)+'px';}};document.onmouseout=e=>{const x=e.target.closest('[data-tip]');if(E&&x&&(!e.relatedTarget||!x.contains(e.relatedTarget)))E.style.display='none';};})();"#;

/// Renders a self-contained dark-mode Obsidian-Blue HTML analytics dashboard.
pub fn render_analytics_html(analytics: &Value) -> String {
    let (days, pf, now_ms) = (analytics["window_days"].as_i64().unwrap_or(30), s(&analytics["project_filter"]), analytics["generated_at"].as_i64().filter(|&x| x > 0).unwrap_or_else(now));
    let (cal, tl, graph) = (&analytics["calibration"], analytics["timeline"].as_array().cloned().unwrap_or_default(), &analytics["graph"]);
    let (samples, nodes, sub) = (cal["sample_count"].as_u64().unwrap_or(0), graph["nodes"].as_array().map_or(0, Vec::len), if pf.is_empty() { format!("Last {days} days / All projects") } else { format!("Last {days} days / Project {pf}") });
    format!(r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Task Timing Analytics</title><style>{STYLE}</style></head><body><main class="w"><header class="top"><div><h1>Task Timing Analytics</h1><div class="m">{}</div></div><nav class="tabs" role="tablist"><button type="button" class="tab active" role="tab" aria-selected="true" data-tab="calibration">Calibration <b>{samples}</b></button><button type="button" class="tab" role="tab" aria-selected="false" data-tab="timeline">Timeline <b>{}</b></button><button type="button" class="tab" role="tab" aria-selected="false" data-tab="dependencies">Dependencies <b>{nodes}</b></button></nav></header><section class="panel active" data-panel="calibration">{}</section><section class="panel" data-panel="timeline">{}</section><section class="panel" data-panel="dependencies">{}</section></main><div id="tip" role="tooltip"></div><script>{SCRIPT}</script></body></html>"#, esc(&sub), tl.len(), render_cal(cal, &tl, days), render_tl(&tl, now_ms), render_dag(graph))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api, db::Db, hive::Engine, http::Req};
    fn test_hive() -> std::sync::Arc<Hive> { Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), "http://127.0.0.1:8790".into()) }
    fn add(h: &Hive, (p, t, st, who): (&str, &str, &str, &str), (est, s0, d0): (i64, i64, i64), (dep, dj, fu): (i64, &str, i64)) -> i64 { h.db.run("insert into tasks(project,title,status,assignee,estimated_mins,started_at,completed_at,at,updated,depends_on,depends_on_json,follows_up_id) values(?,?,?,?,?,?,?,?,?,?,?,?)", args!(p, t, st, who, est, s0, d0, s0, d0.max(s0).max(now()), dep, dj, fu)) }
    fn has_yellow(html: &str) -> bool { let b = html.as_bytes(); (0..b.len()).any(|i| b[i] == b'#' && i + 7 <= b.len() && b[i + 1..i + 7].iter().all(u8::is_ascii_hexdigit) && std::str::from_utf8(&b[i + 1..i + 7]).ok().is_some_and(|h| { let (r, g, bl) = (u8::from_str_radix(&h[0..2], 16).unwrap_or(0), u8::from_str_radix(&h[2..4], 16).unwrap_or(0), u8::from_str_radix(&h[4..6], 16).unwrap_or(0)); r >= 170 && g >= 130 && bl <= 110 && (r as i32 - g as i32).abs() <= 90 })) }
    #[test]
    fn calibration_timeline_graph_and_html() {
        let (hive, t0, m) = (test_hive(), now() - 3 * DAY_MS, 60_000i64);
        add(&hive, ("demo-api", "Spec endpoint", "done", "agent"), (20, t0, t0 + 30 * m), (0, "", 0)); add(&hive, ("demo-api", "Add handler", "done", "agent"), (20, t0 + 40 * m, t0 + 60 * m), (0, "", 0));
        assert_eq!((calibrate_estimate_mins(&hive, "demo-api", 20), calibration_hint(&hive, "demo-api"), s(&build_analytics(&hive, 30, "")["calibration"]["calibration_prompt_hint"])), (20, None, String::new()));
        add(&hive, ("demo-api", "Write tests", "done", "agent"), (20, t0 + 80 * m, t0 + 110 * m), (0, "", 0));
        let a = build_analytics(&hive, 30, "");
        assert_eq!((a["calibration"]["sample_count"].as_u64(), a["calibration"]["median_ratio"].as_f64(), a["calibration"]["mean_abs_error_mins"].as_f64(), a["calibration"]["within_25pct_rate"].as_f64()), (Some(3), Some(1.5), Some(6.7), Some(0.333)));
        assert!(s(&a["calibration"]["calibration_prompt_hint"]).contains("1.50x") && calibration_hint(&hive, "demo-api").unwrap().contains("1.50x"));
        assert_eq!((calibrate_estimate_mins(&hive, "demo-api", 20), calibrate_estimate_mins(&hive, "other", 20), calibrate_estimate_mins(&hive, "demo-api", 0)), (30, 30, 0));
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'codex','worker','w','working',?,?)", args!(now(), now()));
        let ptid = hive.db.run("insert into tasks(project,title,status,agent_id,mode,at,updated) values('demo-api','Session','working',?,'worker',?,?)", args!(aid, now(), now()));
        let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"Track A","estimated_mins":20},{"title":"Track B","estimated_mins":10}]}), aid, ptid).unwrap())).unwrap();
        assert_eq!((added["tasks"][0]["estimated_mins"].as_i64(), added["tasks"][0]["raw_estimated_mins"].as_i64()), (Some(30), Some(20)));
        assert!(s(&added["calibration_hint"]).contains("1.50x") && s(&added["tip"]).contains("spawn_subagent"));
        for i in 0..3 { add(&hive, ("slow-svc", &format!("Slow {i}"), "done", "agent"), (10, t0 + i * 60 * m, t0 + (i * 60 + 50) * m), (0, "", 0)); add(&hive, ("fast-svc", &format!("Fast {i}"), "done", "agent"), (20, t0 + i * 60 * m, t0 + (i * 60 + 4) * m), (0, "", 0)); }
        assert_eq!((calibrate_estimate_mins(&hive, "slow-svc", 10), calibrate_estimate_mins(&hive, "fast-svc", 10), calibrate_estimate_mins(&hive, "fast-svc", 1), build_analytics(&hive, 30, "slow-svc")["calibration"]["by_project"].as_array().unwrap().len()), (30, 5, 1, 1));
        let (h2, ts) = (test_hive(), now() - 2 * 3_600_000);
        let t1 = add(&h2, ("web-ui", "Design schema", "done", "agent"), (15, ts, ts + 18 * m), (0, "", 0)); let t2 = add(&h2, ("web-ui", "Review <draft> spec", "working", "owner"), (20, ts + 20 * m, 0), (t1, "", 0));
        let t3 = add(&h2, ("web-ui", "Verify staging", "done", "agent"), (10, ts + 25 * m, ts + 35 * m), (0, "", 0)); let t4 = add(&h2, ("web-ui", "Ship release", "waiting_on", "agent"), (30, 0, 0), (t1, &format!("[{t1},{t2}]"), t3));
        h2.db.run("update tasks set depends_on_json=? where id=?", args!(format!("[{t1},{t2},{t4}]"), t4));
        let own = add(&h2, ("ops", "Sign off launch", "open", "owner"), (10, 0, 0), (0, "", 0)); add(&h2, ("ops", "Cleanup", "open", "agent"), (10, 0, 0), (0, "", 0));
        let b = build_analytics(&h2, 30, ""); let tl = b["timeline"].as_array().unwrap();
        assert_eq!(tl.len(), 3);
        assert!(tl.iter().any(|x| x["id"].as_i64() == Some(t2) && x["assignee"] == "owner" && x["completed_at"].as_i64().unwrap_or(0) >= ts + 20 * m) && tl.iter().any(|x| x["id"].as_i64() == Some(t1) && x["assignee"] == "agent" && x["ratio"].as_f64() == Some(1.2)));
        let nids: Vec<i64> = b["graph"]["nodes"].as_array().unwrap().iter().filter_map(|x| x["id"].as_i64()).collect();
        let epairs: Vec<(i64, i64, String)> = b["graph"]["edges"].as_array().unwrap().iter().map(|e| (e["from"].as_i64().unwrap(), e["to"].as_i64().unwrap(), s(&e["kind"]))).collect();
        assert_eq!((nids, epairs), (vec![t1, t2, t3, t4, own], vec![(t1, t2, "depends_on".into()), (t1, t4, "depends_on".into()), (t2, t4, "depends_on".into()), (t3, t4, "follows_up".into())]));
        let html = render_analytics_html(&b);
        assert!(html.contains("<!doctype html>") && html.contains("#0d0f13") && html.contains("#15171c") && html.contains("#5b9bf8") && html.contains("Inter") && html.contains("<svg") && html.contains("dag-node") && html.contains("dag-edge") && html.contains("&lt;draft&gt;") && html.contains(&format!(r#"data-id="{t1}""#)));
        assert!(!html.contains(&format!("#{t1} ")) && !html.contains(&format!("#{t2} ")) && !html.contains('\u{00B7}') && !has_yellow(&html) && !html.to_ascii_lowercase().contains("yellow") && !html.to_ascii_lowercase().contains("amber"));
        h2.db.run("insert into tokens(hash,node,at) values(?,?,?)", args!(api::hash("tok"), "t", now()));
        let mk = |p: &str| Req { method: "GET".into(), path: p.into(), query: HashMap::new(), headers: [("authorization".into(), "Bearer tok".into()), ("host".into(), "127.0.0.1:8790".into())].into(), body: vec![], peer: "127.0.0.1:1".into() };
        let (rj, rv) = (api::handle(&h2, mk("/api/tasks/analytics")), api::handle(&h2, mk("/api/tasks/analytics/view")));
        assert_eq!((rj.status, rv.status), (200, 200));
        assert!(String::from_utf8_lossy(&rv.body).contains("hive-kit") && rv.headers.iter().any(|(k, v)| k == "Content-Security-Policy" && v.contains("default-src 'none'")));
    }

    #[test]
    fn default_estimate_auto_fill_and_session_tasks_timing() {
        let (hive, t0, m) = (test_hive(), now() - 2 * DAY_MS, 60_000i64);
        assert_eq!(default_estimate_mins(&hive, "alpha-app"), 10);
        // Ignore imported sessions, non-done rows, and >30d old history.
        hive.db.run("insert into tasks(project,title,quote,status,started_at,completed_at,at,updated) values('alpha-app','Imp','Imported session','done',?,?,?,?)", args!(t0, t0 + 90 * m, t0, t0 + 90 * m));
        add(&hive, ("alpha-app", "Still working", "working", "agent"), (0, t0, t0 + 50 * m), (0, "", 0));
        add(&hive, ("alpha-app", "Old task", "done", "agent"), (0, t0 - 40 * DAY_MS, t0 - 40 * DAY_MS + 60 * m), (0, "", 0));
        assert_eq!(default_estimate_mins(&hive, "alpha-app"), 10);
        // Global median fallback when project has no history.
        add(&hive, ("alpha-app", "A1", "done", "agent"), (0, t0, t0 + 20 * m), (0, "", 0));
        add(&hive, ("alpha-app", "A2", "done", "agent"), (0, t0 + 30 * m, t0 + 70 * m), (0, "", 0));
        add(&hive, ("alpha-app", "A3", "done", "agent"), (0, t0 + 80 * m, t0 + 110 * m), (0, "", 0));
        assert_eq!((default_estimate_mins(&hive, "alpha-app"), default_estimate_mins(&hive, "beta-app"), default_estimate_mins(&hive, "")), (30, 30, 30));
        // Project median overrides global median (case-insensitive); clamp to 3..=120 mins.
        add(&hive, ("beta-app", "B1", "done", "agent"), (0, t0, t0 + 14 * m), (0, "", 0));
        add(&hive, ("beta-app", "B2", "done", "agent"), (0, t0 + 20 * m, t0 + 38 * m), (0, "", 0));
        assert_eq!((default_estimate_mins(&hive, "beta-app"), default_estimate_mins(&hive, "BETA-APP"), default_estimate_mins(&hive, "gamma-app")), (16, 16, 20));
        add(&hive, ("fast-svc", "F1", "done", "agent"), (0, t0, t0 + 30_000), (0, "", 0));
        add(&hive, ("huge-svc", "H1", "done", "agent"), (0, t0, t0 + 240 * m), (0, "", 0));
        assert_eq!((default_estimate_mins(&hive, "fast-svc"), default_estimate_mins(&hive, "huge-svc")), (3, 120));
        // add_tasks auto-fills omitted estimated_mins and never stores 0.
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'antigravity','external','antigravity:sess-timing','working',?,?)", args!(now(), now()));
        let ptid = hive.db.run("insert into tasks(project,title,status,agent_id,mode,at,updated) values('beta-app','Session','working',?,'worker',?,?)", args!(aid, now(), now()));
        let added: Value = serde_json::from_str(&s(&hive.tool_inner("add_tasks", &json!({"tasks":[{"title":"No est task"}]}), aid, ptid).unwrap())).unwrap();
        let ck_id = added["tasks"][0]["id"].as_i64().unwrap();
        assert_eq!((added["tasks"][0]["estimated_mins"].as_i64(), added["tasks"][0].get("raw_estimated_mins")), (Some(16), None));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(ck_id)).unwrap()["estimated_mins"].as_i64(), Some(16));
        // add_task auto-fills omitted estimated_mins (except Imported session) and honors explicit estimates.
        let auto_tid = hive.add_task(0, &json!({"title":"Auto est task","project":"beta-app","mode":"external","agent":"antigravity:sess-timing"}));
        let exp_tid = hive.add_task(0, &json!({"title":"Explicit est task","project":"beta-app","estimated_mins":25}));
        let imp_tid = hive.add_task(0, &json!({"title":"Imported","quote":"Imported session","project":"beta-app"}));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(auto_tid)).unwrap()["estimated_mins"].as_i64(), Some(16));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(exp_tid)).unwrap()["estimated_mins"].as_i64(), Some(25));
        assert_eq!(hive.db.get("select estimated_mins from tasks where id=?", args!(imp_tid)).unwrap()["estimated_mins"].as_i64(), Some(0));
        // ops::session_tasks returns estimated_mins, started_at, completed_at.
        let done_ts = now();
        hive.db.run("update tasks set status='done', started_at=?, completed_at=? where id=?", args!(done_ts - 5 * m, done_ts, auto_tid));
        let st_rows = crate::ops::session_tasks(&hive, "sess-timing", false);
        let row = st_rows.iter().find(|r| r["id"].as_i64() == Some(auto_tid)).expect("missing session task");
        assert_eq!((row["estimated_mins"].as_i64(), row["started_at"].as_i64(), row["completed_at"].as_i64()), (Some(16), Some(done_ts - 5 * m), Some(done_ts)));
    }
}
