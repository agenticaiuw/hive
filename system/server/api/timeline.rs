//! Prompt-centric Timeline, Historical Backfill Query, Per-Prompt Trace/Thinking, and Project Terminal API.
// @synthesis: replaced global-limit timeline scans and eager per-prompt git diff enrichment with indexed bounded project queries, response caching per state_ver, messages owner_steer/queued_owner recovery, clean wrapper unwrapping, paginated lazy trace summaries, and pure task-centric zero Lead prose replies
use super::s;
use crate::{args, hive::Hive};
use hive_protocol::short;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

mod coalesce;
mod handler;
mod handoff;
mod parse;
mod prompts;
mod scope;

pub(super) use handler::{
    handle_project_terminal, handle_project_timeline, handle_prompt_trace, handle_task_timeline,
};

use coalesce::{
    add_thinking, clean_sub_name, norm_sub_st, push_child_sub, push_trace_row,
    settle_stale_running_steps,
};
use parse::{clean_owner_text, join_i64, norm_ts, parse_i64_list, task_ts};
use prompts::{build_prompts, compute_shared_rids, rid_prompt_slot, sub_prompt_slot, ts_slot};

const TRACE_WHO_SQL: &str = "who in ('thinking','subagent','tool','tool-item','command','files','edit','read','file','search','error')";
const TRACE_TEXT_COMPACT_SQL: &str = "case when length(text)>4000 and substr(ltrim(text),1,1)='{' then json_object('id',coalesce(json_extract(text,'$.id'),json_extract(text,'$.item_id'),json_extract(text,'$.call_id'),''),'tool',coalesce(json_extract(text,'$.tool'),''),'kind',coalesce(json_extract(text,'$.kind'),''),'label',substr(coalesce(json_extract(text,'$.label'),''),1,240),'command',substr(coalesce(json_extract(text,'$.command'),''),1,240),'status',coalesce(json_extract(text,'$.status'),''),'name',substr(coalesce(json_extract(text,'$.name'),json_extract(text,'$.role'),json_extract(text,'$.title'),''),1,160),'task_id',coalesce(json_extract(text,'$.task_id'),0),'backing_task_id',coalesce(json_extract(text,'$.backing_task_id'),0),'parent_task_id',coalesce(json_extract(text,'$.parent_task_id'),0),'summary',substr(coalesce(json_extract(text,'$.summary'),''),1,240),'path',coalesce(json_extract(text,'$.path'),json_extract(text,'$.file'),json_extract(text,'$.file_path'),json_extract(text,'$.arguments.path'),json_extract(text,'$.arguments.Path'),json_extract(text,'$.args.path'),json_extract(text,'$.args.Path'),'')) else substr(text,1,4000) end as text";
const TRACE_TEXT_FULL_SQL: &str = "case when length(text)>16000 and substr(ltrim(text),1,1)='{' then json_object('id',coalesce(json_extract(text,'$.id'),json_extract(text,'$.item_id'),json_extract(text,'$.call_id'),''),'tool',coalesce(json_extract(text,'$.tool'),''),'kind',coalesce(json_extract(text,'$.kind'),''),'label',substr(coalesce(json_extract(text,'$.label'),''),1,240),'command',substr(coalesce(json_extract(text,'$.command'),''),1,400),'status',coalesce(json_extract(text,'$.status'),''),'name',substr(coalesce(json_extract(text,'$.name'),json_extract(text,'$.role'),json_extract(text,'$.title'),''),1,160),'task_id',coalesce(json_extract(text,'$.task_id'),0),'backing_task_id',coalesce(json_extract(text,'$.backing_task_id'),0),'parent_task_id',coalesce(json_extract(text,'$.parent_task_id'),0),'summary',substr(coalesce(json_extract(text,'$.summary'),''),1,240),'path',coalesce(json_extract(text,'$.path'),json_extract(text,'$.file'),json_extract(text,'$.file_path'),json_extract(text,'$.arguments.path'),json_extract(text,'$.arguments.Path'),json_extract(text,'$.args.path'),json_extract(text,'$.args.Path'),''),'output',substr(coalesce(json_extract(text,'$.output'),''),1,2000),'diff',substr(coalesce(json_extract(text,'$.diff'),''),1,2000)) else substr(text,1,16000) end as text";

type AgyTxEntry = (u128, u64, Vec<(i64, String, i64)>, Vec<(i64, String)>);
static AGY_TX_CACHE: OnceLock<Mutex<HashMap<PathBuf, AgyTxEntry>>> = OnceLock::new();

struct Scope {
    project: String,
    project_dir: Option<PathBuf>,
    task_id: i64,
    lead_agent_id: i64,
    all_tasks: Vec<Value>,
    derived: Vec<Value>,
    child_subs: Vec<Value>,
    requests: Vec<Value>,
    prompt_logs: Vec<Value>,
    owner_messages: Vec<Value>,
    non_sub_aids: HashSet<i64>,
    non_sub_tids: HashSet<i64>,
    sub_tids: HashSet<i64>,
    proj_titles: HashMap<String, String>,
}

struct Prompt {
    id: String,
    num_id: i64,
    at: i64,
    text: String,
    clean_key: String,
    who: &'static str,
    sender_name: String,
    sender_project: String,
    sender_task_id: i64,
    followup_task_id: i64,
    followup_task_title: String,
    attachments: Vec<Value>,
    request_id: i64,
    anchor_log_id: i64,
    anchor_task_id: i64,
    agent_id: i64,
    session_key: String,
    session_label: String,
    derived: Vec<usize>,
}

#[derive(Default)]
struct Trace {
    thinking: Vec<(i64, String, i64)>,
    steps: Vec<Value>,
    step_idx: HashMap<String, usize>,
    sub_ord: Vec<String>,
    sub_map: HashMap<String, Value>,
    git_cache: HashMap<String, Option<(String, usize, usize)>>,
}

fn load_owner_messages(hive: &Hive, tid_in: &str, lead_agent_id: i64, non_sub_aids: &HashSet<i64>) -> Vec<Value> {
    let mut mmap: HashMap<i64, Value> = HashMap::new();
    let mut put_m = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { mmap.insert(id, r); } };
    if !tid_in.is_empty() {
        put_m(hive.db.all(&format!("select id, at, from_task, to_task, to_agent, kind, text from messages where kind in ('owner_steer','queued_owner') and to_task in ({tid_in})"), &[]));
        put_m(hive.db.all(&format!("select id, at, from_task, to_task, to_agent, kind, text from messages where kind in ('owner_steer','queued_owner') and from_task in ({tid_in})"), &[]));
    }
    if lead_agent_id > 0 && non_sub_aids.contains(&lead_agent_id) {
        put_m(hive.db.all("select id, at, from_task, to_task, to_agent, kind, text from messages where kind in ('owner_steer','queued_owner') and to_agent=?", args!(lead_agent_id)));
    }
    let mut owner_messages: Vec<Value> = mmap.into_values().collect();
    owner_messages.sort_by_key(|m| (norm_ts(m["at"].as_i64().unwrap_or(0)), m["id"].as_i64().unwrap_or(0)));
    owner_messages
}

fn query_trace_logs(hive: &Hive, sc: &Scope, min_at: i64, end_at: i64, page_rids: &HashSet<i64>, full_payload: bool) -> Vec<Value> {
    let (mut lmap, aid_in, tid_in) = (HashMap::<i64, Value>::new(), join_i64(&sc.non_sub_aids), join_i64(&sc.non_sub_tids));
    let mut put = |rows: Vec<Value>| for r in rows { if let Some(id) = r["id"].as_i64().filter(|&n| n > 0) { lmap.insert(id, r); } };
    let text_sql = if full_payload { TRACE_TEXT_FULL_SQL } else { TRACE_TEXT_COMPACT_SQL };
    let tc = if min_at > 0 && end_at < i64::MAX { format!(" and at>={min_at} and at<{end_at}") } else if min_at > 0 { format!(" and at>={min_at}") } else { String::new() };
    let fetch = |w: &str, lim: usize| hive.db.all(&format!("select id, at, agent_id, task_id, request_id, who, {text_sql} from log where id in (select id from log where {w} order by id desc limit {lim})"), &[]);
    for (col, ids) in [("agent_id", aid_in.as_str()), ("task_id", tid_in.as_str())] {
        if ids.is_empty() { continue; }
        put(fetch(&format!("{col} in ({ids}) and {TRACE_WHO_SQL}{tc}"), 1200));
        if min_at > 0 { put(fetch(&format!("{col} in ({ids}) and who='subagent'"), 200)); }
    }
    if !page_rids.is_empty() { put(fetch(&format!("request_id in ({}) and {TRACE_WHO_SQL}{tc}", join_i64(page_rids)), 1200)); }
    let mut rows: Vec<Value> = lmap.into_values().collect();
    rows.sort_by_key(|r| (norm_ts(r["at"].as_i64().unwrap_or(0)), r["id"].as_i64().unwrap_or(0)));
    rows
}

fn parse_iso_ms(raw: &str) -> i64 {
    let b = raw.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' { return 0; }
    let p = |r: std::ops::Range<usize>| std::str::from_utf8(&b[r]).ok()?.parse::<i64>().ok();
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (p(0..4), p(5..7), p(8..10), p(11..13), p(14..16), p(17..19)) else { return 0; };
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe) = (if y >= 0 { y } else { y - 399 } / 400, y - (if y >= 0 { y } else { y - 399 } / 400) * 400);
    ((era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 719469) * 86400 + h * 3600 + mi * 60 + se) * 1000
}

type AgyTranscript = (Vec<(String, i64, String, i64)>, Vec<(String, i64, String)>);
fn collect_agy_transcript(hive: &Hive, sc: &Scope, window: Option<(i64, i64)>) -> AgyTranscript {
    let mut threads: HashSet<String> = HashSet::new();
    for t in &sc.all_tasks {
        if let Some((w_min, w_max)) = window {
            let t_at = task_ts(t);
            let t_upd = norm_ts(t["updated"].as_i64().unwrap_or(0)).max(t_at);
            if t_upd > 0 && t_upd < w_min { continue; }
            if w_max < i64::MAX && t_at > w_max + 600_000 { continue; }
        }
        let th = s(&t["agent_thread"]).trim().to_string(); if !th.is_empty() { threads.insert(th); }
        if let Some(rest) = s(&t["agent_name"]).strip_prefix("antigravity:") { if !rest.trim().is_empty() { threads.insert(rest.trim().to_string()); } }
    }
    if threads.is_empty() { return (vec![], vec![]); }
    let mut roots: Vec<PathBuf> = vec![hive.state.join(".gemini/antigravity-cli/brain"), hive.state.join(".gemini/antigravity/brain")];
    if let Ok(home) = std::env::var("HOME") { let hb = PathBuf::from(home); roots.push(hb.join(".gemini/antigravity-cli/brain")); roots.push(hb.join(".gemini/antigravity/brain")); }
    let (mut thoughts, mut inputs, tx_cache) = (Vec::new(), Vec::new(), AGY_TX_CACHE.get_or_init(|| Mutex::new(HashMap::new())));
    for tid in threads.into_iter().take(12) {
        for r in &roots {
            let ld = r.join(&tid).join(".system_generated/logs");
            let Some(p) = [ld.join("transcript_full.jsonl"), ld.join("transcript.jsonl")].into_iter().find(|c| c.is_file()) else { continue };
            let Ok(meta) = std::fs::metadata(&p) else { continue };
            let (mt, fl, cp) = (meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), meta.len(), std::fs::canonicalize(&p).unwrap_or(p));
            if let Some((cth, cin)) = tx_cache.lock().ok().and_then(|g| g.get(&cp).filter(|e| e.0 == mt && e.1 == fl).map(|e| (e.2.clone(), e.3.clone()))) { thoughts.extend(cth.into_iter().map(|(a, t, d)| (tid.clone(), a, t, d))); inputs.extend(cin.into_iter().map(|(a, s)| (tid.clone(), a, s))); break; }
            let Ok(mut f) = std::fs::File::open(&cp) else { continue };
            if fl > 1_048_576 { let _ = f.seek(SeekFrom::Start(fl - 1_048_576)); }
            let (mut fth, mut fin, mut prev_at) = (Vec::new(), Vec::new(), 0i64);
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let at = norm_ts(v["at"].as_i64().filter(|&n| n > 0).unwrap_or_else(|| parse_iso_ms(&s(&v["created_at"]))));
                if s(&v["type"]) == "USER_INPUT" { let raw = s(&v["content"]); let cleaned = clean_owner_text(raw.split("<USER_REQUEST>").nth(1).and_then(|x| x.split("</USER_REQUEST>").next()).unwrap_or(&raw).trim()); if !cleaned.is_empty() { fin.push((at, short(&cleaned, 1600))); } }
                let th = s(&v["thinking"]);
                if !th.trim().is_empty() { let dur = v["duration_ms"].as_i64().or_else(|| v["thinking_duration_ms"].as_i64()).filter(|&d| d > 0).unwrap_or_else(|| if prev_at > 0 && at > prev_at && at - prev_at <= 600_000 { at - prev_at } else { 0 }); fth.push((at, th, dur)); }
                if at > 0 { prev_at = at; }
            }
            thoughts.extend(fth.iter().map(|(a, t, d)| (tid.clone(), *a, t.clone(), *d))); inputs.extend(fin.iter().map(|(a, s)| (tid.clone(), *a, s.clone())));
            if let Ok(mut g) = tx_cache.lock() { if g.len() >= 64 { g.clear(); } g.insert(cp, (mt, fl, fth, fin)); }
            break;
        }
    }
    (thoughts, inputs)
}

fn build_slice_traces(hive: &Hive, sc: &Scope, ps: &[Prompt], slice: &[usize], enrich_git: bool) -> Vec<Trace> {
    let mut trs: Vec<Trace> = (0..slice.len()).map(|_| Trace::default()).collect(); if slice.is_empty() || ps.is_empty() { return trs; }
    let idx_to_pos: HashMap<usize, usize> = slice.iter().enumerate().map(|(pos, &pi)| (pi, pos)).collect();
    let (min_at, end_at, page_rids) = (slice.iter().filter_map(|&pi| (ps[pi].at > 0).then_some(ps[pi].at)).min().unwrap_or(0), slice.last().and_then(|&last| ps.get(last + 1).map(|n| n.at)).unwrap_or(i64::MAX), slice.iter().filter_map(|&pi| (ps[pi].request_id > 0).then_some(ps[pi].request_id)).collect::<HashSet<i64>>());
    let (shared_rids, mut tid_map) = (compute_shared_rids(sc, ps.len()), HashMap::new());
    for (pi, p) in ps.iter().enumerate() { for &ti in &p.derived { if let Some(tid) = sc.derived.get(ti).and_then(|t| t["id"].as_i64()).filter(|&n| n > 0) { tid_map.entry(tid).or_insert(pi); } } }
    for (pi, p) in ps.iter().enumerate() { if p.anchor_task_id > 0 && p.followup_task_id != p.anchor_task_id { tid_map.entry(p.anchor_task_id).or_insert(pi); } }
    let child_by_id: HashMap<i64, &Value> = sc.child_subs.iter().filter_map(|c| c["id"].as_i64().filter(|&n| n > 0).map(|id| (id, c))).collect();
    let slot = |at: i64, rid: i64| rid_prompt_slot(ps, &shared_rids, rid, at).or_else(|| ts_slot(ps, at, 2_000)).and_then(|pi| idx_to_pos.get(&pi).copied());
    let slot_for_agent = |at: i64, rid: i64, aid: i64| -> Option<usize> {
        if aid > 0 && ps.iter().any(|p| p.agent_id == aid) {
            if let Some(pi) = rid_prompt_slot(ps, &shared_rids, rid, at).filter(|&i| ps[i].agent_id == aid)
                .or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.agent_id == aid && p.at <= at).map(|(i, _)| i))
                .or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.agent_id == aid && p.at <= at + 2_000).map(|(i, _)| i))
            {
                if let Some(&pos) = idx_to_pos.get(&pi) { return Some(pos); }
            }
        }
        slot(at, rid)
    };
    for r in &query_trace_logs(hive, sc, min_at.saturating_sub(5_000), end_at, &page_rids, enrich_git) {
        if s(&r["who"]) == "subagent" {
            let Ok(o) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
            let (stid, ch) = (o["task_id"].as_i64().unwrap_or(0), o["task_id"].as_i64().filter(|&n| n > 0).and_then(|id| child_by_id.get(&id).copied()));
            let mut dtids: Vec<i64> = [stid, o["backing_task_id"].as_i64().unwrap_or(0), o["parent_task_id"].as_i64().unwrap_or(0)].into_iter().chain(["target_task_ids", "target_tasks", "target_task_id"].into_iter().flat_map(|k| parse_i64_list(&o[k]))).collect();
            if let Some(c) = ch { dtids.extend([c["backing_task_id"].as_i64().unwrap_or(0), c["parent_task_id"].as_i64().unwrap_or(0)]); dtids.extend(parse_i64_list(&c["target_tasks"])); }
            let mut txts: Vec<String> = ["prompt", "name", "title", "summary", "activity"].into_iter().map(|k| s(&o[k])).collect();
            if let Some(c) = ch { txts.extend(["quote", "title", "progress", "outcome"].into_iter().map(|k| s(&c[k]))); }
            if let Some(pos) = sub_prompt_slot(ps, &tid_map, &shared_rids, &dtids, &txts, r["task_id"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0), norm_ts(r["at"].as_i64().unwrap_or(0))).and_then(|pi| idx_to_pos.get(&pi).copied()) { push_trace_row(hive, sc, &mut trs[pos], r, enrich_git); }
        } else if let Some(pos) = slot_for_agent(norm_ts(r["at"].as_i64().unwrap_or(0)), r["request_id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0)) { push_trace_row(hive, sc, &mut trs[pos], r, enrich_git); }
    }
    for (conv_id, at, txt, dur) in collect_agy_transcript(hive, sc, (min_at > 0).then_some((min_at.saturating_sub(600_000), end_at))).0 {
        let pos = (!conv_id.is_empty())
            .then(|| ps.iter().enumerate().rev().find(|(_, p)| p.session_key.ends_with(&conv_id) && p.at <= at).or_else(|| ps.iter().enumerate().rev().find(|(_, p)| p.session_key.ends_with(&conv_id) && p.at <= at + 2_000)).and_then(|(pi, _)| idx_to_pos.get(&pi).copied()))
            .flatten()
            .or_else(|| slot(at, 0));
        if let Some(pos) = pos { add_thinking(&mut trs[pos], at, txt, dur); }
    }
    for ch in &sc.child_subs {
        let mut dtids = vec![ch["backing_task_id"].as_i64().unwrap_or(0), ch["parent_task_id"].as_i64().unwrap_or(0), ch["id"].as_i64().unwrap_or(0)]; dtids.extend(parse_i64_list(&ch["target_tasks"]));
        let txts: Vec<String> = ["quote", "title", "progress", "outcome"].into_iter().map(|k| s(&ch[k])).collect();
        if let Some(pos) = sub_prompt_slot(ps, &tid_map, &shared_rids, &dtids, &txts, 0, ch["request_id"].as_i64().unwrap_or(0), task_ts(ch)).and_then(|pi| idx_to_pos.get(&pi).copied()) { push_child_sub(&mut trs[pos], ch); }
    }
    trs
}

fn trace_json(prompt_id: &str, mut tr: Trace, allow_tail_running: bool) -> Value {
    tr.thinking.sort_by_key(|(at, _, _)| *at);
    settle_stale_running_steps(&mut tr.steps, allow_tail_running);
    let thinking: Vec<Value> = tr.thinking.into_iter().map(|(at, text, duration_ms)| json!({"at": at, "text": text, "duration_ms": duration_ms})).collect();
    let subagents: Vec<Value> = tr.sub_ord.into_iter().filter_map(|k| tr.sub_map.remove(&k)).collect();
    json!({"prompt_id": prompt_id, "thinking": thinking, "steps": tr.steps, "subagents": subagents})
}

fn render_timeline(hive: &Hive, sc: &Scope, limit: usize, before_at: i64) -> Value {
    let (ps, mut sub_by_target) = (build_prompts(hive, sc), HashMap::<i64, (String, String)>::new());
    let total_prompts = ps.len();
    let elig: Vec<usize> = ps.iter().enumerate().filter(|(_, p)| before_at <= 0 || p.at < before_at).map(|(i, _)| i).collect();
    let (has_more, slice) = (elig.len() > limit, &elig[elig.len().saturating_sub(limit)..]);
    let next_before_at = slice.first().map(|&i| ps[i].at).unwrap_or(0);
    // Compute lightweight trace summaries ONLY for the paginated slice (zero git subprocesses).
    let trs = build_slice_traces(hive, sc, &ps, slice, false);
    let derived_tids: HashSet<i64> = sc.derived.iter().filter_map(|t| t["id"].as_i64().filter(|&n| n > 0)).collect();
    let mut unbound_working: Vec<&Value> = Vec::new();
    for ch in &sc.child_subs {
        if s(&ch["status"]) == "working" {
            let (cid, nm) = (ch["id"].as_i64().unwrap_or(0), { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { clean_sub_name(&s(&ch["agent_name"])) } });
            let bt = ch["backing_task_id"].as_i64().unwrap_or(0);
            let primary = if bt > 0 { Some(bt) } else { parse_i64_list(&ch["target_tasks"]).into_iter().next().or_else(|| ch["parent_task_id"].as_i64().filter(|&n| n > 0 && derived_tids.contains(&n))) };
            if let Some(tid) = primary.filter(|t| derived_tids.contains(t)) { sub_by_target.entry(tid).or_insert((cid.to_string(), nm)); } else { unbound_working.push(ch); }
        }
    }
    if !unbound_working.is_empty() {
        let mut cands: Vec<Value> = sc.derived.iter().filter(|t| { let tid = t["id"].as_i64().unwrap_or(0); tid > 0 && s(&t["mode"]) == "checklist" && matches!(s(&t["status"]).as_str(), "open" | "queued" | "idle" | "working") && !matches!(s(&t["progress"]).trim(), "Paused by owner." | "Parked for later") && !sub_by_target.contains_key(&tid) }).cloned().collect();
        for ch in unbound_working {
            let Some(ck_tid) = Hive::pick_best_checklist_for_subagent(&s(&ch["title"]), &s(&ch["quote"]), ch["request_id"].as_i64().unwrap_or(0), &cands) else { break };
            let (cid, nm) = (ch["id"].as_i64().unwrap_or(0), { let t = clean_sub_name(&s(&ch["title"])); if !t.is_empty() { t } else { clean_sub_name(&s(&ch["agent_name"])) } });
            sub_by_target.entry(ck_tid).or_insert((cid.to_string(), nm));
            cands.retain(|c| c["id"].as_i64() != Some(ck_tid));
        }
    }
    let ts_now = crate::db::now();
    let prompts: Vec<Value> = slice.iter().enumerate().map(|(pos, &i)| {
        let (p, tr) = (&ps[i], &trs[pos]);
        let tasks: Vec<Value> = p.derived.iter().filter_map(|&ti| sc.derived.get(ti)).map(|t| {
            let (tid, mut st) = (t["id"].as_i64().unwrap_or(0), s(&t["status"]));
            let (sid, snm) = sub_by_target.get(&tid).cloned().unwrap_or_default();
            if !sid.is_empty() && matches!(st.as_str(), "open" | "queued" | "idle") { st = "working".into(); }
            else if st == "working" && sid.is_empty() && s(&t["mode"]) == "checklist" && !hive.has_active_checklist_subagent(tid, ts_now) && (hive.is_pure_lead_agent(t["agent_id"].as_i64().unwrap_or(0)) || s(&t["agent_status"]) != "working") { st = "open".into(); }
            let unread = st == "done" && t["reviewed_at"].as_i64().unwrap_or(0) == 0 && !s(&t["outcome"]).trim().is_empty();
            json!({"id": tid, "title": s(&t["title"]), "status": st, "updated": norm_ts(t["updated"].as_i64().unwrap_or_else(|| task_ts(t))), "unread": unread, "active_subagent_id": sid, "active_subagent_name": snm})
        }).collect();
        let active_ucnt = tr.sub_map.values().filter(|v| norm_sub_st(&s(&v["status"])) == "working").count();
        let (scnt, ucnt, tcnt, tdur) = (tr.steps.len(), tr.sub_ord.len(), tr.thinking.len(), tr.thinking.iter().map(|(_, _, d)| *d).sum::<i64>());
        json!({"id": p.id, "at": p.at, "text": p.text, "who": p.who, "sender_name": p.sender_name, "sender_project": p.sender_project, "sender_task_id": p.sender_task_id, "followup_task_id": p.followup_task_id, "followup_task_title": p.followup_task_title, "session_key": p.session_key, "session_label": p.session_label, "attachments": p.attachments, "tasks": tasks, "replies": [], "trace_summary": {"steps": scnt, "subagents": ucnt, "active_subagents": active_ucnt, "thinking": tcnt, "thinking_duration_ms": tdur, "has_trace": scnt + ucnt + tcnt > 0}})
    }).collect();
    json!({"project": sc.project, "task_id": sc.task_id, "lead_agent_id": sc.lead_agent_id, "total_prompts": total_prompts, "has_more": has_more, "next_before_at": next_before_at, "prompts": prompts})
}

#[cfg(test)]
mod tests;
