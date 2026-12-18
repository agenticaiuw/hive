//! Floating Agent Catch-Up view (since-last-checked progress review), cloud-synced UI input drafts,
//! normalized contrastive rule/memory influence capture, and task workspace decision/summary wrappers.
use crate::{db::{now, Db}, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_DRAFTS: usize = 64;
const MAX_DRAFT_CHARS: usize = 12_000;

/// Load all persisted unsent UI input drafts for the owner (`{ key: text }`).
pub fn get_drafts(db: &Db) -> Value {
    let Some(row) = db.get("select data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]) else { return json!({}); };
    let data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    if data["drafts"].is_object() { data["drafts"].clone() } else if data.is_object() { data } else { json!({}) }
}

/// Upsert or clear a single unsent UI input draft silently in SQLite (no `hive.bump()` so typing never flickers clients).
pub fn set_draft(hive: &Hive, raw_key: &str, raw_text: &str) -> Result<Value, String> {
    let key = raw_key.trim();
    if key.is_empty() || key.chars().count() > 96 || key.chars().any(char::is_control) { return Err("Invalid draft key.".into()); }
    let text: String = raw_text.chars().take(MAX_DRAFT_CHARS).collect();
    let existing = hive.db.get("select id, data_json from objects where kind='ui_drafts' and scope='owner' order by id desc limit 1", &[]);
    let mut data = existing.as_ref().and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).filter(|v| v.is_object()).unwrap_or_else(|| json!({"drafts": {}, "ts": {}}));
    if !data["drafts"].is_object() { data["drafts"] = json!({}); }
    if !data["ts"].is_object() { data["ts"] = json!({}); }
    let mut drafts = data["drafts"].as_object().cloned().unwrap_or_default();
    let mut ts = data["ts"].as_object().cloned().unwrap_or_default();
    if text.trim().is_empty() { drafts.remove(key); ts.remove(key); } else {
        drafts.insert(key.into(), json!(text));
        ts.insert(key.into(), json!(now()));
        while drafts.len() > MAX_DRAFTS {
            let Some(oldest) = drafts.keys().filter(|k| k.as_str() != key).min_by_key(|k| ts.get(*k).and_then(Value::as_i64).unwrap_or(0)).cloned() else { break };
            drafts.remove(&oldest); ts.remove(&oldest);
        }
    }
    data["drafts"] = Value::Object(drafts);
    data["ts"] = Value::Object(ts);
    let (ts_now, json_s) = (now(), data.to_string());
    if let Some(eid) = existing.and_then(|r| r["id"].as_i64()) {
        hive.db.run("update objects set data_json=?, updated=? where id=?", args!(json_s, ts_now, eid));
    } else {
        hive.db.run("insert into objects(kind, scope, status, title, data_json, created, updated) values('ui_drafts','owner','open','Unsent Input Drafts',?,?,?)", args!(json_s, ts_now, ts_now));
    }
    Ok(json!({"ok": true, "key": key, "saved": !text.trim().is_empty()}))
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
    let payload = json!({"kind":"influenced","trigger":if trigger.trim().is_empty() { "end_task" } else { trigger.trim() },"rule_ids":rule_ids,"memory_ids":memory_ids,"items":normalized,"influences":normalized});
    hive.log(agent, tid, 0, "influence", &payload.to_string());
    json!({"recorded": normalized.len(), "rule_ids": rule_ids, "memory_ids": memory_ids})
}

/// Recent saved contrastive influences keyed by memory ID for expanded Knowledge Base cards.
pub fn memory_influences_map(hive: &Hive) -> HashMap<i64, Vec<Value>> {
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    for r in hive.db.all("select l.at, l.task_id, l.text, coalesce(t.title,'') as title from log l left join tasks t on t.id=l.task_id where l.who='influence' order by l.id desc limit 240", &[]) {
        let Ok(v) = serde_json::from_str::<Value>(&s(&r["text"])) else { continue };
        let Some(items) = v["influences"].as_array().or_else(|| v["items"].as_array()) else { continue };
        let (at, tid, stitle) = (r["at"].as_i64().unwrap_or(0), r["task_id"].as_i64().unwrap_or(0), s(&r["title"]));
        for it in items {
            if !it["kind"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("memory")) { continue; }
            let mid = it["id"].as_i64().unwrap_or(0);
            let (def, chg) = (s(&it["default_action"]), s(&it["changed_to"]));
            if mid <= 0 || (def.is_empty() && chg.is_empty()) { continue; }
            let bucket = out.entry(mid).or_default();
            if bucket.len() < 5 { bucket.push(json!({"at": at, "task_id": tid, "session_title": stitle, "default_action": def, "changed_to": chg})); }
        }
    }
    out
}

fn esc_html(raw: &str) -> String { raw.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

pub fn render_decision_view(tid: i64, title: &str, why: &str, need: &str, clarify: &Value, has_custom: bool) -> String {
    let opts = clarify["options"].as_array().cloned().unwrap_or_default();
    let prompt = { let n = need.trim(); if !n.is_empty() { n } else { why.trim() } };
    let init = serde_json::to_string(&json!({"tid":tid,"title":title,"prompt":prompt,"options":opts,"has_custom":has_custom})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(
        r#"<section id="hive-decision" style="margin:0 0 14px;padding:16px 18px;border-radius:14px;background:var(--surface,#191714);border:1px solid rgb(235 184 82 / .38)"><div style="display:flex;align-items:center;gap:8px;margin-bottom:8px"><span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">Choose an option</span><strong style="font-size:14.5px;flex:1" id="hd-q"></strong>{toggle}</div><div id="hd-viz" style="margin:0 0 12px"></div><div id="hd-opts" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:10px"></div><div style="display:flex;gap:8px;margin-top:12px;align-items:center;flex-wrap:wrap"><input id="hd-note" data-draft="decision:{tid}" type="text" placeholder="Optional details or custom answer…" style="flex:1;min-width:200px"><button type="button" class="primary" id="hd-go">Choose &amp; continue</button></div><div id="hd-msg" style="margin-top:8px;font-size:12.5px;color:var(--good);display:none"></div></section>
<script>(()=>{{const D={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),qEl=document.getElementById('hd-q'),vEl=document.getElementById('hd-viz'),oEl=document.getElementById('hd-opts'),nEl=document.getElementById('hd-note'),gEl=document.getElementById('hd-go'),mEl=document.getElementById('hd-msg');
let sel=Math.max(0,D.options.findIndex(o=>o.recommended));qEl.textContent=D.prompt||D.title||'Choose how to proceed';
if(nEl&&window.hive?.draft){{const sv=window.hive.draft('decision:'+D.tid);if(sv)nEl.value=sv;}}
if(!D.has_custom&&D.options.length>=2&&window.hive?.viz?.graph){{const nodes=[{{id:'ask',label:'Your decision',sub:`${{D.options.length}} paths`,status:'warn'}},...D.options.map((o,i)=>({{id:'o'+i,label:o.label,sub:o.recommended?'Recommended':(o.detail||'Option '+(i+1)),status:o.recommended?'ok':'open'}}))];window.hive.viz.graph(vEl,{{nodes,edges:D.options.map((_,i)=>['ask','o'+i,'']),selected:'o'+sel,onSelect:n=>{{const m=/^o(\d+)$/.exec(n.id);if(m){{sel=+m[1];paint();}}}}}});}}else{{vEl.style.display='none';}}
function paint(){{if(!D.options.length){{oEl.style.display='none';gEl.textContent='Send reply';return;}}oEl.innerHTML=D.options.map((o,i)=>`<button type="button" class="hive-cell" data-i="${{i}}" aria-selected="${{i===sel?'true':'false'}}" style="display:flex;flex-direction:column;gap:5px;padding:12px 13px;align-items:flex-start;white-space:normal;min-height:auto"><div style="display:flex;align-items:center;gap:6px;width:100%"><strong style="font-size:13.5px;color:var(--fg);text-align:left;flex:1">${{E(o.label)}}</strong>${{o.recommended?'<span class="hive-tag" style="background:var(--honey-surface);color:var(--honey)">Recommended</span>':''}}</div>${{o.detail?`<span style="font-size:12.5px;color:var(--muted);text-align:left;line-height:1.45">${{E(o.detail)}}</span>`:''}}</button>`).join('');}}
oEl.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;sel=+b.dataset.i;paint();}};
gEl.onclick=()=>{{const o=D.options[sel],note=nEl.value.trim(),choice=o?o.label:note;if(!choice){{nEl.focus();return;}}window.hive?.clearDraft?.('decision:'+D.tid);gEl.disabled=true;mEl.style.display='block';mEl.textContent='Choice sent — resuming agent…';window.hive?.action?.({{kind:'clarify',direct:true,option_index:o?sel:null,choice,detail:o?.detail||'',note}});}};
const tg=document.getElementById('hd-tg');if(tg)tg.onclick=()=>{{const body=[vEl,oEl,nEl.parentElement];const hide=tg.dataset.c!=='1';tg.dataset.c=hide?'1':'0';tg.textContent=hide?'Show choices':'Hide';body.forEach(x=>x&&(x.style.display=hide?'none':''));if(!hide&&(D.has_custom||D.options.length<2))vEl.style.display='none';}};paint();}})();</script>"#,
        toggle = if has_custom { r#"<button type="button" id="hd-tg" style="min-height:26px;padding:0 10px;font-size:12px">Hide</button>"# } else { "" }
    )
}

pub fn task_view_with_summary(hive: &Hive, r: &Value) -> String {
    let (tid, aid, status) = (r["id"].as_i64().unwrap_or(0), r["agent_id"].as_i64().unwrap_or(0), s(&r["status"]));
    let mut custom = s(&r["view_html"]);
    if aid > 0 {
        let cur_upd = r["updated"].as_i64().unwrap_or(0);
        if let Some(fresher) = hive.db.get("select id, view_html, updated from tasks where agent_id=? and length(trim(coalesce(view_html,'')))>0 and status!='dropped' order by updated desc, id desc limit 1", args!(aid)) {
            if custom.trim().is_empty() || fresher["updated"].as_i64().unwrap_or(0) > cur_upd { custom = s(&fresher["view_html"]); }
        }
    }
    if status == "needs" {
        if ops::is_needs_error_row(r) { return custom; }
        let vst: Value = serde_json::from_str(&s(&r["view_state"])).unwrap_or(Value::Null);
        let custom_has_clarify = vst["has_clarify"] == true || (custom.contains("kind:'clarify'") || custom.contains("kind:\"clarify\"") || custom.contains("\"clarify\""));
        if custom_has_clarify { return custom; }
        let clarify = ops::open_clarify_for(hive, tid);
        let panel = render_decision_view(tid, &s(&r["title"]), &s(&r["why"]), &s(&r["need"]), &clarify, !custom.trim().is_empty());
        return if custom.trim().is_empty() { panel } else { format!("{panel}\n{custom}") };
    }
    if status != "done" { return custom; }
    let outcome = { let o = s(&r["outcome"]); if !o.trim().is_empty() { o } else { s(&r["progress"]) } };
    let siblings = if aid > 0 { hive.db.all("select id,title,status,outcome from tasks where agent_id=? and coalesce(quote,'')!='Imported session' and status!='dropped' order by id desc limit 24", args!(aid)) } else { vec![r.clone()] };
    let diff = hive.db.get("select text from log where task_id=? and who='diff' order by id desc limit 1", args!(tid)).map(|x| s(&x["text"])).unwrap_or_default();
    let checks = hive.db.get("select count(*) as n from log where task_id=? and who='check' and lower(text) like 'pass%'", args!(tid)).and_then(|x| x["n"].as_i64()).unwrap_or(0);
    let done_cnt = siblings.iter().filter(|x| s(&x["status"]) == "done").count().max(1);
    if !custom.trim().is_empty() {
        if outcome.trim().is_empty() { return custom; }
        let meta = [if done_cnt > 1 { format!("{done_cnt} deliverables") } else { String::new() }, diff, if checks > 0 { format!("{checks} checks passed") } else { String::new() }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        return format!(r#"<details style="margin:0 0 12px;padding:10px 14px;border-radius:12px;background:var(--surface,#1c1815);border:1px solid var(--line,rgba(255,244,224,.12))"><summary style="cursor:pointer;display:flex;align-items:center;gap:8px;list-style:none"><b style="color:var(--good,#4ec985);font-size:12px">Session Complete</b><span style="color:var(--fg);font-size:13px;flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">{short_out}</span>{meta_tag}</summary><p style="margin:8px 0 0;font-size:13px;line-height:1.5;color:var(--muted);white-space:pre-wrap">{full_out}</p></details>{custom}"#,
            short_out = esc_html(&short(outcome.trim(), 140)),
            meta_tag = if meta.is_empty() { String::new() } else { format!(r#"<small style="color:var(--muted);white-space:nowrap">{}</small>"#, esc_html(&meta)) },
            full_out = esc_html(outcome.trim()));
    }
    let files: Vec<String> = hive.db.all("select distinct text from log where task_id=? and who='files' order by id desc limit 24", args!(tid)).into_iter().map(|x| s(&x["text"])).collect();
    let items: Vec<Value> = siblings.iter().map(|x| json!({"id":x["id"],"title":s(&x["title"]),"status":s(&x["status"]),"outcome":s(&x["outcome"])})).collect();
    let meta = [format!("{done_cnt} deliverable{}", if done_cnt == 1 { "" } else { "s" }), diff, if checks > 0 { format!("{checks} checks passed") } else { String::new() }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    let init = serde_json::to_string(&json!({"items":items,"files":files,"outcome":outcome})).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(r#"<div style="display:flex;align-items:center;gap:10px;padding:10px 0 12px;border-bottom:1px solid var(--line);margin-bottom:12px"><span style="width:7px;height:7px;border-radius:50%;background:var(--good)"></span><strong style="font-size:14px">{title}</strong><span style="margin-left:auto;font-size:12px;color:var(--muted)">{meta}</span></div><div class="hive-split"><div class="hive-stage"><div id="ss-list" class="hive-matrix"></div>{files_html}</div><div class="hive-inspector" id="ss-det"><strong>{title}</strong><p style="font-size:13px;line-height:1.55;color:var(--muted);margin-top:8px;white-space:pre-wrap">{out}</p></div></div><script>const S={init},E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),L=document.getElementById('ss-list'),D=document.getElementById('ss-det');L.innerHTML=S.items.map((x,i)=>`<button class="btn" style="justify-content:space-between;width:100%;text-align:left;padding:8px 10px" data-i="${{i}}"><span>${{E(x.title)}}</span><small style="color:var(--good)">${{E(x.status)}}</small></button>`).join('');L.onclick=e=>{{const b=e.target.closest('button[data-i]');if(!b)return;const x=S.items[+b.dataset.i];D.innerHTML=`<strong>${{E(x.title)}}</strong><p style="font-size:13px;line-height:1.55;color:var(--muted);margin-top:8px;white-space:pre-wrap">${{E(x.outcome||'Completed.')}}</p>`;}};</script>"#,
        meta = esc_html(&meta),
        files_html = if files.is_empty() { String::new() } else { format!(r#"<div style="font-size:11px;font-weight:600;text-transform:uppercase;letter-spacing:.04em;color:var(--faint);margin:14px 0 6px">Files touched</div><div style="font-size:12px;color:var(--muted);line-height:1.6">{}</div>"#, files.iter().map(|f| esc_html(f)).collect::<Vec<_>>().join("<br>")) },
        title = esc_html(&s(&r["title"])), out = esc_html(if outcome.trim().is_empty() { "Completed." } else { outcome.trim() }))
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
        let tid = hive.db.run("insert into tasks(title,quote,status,agent_id,view_html,view_rev,why,need,at,updated) values('Podcast','Podcast','needs',?,?,1,'Need email','Pick email',?,?)", args!(aid, "<button onclick=\"hive.action({kind:'clarify',choice:'team'})\">Team</button>", now(), now()));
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

        // 3. Custom clarify Workspace skips duplicate generic banner, and answer_clarification bumps view_rev
        let trow = hive.db.get("select * from tasks where id=?", args!(tid)).unwrap();
        assert!(!task_view_with_summary(&hive, &trow).contains("id=\"hive-decision\""));
        let _ = ops::answer_clarification(&hive, tid, &json!({"choice":"team@agenticaiuw.com"})).unwrap();
        let trow2 = hive.db.get("select status, view_rev from tasks where id=?", args!(tid)).unwrap();
        assert_eq!(s(&trow2["status"]), "working");
        assert!(trow2["view_rev"].as_i64().unwrap_or(0) >= 2);
    }
}
