//! Floating Agent Catch-Up view (since-last-checked progress review), cloud-synced UI input drafts,
//! normalized contrastive rule/memory influence capture, and task workspace decision/summary wrappers.
use crate::{db::{now, Db}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const CATCHUP_HTML: &str = include_str!("../../../product-design/web/catchup.html");
const MAX_DRAFTS: usize = 64;
const MAX_DRAFT_CHARS: usize = 12_000;

/// Load all persisted unsent UI input drafts for the owner (`{ key: text }`).
pub fn get_drafts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else { return json!({}); };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data } else { json!({}) }
}

/// Load persisted unsent UI drafts together with per-key save and clear timestamps so clients never resurrect cleared drafts.
pub fn get_drafts_with_ts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else {
        return json!({"drafts": {}, "ts": {}, "cleared": {}});
    };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let drafts = if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data.clone() } else { json!({}) };
    let ts = if data["ts"].is_object() { data["ts"].clone() } else { json!({}) };
    let cleared = if data["cleared"].is_object() { data["cleared"].clone() } else { json!({}) };
    json!({"drafts": drafts, "ts": ts, "cleared": cleared})
}

/// Upsert or clear a single unsent UI input draft silently in SQLite (no `hive.bump()` so typing never flickers clients).
pub fn set_draft(hive: &Hive, raw_key: &str, raw_text: &str) -> Result<Value, String> {
    set_draft_at(hive, raw_key, raw_text, None)
}

/// Timestamp-aware draft upsert/clear so stale debounced writes arriving after a send can never resurrect cleared text.
pub fn set_draft_at(hive: &Hive, raw_key: &str, raw_text: &str, client_ts: Option<i64>) -> Result<Value, String> {
    let key = raw_key.trim();
    if key.is_empty() || key.chars().count() > 96 || key.chars().any(char::is_control) { return Err("Invalid draft key.".into()); }
    let text: String = raw_text.chars().take(MAX_DRAFT_CHARS).collect();
    let existing = hive.db.get("select id, data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]);
    let mut data = existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({"drafts": {}, "ts": {}, "cleared": {}}));
    if !data["drafts"].is_object() { data["drafts"] = json!({}); }
    if !data["ts"].is_object() { data["ts"] = json!({}); }
    if !data["cleared"].is_object() { data["cleared"] = json!({}); }
    let mut drafts = data["drafts"].as_object().cloned().unwrap_or_default();
    let mut ts = data["ts"].as_object().cloned().unwrap_or_default();
    let mut cleared = data["cleared"].as_object().cloned().unwrap_or_default();
    let ts_now = now();
    let eff_ts = client_ts.filter(|&v| v > 0).unwrap_or(ts_now);
    if text.trim().is_empty() {
        let prev_saved = ts.get(key).and_then(Value::as_i64).unwrap_or(0);
        if let Some(ct) = client_ts.filter(|&v| v > 0) {
            if prev_saved > ct {
                return Ok(json!({"ok": true, "key": key, "saved": drafts.contains_key(key), "ignored_stale": true}));
            }
        }
        let mark = ts_now.max(eff_ts);
        drafts.remove(key);
        ts.remove(key);
        cleared.insert(key.into(), json!(mark));
        while cleared.len() > MAX_DRAFTS * 2 {
            let Some(oldest) = cleared.keys().filter(|k| k.as_str() != key).min_by_key(|k| cleared.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            cleared.remove(&oldest);
        }
    } else {
        let cleared_at = cleared.get(key).and_then(Value::as_i64).unwrap_or(0);
        let stale = if let Some(ct) = client_ts.filter(|&v| v > 0) {
            cleared_at > 0 && ct <= cleared_at
        } else {
            cleared_at > 0 && ts_now.saturating_sub(cleared_at) < 2_000
        };
        if stale {
            return Ok(json!({"ok": true, "key": key, "saved": false, "ignored_stale": true}));
        }
        drafts.insert(key.into(), json!(text));
        ts.insert(key.into(), json!(ts_now.max(eff_ts)));
        while drafts.len() > MAX_DRAFTS {
            let Some(oldest) = drafts.keys().filter(|k| k.as_str() != key).min_by_key(|k| ts.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            drafts.remove(&oldest); ts.remove(&oldest);
        }
    }
    data["drafts"] = Value::Object(drafts);
    data["ts"] = Value::Object(ts);
    data["cleared"] = Value::Object(cleared);
    let json_s = data.to_string();
    if let Some(eid) = existing.and_then(|r| r["id"].as_i64()) {
        hive.db.run("update objects set data_json=?, updated=? where id=?", args!(json_s, ts_now, eid));
    } else {
        hive.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('ui_drafts','owner','open','Unsent Input Drafts',?,?,?)", args!(json_s, ts_now, ts_now));
    }
    Ok(json!({"ok": true, "key": key, "saved": !text.trim().is_empty()}))
}

/// Immediately clear a server draft (used when a message/session/request is accepted so sent text can never come back).
pub fn clear_draft(hive: &Hive, key: &str) {
    let _ = set_draft_at(hive, key, "", None);
}

/// Normalize and persist contrastive behavioral-delta influences (`Would have -> Changed to`)
/// under a unified schema (`items` + `influences`) readable by Chat, Rules Usage Inspector, KB, and Catch-Up.
pub fn record_influences(hive: &Hive, agent: i64, tid: i64, trigger: &str, raw_infs: &[Value]) -> Value {
    let (mut normalized, mut rule_ids, mut memory_ids) = (Vec::new(), Vec::new(), Vec::new());
    for item in raw_infs {
        let Some(id) = item["id"].as_i64().filter(|&n| n > 0) else { continue };
        let is_mem = item["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory"));
        let (def, chg) = (item["default_action"].as_str().unwrap_or("").trim(), item["changed_to"].as_str().unwrap_or("").trim());
        if def.is_empty() && chg.is_empty() { continue; }
        let mut title = item["title"].as_str().unwrap_or("").trim().to_string();
        if title.is_empty() {
            title = if is_mem {
                hive.db.get("select key, title from memory where id=?", args!(id)).map(|r| { let k = s(&r["key"]); if k.is_empty() { s(&r["title"]) } else { k } }).unwrap_or_default()
            } else {
                hive.db.get("select text from rules where id=?", args!(id)).map(|r| short(&s(&r["text"]), 96)).unwrap_or_default()
            };
        }
        if is_mem { if !memory_ids.contains(&id) { memory_ids.push(id); } } else if !rule_ids.contains(&id) { rule_ids.push(id); }
        normalized.push(json!({"kind": if is_mem { "memory" } else { "rule" }, "id": id, "title": title, "default_action": short(def, 240), "changed_to": short(chg, 240)}));
    }
    if normalized.is_empty() { return json!({"recorded": 0, "rule_ids": [], "memory_ids": []}); }
    if !rule_ids.is_empty() { ops::record_rule_acks(hive, &rule_ids, true); }
    if !memory_ids.is_empty() { crate::memory::record_acks(&hive.db, &memory_ids, true); }
    let payload = json!({"kind":"ack","trigger":if trigger.trim().is_empty() { "end_task" } else { trigger.trim() },"rule_ids":rule_ids,"memory_ids":memory_ids,"items":normalized,"influences":normalized});
    hive.log(agent, tid, 0, "influence", &payload.to_string());
    json!({"recorded": normalized.len(), "rule_ids": rule_ids, "memory_ids": memory_ids})
}

/// Recent saved contrastive acknowledgments keyed by memory ID (deduplicated) for Knowledge Base detail views.
pub fn memory_influences_map(hive: &Hive) -> HashMap<i64, Vec<Value>> {
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut seen: HashMap<(i64, String, String), usize> = HashMap::new();
    for r in hive.db.all("select l.at, l.task_id, l.text, coalesce(t.title,'') as title from log l left join tasks t on t.id=l.task_id where l.who='influence' order by l.id desc limit 240", &[]) {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let Some(items) = v["influences"].as_array().or_else(|| v["items"].as_array()) else { continue };
        let (at, tid, stitle) = (r["at"].as_i64().unwrap_or(0), r["task_id"].as_i64().unwrap_or(0), s(&r["title"]));
        for it in items {
            if !it["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory")) { continue; }
            let mid = it["id"].as_i64().unwrap_or(0);
            let (def, chg) = (s(&it["default_action"]), s(&it["changed_to"]));
            if mid <= 0 || (def.is_empty() && chg.is_empty()) { continue; }
            let k = (mid, def.to_ascii_lowercase(), chg.to_ascii_lowercase());
            let bucket = out.entry(mid).or_default();
            if let Some(&idx) = seen.get(&k) {
                let c = bucket[idx]["count"].as_i64().unwrap_or(1) + 1;
                bucket[idx]["count"] = json!(c);
            } else if bucket.len() < 5 {
                seen.insert(k, bucket.len());
                bucket.push(json!({"at": at, "task_id": tid, "session_title": stitle, "default_action": def, "changed_to": chg, "count": 1}));
            }
        }
    }
    out
}

pub fn render_decision_view(tid: i64, title: &str, why: &str, need: &str, clarify: &Value, has_custom: bool) -> String {
    let opts = clarify["options"].as_array().cloned().unwrap_or_default();
    let cq = s(&clarify["question"]);
    let prompt = if !cq.trim().is_empty() { cq.trim() } else if !need.trim().is_empty() { need.trim() } else { why.trim() };
    let has_opts = !opts.is_empty();
    let badge = if has_opts { "Choose an option" } else { "Needs your reply" };
    let ph = if has_opts { "Optional details or custom answer…" } else { "Type your reply…" };
    let init = serde_json::to_string(&json!({"tid":tid,"title":title,"prompt":prompt,"options":opts,"has_custom":has_custom})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<section id="hive-decision" style="margin:0 0 14px;padding:16px 18px;border-radius:14px;background:var(--surface,#191714);border:1px solid rgb(235 184 82 / .38)"><div style="display:flex;align-items:center;gap:8px;margin-bottom:8px"><span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">{badge}</span><strong style="font-size:14.5px;flex:1" id="hd-q"></strong>{toggle}</div><div id="hd-viz" style="margin:0 0 12px"></div><div id="hd-opts" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:10px"></div><div style="display:flex;gap:8px;margin-top:12px;align-items:center;flex-wrap:wrap"><input id="hd-note" data-draft="decision:{tid}" type="text" placeholder="{ph}" style="flex:1;min-width:200px"><button type="button" class="primary" id="hd-go">Choose &amp; continue</button></div><div id="hd-msg" style="margin-top:8px;font-size:12.5px;color:var(--good);display:none"></div></section>
<script>(()=>{{const D={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),qEl=document.getElementById('hd-q'),vEl=document.getElementById('hd-viz'),oEl=document.getElementById('hd-opts'),nEl=document.getElementById('hd-note'),gEl=document.getElementById('hd-go'),mEl=document.getElementById('hd-msg');
let sel=Math.max(0,D.options.findIndex(o=>o.recommended));qEl.textContent=D.prompt||D.title||'Needs your reply';
if(nEl&&window.hive?.draft){{const sv=window.hive.draft('decision:'+D.tid);if(sv)nEl.value=sv;}}
if(!D.has_custom&&D.options.length>=2&&window.hive?.viz?.graph){{const nodes=[{{id:'ask',label:'Your decision',sub:`${{D.options.length}} paths`,status:'warn'}},...D.options.map((o,i)=>({{id:'o'+i,label:o.label,sub:o.recommended?'Recommended':(o.detail||'Option '+(i+1)),status:o.recommended?'ok':'open'}}))];window.hive.viz.graph(vEl,{{nodes,edges:D.options.map((_,i)=>['ask','o'+i,'']),selected:'o'+sel,onSelect:n=>{{const m=/^o(\d+)$/.exec(n.id);if(m){{sel=+m[1];paint();}}}}}});}}else{{vEl.style.display='none';}}
function paint(){{if(!D.options.length){{oEl.style.display='none';if(D.has_custom){{nEl.parentElement.style.display='none';}}else{{gEl.textContent='Send reply';}}return;}}oEl.innerHTML=D.options.map((o,i)=>`<button type="button" class="hive-cell" data-i="${{i}}" aria-selected="${{i===sel?'true':'false'}}" style="display:flex;flex-direction:column;gap:5px;padding:12px 13px;align-items:flex-start;white-space:normal;min-height:auto"><div style="display:flex;align-items:center;gap:6px;width:100%"><strong style="font-size:13.5px;color:var(--fg);text-align:left;flex:1">${{E(o.label)}}</strong>${{o.recommended?'<span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">Recommended</span>':''}}</div>${{o.detail?`<span style="font-size:12.5px;color:var(--muted);text-align:left;line-height:1.45">${{E(o.detail)}}</span>`:''}}</button>`).join('');}}
oEl.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;sel=+b.dataset.i;paint();}};
gEl.onclick=async()=>{{const o=D.options[sel],note=nEl.value.trim(),choice=o?o.label:note;if(!choice){{nEl.focus();return;}}const r=await window.hive?.action?.({{kind:'clarify',option_index:o?sel:null,choice,detail:o?.detail||'',note}});if(r?.cancelled)return;window.hive?.clearDraft?.('decision:'+D.tid);gEl.disabled=true;mEl.style.display='block';mEl.textContent='Reply sent — resuming agent…';}};
const tg=document.getElementById('hd-tg');if(tg)tg.onclick=()=>{{const body=[vEl,oEl,nEl.parentElement];const hide=tg.dataset.c!=='1';tg.dataset.c=hide?'1':'0';tg.textContent=hide?'Show':'Hide';body.forEach(x=>x&&(x.style.display=hide?'none':''));if(!hide&&(D.has_custom||D.options.length<2))vEl.style.display='none';}};paint();}})();</script>"#,
        toggle = if has_custom { r#"<button type="button" id="hd-tg" style="min-height:26px;padding:0 10px;font-size:12px">Hide</button>"# } else { "" }
    )
}

pub fn custom_task_view(hive: &Hive, r: &Value) -> String {
    let aid = r["agent_id"].as_i64().unwrap_or(0);
    let mut custom = s(&r["view_html"]);
    if aid > 0 {
        let cur_upd = r["updated"].as_i64().unwrap_or(0);
        if let Some(fresher) = hive.db.get("select id, view_html, updated from tasks where agent_id=? and length(trim(coalesce(view_html,'')))>0 and status!='dropped' order by updated desc, id desc limit 1", args!(aid)) {
            if custom.trim().is_empty() || fresher["updated"].as_i64().unwrap_or(0) > cur_upd { custom = s(&fresher["view_html"]); }
        }
    }
    custom
}

// Custom interactive pages may already handle the choice themselves.
pub fn needs_decision(custom: &str, view_state: &str, clarify: &Value) -> bool {
    let vst = serde_json::from_str::<Value>(view_state).unwrap_or(Value::Null);
    let handled = vst["has_clarify"] == true || custom.contains("\"clarify\"") || custom.contains("'clarify'");
    let has_controls = clarify["options"].as_array().is_some_and(|a| !a.is_empty()) || clarify["fields"].as_array().is_some_and(|a| !a.is_empty());
    !handled && (!custom.contains("hive.action(") || has_controls)
}

pub fn task_view_with_summary(hive: &Hive, r: &Value) -> String {
    let custom = custom_task_view(hive, r);
    if r["status"] == "needs" && !ops::is_needs_error_row(r) {
        let tid = r["id"].as_i64().unwrap_or(0);
        let aid = r["agent_id"].as_i64().unwrap_or(0);
        if ops::has_pending_approval(hive, aid, tid) || !custom.trim().is_empty() {
            return custom;
        }
        let clarify = ops::open_clarify_for(hive, tid);
        if !needs_decision(&custom, &s(&r["view_state"]), &clarify) { return custom; }
        return render_decision_view(tid, &s(&r["title"]), &s(&r["why"]), &s(&r["need"]), &clarify, false);
    }
    custom
}

fn harness_label(task: &Value) -> String {
    let (aname, role, kind, prov) = (s(&task["agent_name"]), s(&task["agent_role"]), s(&task["agent_kind"]), s(&task["provider"]));
    if role == "external" {
        return match aname.split_once(':').map(|(p, _)| p.to_ascii_lowercase()).as_deref() {
            Some("antigravity") => "Antigravity".into(), Some("claude" | "claude-code") => "Claude Code".into(),
            Some("codex") => "Codex".into(), Some("cursor") => "Cursor".into(), Some("gemini" | "gemini-cli") => "Gemini CLI".into(),
            _ => "External".into(),
        };
    }
    match if !prov.is_empty() { prov.as_str() } else { kind.as_str() } { "claude" => "Hive · Claude".into(), "codex" => "Hive · Codex".into(), _ => "Hive".into() }
}

fn session_task_ids(hive: &Hive, task_id: i64, aid: i64) -> Vec<i64> {
    if aid <= 0 { return vec![task_id]; }
    let mut ids: Vec<i64> = hive.db.all("select id from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status!='dropped' order by id asc", args!(aid)).into_iter().filter_map(|r| r["id"].as_i64()).collect();
    if !ids.contains(&task_id) { ids.push(task_id); }
    ids
}

fn is_subagent_row(r: &Value) -> bool {
    r["parent_task_id"].as_i64().unwrap_or(0) > 0
        || !s(&r["handoff_from"]).trim().is_empty()
        || s(&r["agent_role"]) == "subagent"
        || s(&r["mode"]) == "subagent"
}

fn board_queue(hive: &Hive) -> Vec<Value> {
    let rows = hive.db.all(r#"select t.id, t.title, t.project, t.agent_id, coalesce(t.assignee,'agent') as assignee,
        case when t.status='working' and a.status='idle' then 'idle' else t.status end as status,
        coalesce(t.reviewed_at,0) as reviewed_at, coalesce(t.checked_at,0) as checked_at,
        coalesce(t.checked_log_id,0) as checked_log_id, t.updated,
        coalesce((select max(ml.id) from log ml where ml.task_id=t.id and ml.who in ('agent','progress','done','needs you','subagent','handoff') and ml.text not like '%{"%'), 0) as latest_ml
        from tasks t left join agents a on a.id=t.agent_id left join requests r on r.id=t.request_id
        where coalesce(t.quote,'')!='Imported session' and t.status!='dropped' and coalesce(t.assignee,'agent')!='owner' and t.title not like 'Index My Life (Incremental%'
        and cast(coalesce(json_extract(r.context,'$.parent_task_id'),0) as integer)=0
        and coalesce(json_extract(r.context,'$.handoff_from'),'')=''
        and coalesce(a.role,'')!='subagent' and coalesce(t.mode,'worker')!='subagent'
        and (t.status in ('needs','working','open','queued','waiting_on') or (t.status='done' and (coalesce(t.reviewed_at,0)=0 or t.reviewed_at<t.updated)))
        order by t.updated desc, t.id desc limit 160"#, &[]);
    let prio = |st: &str| match st { "needs" => 0, "working" | "open" | "queued" | "waiting_on" => 1, "done" => 2, _ => 3 };
    let mut by_sess: HashMap<String, (Value, i64, i64, i64)> = HashMap::new();
    for r in rows {
        if crate::hive::project_lead::is_secondary_project_task(hive, &r) { continue; }
        let aid = r["agent_id"].as_i64().unwrap_or(0);
        let key = if aid > 0 { format!("a:{aid}") } else { format!("t:{}", r["id"].as_i64().unwrap_or(0)) };
        let (ca, cl, ml) = (r["checked_at"].as_i64().unwrap_or(0), r["checked_log_id"].as_i64().unwrap_or(0), r["latest_ml"].as_i64().unwrap_or(0));
        match by_sess.get_mut(&key) {
            Some((prev, mca, mcl, mml)) => {
                *mca = (*mca).max(ca); *mcl = (*mcl).max(cl); *mml = (*mml).max(ml);
                let (a, b) = (prio(&s(&r["status"])), prio(&s(&prev["status"])));
                if a < b || (a == b && r["updated"].as_i64().unwrap_or(0) > prev["updated"].as_i64().unwrap_or(0)) { *prev = r; }
            }
            None => { by_sess.insert(key, (r, ca, cl, ml)); }
        }
    }
    let mut list: Vec<Value> = by_sess.into_values().filter_map(|(r, mca, mcl, mml)| {
        let st = s(&r["status"]);
        if st == "idle" { return None; }
        let upd = r["updated"].as_i64().unwrap_or(0);
        let needs_catchup = match st.as_str() {
            "done" => r["reviewed_at"].as_i64().unwrap_or(0) < upd.max(1),
            "needs" => mca == 0 || mml > mcl || upd > mca,
            "working" | "open" | "queued" | "waiting_on" => mca == 0 || mml > mcl,
            _ => false,
        };
        needs_catchup.then_some(r)
    }).collect();
    list.sort_by(|a, b| prio(&s(&a["status"])).cmp(&prio(&s(&b["status"]))).then_with(|| b["updated"].as_i64().unwrap_or(0).cmp(&a["updated"].as_i64().unwrap_or(0))));
    list
}

fn clean_milestone(raw: &str) -> String {
    let (stripped, _) = crate::hive::split_trailing_end_turn(raw);
    let cleaned = ops::summary_text(stripped);
    let mut lines = Vec::new();
    for ln in cleaned.lines() {
        let t = ln.trim().trim_start_matches('#').trim();
        if t.is_empty() || t.starts_with('{') || t.starts_with('[') || t.starts_with("```") { continue; }
        lines.push(t.replace("**", "").replace('`', ""));
    }
    let joined = lines.join(" · ");
    let j = joined.trim();
    if j.is_empty() { String::new() } else { short(j, 240) }
}

fn text_overlaps_heavily(a: &str, b: &str) -> bool {
    let (la, lb) = (a.trim().to_ascii_lowercase(), b.trim().to_ascii_lowercase());
    if la.is_empty() || lb.is_empty() { return true; }
    if la.contains(&lb) || lb.contains(&la) { return true; }
    let words = |t: &str| -> HashSet<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 4).map(String::from).collect() };
    let (wa, wb) = (words(&la), words(&lb));
    let denom = wa.len().min(wb.len());
    denom > 0 && wa.intersection(&wb).count() * 2 >= denom
}

pub fn unblock_dependents(hive: &Arc<Hive>, completed_tid: i64) -> Vec<i64> {
    let done = hive.db.get("select title, coalesce(outcome,'') as outcome, coalesce(agent_id,0) as agent_id from tasks where id=?", args!(completed_tid));
    let (done_title, outcome, done_aid) = done.map(|r| (s(&r["title"]), s(&r["outcome"]), r["agent_id"].as_i64().unwrap_or(0))).unwrap_or_default();
    let (ts, mut unblocked) = (now(), Vec::new());
    for row in hive.db.all("select t.id, t.agent_id, t.title, t.status, coalesce(t.mode,'worker') as mode, coalesce(t.assignee,'agent') as assignee, t.depends_on, coalesce(t.depends_on_json,'') as depends_on_json, cast(coalesce(json_extract(r.context,'$.run_at'),0) as integer) as run_at from tasks t left join requests r on r.id=t.request_id where t.status in ('waiting_on','open','queued','idle','working') and (coalesce(t.depends_on,0)>0 or coalesce(t.depends_on_json,'')!='')", &[]) {
        let (dep_tid, deps) = (row["id"].as_i64().unwrap_or(0), hive.task_deps(&row));
        if dep_tid <= 0 || dep_tid == completed_tid || !deps.contains(&completed_tid) || !hive.unresolved_deps(&deps).is_empty() { continue; }
        let (st, aid, mode) = (s(&row["status"]), row["agent_id"].as_i64().unwrap_or(0), s(&row["mode"]));
        if s(&row["assignee"]) == "owner" {
            if matches!(st.as_str(), "waiting_on" | "queued") {
                hive.db.run("update tasks set status='open', progress=?, updated=? where id=?", args!(format!("[ready] #{completed_tid} done"), ts, dep_tid));
                hive.log(0, dep_tid, 0, "hive", &format!("Prerequisite #{completed_tid} ({}) completed — ready for owner.", short(&done_title, 90)));
                unblocked.push(dep_tid);
                hive.bump();
            }
            continue;
        }
        let note = format!("Dependency #{completed_tid} ({}) completed! Outcome: {}. Dependent task #{dep_tid} ({}) is now UNBLOCKED — start it now.", short(&done_title, 90), short(&outcome, 300), short(&s(&row["title"]), 90));
        let is_external = aid > 0 && hive.db.get("select role, kind from agents where id=?", args!(aid)).is_some_and(|a| s(&a["role"]) == "external" || s(&a["kind"]) == "claude");
        if mode == "checklist" && matches!(st.as_str(), "open" | "waiting_on" | "queued") {
            hive.db.run("update tasks set status='working', progress='', started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?", args!(ts, ts, dep_tid));
            if is_external && aid != done_aid { let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency"); }
            unblocked.push(dep_tid);
            hive.bump();
        } else if is_external {
            hive.db.run("update tasks set status='working', progress=?, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, updated=? where id=?", args!(format!("[unblocked] #{completed_tid} done"), ts, ts, dep_tid));
            let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency");
            unblocked.push(dep_tid);
        } else {
            let run_at = row["run_at"].as_i64().unwrap_or(0);
            let self_paused = aid > 0 && run_at <= ts && st == "waiting_on" && hive.db.get("select task_id from agents where id=?", args!(aid)).is_some_and(|a| a["task_id"].as_i64() == Some(dep_tid));
            if self_paused { let _ = hive.message_task(dep_tid, 0, &note, "hive-dependency"); unblocked.push(dep_tid); continue; }
            if !matches!(st.as_str(), "waiting_on" | "open" | "queued") { continue; }
            let direct_ready = mode == "direct" && aid == 0 && (run_at <= 0 || run_at <= ts);
            let next_st = if aid > 0 || run_at > ts { "queued" } else { "open" };
            hive.db.run("update tasks set status=?, progress=?, updated=? where id=? and status in ('waiting_on','open','queued')", args!(next_st, format!("[unblocked] #{completed_tid} done"), ts, dep_tid));
            hive.log(aid, dep_tid, 0, "hive", &note);
            unblocked.push(dep_tid);
            hive.bump();
            if direct_ready { let me = hive.clone(); std::thread::spawn(move || me.start_agent(dep_tid)); }
        }
    }
    unblocked
}

pub fn start_tasks_batch(hive: &Hive, a: &Value) -> Result<Value, String> {
    let top_est = a["estimated_mins"].as_i64().unwrap_or(0).clamp(0, 10_080);
    let mut targets: Vec<(i64, i64)> = Vec::new();
    if let Some(arr) = a["tasks"].as_array() {
        for item in arr {
            let (tid, est) = if let Some(n) = item.as_i64() { (n, top_est) } else { (item["task"].as_i64().or_else(|| item["id"].as_i64()).unwrap_or(0), item["estimated_mins"].as_i64().unwrap_or(top_est).clamp(0, 10_080)) };
            if tid > 0 { targets.push((tid, est)); }
        }
    } else if let Some(tid) = a["task"].as_i64().filter(|&n| n > 0) {
        targets.push((tid, top_est));
    }
    if targets.is_empty() { return Err("Give `task` id or non-empty `tasks` array for start_tasks.".into()); }
    let (ts, mut started) = (now(), Vec::with_capacity(targets.len()));
    for (tid, est) in targets {
        let Some(row) = hive.db.get("select id, title, status, coalesce(mode,'worker') as mode, coalesce(assignee,'agent') as assignee, coalesce(agent_id,0) as agent_id, coalesce(started_at,0) as started_at, coalesce(estimated_mins,0) as estimated_mins from tasks where id=?", args!(tid)) else {
            return Err(format!("No such task #{tid}."));
        };
        let (aid, title) = (row["agent_id"].as_i64().unwrap_or(0), s(&row["title"]));
        let is_owner_or_bound = s(&row["assignee"]) == "owner" || aid > 0;
        let sql = if is_owner_or_bound {
            "update tasks set status=case when status in ('open','idle','waiting_on','needs','queued') then 'working' else status end, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, estimated_mins=case when ?>0 then ? else estimated_mins end, updated=case when status in ('done','dropped') then updated else ? end where id=?"
        } else {
            "update tasks set status=case when status in ('open','idle','waiting_on','needs') then 'working' else status end, started_at=case when coalesce(started_at,0)=0 then ? else started_at end, estimated_mins=case when ?>0 then ? else estimated_mins end, updated=case when status in ('done','dropped') then updated else ? end where id=?"
        };
        hive.db.run(sql, args!(ts, est, est, ts, tid));
        if s(&row["mode"]) == "checklist" && aid > 0 && !title.trim().is_empty() {
            hive.db.run("update tasks set progress=?, updated=? where agent_id=? and coalesce(mode,'worker')!='checklist' and status='working'", args!(format!("Working on {}", short(title.trim(), 180)), ts, aid));
        }
        if !is_owner_or_bound { let _ = hive.start_now(tid); }
        let eff_started = row["started_at"].as_i64().filter(|&v| v > 0).unwrap_or(ts);
        let eff_est = if est > 0 { est } else { row["estimated_mins"].as_i64().unwrap_or(0) };
        let elapsed_mins = (ts - eff_started).max(0) / 60_000;
        started.push(json!({"id": tid, "title": title, "status": "working", "started_at": eff_started, "estimated_mins": eff_est, "elapsed_mins": elapsed_mins}));
    }
    hive.bump();
    Ok(json!({"ok": true, "started": started}))
}

/// Promotes richer checklist deliverable(s) produced during the same `(agent_id, request_id)`
/// onto a root `direct`/`worker` task whose own `end_turn` outcome is only a brief 1-line pointer.
pub(crate) fn resolve_direct_session_deliverable(
    hive: &Hive,
    tid: i64,
    aid: i64,
    req_id: i64,
    cur_out: &str,
    cur_html: &str,
    cur_diff: &str,
    cur_controls: &str,
) -> Option<(String, String, String, String)> {
    if aid <= 0 || req_id <= 0 { return None; }
    let siblings = hive.db.all(
        "select id, title, coalesce(outcome,'') as outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json from tasks where agent_id=?1 and request_id=?2 and id!=?3 and mode='checklist' and coalesce(assignee,'agent')!='owner' and status='done' and (length(trim(coalesce(outcome,'')))>0 or length(trim(coalesce(outcome_html,'')))>0 or length(trim(coalesce(outcome_diff,'')))>0 or length(trim(coalesce(controls_json,'')))>0) order by id asc limit 12",
        args!(aid, req_id, tid),
    );
    if siblings.is_empty() { return None; }
    let (base_out, base_html, base_diff, base_ctrl) = (cur_out.trim(), cur_html.trim(), cur_diff.trim(), cur_controls.trim());
    let (mut next_out, mut next_html, mut next_diff, mut next_ctrl) = (base_out.to_string(), base_html.to_string(), base_diff.to_string(), base_ctrl.to_string());
    if siblings.len() == 1 {
        let ck = &siblings[0];
        let (co, ch, cd, cc) = (s(&ck["outcome"]).trim().to_string(), s(&ck["outcome_html"]).trim().to_string(), s(&ck["outcome_diff"]).trim().to_string(), s(&ck["controls_json"]).trim().to_string());
        if base_out.len() < 400 && co.len() > base_out.len() { next_out = co; }
        if next_html.is_empty() && !ch.is_empty() { next_html = ch; }
        if next_diff.is_empty() && !cd.is_empty() { next_diff = cd; }
        if next_ctrl.is_empty() && !cc.is_empty() { next_ctrl = cc; }
    } else {
        if base_out.len() < 400 {
            let mut parts = Vec::new();
            if !base_out.is_empty() { parts.push(base_out.to_string()); }
            for ck in &siblings {
                let co = s(&ck["outcome"]);
                let co_t = co.trim();
                if co_t.is_empty() { continue; }
                let ct = s(&ck["title"]);
                let ct_t = ct.trim();
                if !ct_t.is_empty() { parts.push(format!("### {ct_t}

{co_t}")); } else { parts.push(co_t.to_string()); }
            }
            let joined = parts.join("

");
            if joined.len() > base_out.len() { next_out = joined; }
        }
        if next_html.is_empty() { if let Some(v) = siblings.iter().rev().map(|ck| s(&ck["outcome_html"])).find(|v| !v.trim().is_empty()) { next_html = v.trim().to_string(); } }
        if next_diff.is_empty() { if let Some(v) = siblings.iter().rev().map(|ck| s(&ck["outcome_diff"])).find(|v| !v.trim().is_empty()) { next_diff = v.trim().to_string(); } }
        if next_ctrl.is_empty() { if let Some(v) = siblings.iter().rev().map(|ck| s(&ck["controls_json"])).find(|v| !v.trim().is_empty()) { next_ctrl = v.trim().to_string(); } }
    }
    if next_out != base_out || next_html != base_html || next_diff != base_diff || next_ctrl != base_ctrl {
        Some((next_out, next_html, next_diff, next_ctrl))
    } else {
        None
    }
}

/// Startup backfill promoting full checklist deliverables onto recent `direct`/`worker` tasks
/// that previously stored only a short 1-line `end_turn` pointer, preserving read state.
pub(crate) fn backfill_stub_direct_outcomes(hive: &Hive) -> usize {
    let rows = hive.db.all(
        "select d.id, d.agent_id, d.request_id, coalesce(d.outcome,'') as outcome, coalesce(d.outcome_html,'') as outcome_html, coalesce(d.outcome_diff,'') as outcome_diff, coalesce(d.controls_json,'') as controls_json from tasks d where coalesce(d.mode,'worker') in ('direct','worker') and d.status='done' and coalesce(d.agent_id,0)>0 and coalesce(d.request_id,0)>0 and length(trim(coalesce(d.outcome,'')))<400 and exists (select 1 from tasks c where c.agent_id=d.agent_id and c.request_id=d.request_id and c.id!=d.id and c.mode='checklist' and coalesce(c.assignee,'agent')!='owner' and c.status='done' and (length(trim(coalesce(c.outcome,'')))>length(trim(coalesce(d.outcome,''))) or length(trim(coalesce(c.outcome_html,'')))>0 or length(trim(coalesce(c.outcome_diff,'')))>0)) order by d.id desc limit 60",
        &[],
    );
    let mut updated = 0usize;
    for r in rows {
        let (tid, aid, rid) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), r["request_id"].as_i64().unwrap_or(0));
        if let Some((out, html, diff, ctrl)) = resolve_direct_session_deliverable(hive, tid, aid, rid, &s(&r["outcome"]), &s(&r["outcome_html"]), &s(&r["outcome_diff"]), &s(&r["controls_json"])) {
            hive.db.run(
                "update tasks set outcome=?1, outcome_html=?2, outcome_diff=?3, controls_json=?4, reviewed_at=case when coalesce(reviewed_at,0)>0 and coalesce(reviewed_at,0)>=coalesce(updated,0) then coalesce(updated,0)+1 else reviewed_at end, updated=coalesce(updated,0)+1 where id=?5",
                args!(out, html, diff, ctrl, tid),
            );
            updated += 1;
        }
    }
    updated
}

pub fn task_outcome_view_row(hive: &Hive, tid: i64, rev: i64) -> Option<Value> {
    if rev > 0 {
        hive.db.get(
            "select t.id, t.title, coalesce(r.outcome_html,'') as outcome_html, coalesce(t.view_state,'{}') as view_state from task_outcome_revisions r join tasks t on t.id=r.task_id where r.id=? and r.task_id=?",
            args!(rev, tid),
        )
    } else {
        let mut row = hive.db.get(
            "select id, agent_id, request_id, coalesce(mode,'worker') as mode, title, coalesce(outcome_html,'') as outcome_html, coalesce(view_state,'{}') as view_state from tasks where id=?",
            args!(tid),
        )?;
        if s(&row["outcome_html"]).trim().is_empty() && !matches!(s(&row["mode"]).as_str(), "checklist" | "external") {
            let (aid, rid) = (row["agent_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
            if let Some((_, html, _, _)) = resolve_direct_session_deliverable(hive, tid, aid, rid, "", "", "", "") {
                if !html.trim().is_empty() { row["outcome_html"] = json!(html); }
            }
        }
        Some(row)
    }
}

pub fn task_outcome_payload(hive: &Hive, tid: i64) -> Option<Value> {
    let mut row = hive.db.get("select id, request_id, agent_id, at, title, status, mode, quote, outcome, coalesce(outcome_html,'') as outcome_html, coalesce(outcome_diff,'') as outcome_diff, coalesce(controls_json,'') as controls_json, why, need, progress, updated, coalesce(reviewed_at,0) as reviewed_at, coalesce(depends_on,0) as depends_on, coalesce(depends_on_json,'') as depends_on_json, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id, coalesce(estimated_mins,0) as estimated_mins, coalesce(started_at,0) as started_at, coalesce(completed_at,0) as completed_at, coalesce(active_ms,0) as active_ms, coalesce(human_wait_ms,0) as human_wait_ms, coalesce(phase_changed_at,0) as phase_changed_at, coalesce(assignee,'agent') as assignee, coalesce(due_at,0) as due_at from tasks where id=?", args!(tid))?;
    let (aid, req_id) = (row["agent_id"].as_i64().unwrap_or(0), row["request_id"].as_i64().unwrap_or(0));
    let (created_at, updated_at, mode) = (row["at"].as_i64().unwrap_or(0), row["updated"].as_i64().unwrap_or(0), s(&row["mode"]));
    let mut recalled: Vec<Value> = Vec::new();
    let mut seen_rec: HashSet<(String, i64)> = Default::default();
    // Scope behavioral disclosures strictly to this exact task (never bleed 24 passive session-wide context rules into every task).
    let inf_rows = hive.db.all("select text from log where who='influence' and task_id=? order by id desc limit 20", args!(tid));
    for r in inf_rows {
        if let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) {
            for it in v["items"].as_array().or_else(|| v["influences"].as_array()).into_iter().flatten() {
                let kind = if s(&it["kind"]).eq_ignore_ascii_case("memory") { "memory" } else { "rule" };
                let rid = it["id"].as_i64().unwrap_or(0);
                if rid > 0 && seen_rec.insert((kind.into(), rid)) {
                    let (full_title, quote, created) = if kind == "rule" {
                        hive.db.get("select text, quote, at from rules where id=?", args!(rid))
                            .map(|rr| (s(&rr["text"]), s(&rr["quote"]), rr["at"].as_i64().unwrap_or(0)))
                            .unwrap_or_default()
                    } else {
                        hive.db.get("select key, title, value, updated from memory where id=?", args!(rid))
                            .map(|mr| {
                                let t = if !s(&mr["title"]).is_empty() { s(&mr["title"]) } else { s(&mr["key"]) };
                                (t, s(&mr["value"]), mr["updated"].as_i64().unwrap_or(0))
                            })
                            .unwrap_or_default()
                    };
                    let title_out = if !s(&it["title"]).trim().is_empty() { s(&it["title"]) } else { full_title };
                    recalled.push(json!({"kind":kind,"id":rid,"title":title_out,"default_action":s(&it["default_action"]),"changed_to":s(&it["changed_to"]),"quote":quote,"created_at":created,"source":"influence"}));
                }
            }
        }
    }
    recalled.truncate(12);
    let mut steps = hive.db.all(
        "select id, at, who, text from log where task_id=? and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite','context','influence') order by id desc limit 120",
        args!(tid),
    );
    if steps.is_empty() && mode == "checklist" && aid > 0 && created_at > 0 {
        let end_ts = if updated_at > created_at { updated_at + 15_000 } else { now() };
        steps = hive.db.all(
            "select id, at, who, text from log where agent_id=? and at>=? and at<=? and who in ('tool-item','tool','command','files','subagent','progress','gate','check','cite') order by id desc limit 120",
            args!(aid, created_at.saturating_sub(10_000), end_ts),
        );
    }
    steps.reverse();
    for st in &mut steps { hive_protocol::compact_log_row(st); }
    // Email-style thread lineage (RFC 5322 In-Reply-To / References equivalent).
    let follows_up_id = row["follows_up_id"].as_i64().unwrap_or(0);
    let thread_root_id = row["thread_root_id"].as_i64().unwrap_or(0);
    let effective_root = if thread_root_id > 0 { thread_root_id } else if follows_up_id > 0 { follows_up_id } else { tid };
    let thread_chain = hive.db.all(
        "select id, title, status, updated, coalesce(outcome,'') as outcome, coalesce(follows_up_id,0) as follows_up_id, coalesce(thread_root_id,0) as thread_root_id from tasks where status!='dropped' and (id=? or thread_root_id=? or follows_up_id=?) order by id asc limit 30",
        args!(effective_root, effective_root, effective_root),
    );
    let follow_ups = hive.db.all(
        "select id, title, status, updated from tasks where follows_up_id=? and status!='dropped' order by id asc limit 20",
        args!(tid),
    );
    let follows_up = if follows_up_id > 0 {
        hive.db.get("select id, title, status, updated, coalesce(outcome,'') as outcome from tasks where id=?", args!(follows_up_id))
    } else { None };
    let st = s(&row["status"]);
    if !matches!(mode.as_str(), "checklist" | "external") && st == "done" {
        if let Some((out, html, diff, ctrl)) = resolve_direct_session_deliverable(hive, tid, aid, req_id, &s(&row["outcome"]), &s(&row["outcome_html"]), &s(&row["outcome_diff"]), &s(&row["controls_json"])) {
            row["outcome"] = json!(out);
            row["outcome_html"] = json!(html);
            row["outcome_diff"] = json!(diff);
            row["controls_json"] = json!(ctrl);
        }
    }
    if s(&row["outcome"]).trim().is_empty() && matches!(st.as_str(), "needs" | "done") {
        for lr in hive.db.all("select text from log where task_id=? and who in ('agent','done') order by id desc limit 10", args!(tid)) {
            let raw = s(&lr["text"]);
            let (clean, _) = crate::hive::split_trailing_end_turn(&raw);
            if !clean.trim().is_empty() { row["outcome"] = json!(clean.trim()); break; }
        }
    }
    if st == "needs" { row["clarify"] = ops::open_clarify_for(hive, tid); }
    let mut outcome_history: Vec<Value> = hive.db
        .all("select id, at, status, why, need, outcome, outcome_html, outcome_diff from task_outcome_revisions where task_id=? order by id asc", args!(tid))
        .into_iter()
        .enumerate()
        .map(|(i, r)| json!({"id": r["id"], "rev": (i + 1) as i64, "at": r["at"], "status": s(&r["status"]), "why": s(&r["why"]), "need": s(&r["need"]), "outcome": s(&r["outcome"]), "outcome_html": s(&r["outcome_html"]), "outcome_diff": s(&r["outcome_diff"]), "is_current": false}))
        .collect();
    let (cur_out, cur_html, cur_diff) = (s(&row["outcome"]), s(&row["outcome_html"]), s(&row["outcome_diff"]));
    if !cur_out.trim().is_empty() || !cur_html.trim().is_empty() || !cur_diff.trim().is_empty() {
        let rev = (outcome_history.len() + 1) as i64;
        outcome_history.push(json!({"id": 0, "rev": rev, "at": if updated_at > 0 { updated_at } else { created_at }, "status": st, "why": s(&row["why"]), "need": s(&row["need"]), "outcome": cur_out, "outcome_html": cur_html, "outcome_diff": cur_diff, "is_current": true}));
    }
    ops::enrich_task_deps(hive, &mut row);
    crate::db::manager_autopsy::enrich_task_timing(hive, &mut row, now());
    let controls = crate::db::settings_catalog::hydrate_controls(hive, &s(&row["controls_json"]));
    row["controls"] = json!(controls);
    row["recalled"] = json!(recalled);
    row["steps"] = json!(steps);
    row["outcome_rev_count"] = json!(outcome_history.len() as i64);
    row["outcome_history"] = json!(outcome_history);
    row["thread_chain"] = json!(if thread_chain.len() > 1 { thread_chain } else { Vec::new() });
    row["follow_ups"] = json!(follow_ups);
    if let Some(fu) = follows_up { row["follows_up"] = fu; }
    Some(row)
}

/// Build the delta-first Catch-Up snapshot for a session: waiting blockers, done since `checked_log_id`,
/// live custom Workspace detection, deterministic proof + edit-staleness detection, and collapsed earlier context.
pub fn catchup_snapshot(hive: &Hive, task_id: i64) -> Result<Value, String> {
    let Some(task) = hive.db.get("select t.*, coalesce((select cast(json_extract(r.context,'$.parent_task_id') as integer) from requests r where r.id=t.request_id), 0) as parent_task_id, coalesce((select json_extract(r.context,'$.handoff_from') from requests r where r.id=t.request_id), '') as handoff_from, coalesce((select ft.title from tasks ft where ft.agent_id=t.agent_id and t.agent_id>0 and coalesce(ft.assignee,'agent')!='owner' and coalesce(ft.quote,'')!='Imported session' and ft.status!='dropped' and ft.title not like '%??%' and substr(trim(ft.title),-1)!='?' order by ft.id asc limit 1), t.title) as session_title, coalesce(a.name,'') as agent_name, coalesce(a.session_title,'') as agent_session_title, case when t.agent_id>0 then (select count(*) from tasks tc where tc.agent_id=t.agent_id and tc.status!='dropped' and coalesce(tc.assignee,'agent')!='owner') else case when coalesce(t.assignee,'agent')='owner' then 0 else 1 end end as agent_task_count, coalesce(a.role,'') as agent_role, coalesce(a.kind,'') as agent_kind, coalesce(nullif(t.model,''),nullif(a.model,''),'') as agent_model, coalesce(t.checked_at,0) as checked_at, coalesce(t.checked_log_id,0) as checked_log_id, coalesce(t.reviewed_at,0) as reviewed_at, coalesce(t.needs_is_error,0) as needs_is_error, case when length(coalesce(t.view_html,''))>0 or t.status='done' then 1 else 0 end as has_view, case when t.status='working' and a.status='idle' then 'idle' else t.status end as eff_status from tasks t left join agents a on a.id=t.agent_id where t.id=?", args!(task_id)) else { return Err("No such task.".into()); };
    let is_subagent = is_subagent_row(&task) || crate::hive::project_lead::is_secondary_project_task(hive, &task);
    let (aid, st) = (task["agent_id"].as_i64().unwrap_or(0), s(&task["eff_status"]));
    let siblings = if aid > 0 { hive.db.all("select id, title, quote, status, outcome, progress, why, need, at, updated, coalesce(checked_at,0) as checked_at, coalesce(checked_log_id,0) as checked_log_id, coalesce(reviewed_at,0) as reviewed_at from tasks where agent_id=? and coalesce(assignee,'agent')!='owner' and coalesce(quote,'')!='Imported session' and status!='dropped' order by id desc limit 40", args!(aid)) } else { vec![task.clone()] };
    let tids = session_task_ids(hive, task_id, aid);
    let in_clause = tids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let watermark_at = siblings.iter().map(|r| r["checked_at"].as_i64().unwrap_or(0)).max().unwrap_or(0).max(task["checked_at"].as_i64().unwrap_or(0));
    let watermark_log_id = siblings.iter().map(|r| r["checked_log_id"].as_i64().unwrap_or(0)).max().unwrap_or(0).max(task["checked_log_id"].as_i64().unwrap_or(0));
    let mut logs = hive.db.all(&format!("select id, at, task_id, who, text from log where task_id in ({in_clause}) and who not in ('orchestrator input','session configuration','tool result','monitor') order by id desc limit 1200"), &[]);
    let latest_log_id = { logs.reverse(); logs.last().and_then(|r| r["id"].as_i64()).unwrap_or(watermark_log_id) };
    // Natural baseline when never explicitly checked: anchor to the latest owner reply before the latest update,
    // or else to the latest completion burst (15-min window) so Catch-Up never dumps 40 old historical tasks.
    let latest_done_at = siblings.iter().filter(|r| s(&r["status"]) == "done").map(|r| r["updated"].as_i64().unwrap_or(0)).max().unwrap_or(0);
    let latest_activity_at = latest_done_at.max(logs.iter().filter(|r| matches!(s(&r["who"]).as_str(), "agent" | "done" | "needs you" | "handoff")).map(|r| r["at"].as_i64().unwrap_or(0)).max().unwrap_or(0));
    let last_owner_log = logs.iter().rev().find(|r| s(&r["who"]) == "owner" && (latest_activity_at == 0 || r["at"].as_i64().unwrap_or(0) <= latest_activity_at));
    let (eff_at, eff_log_id, baseline_kind) = if watermark_at > 0 {
        (watermark_at, watermark_log_id, "checked")
    } else if let Some(ol) = last_owner_log {
        (ol["at"].as_i64().unwrap_or(0), ol["id"].as_i64().unwrap_or(0), "latest")
    } else if latest_done_at > 0 {
        (latest_done_at.saturating_sub(15 * 60_000), 0, "latest")
    } else {
        (0, 0, "latest")
    };
    let (mut done_since, mut done_earlier, mut active_tasks, mut all_tasks, mut seen_out) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), HashSet::new());
    for sb in &siblings {
        let (sst, out, prog, upd) = (s(&sb["status"]), ops::summary_text(&s(&sb["outcome"])).trim().to_string(), ops::summary_text(&s(&sb["progress"])).trim().to_string(), sb["updated"].as_i64().unwrap_or(0));
        let is_new = if eff_at > 0 { upd >= eff_at } else { true };
        let rv = json!({"id": sb["id"], "title": s(&sb["title"]), "status": sst, "outcome": short(&out, 400), "progress": short(&prog, 220), "updated": upd, "is_new": is_new});
        all_tasks.push(rv.clone());
        if sst == "done" {
            if !out.is_empty() { seen_out.insert(out.chars().take(60).collect::<String>().to_ascii_lowercase()); }
            if is_new { done_since.push(rv); } else { done_earlier.push(rv); }
        } else { active_tasks.push(rv); }
    }
    let (mut updates_since, mut updates_earlier, mut prog_fb, mut files_since, mut files_all, mut checks_list, mut inf_since, mut inf_all, mut subs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut sf_s, mut sf_a, mut seen_sub) = (HashSet::new(), HashSet::new(), HashSet::new());
    let (mut last_file_lid, mut last_chk_lid, mut chk_ok, mut chk_bad, mut tool_steps) = (0i64, 0i64, 0i64, 0i64, 0i64);
    let (mut latest_diff, mut latest_live) = (String::new(), String::new());
    for r in &logs {
        let (lid, at, who, raw) = (r["id"].as_i64().unwrap_or(0), r["at"].as_i64().unwrap_or(0), s(&r["who"]), s(&r["text"]));
        let is_new = if eff_log_id > 0 { lid > eff_log_id } else if eff_at > 0 { at >= eff_at } else { true };
        match who.as_str() {
            "files" => {
                if lid > last_file_lid { last_file_lid = lid; }
                for f in raw.lines().map(str::trim).filter(|x| !x.is_empty()) {
                    if sf_a.insert(f.to_string()) { files_all.push(f.to_string()); }
                    if is_new && sf_s.insert(f.to_string()) { files_since.push(f.to_string()); }
                }
            }
            "diff" if !raw.trim().is_empty() => latest_diff = short(raw.trim(), 120),
            "check" => {
                if lid > last_chk_lid { last_chk_lid = lid; }
                let pass = raw.to_ascii_lowercase().starts_with("pass");
                if pass { chk_ok += 1; } else { chk_bad += 1; }
                checks_list.push(json!({"at": at, "pass": pass, "text": short(raw.trim(), 160), "is_new": is_new}));
            }
            "tool" | "tool-item" | "command" => {
                if is_new { tool_steps += 1; }
                let c = ops::summary_text(&raw); if !c.trim().is_empty() { latest_live = short(c.trim(), 160); }
            }
            "subagent" => {
                if is_new { tool_steps += 1; }
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    let k = if s(&v["id"]).is_empty() { format!("s-{lid}") } else { s(&v["id"]) };
                    if seen_sub.insert(k.clone()) { subs.push(json!({"id":k,"name":if s(&v["name"]).is_empty(){"Subagent".into()}else{s(&v["name"])},"status":if s(&v["status"]).is_empty(){"working".into()}else{s(&v["status"])},"summary":short(&s(&v["summary"]),180),"at":at})); }
                }
            }
            "influence" => {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    for it in v["influences"].as_array().or_else(|| v["items"].as_array()).into_iter().flatten() {
                        let e = json!({"kind":s(&it["kind"]),"id":it["id"].as_i64().unwrap_or(0),"title":s(&it["title"]),"default_action":s(&it["default_action"]),"changed_to":s(&it["changed_to"]),"at":at,"is_new":is_new});
                        if is_new { inf_since.push(e.clone()); }
                        inf_all.push(e);
                    }
                }
            }
            "agent" | "done" | "needs you" | "handoff" => {
                let txt = clean_milestone(&raw);
                if !txt.is_empty() && !seen_out.contains(&txt.chars().take(60).collect::<String>().to_ascii_lowercase()) {
                    let row = json!({"id": lid, "at": at, "who": who, "text": txt});
                    if is_new { updates_since.push(row); } else { updates_earlier.push(row); }
                }
            }
            "progress" => {
                let txt = clean_milestone(&raw);
                if !txt.is_empty() { latest_live = short(&txt, 180); if is_new { prog_fb.push(json!({"id": lid, "at": at, "who": "progress", "text": txt})); } }
            }
            _ => {}
        }
    }
    if updates_since.is_empty() && done_since.is_empty() && !prog_fb.is_empty() { updates_since = prog_fb.into_iter().rev().take(3).rev().collect(); }
    else if updates_since.len() > 4 { updates_since = updates_since.into_iter().rev().take(4).rev().collect(); }
    if updates_earlier.len() > 8 { updates_earlier = updates_earlier.into_iter().rev().take(8).rev().collect(); }
    if checks_list.len() > 8 { checks_list = checks_list.into_iter().rev().take(8).rev().collect(); }
    // Detect whether this session has a genuine custom interactive Workspace HTML (e.g. covers/audio/studio)
    let mut custom_html = s(&task["view_html"]);
    let mut custom_rev = task["view_rev"].as_i64().unwrap_or(0);
    if aid > 0 {
        let cur_upd = task["updated"].as_i64().unwrap_or(0);
        if let Some(fresher) = hive.db.get("select view_html, view_rev, updated from tasks where agent_id=? and length(trim(coalesce(view_html,'')))>0 and status!='dropped' order by updated desc, id desc limit 1", args!(aid)) {
            if custom_html.trim().is_empty() || fresher["updated"].as_i64().unwrap_or(0) > cur_upd {
                custom_html = s(&fresher["view_html"]);
                custom_rev = custom_rev.max(fresher["view_rev"].as_i64().unwrap_or(0));
            }
        }
    }
    let has_custom_view = !custom_html.trim().is_empty();
    let vst: Value = serde_json::from_str(&s(&task["view_state"])).unwrap_or(Value::Null);
    let custom_has_clarify = has_custom_view && (vst["has_clarify"] == true || custom_html.contains("kind:'clarify'") || custom_html.contains("kind:\"clarify\"") || custom_html.contains("\"clarify\""));
    let approvals = hive.db.all(&format!("select id, tool, summary, detail as reason, at from approvals where status='pending' and task_id in ({in_clause}) order by id desc limit 6"), &[]);
    let is_err = ops::is_needs_error_row(&task);
    let waiting = if st == "needs" {
        let clarify = if is_err { Value::Null } else { ops::open_clarify_for(hive, task_id) };
        let opts = clarify["options"].as_array().cloned().unwrap_or_default();
        let fields = clarify["fields"].as_array().cloned().unwrap_or_default();
        let prompt = {
            let cq = s(&clarify["question"]);
            let nd = s(&task["need"]);
            let wh = s(&task["why"]);
            if !cq.trim().is_empty() { cq } else if !nd.trim().is_empty() { nd } else { wh }
        };
        let why_raw = s(&task["why"]);
        let why = if text_overlaps_heavily(&prompt, &why_raw) { String::new() } else { why_raw };
        let mut w = json!({"is_error": is_err, "why": why, "need": prompt, "options": opts});
        if !fields.is_empty() { w["fields"] = json!(fields); }
        Some(w)
    } else { None };
    let queue = board_queue(hive);
    let q_idx = if is_subagent { None } else { queue.iter().position(|q| q["id"].as_i64() == Some(task_id) || (aid > 0 && q["agent_id"].as_i64() == Some(aid))) };
    let prev_id = q_idx.and_then(|i| i.checked_sub(1).and_then(|j| queue.get(j))).and_then(|x| x["id"].as_i64()).unwrap_or(0);
    let next_id = if is_subagent { 0 } else { q_idx.and_then(|i| queue.get(i + 1)).and_then(|x| x["id"].as_i64()).unwrap_or_else(|| queue.iter().find(|x| x["id"].as_i64() != Some(task_id) && (aid == 0 || x["agent_id"].as_i64() != Some(aid))).and_then(|x| x["id"].as_i64()).unwrap_or(0)) };
    let proj = s(&task["project"]);
    let p_lbl = hive.db.get("select title from projects where lower(slug)=lower(?)", args!(proj.clone())).map(|r| s(&r["title"])).unwrap_or_default();
    let derived = crate::hive::session_naming::resolve_agent_session_title(&s(&task["agent_session_title"]), &s(&task["session_title"]), &proj, &p_lbl, task["agent_task_count"].as_i64().unwrap_or(1));
    let cur_step = if st == "needs" { String::new() } else {
        let p = ops::summary_text(&s(&task["progress"])).trim().to_string();
        if !p.is_empty() && !p.to_ascii_lowercase().starts_with("[blocked]") { short(&p, 180) } else { latest_live }
    };
    let mut snap = json!({
        "task_id": task_id, "agent_id": aid,
        "title": if derived.is_empty() { s(&task["title"]) } else { derived }, "task_title": s(&task["title"]),
        "project": proj, "status": st, "harness": harness_label(&task), "model": s(&task["agent_model"]), "updated": task["updated"],
        "has_view": task["has_view"].as_i64().unwrap_or(0) > 0, "has_custom_view": has_custom_view, "custom_has_clarify": custom_has_clarify, "view_rev": custom_rev,
        "reviewed_at": task["reviewed_at"], "checked_at": watermark_at, "checked_log_id": watermark_log_id,
        "baseline_kind": baseline_kind, "baseline_at": eff_at, "latest_done_at": latest_done_at,
        "latest_log_id": latest_log_id, "has_unread": !is_subagent && (latest_log_id > watermark_log_id || (st == "done" && task["reviewed_at"].as_i64().unwrap_or(0) < task["updated"].as_i64().unwrap_or(1).max(1)) || st == "needs"),
        "outcome": ops::summary_text(&s(&task["outcome"])).trim().to_string(), "current_step": cur_step, "waiting": waiting, "approvals": approvals,
        "done_since": done_since, "updates_since": updates_since, "done_earlier": done_earlier, "updates_earlier": updates_earlier,
        "active_tasks": active_tasks, "all_tasks": all_tasks, "tool_steps_since": tool_steps,
        "proof": {"files_since": files_since, "files_all": files_all, "diff": latest_diff, "checks_passed": chk_ok, "checks_failed": chk_bad, "checks": checks_list, "stale_after_edit": last_file_lid > 0 && last_file_lid > last_chk_lid},
        "influences_since": inf_since, "influences_all": inf_all, "subagents": subs,
        "queue": {"pos": q_idx.map(|i| i + 1).unwrap_or(1), "total": queue.len(), "prev_id": prev_id, "next_id": next_id}, "now": now()
    });
    snap["is_subagent"] = json!(is_subagent);
    snap["parent_task_id"] = json!(task["parent_task_id"].as_i64().unwrap_or(0));
    crate::db::manager_autopsy::enrich_target_from_task(hive, &task, &mut snap, now());
    Ok(snap)
}

fn set_session_watermark(hive: &Hive, task_id: i64, checked_at: i64, checked_log_id: i64, reviewed: Option<i64>) {
    let aid = hive.db.get("select agent_id from tasks where id=?", args!(task_id)).and_then(|r| r["agent_id"].as_i64()).unwrap_or(0);
    let in_clause = session_task_ids(hive, task_id, aid).iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    if let Some(rv) = reviewed { hive.db.run(&format!("update tasks set checked_at=?, checked_log_id=?, reviewed_at=case when status='done' and (?=0 or updated<=?) then ? else reviewed_at end where id in ({in_clause})"), args!(checked_at, checked_log_id, rv, rv, rv)); }
    else { hive.db.run(&format!("update tasks set checked_at=?, checked_log_id=? where id in ({in_clause})"), args!(checked_at, checked_log_id)); }
    hive.bump();
}

pub fn handle_catchup_action(hive: &Arc<Hive>, url_task_id: i64, body: &Value) -> Result<Value, String> {
    let tid = body["task_id"].as_i64().filter(|&n| n > 0).unwrap_or(url_task_id);
    match s(&body["kind"]).trim() {
        "switch" => {
            let target = body["target_id"].as_i64().filter(|&n| n > 0).ok_or("Missing target_id.")?;
            Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, target)?}))
        }
        "mark_caught_up" => {
            let snap = catchup_snapshot(hive, tid)?;
            let (ts, log_id, is_done, next_id) = (now(), body["log_id"].as_i64().unwrap_or(0).max(snap["latest_log_id"].as_i64().unwrap_or(0)), s(&snap["status"]) == "done", snap["queue"]["next_id"].as_i64().unwrap_or(0));
            let review = is_done && body["also_review"] == true;
            if review && body["review_updated"].is_number() && body["review_updated"] != snap["updated"] {
                return Err("This result changed. Review it again.".into());
            }
            set_session_watermark(hive, tid, ts, log_id, review.then(|| snap["updated"].as_i64().unwrap_or(ts).max(1)));
            let advance = body["advance"].as_bool().unwrap_or(false);
            if advance && next_id > 0 && next_id != tid { Ok(json!({"ok": true, "checked_at": ts, "checked_log_id": log_id, "next_task_id": next_id, "snapshot": catchup_snapshot(hive, next_id)?})) }
            else { Ok(json!({"ok": true, "checked_at": ts, "checked_log_id": log_id, "close": advance, "snapshot": catchup_snapshot(hive, tid)?})) }
        }
        "keep_unread" => {
            let is_done = hive.db.get("select status from tasks where id=?", args!(tid)).is_some_and(|r| s(&r["status"]) == "done");
            set_session_watermark(hive, tid, body["prev_checked_at"].as_i64().unwrap_or(0), body["prev_checked_log_id"].as_i64().unwrap_or(0), is_done.then_some(0));
            Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, tid)?}))
        }
        "steer" => {
            let text = s(&body["text"]).trim().to_string();
            if text.is_empty() { return Err("Say what to steer or reply.".into()); }
            hive.message_task(tid, 0, &text, "owner")?;
            let _ = set_draft(hive, &format!("catchup:{tid}"), "");
            let latest = catchup_snapshot(hive, tid)?["latest_log_id"].as_i64().unwrap_or(0);
            set_session_watermark(hive, tid, now(), latest, None);
            Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, tid)?}))
        }
        "clarify" => {
            ops::answer_clarification(hive, tid, body)?;
            let _ = set_draft(hive, &format!("catchup:{tid}"), "");
            let latest = catchup_snapshot(hive, tid)?["latest_log_id"].as_i64().unwrap_or(0);
            set_session_watermark(hive, tid, now(), latest, None);
            Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, tid)?}))
        }
        k @ ("approve" | "deny") => {
            let aid = s(&body["approval_id"]);
            if aid.is_empty() { return Err("Missing approval_id.".into()); }
            ops::decide_approval(hive, &aid, &json!({"action": if k == "approve" { "approve" } else { "deny" }, "scope": s(&body["scope"])}))?;
            let latest = catchup_snapshot(hive, tid)?["latest_log_id"].as_i64().unwrap_or(0);
            set_session_watermark(hive, tid, now(), latest, None);
            Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, tid)?}))
        }
        "pause" => { hive.pause_task(tid)?; Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, tid)?})) }
        "resume" => { hive.resume_task(tid)?; Ok(json!({"ok": true, "snapshot": catchup_snapshot(hive, tid)?})) }
        other => Err(format!("Unknown catch-up action '{other}'.")),
    }
}

pub fn render_catchup_html(snap: &Value) -> String {
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    CATCHUP_HTML.replace("/*catchup*/{}", &init)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::Engine;

    #[test]
    fn drafts_influences_and_decision_banner_reload_work_end_to_end() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        // 1. Drafts save, retrieve, clear
        assert_eq!(get_drafts(&hive.db), json!({}));
        set_draft(&hive, "planner:steer", "Move workout to 6pm").unwrap();
        assert_eq!(s(&get_drafts(&hive.db)["planner:steer"]), "Move workout to 6pm");
        set_draft(&hive, "planner:steer", "").unwrap();
        assert!(get_drafts(&hive.db).get("planner:steer").is_none());

        // 2. Contrastive influences unify rules, memories, Chat (`items`), Usage Inspector (`influences`), and KB cards
        let rid = ops::add_rule(&hive, "Use dark mode only", "dark mode only", "").unwrap();
        let _ = crate::memory::save_profile(&hive.db, "food.dinner", "Prefers Panera").unwrap();
        let mid = hive.db.get("select id from memory where key='food.dinner'", &[]).unwrap()["id"].as_i64().unwrap();
        let aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('antigravity:s1','external','antigravity','working',?)", args!(now()));
        let tid = hive.db.run("insert into tasks(title,quote,status,agent_id,view_html,view_rev,why,need,at,updated) values('Podcast','Podcast','needs',?,?,1,'Need email','Pick email',?,?)", args!(aid, "<canvas></canvas><button onclick=\"hive.action({kind:'clarify',choice:'team'})\">Team</button>", now(), now()));
        let rec = record_influences(&hive, aid, tid, "end_task", &[
            json!({"kind":"rule","id":rid,"default_action":"Used light card","changed_to":"Kept pure dark #14110F"}),
            json!({"kind":"memory","id":mid,"default_action":"Random dinner","changed_to":"Panera Rapid Pick-Up"}),
        ]);
        assert_eq!(rec["recorded"].as_i64(), Some(2));
        let row = hive.db.get("select text from log where task_id=? and who='influence' order by id desc limit 1", args!(tid)).unwrap();
        let parsed: Value = serde_json::from_str(&s(&row["text"])).unwrap();
        assert_eq!((parsed["items"].as_array().unwrap().len(), parsed["influences"].as_array().unwrap().len()), (2, 2));
        assert_eq!(s(&ops::telemetry_usage(&hive, "rule", rid)["events"][0]["changed_to"]), "Kept pure dark #14110F");
        assert_eq!(s(&ops::telemetry_usage(&hive, "memory", mid)["events"][0]["changed_to"]), "Panera Rapid Pick-Up");
        assert_eq!(s(&memory_influences_map(&hive)[&mid][0]["changed_to"]), "Panera Rapid Pick-Up");

        // 3. Per-task clarification isolation (never leak or unlock sibling needs tasks) + custom clarify skip + no duplicate owner note
        let sib = hive.db.run("insert into tasks(title,quote,status,agent_id,why,need,at,updated) values('Sibling','Sibling','needs',?,'Need choice','Pick option',?,?)", args!(aid, now(), now()));
        ops::save_clarification(&hive, tid, "Need email", "Pick account", &json!([{"label":"Club","recommended":true},{"label":"Personal"}]));
        assert!(ops::open_clarify_for(&hive, sib).is_null(), "open_clarify_for must never leak sibling clarify options onto another task");
        assert_eq!(ops::open_clarify_for(&hive, tid)["options"].as_array().map(Vec::len), Some(2));
        let trow = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
        assert!(!task_view_with_summary(&hive, &trow).contains("id=\"hive-decision\""));
        ops::save_clarification(&hive, sib, "Need choice", "Pick option", &json!([{"label":"Alpha","recommended":true},{"label":"Beta"}]));
        let _ = ops::answer_clarification(&hive, sib, &json!({"choice":"Alpha","note":"Alpha"})).unwrap();
        let owner_msg = hive.db.get("select text from log where task_id=? and who='owner' order by id desc limit 1", args!(sib)).map(|r| s(&r["text"])).unwrap_or_default();
        assert!(owner_msg.contains("Alpha") && !owner_msg.contains("Additional owner note:"));
        let sib_after = hive.db.get("select status, why, need from tasks where id=?", args!(sib)).unwrap();
        assert_eq!((s(&sib_after["status"]).as_str(), sib_after["why"].is_null(), sib_after["need"].is_null(), ops::open_clarify_for(&hive, sib).is_null()), ("working", true, true, true));
        // Sibling `tid` MUST remain untouched (`needs`, original why/need, open clarify options intact).
        let tid_still = hive.db.get("select status, why, need from tasks where id=?", args!(tid)).unwrap();
        assert_eq!((s(&tid_still["status"]).as_str(), s(&tid_still["why"]).as_str(), s(&tid_still["need"]).as_str(), ops::open_clarify_for(&hive, tid)["options"].as_array().map(Vec::len)), ("needs", "Need email", "Pick email", Some(2)));
        let _ = ops::answer_clarification(&hive, tid, &json!({"choice":"Club","note":"Club"})).unwrap();
        let trow2 = hive.db.get("select status, view_rev from tasks where id=?", args!(tid)).unwrap();
        assert_eq!(s(&trow2["status"]), "working");
        assert!(trow2["view_rev"].as_i64().unwrap_or(0) >= 2);
        let _ = ops::report_progress(&hive, ops::Actor { agent_id: aid, task_id: tid, role: ops::Role::Worker }, "blocked", "Need iPad", "Find My ON").unwrap();
        assert_eq!(hive.db.get("select count(*) as n from log where task_id=? and who='worker' and text like '%blocker:%'", args!(tid)).and_then(|r| r["n"].as_i64()), Some(0));

        // 4. Catch-Up delta engine: watermark advance, queue shrinking, natural baseline, markdown stripping, stale edit detection
        hive.log(aid, tid, 0, "files", "cloud/server/db/catchup_view.rs");
        hive.log(aid, tid, 0, "check", "pass: cargo test");
        hive.log(aid, tid, 0, "agent", "### 1. Built **delta** `engine`.");
        hive.log(aid, tid, 0, "tool-item", "git diff");
        let s1 = catchup_snapshot(&hive, tid).unwrap();
        assert_eq!((s1["updates_since"].as_array().unwrap().len(), s1["tool_steps_since"].as_i64(), s1["proof"]["stale_after_edit"].as_bool(), s1["has_custom_view"].as_bool()), (1, Some(1), Some(false), Some(true)));
        assert!(!s(&s1["updates_since"][0]["text"]).contains("###") && !s(&s1["updates_since"][0]["text"]).contains("**"));
        assert_eq!(s1["queue"]["total"].as_u64(), Some(1));
        let cu = handle_catchup_action(&hive, tid, &json!({"kind":"mark_caught_up","advance":true})).unwrap();
        assert!(cu["checked_log_id"].as_i64().unwrap() > 0 && cu["close"] == json!(true));
        let s2 = catchup_snapshot(&hive, tid).unwrap();
        assert_eq!((s2["updates_since"].as_array().unwrap().len(), s2["updates_earlier"].as_array().unwrap().len(), s2["queue"]["total"].as_u64()), (0, 1, Some(0)));
        hive.log(aid, tid, 0, "files", "cloud/server/api/mod.rs");
        hive.log(aid, tid, 0, "agent", "Wired catch-up routes.");
        let s3 = catchup_snapshot(&hive, tid).unwrap();
        assert_eq!((s3["has_unread"].as_bool(), s3["updates_since"].as_array().unwrap().len(), s3["proof"]["stale_after_edit"].as_bool(), s3["queue"]["total"].as_u64()), (Some(true), 1, Some(true), Some(1)));
        let _ = handle_catchup_action(&hive, tid, &json!({"kind":"keep_unread","prev_checked_at":0,"prev_checked_log_id":0})).unwrap();
        assert_eq!(catchup_snapshot(&hive, tid).unwrap()["updates_since"].as_array().unwrap().len(), 2);
        let html = render_catchup_html(&s3);
        assert!(html.contains("cu-body") && html.contains("data-draft=") && !html.contains("Tasks (") && !html.contains("#fff"));

        // 5. Subagents (parent_task_id > 0, handoff_from, or role/mode=subagent) NEVER enter Ready to Review / Reviewed & Next queues.
        let req_sub1 = hive.db.run("insert into requests(text,node,context,at) values('Audit child','vm',?,?)", args!(json!({"parent_task_id": tid}).to_string(), now()));
        let sub_aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('Audit Child','worker','antigravity','idle',?)", args!(now()));
        let sub_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,outcome,at,updated,reviewed_at) values(?,'Deep Audit Subagent','audit','done',?,'Audited',?,?,0)", args!(req_sub1, sub_aid, now(), now()));
        let req_sub2 = hive.db.run("insert into requests(text,node,context,at) values('Handoff child','vm',?,?)", args!(json!({"handoff_from":"antigravity:s1"}).to_string(), now()));
        let sub_tid2 = hive.db.run("insert into tasks(request_id,title,quote,status,outcome,at,updated,reviewed_at) values(?,'Handoff Subagent','handoff','done','Done',?,?,0)", args!(req_sub2, now(), now()));
        let q_after = board_queue(&hive);
        assert!(q_after.iter().all(|q| q["id"].as_i64() != Some(sub_tid) && q["id"].as_i64() != Some(sub_tid2)), "subagents must never enter review/catchup queue: {q_after:?}");
        let sub_snap = catchup_snapshot(&hive, sub_tid).unwrap();
        assert_eq!((sub_snap["is_subagent"].as_bool(), sub_snap["has_unread"].as_bool(), sub_snap["queue"]["next_id"].as_i64()), (Some(true), Some(false), Some(0)));
        let adv = handle_catchup_action(&hive, tid, &json!({"kind":"mark_caught_up","advance":true})).unwrap();
        assert!(adv["next_task_id"].as_i64().unwrap_or(0) == 0 && adv["close"] == json!(true), "advancing past parent must never land on subagent: {adv}");
    }

    #[test]
    fn end_tasks_pause_requires_options_persists_outcome_and_legacy_fallback_returns_full_proposal() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let rid = hive.db.run("insert into requests(text, node, context, status, at) values('Review redesign plan, build API, and deploy UI','mac','{}','done',?)", args!(now()));
        let root_tid = hive.add_task(rid, &json!({"title":"Session root","quote":"Review redesign plan, build API, and deploy UI","nodes":["vm"],"mode":"direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Session root','working',?,?)", args!(root_tid, now(), now()));
        hive.db.run("update tasks set agent_id=? where id=?", args!(aid, root_tid));
        let add_t = |title: &str| serde_json::from_str::<Value>(&s(&hive.tool_inner("add_tasks", &json!({"title":title,"quote":title}), aid, root_tid).unwrap())).unwrap()["tasks"][0]["id"].as_i64().unwrap();
        let (t_pause, t_prereq, t_dep) = (add_t("Review redesign plan"), add_t("Build API"), add_t("Deploy UI"));

        // 1. Missing or empty options on done=false without depends_on is deterministically rejected.
        for bad_opts in [Value::Null, json!([]), json!([{"label": "   "}])] {
            let err = hive.tool_inner("end_tasks", &json!({"task":t_pause,"done":false,"why":"Need approval","need":"Approve redesign?","options":bad_opts}), aid, root_tid).unwrap_err();
            assert!(err.contains("done=false without depends_on") && err.contains("clickable options") && err.contains("outcome"), "got: {err}");
        }

        // 2. Providing outcome + options succeeds, auto-marks first recommended, and /outcome returns full proposal + clarify.options.
        let proposal = "## Full Redesign Proposal\n\n- Replace upload widget\n- Add keyboard navigation\n- Keep zero breaking changes";
        hive.tool_inner("end_tasks", &json!({"task":t_pause,"done":false,"why":"Ready for owner sign-off","need":"Approve this plan?","outcome":proposal,"outcome_diff":"--- a/app.js\n+++ b/app.js\n@@ -1 +1 @@\n-a()\n+b()\n","options":[{"label":"Approve & build","detail":"Start implementation"},{"label":"Request edits"}]}), aid, root_tid).unwrap();
        let out = task_outcome_payload(&hive, t_pause).unwrap();
        assert_eq!((s(&out["status"]), s(&out["outcome"]), out["clarify"]["options"].as_array().map(Vec::len), out["clarify"]["options"][0]["recommended"].as_bool()), ("needs".into(), proposal.into(), Some(2), Some(true)));
        assert!(s(&out["outcome_diff"]).contains("+b()"));

        // 3. done=false with depends_on enters waiting_on WITHOUT requiring options and unblocks when prereq finishes.
        hive.tool_inner("end_tasks", &json!({"task":t_dep,"done":false,"depends_on":[t_prereq],"why":"Waiting on API"}), aid, root_tid).unwrap();
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "waiting_on");
        hive.tool_inner("end_tasks", &json!({"task":t_prereq,"done":true,"outcome":"API ready"}), aid, root_tid).unwrap();
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(t_dep)).unwrap()["status"]), "working");

        // 4. Legacy needs task with empty tasks.outcome + 3,000-char log(who='agent') returns the FULL 3,000-char proposal.
        let legacy_tid = hive.db.run("insert into tasks(request_id,title,quote,status,agent_id,outcome,why,need,progress,at,updated) values(?,'Legacy Proposal','Plan','needs',?,'','Need sign-off','Approve?','<input type=\"fil',?,?)", args!(rid, aid, now(), now()));
        let long_prop = format!("## Detailed Architecture\n\n{}", "Section details for proposal review. ".repeat(85).trim());
        assert!(long_prop.len() > 3000);
        hive.log(aid, legacy_tid, 0, "agent", &format!("{long_prop}\n{{\"done\":false,\"why\":\"Need sign-off\",\"need\":\"Approve?\"}}"));
        let legacy_out = task_outcome_payload(&hive, legacy_tid).unwrap();
        assert_eq!(s(&legacy_out["outcome"]), long_prop);

        // 5. Bug 1 + Bug 3 regression: start_tasks refreshes root progress; checklist clarification mid-turn clears stale progress and wakes worker without swallowing or hijacking agents.task_id; resume_working preserves unanswered owner replies.
        hive.db.run("update tasks set status='working', progress='[working] 30m stale progress' where id=?", args!(root_tid));
        start_tasks_batch(&hive, &json!({"task": t_prereq})).unwrap();
        assert_eq!(s(&hive.db.get("select progress from tasks where id=?", args!(root_tid)).unwrap()["progress"]), "Working on Build API");
        ops::answer_clarification(&hive, t_pause, &json!({"option_index": 0, "choice": "Approve & build"})).unwrap();
        assert_eq!((s(&hive.db.get("select progress from tasks where id=?", args!(root_tid)).unwrap()["progress"]), s(&hive.db.get("select status from tasks where id=?", args!(t_pause)).unwrap()["status"]), hive.db.get("select task_id from agents where id=?", args!(aid)).unwrap()["task_id"].as_i64()), (String::new(), "working".into(), Some(root_tid)));
        assert!(hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]).contains("Clarification selected: Approve & build")));
        hive.resume_working();
        assert!(hive.db.get("select text from log where agent_id=? and who='model input' order by id desc limit 1", args!(aid)).is_some_and(|r| s(&r["text"]).contains("Clarification selected: Approve & build")));
    }

    #[test]
    fn answering_one_clarification_or_followup_or_approval_never_unlocks_sibling_waiting_tasks() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        // 1. External session: answering T1 leaves sibling T2 (with options) and T3 (no options) 100% intact, and open_clarify_for never leaks T2's options onto T3.
        let ext_aid = hive.db.run("insert into agents(name,role,kind,status,updated) values('antigravity:iso-1','external','antigravity','idle',?)", args!(now()));
        let t1 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task One','Q1','external','needs',?,'Need path 1','Pick route 1?','[blocked] Pick route 1?',?,?)", args!(ext_aid, now(), now()));
        let t2 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task Two','Q2','external','needs',?,'Need path 2','Pick route 2?','[blocked] Pick route 2?',?,?)", args!(ext_aid, now(), now()));
        let t3 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Task Three','Q3','external','needs',?,'Need free reply','Paste token?','[blocked] Paste token?',?,?)", args!(ext_aid, now(), now()));
        ops::save_clarification(&hive, t1, "Need path 1", "Pick route 1?", &json!([{"label":"Route 1A","recommended":true},{"label":"Route 1B"}]));
        ops::save_clarification(&hive, t2, "Need path 2", "Pick route 2?", &json!([{"label":"Route 2A","recommended":true},{"label":"Route 2B"}]));
        assert!(ops::open_clarify_for(&hive, t3).is_null(), "open_clarify_for must never leak sibling clarify options onto another task");
        ops::answer_clarification(&hive, t1, &json!({"option_index": 0})).unwrap();
        let r1 = hive.db.get("select status, why, need, progress from tasks where id=?", args!(t1)).unwrap();
        let r2 = hive.db.get("select status, why, need, progress from tasks where id=?", args!(t2)).unwrap();
        let r3 = hive.db.get("select status, why, need from tasks where id=?", args!(t3)).unwrap();
        assert_eq!((s(&r1["status"]).as_str(), r1["why"].is_null(), r1["need"].is_null(), s(&r1["progress"]).as_str(), ops::open_clarify_for(&hive, t1).is_null()), ("working", true, true, "", true));
        assert_eq!((s(&r2["status"]).as_str(), s(&r2["why"]).as_str(), s(&r2["need"]).as_str(), ops::open_clarify_for(&hive, t2)["options"].as_array().map(Vec::len)), ("needs", "Need path 2", "Pick route 2?", Some(2)));
        assert_eq!((s(&r3["status"]).as_str(), s(&r3["why"]).as_str(), s(&r3["need"]).as_str()), ("needs", "Need free reply", "Paste token?"));

        // 2. Follow-up redirect on external tasks: messaging selectedChat (T2) with follow-up targeting T4 (mode='external') redirects cleanly to T4 and leaves T2 untouched in needs.
        let t4 = hive.db.run("insert into tasks(title,quote,mode,status,agent_id,why,need,progress,at,updated) values('Deploy Staging Build','Q4','external','needs',?,'Need region','Pick region?','[blocked] Pick region?',?,?)", args!(ext_aid, now(), now()));
        ops::save_clarification(&hive, t4, "Need region", "Pick region?", &json!([{"label":"US-West","recommended":true},{"label":"EU-Central"}]));
        hive.message_task_with_followup(t2, 0, "> Follow up on \"Deploy Staging Build\"\n\nUse US-West", "owner", 0).unwrap();
        let r2_after_fu = hive.db.get("select status, why, need from tasks where id=?", args!(t2)).unwrap();
        let r4_after_fu = hive.db.get("select status, why, need from tasks where id=?", args!(t4)).unwrap();
        assert_eq!((s(&r2_after_fu["status"]).as_str(), s(&r2_after_fu["why"]).as_str(), s(&r2_after_fu["need"]).as_str(), ops::open_clarify_for(&hive, t2)["options"].as_array().map(Vec::len)), ("needs", "Need path 2", "Pick route 2?", Some(2)));
        assert_eq!((s(&r4_after_fu["status"]).as_str(), r4_after_fu["why"].is_null(), r4_after_fu["need"].is_null(), ops::open_clarify_for(&hive, t4).is_null()), ("working", true, true, true));
        assert!(hive.db.get("select to_task, text from messages where to_agent=? and kind='inbox' order by id desc limit 1", args!(ext_aid)).is_some_and(|m| m["to_task"].as_i64() == Some(t4) && s(&m["text"]).contains(&format!("task #{t4}"))));

        // 3. Internal worker: answering checklist C1 leaves BOTH sibling checklist C2 AND waiting root_tid intact in needs.
        let rid = hive.db.run("insert into requests(text, node, context, status, at) values('Multi','mac','{}','done',?)", args!(now()));
        let root = hive.add_task(rid, &json!({"title":"Root task","quote":"Multi","nodes":["vm"],"mode":"direct"}));
        let aid = hive.db.run("insert into agents(task_id, kind, role, name, status, at, updated) values(?,'antigravity','worker','Root','idle',?,?)", args!(root, now(), now()));
        hive.db.run("update tasks set agent_id=?, status='needs', why='Root wait', need='Confirm root?' where id=?", args!(aid, root));
        ops::save_clarification(&hive, root, "Root wait", "Confirm root?", &json!([{"label":"Yes root","recommended":true}]));
        let c1 = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,at,updated) values(?,'Check 1','C1','checklist','needs',?,'Need C1','Approve C1?',?,?)", args!(rid, aid, now(), now()));
        let c2 = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,at,updated) values(?,'Check 2','C2','checklist','needs',?,'Need C2','Approve C2?',?,?)", args!(rid, aid, now(), now()));
        ops::save_clarification(&hive, c1, "Need C1", "Approve C1?", &json!([{"label":"Approve C1","recommended":true}]));
        ops::save_clarification(&hive, c2, "Need C2", "Approve C2?", &json!([{"label":"Approve C2","recommended":true}]));
        ops::answer_clarification(&hive, c1, &json!({"option_index": 0})).unwrap();
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(c1)).unwrap()["status"]), "working");
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, c2)["options"].as_array().map(Vec::len)), ("needs", Some(1)));
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(root)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, root)["options"].as_array().map(Vec::len)), ("needs", Some(1)));

        // 4. Resolving a floating approval clears the approval-waiting task without unlocking unrelated sibling clarification C2.
        let apr_t = hive.db.run("insert into tasks(request_id,title,quote,mode,status,agent_id,why,need,progress,at,updated) values(?,'Approval Step','Apr','checklist','needs',?,'','','Waiting for approval in floating window',?,?)", args!(rid, aid, now(), now()));
        ops::clear_session_waiting_on_approval(&hive, aid, apr_t, true, "approval_approved");
        assert_eq!(s(&hive.db.get("select status from tasks where id=?", args!(apr_t)).unwrap()["status"]), "working");
        assert_eq!((s(&hive.db.get("select status from tasks where id=?", args!(c2)).unwrap()["status"]).as_str(), ops::open_clarify_for(&hive, c2)["options"].as_array().map(Vec::len)), ("needs", Some(1)));
    }

    #[test]
    fn direct_root_task_surfaces_and_backfills_session_checklist_deliverables() {
        let hive = crate::hive::Hive::new(crate::db::Db::open(":memory:"), std::env::temp_dir(), None, crate::hive::Engine::Codex { cmd: String::new(), env: vec![] }, "test".into(), String::new());
        let ts = now();
        let aid = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Assembly Ideas','done',?,?)", args!(ts, ts));
        let root = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated,reviewed_at) values(4300,'','Viral Assembly Project Ideas','q','[]','normal','done',?,'direct','Delivered 7 ranked viral pure-assembly project ideas.',?,?,0)", args!(aid, ts, ts));
        let full_md = "**Top viral angle:** Build a <100 KB pure-assembly GUI/media app.\n\n1. 64 KB Polyphonic Synth (`daw.asm`)\n2. 250 KB Minimal Web Browser (`web.asm`)\n3. 100 KB Native Chat Client (`chat.asm`)".repeat(4);
        let _ck = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,outcome_html,at,updated) values(4300,'','Brainstorm pure-assembly project ideas','q','[]','normal','done',?,'checklist',?,'<div>Ranking table</div>',?,?)", args!(aid, full_md.clone(), ts, ts));
        let p = task_outcome_payload(&hive, root).unwrap();
        assert_eq!(s(&p["outcome"]), full_md);
        assert_eq!(s(&task_outcome_view_row(&hive, root, 0).unwrap()["outcome_html"]), "<div>Ranking table</div>");
        assert_eq!(backfill_stub_direct_outcomes(&hive), 1);
        let saved = hive.db.get("select outcome, outcome_html, updated, reviewed_at from tasks where id=?", args!(root)).unwrap();
        assert_eq!(s(&saved["outcome"]), full_md);
        assert_eq!(s(&saved["outcome_html"]), "<div>Ranking table</div>");
        assert_eq!(saved["updated"].as_i64(), Some(ts + 1));
        assert_eq!(saved["reviewed_at"].as_i64(), Some(0));
        let aid2 = hive.db.run("insert into agents(task_id,kind,role,name,status,at,updated) values(0,'agy','worker','Audit','done',?,?)", args!(ts, ts));
        let root2 = hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(4301,'demo','Audit','q','[]','normal','done',?,'direct','Completed 2 checks.',?,?)", args!(aid2, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(4301,'demo','Check A','q','[]','normal','done',?,'checklist','Result A details',?,?)", args!(aid2, ts, ts));
        hive.db.run("insert into tasks(request_id,project,title,quote,nodes,level,status,agent_id,mode,outcome,at,updated) values(4301,'demo','Check B','q','[]','normal','done',?,'checklist','Result B details',?,?)", args!(aid2, ts, ts));
        let out2 = s(&task_outcome_payload(&hive, root2).unwrap()["outcome"]);
        assert!(out2.contains("### Check A") && out2.contains("Result A details") && out2.contains("### Check B") && out2.contains("Result B details"));
    }
}
