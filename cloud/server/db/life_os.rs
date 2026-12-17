//! Generalized Personal-OS Engine: owner-agnostic Goal & Responsibility Graph (`life_goal`),
//! Signal Lenses (`life_signal`), Prerequisite Knowledge Tree & Quizzes (`knowledge_node`),
//! and Action-Native Opportunities (`opportunity` with inline editors & auto check-off).
use crate::{args, db::now, hive::Hive, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

fn list_kind(hive: &Hive, kind: &str, limit: i64) -> Vec<Value> {
    hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where kind=? and status not in ('deleted','archived') order by updated desc, id desc limit ?", args!(kind, limit))
        .iter().map(|r| json!({"id":r["id"],"kind":r["kind"],"scope":r["scope"],"status":r["status"],"title":r["title"],"updated":r["updated"],"data":serde_json::from_str::<Value>(&s(&r["data_json"])).unwrap_or_else(|_| json!({}))})).collect()
}

pub fn snapshot(hive: &Hive) -> Value {
    let (goals, signals, knowledge, mut opps) = (list_kind(hive, "life_goal", 80), list_kind(hive, "life_signal", 60), list_kind(hive, "knowledge_node", 120), list_kind(hive, "opportunity", 80));
    opps.sort_by(|a, b| (s(&a["status"]) == "done").cmp(&(s(&b["status"]) == "done")).then_with(|| b["data"]["priority"].as_i64().unwrap_or(50).cmp(&a["data"]["priority"].as_i64().unwrap_or(50))));
    let open_opps = opps.iter().filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "dismissed")).count();
    let mastered = knowledge.iter().filter(|k| k["data"]["mastery"].as_f64().unwrap_or(0.0) >= 0.75).count();
    let avg_m = if knowledge.is_empty() { 0.0 } else { knowledge.iter().map(|k| k["data"]["mastery"].as_f64().unwrap_or(0.0)).sum::<f64>() / (knowledge.len() as f64) };
    json!({"goals":goals,"signals":signals,"knowledge":knowledge,"opportunities":opps,"summary":{"goals":goals.len(),"signals":signals.len(),"concepts":knowledge.len(),"mastered":mastered,"avg_mastery":(avg_m*100.0).round(),"open_opportunities":open_opps}})
}

pub fn record_quiz_attempt(hive: &Hive, body: &Value) -> Result<Value, String> {
    let nid = body["node_id"].as_i64().or_else(|| body["id"].as_i64()).unwrap_or(0);
    let row = hive.db.get("select * from objects where id=? and kind='knowledge_node'", args!(nid)).ok_or("No such knowledge node.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let (cur_m, cur_s) = (data["mastery"].as_f64().unwrap_or(0.3).clamp(0.0, 1.0), data["stability_days"].as_f64().unwrap_or(2.0).max(0.5));
    let (new_m, new_s) = match s(&body["outcome"]).trim().to_ascii_lowercase().as_str() {
        "missed" | "again" | "wrong" => ((cur_m * 0.45).max(0.10), 1.0),
        "shaky" | "hard" | "partial" => ((cur_m * 0.75 + 0.12).clamp(0.25, 0.72), (cur_s * 1.1).clamp(1.0, 7.0)),
        "effortless" | "easy" => ((cur_m + (1.0 - cur_m) * 0.68).clamp(0.82, 0.99), (cur_s * 3.0).clamp(7.0, 180.0)),
        "solid" | "good" | "correct" | "" => ((cur_m + (1.0 - cur_m) * 0.42).clamp(0.55, 0.94), (cur_s * 2.1).clamp(3.0, 90.0)),
        other => return Err(format!("Unknown quiz outcome '{other}' (use missed|shaky|solid|effortless).")),
    };
    data["mastery"] = json!((new_m * 1000.0).round() / 1000.0); data["stability_days"] = json!((new_s * 10.0).round() / 10.0);
    data["last_tested_at"] = json!(now()); data["attempts"] = json!(data["attempts"].as_i64().unwrap_or(0) + 1);
    let ans = s(&body["answer"]).trim().to_string();
    if !ans.is_empty() { data["last_answer"] = json!(short(&ans, 400)); }
    ops::update_object(hive, nid, &json!({"data": data}))?;
    let all = list_kind(hive, "knowledge_node", 120);
    let m_of = |cid: &str| all.iter().find(|n| s(&n["data"]["concept_id"]).eq_ignore_ascii_case(cid) || s(&n["title"]).eq_ignore_ascii_case(cid)).map(|n| n["data"]["mastery"].as_f64().unwrap_or(0.0)).unwrap_or(0.0);
    let my_cid = { let c = s(&data["concept_id"]); if c.is_empty() { s(&row["title"]) } else { c } };
    let unlocked: Vec<String> = all.iter().filter(|n| {
        let prs: Vec<&str> = n["data"]["prerequisites"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        prs.iter().any(|p| p.eq_ignore_ascii_case(&my_cid)) && prs.iter().all(|p| m_of(p) >= 0.75)
    }).map(|n| s(&n["title"])).collect();
    hive.bump();
    Ok(json!({"ok":true,"node_id":nid,"mastery":data["mastery"],"stability_days":data["stability_days"],"unlocked":unlocked}))
}

pub fn execute_opportunity(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let oid = body["id"].as_i64().or_else(|| body["opportunity_id"].as_i64()).unwrap_or(0);
    let row = hive.db.get("select * from objects where id=? and kind='opportunity'", args!(oid)).ok_or("No such opportunity.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mode = s(&body["mode"]).trim().to_ascii_lowercase();
    if matches!(mode.as_str(), "complete" | "done" | "dismiss") {
        let st = if mode == "dismiss" { "dismissed" } else { "done" };
        data["completed_at"] = json!(now()); ops::update_object(hive, oid, &json!({"status": st, "data": data}))?; hive.bump();
        return Ok(json!({"ok": true, "id": oid, "status": st}));
    }
    let kind = { let k = s(&body["action_kind"]); if k.is_empty() { s(&data["action_kind"]) } else { k } }.to_ascii_lowercase();
    let title = { let t = s(&body["title"]); if t.trim().is_empty() { s(&row["title"]) } else { t.trim().into() } };
    let mut draft = data["draft"].as_object().cloned().unwrap_or_default();
    for k in ["to", "subject", "body", "due", "start", "end", "list", "calendar", "notes"] { if let Some(v) = body[k].as_str() { draft.insert(k.into(), json!(v.trim())); } }
    data["draft"] = Value::Object(draft.clone());
    let str_d = |k: &str| draft.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let apple = match kind.as_str() {
        "reminder" => Some(json!({"action":"create_reminder","title":title,"list":str_d("list"),"due":str_d("due"),"notes":str_d("notes")})),
        "calendar" => Some(json!({"action":"create_event","title":title,"calendar":str_d("calendar"),"start":str_d("start"),"end":str_d("end"),"notes":str_d("notes")})),
        _ => None,
    };
    if let Some(a) = apple {
        if let Ok((txt, _)) = hive.call_device_tool("mac_apple", &a, "life_os") {
            data["receipt"] = json!(short(&txt, 240)); data["completed_at"] = json!(now());
            ops::update_object(hive, oid, &json!({"status": "done", "data": data}))?; hive.bump();
            return Ok(json!({"ok": true, "id": oid, "status": "done", "executed": "mac_apple", "receipt": txt}));
        }
    }
    let prompt = match kind.as_str() {
        "email" | "outreach" => format!("Execute this owner-approved {kind} from Hive Life OS and mark object #{oid} done once sent:\nTo: {}\nSubject: {}\nBody:\n{}\nNotes: {}", str_d("to"), str_d("subject"), str_d("body"), str_d("notes")),
        "reminder" | "calendar" => format!("Execute this owner-approved {kind} via `mac_apple` (or connected calendar/reminders) and mark object #{oid} done:\nTitle: {title}\nDetails: {}", data["draft"]),
        _ => format!("Execute this owner-approved action from Hive Life OS and mark object #{oid} done once verified:\nTitle: {title}\nContext: {data}"),
    };
    let mut sreq = json!({"title": short(&title, 72), "prompt": prompt, "node": "life_os", "approved_draft": true});
    let run_at = s(&body["run_at"]);
    if !run_at.trim().is_empty() { sreq["run_at"] = json!(run_at.trim()); }
    if let Some(rm) = body["repeat_every_mins"].as_i64().filter(|&n| n > 0) { sreq["repeat_every_mins"] = json!(rm); }
    let tid = hive.start_direct_session(&sreq)?["id"].as_i64().unwrap_or(0);
    data["linked_task_id"] = json!(tid); ops::update_object(hive, oid, &json!({"status": "in_progress", "data": data}))?; hive.bump();
    Ok(json!({"ok": true, "id": oid, "status": "in_progress", "task_id": tid}))
}

pub fn complete_linked_opportunity(hive: &Hive, task_id: i64, outcome: &str) {
    if task_id <= 0 { return; }
    for row in hive.db.all("select id, data_json from objects where kind='opportunity' and status='in_progress' and cast(coalesce(json_extract(data_json,'$.linked_task_id'),0) as integer)=?", args!(task_id)) {
        let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
        data["completed_at"] = json!(now()); data["receipt"] = json!(short(outcome, 240));
        let _ = ops::update_object(hive, row["id"].as_i64().unwrap_or(0), &json!({"status": "done", "data": data}));
    }
}

pub fn render_workspace_html(snap: &Value) -> String {
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(r#"<style>.lo-tabs{{display:flex;gap:6px;flex-wrap:wrap;align-items:center;margin:10px 0 12px}}.lo-tab{{padding:6px 12px;border-radius:999px;border:1px solid var(--line);background:var(--surface);color:var(--muted);font-size:12.5px;font-weight:600;cursor:pointer}}.lo-tab.on{{background:var(--honey);color:#14110f;border-color:transparent}}.lo-grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(230px,1fr));gap:10px}}.lo-card{{width:100%;box-sizing:border-box;min-width:0;padding:11px 12px;border-radius:10px;background:var(--surface);border:1px solid var(--line);display:flex;flex-direction:column;align-items:flex-start;text-align:left;white-space:normal;gap:6px}}.lo-card strong,.lo-muted{{max-width:100%;white-space:normal;overflow-wrap:anywhere;text-align:left}}.lo-card.sel{{border-color:var(--honey)}}.lo-tag{{display:inline-flex;padding:2px 7px;border-radius:999px;font-size:10.5px;font-weight:600;background:var(--surface-2);color:var(--muted)}}.lo-tag.hi{{background:rgba(240,180,58,.18);color:var(--honey)}}.lo-tag.ok{{background:rgba(78,201,133,.16);color:var(--good)}}.lo-ed{{display:flex;flex-direction:column;gap:8px}}.lo-ed input,.lo-ed textarea{{width:100%;background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:7px 9px;font:12.5px/1.45 inherit}}.lo-ed textarea{{min-height:105px;resize:vertical}}.lo-row{{display:flex;gap:7px;flex-wrap:wrap;align-items:center}}.lo-muted{{font-size:12px;color:var(--muted);line-height:1.45}}</style>
<div class="hive-kpis" id="lo-kpis"></div><div class="lo-tabs"><button class="lo-tab on" data-t="goals">Goals &amp; Signals</button><button class="lo-tab" data-t="tree">Knowledge Tree &amp; Quizzes</button><button class="lo-tab" data-t="act">Action Queue</button><span style="flex:1"></span><button class="btn primary" id="lo-plan" type="button">Plan week from Notes &amp; Calendar</button><button class="btn" id="lo-scout" type="button">Scout opportunities</button></div><div id="lo-body"></div>
<script>let D={init},S=D.summary||{{}};const E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c]));let tab=(window.hive?.state?.tab)||'goals',selNode=0,selOpp=0,showHint=false;
const renderKpis=()=>{{document.getElementById('lo-kpis').innerHTML=`<div class="hive-kpi"><b>${{S.goals||0}}</b><small>Active goals</small></div><div class="hive-kpi"><b>${{S.signals||0}}</b><small>Signal lenses</small></div><div class="hive-kpi"><b>${{S.mastered||0}}/${{S.concepts||0}}</b><small>Mastered (${{S.avg_mastery||0}}%)</small></div><div class="hive-kpi"><b>${{S.open_opportunities||0}}</b><small>Actionable now</small></div>`;}};
const act=p=>Promise.resolve(window.hive?.action?.(p)).then(r=>r&&typeof r.json==='function'?r.json():null).then(j=>{{if(j?.snapshot){{D=j.snapshot;S=D.summary||{{}};renderKpis();render();}}}});
renderKpis();
function render(){{document.querySelectorAll('.lo-tab').forEach(b=>b.classList.toggle('on',b.dataset.t===tab));const B=document.getElementById('lo-body');
if(tab==='goals'){{const gs=D.goals||[],sg=D.signals||[];B.innerHTML=`<div class="hive-split"><div class="hive-stage"><strong>Multi-Horizon Goal Graph</strong><div class="lo-grid" style="margin-top:8px">${{gs.length?gs.map(g=>`<div class="lo-card"><div class="lo-row"><span class="lo-tag hi">${{E(g.data?.horizon||'medium')}}</span><span class="lo-tag">${{E(g.scope||'general')}}</span></div><strong>${{E(g.title)}}</strong><div class="lo-muted">${{E((g.data?.commitments||g.data?.kpis||[]).slice(0,3).join(' · ')||g.data?.summary||'')}}</div></div>`).join(''):'<div class="lo-muted">Run Index My Life to map your domains and short/medium/long-term goals.</div>'}}</div></div><div class="hive-inspector"><strong>Signal Lenses</strong><div style="display:flex;flex-direction:column;gap:8px;margin-top:8px">${{sg.length?sg.map(x=>`<div class="lo-card"><span class="lo-tag">${{E(x.scope||'signal')}}</span><strong>${{E(x.title)}}</strong><div class="lo-muted">${{E(x.data?.summary||JSON.stringify(x.data||{{}}).slice(0,180))}}</div></div>`).join(''):'<div class="lo-muted">Attention/taste, time/energy, spend, and obligation signals appear here after indexing.</div>'}}</div></div></div>`;}}
else if(tab==='tree'){{const ks=D.knowledge||[];if(!selNode&&ks[0])selNode=ks[0].id;const cur=ks.find(k=>k.id===selNode)||ks[0];B.innerHTML=`<div class="hive-split"><div class="hive-stage"><div class="lo-row" style="justify-content:space-between;margin-bottom:8px"><strong>Prerequisite Mastery Tree</strong><button class="btn" id="lo-genq" type="button">Generate probes</button></div><div id="lo-dag" style="min-height:240px"></div></div><div class="hive-inspector" id="lo-kinsp"></div></div>`;
if(ks.length&&window.hive?.viz?.graph){{const idBy=new Map();ks.forEach(k=>{{idBy.set(String(k.data?.concept_id||k.title).toLowerCase(),String(k.id));idBy.set(String(k.title).toLowerCase(),String(k.id));}});const nodes=ks.map(k=>{{const m=Math.round((k.data?.mastery||0)*100);return{{id:String(k.id),label:k.title,sub:`${{m}}% · ${{k.scope||'core'}}`,status:m>=75?'ok':m>=45?'warn':'open'}};}}),edges=[];ks.forEach(k=>{{(k.data?.prerequisites||[]).forEach(p=>{{const pid=idBy.get(String(p).toLowerCase());if(pid)edges.push([pid,String(k.id),'prereq']);}});}});window.hive.viz.graph(document.getElementById('lo-dag'),{{nodes,edges,selected:cur?String(cur.id):'',onSelect:n=>{{selNode=Number(n.id);showHint=false;render();}}}});}}
else document.getElementById('lo-dag').innerHTML='<div class="lo-muted">No knowledge concepts indexed yet. Run Index My Life or click Generate probes.</div>';
const I=document.getElementById('lo-kinsp');if(!cur)I.innerHTML='<div class="lo-muted">Select a concept to inspect prerequisites and test mastery.</div>';else{{const m=Math.round((cur.data?.mastery||0)*100),pr=(cur.data?.prerequisites||[]).join(', ')||'None',probe=(cur.data?.probes||[])[0]||{{q:`Explain the core intuition, tradeoffs, and edge cases of "${{cur.title}}" in your own words.`}};I.innerHTML=`<div class="lo-row"><span class="lo-tag ${{m>=75?'ok':'hi'}}">${{m}}% mastery</span><span class="lo-tag">${{E(cur.scope||'topic')}}</span></div><strong style="display:block;margin-top:6px">${{E(cur.title)}}</strong><div class="lo-muted" style="margin:4px 0 10px">Prerequisites: ${{E(pr)}}</div><div class="lo-card"><strong>Interactive Probe</strong><div class="lo-muted">${{E(probe.q)}}</div><textarea id="lo-ans" rows="3" placeholder="Sketch your answer or key steps…" style="width:100%;background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:7px;font:12.5px inherit"></textarea>${{probe.answer_hint?`<button class="btn" id="lo-hint" type="button">${{showHint?'Hide rubric':'Check rubric / hint'}}</button>${{showHint?`<div class="lo-muted">${{E(probe.answer_hint)}}</div>`:''}}`:''}}<div class="lo-row" style="margin-top:4px"><button class="btn" data-qo="missed">Missed</button><button class="btn" data-qo="shaky">Shaky</button><button class="btn primary" data-qo="solid">Solid</button><button class="btn" data-qo="effortless">Effortless</button></div></div>`;const hb=I.querySelector('#lo-hint');if(hb)hb.onclick=()=>{{showHint=!showHint;render();}};I.querySelectorAll('button[data-qo]').forEach(b=>b.onclick=()=>act({{kind:'life_quiz',direct:true,node_id:cur.id,outcome:b.dataset.qo,answer:I.querySelector('#lo-ans')?.value||'',state:{{tab:'tree'}}}}));}}
const gq=document.getElementById('lo-genq');if(gq)gq.onclick=()=>act({{kind:'generate_probes',prompt:'Analyze my indexed courses, repos, bookmarks, and notes to update my prerequisite Knowledge Tree (objects kind=knowledge_node) with fresh interactive concept probes.'}});}}
else{{const os=D.opportunities||[];if(!selOpp&&os[0])selOpp=os[0].id;const cur=os.find(o=>o.id===selOpp)||os[0];B.innerHTML=`<div class="hive-split"><div class="hive-stage"><strong>Ranked Opportunities &amp; Obligations</strong><div style="display:flex;flex-direction:column;gap:7px;margin-top:8px">${{os.length?os.map(o=>`<button class="lo-card ${{o.id===cur?.id?'sel':''}}" style="text-align:left;cursor:pointer" data-oid="${{o.id}}"><div class="lo-row"><span class="lo-tag ${{o.status==='done'?'ok':'hi'}}">${{E(o.status==='done'?'Done':(o.data?.action_kind||'action'))}}</span><span class="lo-tag">${{E(o.scope||'general')}}</span></div><strong>${{E(o.title)}}</strong><div class="lo-muted">${{E(o.data?.why_now||o.data?.rationale||'')}}</div></button>`).join(''):'<div class="lo-muted">No queued actions yet. Click Scout opportunities to surface ranked proposals from your goals and inbox.</div>'}}</div></div><div class="hive-inspector" id="lo-oinsp"></div></div>`;B.querySelectorAll('button[data-oid]').forEach(b=>b.onclick=()=>{{selOpp=Number(b.dataset.oid);render();}});
const I=document.getElementById('lo-oinsp');if(!cur)I.innerHTML='<div class="lo-muted">Select an opportunity to edit and complete it directly inside Hive.</div>';else{{const ak=String(cur.data?.action_kind||'generic').toLowerCase(),dr=cur.data?.draft||{{}};const fields=ak==='email'||ak==='outreach'?`<input id="f-to" placeholder="To" value="${{E(dr.to||'')}}"><input id="f-subj" placeholder="Subject" value="${{E(dr.subject||cur.title)}}"><textarea id="f-body" placeholder="Draft message…">${{E(dr.body||'')}}</textarea>`:ak==='reminder'?`<input id="f-title" placeholder="Reminder title" value="${{E(cur.title)}}"><input id="f-due" placeholder="Due (ISO)" value="${{E(dr.due||'')}}"><input id="f-list" placeholder="Apple Reminders list" value="${{E(dr.list||'')}}"><textarea id="f-notes" placeholder="Notes…">${{E(dr.notes||cur.data?.rationale||'')}}</textarea>`:ak==='calendar'?`<input id="f-title" placeholder="Event title" value="${{E(cur.title)}}"><input id="f-start" placeholder="Start ISO" value="${{E(dr.start||'')}}"><input id="f-end" placeholder="End ISO" value="${{E(dr.end||'')}}"><input id="f-cal" placeholder="Calendar name" value="${{E(dr.calendar||'')}}"><textarea id="f-notes" placeholder="Notes…">${{E(dr.notes||cur.data?.rationale||'')}}</textarea>`:`<input id="f-title" placeholder="Action title" value="${{E(cur.title)}}"><textarea id="f-body" placeholder="Plan / checklist…">${{E(dr.body||dr.notes||cur.data?.rationale||'')}}</textarea>`;const goLbl=ak==='email'||ak==='outreach'?'Send &amp; check off':ak==='reminder'?'Add Reminder &amp; check off':ak==='calendar'?'Add Calendar Block &amp; check off':'Approve &amp; run';I.innerHTML=`<div class="lo-ed"><div class="lo-row"><span class="lo-tag hi">${{E(ak)}}</span><span class="lo-tag">${{E(cur.status)}}</span></div><strong>${{E(cur.title)}}</strong><div class="lo-muted">${{E(cur.data?.rationale||'')}}</div>${{fields}}<input id="f-when" placeholder="Optional schedule (e.g. +2h, +1d, or 2026-12-17T09:00) — runs headless via Hive"><div class="lo-row"><button class="btn primary" id="lo-go" type="button">${{goLbl}}</button><button class="btn" id="lo-done" type="button">Mark done</button><button class="btn" id="lo-dis" type="button">Dismiss</button></div></div>`;const val=id=>I.querySelector('#'+id)?.value||'';I.querySelector('#lo-go').onclick=()=>act({{kind:'life_act',direct:true,mode:'execute',id:cur.id,action_kind:ak,title:val('f-title')||cur.title,to:val('f-to'),subject:val('f-subj'),body:val('f-body'),due:val('f-due'),list:val('f-list'),start:val('f-start'),end:val('f-end'),calendar:val('f-cal'),notes:val('f-notes'),run_at:val('f-when'),state:{{tab:'act'}}}});I.querySelector('#lo-done').onclick=()=>act({{kind:'life_act',direct:true,mode:'complete',id:cur.id,state:{{tab:'act'}}}});I.querySelector('#lo-dis').onclick=()=>act({{kind:'life_act',direct:true,mode:'dismiss',id:cur.id,state:{{tab:'act'}}}});}}}}}}
document.querySelectorAll('.lo-tab').forEach(b=>b.onclick=()=>{{tab=b.dataset.t;window.hive?.setState?.({{tab}});render();}});document.getElementById('lo-plan').onclick=()=>act({{kind:'plan_week',prompt:'Read my Hive Ideas/Notes (objects kind=note), active Life Goals (life_goal), Apple Calendar free slots over the next 7 days, and open/overdue Apple Reminders via mac_apple. Propose concrete time blocks in Apple Calendar and prioritized Apple Reminders (create actionable objects kind=opportunity with action_kind=calendar/reminder AND ask before directly adding any blocks unless clearly overdue/unscheduled).'}});document.getElementById('lo-scout').onclick=()=>act({{kind:'scout_life',prompt:'Review my Hive Notes (note), Multi-Horizon Goal Graph (life_goal), Signal Lenses (life_signal), Knowledge Tree (knowledge_node), inbox, and calendar to upsert ranked actionable proposals (objects kind=opportunity with pre-filled email/reminder/calendar/post/study drafts).'}});render();</script>"#)
}

pub fn handle_action(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let mut res = match s(&body["kind"]).trim() {
        "life_quiz" => record_quiz_attempt(hive, body)?,
        "life_act" => execute_opportunity(hive, body)?,
        k @ ("scout_life" | "generate_probes" | "plan_week") => {
            let prompt = s(&body["prompt"]);
            if prompt.trim().is_empty() { return Err("Missing action prompt.".into()); }
            let title = match k { "plan_week" => "Weekly Life & Calendar Planner", "scout_life" => "Life OS Opportunity Scout", _ => "Knowledge Tree Probes" };
            let started = hive.start_direct_session(&json!({"title": title, "prompt": prompt, "node": "life_os"}))?;
            json!({"ok": true, "task_id": started["id"]})
        }
        other => return Err(format!("Unknown Life OS action '{other}'.")),
    };
    res["snapshot"] = snapshot(hive);
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn goal_graph_mastery_tree_quizzes_and_action_native_opportunities_work_end_to_end() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        let g = ops::put_object(&hive, &json!({"kind":"life_goal","scope":"research","title":"Publish systems paper","data":{"horizon":"medium","commitments":["Draft eval section","Find travel funding"]}})).unwrap();
        let _sig = ops::put_object(&hive, &json!({"kind":"life_signal","scope":"time_energy","title":"Weekly focus allocation","data":{"summary":"14h deep work vs 20h target"}})).unwrap();
        let k1 = ops::put_object(&hive, &json!({"kind":"knowledge_node","scope":"math","title":"Linear Algebra","data":{"concept_id":"lin_alg","prerequisites":[],"mastery":0.6,"stability_days":2.0,"probes":[{"q":"When is A^T A positive definite?","answer_hint":"Full column rank"}]}})).unwrap();
        let _k2 = ops::put_object(&hive, &json!({"kind":"knowledge_node","scope":"ml","title":"Spectral Methods","data":{"concept_id":"spectral","prerequisites":["lin_alg"],"mastery":0.2}})).unwrap();
        let opp = ops::put_object(&hive, &json!({"kind":"opportunity","scope":"research","title":"Follow up on travel funding","data":{"action_kind":"email","priority":90,"rationale":"Deadline next week","draft":{"to":"grants@example.org","subject":"Travel funding inquiry","body":"Hello..."}}})).unwrap();
        let q1 = record_quiz_attempt(&hive, &json!({"node_id": k1["id"], "outcome": "effortless", "answer": "When columns are linearly independent"})).unwrap();
        assert!(q1["mastery"].as_f64().unwrap() >= 0.82 && q1["unlocked"].as_array().unwrap().iter().any(|v| v == "Spectral Methods"));
        let q2 = record_quiz_attempt(&hive, &json!({"node_id": k1["id"], "outcome": "missed"})).unwrap();
        assert!(q2["mastery"].as_f64().unwrap() < 0.5 && q2["stability_days"].as_f64().unwrap() == 1.0);
        let ex = execute_opportunity(&hive, &json!({"id": opp["id"], "action_kind": "email", "to": "grants@example.org", "subject": "Updated subject", "body": "Edited body"})).unwrap();
        let ltid = ex["task_id"].as_i64().unwrap();
        assert!(ltid > 0 && ex["status"] == "in_progress");
        complete_linked_opportunity(&hive, ltid, "Email sent cleanly");
        assert_eq!(s(&hive.db.get("select status from objects where id=?", args!(opp["id"].clone())).unwrap()["status"]), "done");
        let act = handle_action(&hive, &json!({"kind": "life_quiz", "node_id": k1["id"], "outcome": "solid"})).unwrap();
        assert!(act["ok"] == true && act["snapshot"]["summary"]["goals"] == 1);
        assert_eq!(hive.db.get("select count(*) as n from tasks where title='Life OS'", &[]).and_then(|r| r["n"].as_i64()), Some(0));
        let html = render_workspace_html(&snapshot(&hive));
        assert!(html.contains("Multi-Horizon Goal Graph") && html.contains("Prerequisite Mastery Tree") && html.contains("Action Queue") && html.contains("life_quiz") && html.contains("life_act") && !html.contains("#fff"));
        let hits = crate::memory::search(&hive.db, "Linear Algebra systems paper", "", 6);
        assert!(hits.iter().any(|h| h["tier"] == "life_goal" && h["object_id"] == g["id"]));
    }
}
