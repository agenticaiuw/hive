//! Generalized Personal-OS Engine: owner-agnostic Goal & Responsibility Graph (`life_goal`),
//! Signal Lenses (`life_signal`), Prerequisite Knowledge Tree & Quizzes (`knowledge_node`),
//! and Action-Native Opportunities (`opportunity` with inline editors & auto check-off).
use crate::{db::now, hive::{runner, Hive}, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

static PLANNER_RUNNING: AtomicBool = AtomicBool::new(false);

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
    format!(r#"<style>
body{{margin:0!important;padding:0!important;overflow:hidden}}
.lo{{display:flex;flex-direction:column;height:100vh;background:var(--bg);color:var(--fg)}}
.lo-bar{{height:44px;flex:none;display:flex;align-items:center;gap:10px;padding:0 14px;border-bottom:1px solid var(--line);background:var(--surface)}}
.lo-seg{{display:inline-flex;padding:2px;border-radius:8px;background:var(--bg);border:1px solid var(--line)}}
.lo-seg button{{height:26px;min-height:0;padding:0 11px;border:0;border-radius:6px;background:transparent;color:var(--muted);font:500 12px/1 inherit;cursor:pointer}}
.lo-seg button.on{{background:var(--surface-2);color:var(--fg);font-weight:600}}
.lo-stat{{font:500 12px/1 inherit;color:var(--faint);font-variant-numeric:tabular-nums}}
.lo-main{{display:grid;grid-template-columns:minmax(0,1fr) 340px;flex:1;min-height:0}}
@media(max-width:780px){{.lo-main{{grid-template-columns:1fr}}}}
.lo-pane{{display:flex;flex-direction:column;min-height:0;overflow:auto;border-right:1px solid var(--line)}}.lo-pane:last-child{{border-right:0}}
.lo-hd{{height:38px;flex:none;display:flex;align-items:center;justify-content:space-between;padding:0 14px;border-bottom:1px solid var(--line);font:600 12px/1 inherit;color:var(--muted)}}
.lo-row{{flex:none;display:flex;flex-direction:column;gap:3px;padding:10px 14px;border-bottom:1px solid rgba(255,255,255,.045);cursor:pointer;text-align:left;width:100%;border-radius:0;min-height:0;background:transparent;border-left:2px solid transparent}}
.lo-row:hover{{background:rgba(255,255,255,.03)}}.lo-row.sel{{background:rgba(235,184,82,.06);border-left-color:var(--honey)}}
.lo-rt{{display:flex;align-items:baseline;gap:8px;width:100%}}.lo-rt strong{{flex:1;min-width:0;font:560 13px/1.35 inherit;color:var(--fg);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.lo-meta{{font:500 11px/1.2 var(--mono);color:var(--faint);flex:none}}.lo-sub{{font:12px/1.4 inherit;color:var(--muted);display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}}
.lo-insp{{padding:14px;display:flex;flex-direction:column;gap:10px}}
.lo-ed{{display:flex;flex-direction:column;gap:8px}}.lo-ed input,.lo-ed textarea{{width:100%;background:var(--surface);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:7px 9px;font:12.5px/1.4 inherit}}.lo-ed textarea{{min-height:92px;resize:vertical}}
.lo-acts{{display:flex;flex-wrap:wrap;gap:7px;align-items:center}}
</style>
<div class="lo">
  <div class="lo-bar"><div class="lo-seg"><button class="on" data-t="goals">Goals &amp; Signals</button><button data-t="tree">Knowledge Tree</button><button data-t="act">Action Queue</button></div><span class="lo-stat" id="lo-stat"></span><span style="flex:1"></span><button class="btn" id="lo-scout" type="button">Scout</button><button class="btn primary" id="lo-plan" type="button">Plan Week</button></div>
  <div class="lo-main" id="lo-body"></div>
</div>
<script>let D={init},S=D.summary||{{}};const E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c]));let tab=(window.hive?.state?.tab)||'goals',selNode=0,selOpp=0,showHint=false,editDraft=false;
const renderStat=()=>{{document.getElementById('lo-stat').textContent=`${{S.goals||0}} goals · ${{S.mastered||0}}/${{S.concepts||0}} mastered · ${{S.open_opportunities||0}} open`;}};
const act=p=>Promise.resolve(window.hive?.action?.(p)).then(r=>r&&typeof r.json==='function'?r.json():null).then(j=>{{if(j?.snapshot){{D=j.snapshot;S=D.summary||{{}};renderStat();render();}}}});
renderStat();
function render(){{document.querySelectorAll('.lo-seg button').forEach(b=>b.classList.toggle('on',b.dataset.t===tab));document.getElementById('lo-plan')?.classList.toggle('primary',tab==='goals');const B=document.getElementById('lo-body');
if(tab==='goals'){{const gs=D.goals||[],sg=D.signals||[];B.innerHTML=`<div class="lo-pane"><div class="lo-hd"><span>Multi-Horizon Goal Graph</span><span>${{gs.length}}</span></div>${{gs.length?gs.map(g=>`<div class="lo-row" style="cursor:default"><div class="lo-rt"><strong>${{E(g.title)}}</strong><span class="lo-meta">${{E([g.data?.horizon||'medium',g.scope||''].filter(Boolean).join(' · '))}}</span></div>${{(g.data?.commitments||g.data?.kpis||[]).length||g.data?.summary?`<div class="lo-sub">${{E((g.data?.commitments||g.data?.kpis||[]).slice(0,2).join(' · ')||g.data?.summary||'')}}</div>`:''}}</div>`).join(''):'<div class="lo-insp"><span class="lo-sub">Run Index My Life to map your goals.</span></div>'}}</div><div class="lo-pane"><div class="lo-hd"><span>Signal Lenses</span><span>${{sg.length}}</span></div>${{sg.length?sg.map(x=>`<div class="lo-row" style="cursor:default"><div class="lo-rt"><strong>${{E(x.title)}}</strong><span class="lo-meta">${{E(x.scope||'signal')}}</span></div><div class="lo-sub">${{E(x.data?.summary||'')}}</div></div>`).join(''):'<div class="lo-insp"><span class="lo-sub">Time, energy, spend, and focus signals appear here after indexing.</span></div>'}}</div>`;}}
else if(tab==='tree'){{const ks=D.knowledge||[];if(!selNode&&ks[0])selNode=ks[0].id;const cur=ks.find(k=>k.id===selNode)||ks[0];B.innerHTML=`<div class="lo-pane"><div class="lo-hd"><span>Prerequisite Mastery Tree</span><button class="btn" id="lo-genq" type="button" style="height:24px;padding:0 9px;font-size:11.5px">Generate probes</button></div><div id="lo-dag" style="padding:12px;min-height:260px"></div></div><div class="lo-pane"><div class="lo-hd"><span>Concept Check</span>${{cur?`<span class="lo-meta">${{Math.round((cur.data?.mastery||0)*100)}}%</span>`:''}}</div><div class="lo-insp" id="lo-kinsp"></div></div>`;
if(ks.length&&window.hive?.viz?.graph){{const idBy=new Map();ks.forEach(k=>{{idBy.set(String(k.data?.concept_id||k.title).toLowerCase(),String(k.id));idBy.set(String(k.title).toLowerCase(),String(k.id));}});const nodes=ks.map(k=>{{const m=Math.round((k.data?.mastery||0)*100);return{{id:String(k.id),label:k.title,sub:`${{m}}% · ${{k.scope||'core'}}`,status:m>=75?'ok':m>=45?'warn':'open'}};}}),edges=[];ks.forEach(k=>{{(k.data?.prerequisites||[]).forEach(p=>{{const pid=idBy.get(String(p).toLowerCase());if(pid)edges.push([pid,String(k.id),'prereq']);}});}});window.hive.viz.graph(document.getElementById('lo-dag'),{{nodes,edges,selected:cur?String(cur.id):'',onSelect:n=>{{selNode=Number(n.id);showHint=false;render();}}}});}}
else document.getElementById('lo-dag').innerHTML='<span class="lo-sub">No knowledge concepts indexed yet.</span>';
const I=document.getElementById('lo-kinsp');if(!cur)I.innerHTML='<span class="lo-sub">Select a concept to check mastery.</span>';else{{const pr=(cur.data?.prerequisites||[]).join(', ')||'None',probe=(cur.data?.probes||[])[0]||{{q:`Explain the core intuition and edge cases of "${{cur.title}}".`}};I.innerHTML=`<strong>${{E(cur.title)}}</strong><span class="lo-meta">Prerequisites: ${{E(pr)}}</span><div class="lo-sub" style="color:var(--fg)">${{E(probe.q)}}</div><textarea id="lo-ans" rows="3" placeholder="Sketch your answer…" style="width:100%;background:var(--surface);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:7px;font:12.5px inherit"></textarea>${{probe.answer_hint?`<button class="btn" id="lo-hint" type="button" style="align-self:flex-start">${{showHint?'Hide rubric':'Show rubric'}}</button>${{showHint?`<div class="lo-sub">${{E(probe.answer_hint)}}</div>`:''}}`:''}}<div class="lo-acts"><button class="btn" data-qo="missed">Missed</button><button class="btn" data-qo="shaky">Shaky</button><button class="btn primary" data-qo="solid">Solid</button><button class="btn" data-qo="effortless">Effortless</button></div>`;const hb=I.querySelector('#lo-hint');if(hb)hb.onclick=()=>{{showHint=!showHint;render();}};I.querySelectorAll('button[data-qo]').forEach(b=>b.onclick=()=>act({{kind:'life_quiz',direct:true,node_id:cur.id,outcome:b.dataset.qo,answer:I.querySelector('#lo-ans')?.value||'',state:{{tab:'tree'}}}}));}}
const gq=document.getElementById('lo-genq');if(gq)gq.onclick=()=>act({{kind:'generate_probes',prompt:'Analyze my indexed courses, repos, bookmarks, and notes to update my prerequisite Knowledge Tree (objects kind=knowledge_node) with fresh interactive concept probes.'}});}}
else{{const os=D.opportunities||[];if(!selOpp&&os[0])selOpp=os[0].id;const cur=os.find(o=>o.id===selOpp)||os[0];B.innerHTML=`<div class="lo-pane"><div class="lo-hd"><span>Action Queue</span><span>${{os.length}}</span></div>${{os.length?os.map(o=>`<div class="lo-row${{o.id===cur?.id?' sel':''}}" data-oid="${{o.id}}"><div class="lo-rt"><strong>${{E(o.title)}}</strong><span class="lo-meta">${{E(o.status==='done'?'Done':(o.data?.action_kind||'action'))}}</span></div>${{o.data?.why_now||o.data?.rationale?`<div class="lo-sub">${{E(o.data?.why_now||o.data?.rationale)}}</div>`:''}}</div>`).join(''):'<div class="lo-insp"><span class="lo-sub">No queued actions yet.</span></div>'}}</div><div class="lo-pane"><div class="lo-hd"><span>Action</span>${{cur?`<button class="btn" id="lo-edbtn" type="button" style="height:24px;padding:0 9px;font-size:11.5px">${{editDraft?'Done':'Edit'}}</button>`:''}}</div><div class="lo-insp" id="lo-oinsp"></div></div>`;B.querySelectorAll('[data-oid]').forEach(b=>b.onclick=()=>{{selOpp=Number(b.dataset.oid);editDraft=false;render();}});
const edb=document.getElementById('lo-edbtn');if(edb)edb.onclick=()=>{{editDraft=!editDraft;render();}};
const I=document.getElementById('lo-oinsp');if(!cur)I.innerHTML='<span class="lo-sub">Select an item to review.</span>';else{{const ak=String(cur.data?.action_kind||'generic').toLowerCase(),dr=cur.data?.draft||{{}},goLbl=ak==='email'||ak==='outreach'?'Send &amp; done':ak==='reminder'?'Add Reminder':ak==='calendar'?'Add Block':'Approve &amp; run';
const fields=ak==='email'||ak==='outreach'?`<input id="f-to" placeholder="To" value="${{E(dr.to||'')}}"><input id="f-subj" placeholder="Subject" value="${{E(dr.subject||cur.title)}}"><textarea id="f-body" placeholder="Draft…">${{E(dr.body||'')}}</textarea>`:ak==='reminder'?`<input id="f-title" placeholder="Title" value="${{E(cur.title)}}"><input id="f-due" placeholder="Due ISO" value="${{E(dr.due||'')}}"><input id="f-list" placeholder="List" value="${{E(dr.list||'')}}"><textarea id="f-notes" placeholder="Notes…">${{E(dr.notes||cur.data?.rationale||'')}}</textarea>`:ak==='calendar'?`<input id="f-title" placeholder="Title" value="${{E(cur.title)}}"><input id="f-start" placeholder="Start ISO" value="${{E(dr.start||'')}}"><input id="f-end" placeholder="End ISO" value="${{E(dr.end||'')}}"><input id="f-cal" placeholder="Calendar" value="${{E(dr.calendar||'')}}"><textarea id="f-notes" placeholder="Notes…">${{E(dr.notes||cur.data?.rationale||'')}}</textarea>`:`<input id="f-title" placeholder="Title" value="${{E(cur.title)}}"><textarea id="f-body" placeholder="Details…">${{E(dr.body||dr.notes||cur.data?.rationale||'')}}</textarea>`;
const preview=dr.body||dr.notes||cur.data?.rationale||cur.data?.why_now||'',ltid=cur.data?.linked_task_id||0;
I.innerHTML=`<div class="lo-ed"><strong>${{E(cur.title)}}</strong><span class="lo-meta">${{E([ak,cur.scope||'',cur.status].filter(Boolean).join(' · '))}}</span>${{ltid?`<a href="hive://task/${{ltid}}" onclick="event.preventDefault();window.hive?.openNative?.('hive://task/${{ltid}}')" style="font-size:12px">Open running session ›</a>`:''}}${{editDraft?`${{fields}}<input id="f-when" placeholder="Schedule later (optional, e.g. +2h)">`:`${{dr.to?`<span class="lo-meta">To: ${{E(dr.to)}}</span>`:''}}${{preview?`<div class="lo-sub" style="-webkit-line-clamp:6;color:var(--fg)">${{E(preview)}}</div>`:''}}`}}<div class="lo-acts"><button class="btn primary" id="lo-go" type="button">${{goLbl}}</button><button class="btn" id="lo-done" type="button">Done</button><button class="btn" id="lo-dis" type="button">Dismiss</button></div></div>`;const val=id=>I.querySelector('#'+id)?.value||'';I.querySelector('#lo-go').onclick=()=>act({{kind:'life_act',direct:true,mode:'execute',id:cur.id,action_kind:ak,title:val('f-title')||cur.title,to:val('f-to')||dr.to||'',subject:val('f-subj')||dr.subject||cur.title,body:val('f-body')||dr.body||'',due:val('f-due')||dr.due||'',list:val('f-list')||dr.list||'',start:val('f-start')||dr.start||'',end:val('f-end')||dr.end||'',calendar:val('f-cal')||dr.calendar||'',notes:val('f-notes')||dr.notes||'',run_at:val('f-when'),state:{{tab:'act'}}}});I.querySelector('#lo-done').onclick=()=>act({{kind:'life_act',direct:true,mode:'complete',id:cur.id,state:{{tab:'act'}}}});I.querySelector('#lo-dis').onclick=()=>act({{kind:'life_act',direct:true,mode:'dismiss',id:cur.id,state:{{tab:'act'}}}});}}}}}}
document.querySelectorAll('.lo-seg button').forEach(b=>b.onclick=()=>{{tab=b.dataset.t;window.hive?.setState?.({{tab}});render();}});document.getElementById('lo-plan').onclick=()=>act({{kind:'planner_run',direct:true,horizon:'tomorrow'}});document.getElementById('lo-scout').onclick=()=>act({{kind:'scout_life',direct:true,prompt:'Review my Hive Notes (note), Multi-Horizon Goal Graph (life_goal), Signal Lenses (life_signal), Knowledge Tree (knowledge_node), inbox, and calendar to upsert ranked actionable proposals (objects kind=opportunity with pre-filled email/reminder/calendar/post/study drafts).'}});render();</script>"#)
}

pub fn handle_action(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let ids = || body["item_ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
    let mut res = match s(&body["kind"]).trim() {
        "life_quiz" => record_quiz_attempt(hive, body)?,
        "life_act" => execute_opportunity(hive, body)?,
        "planner_config" => { let cfg = save_planner_config(hive, body)?; hive.bump(); json!({"ok": true, "config": cfg}) }
        "planner_run" | "plan_week" => {
            let hz = if s(&body["kind"]).trim() == "plan_week" { "week".to_string() } else { s(&body["horizon"]).trim().to_ascii_lowercase() };
            if !PLANNER_RUNNING.swap(true, Ordering::SeqCst) { hive.bump(); let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, &hz, ""); }); }
            json!({"ok": true, "running": true})
        }
        "planner_steer" => {
            let inst = s(&body["instruction"]).trim().to_string();
            if inst.is_empty() { return Err("Tell Life Planner what to change.".into()); }
            if body["remember"].as_bool() != Some(false) { let _ = add_planner_pref(hive, &inst, "always"); }
            let hz = s(&body["horizon"]).trim().to_ascii_lowercase();
            if !PLANNER_RUNNING.swap(true, Ordering::SeqCst) { hive.bump(); let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle_claimed(&h, true, &hz, &inst); }); }
            json!({"ok": true, "running": true})
        }
        "planner_update_items" => update_plan_items(hive, body)?,
        "planner_pref" => match s(&body["action"]).trim() {
            "delete" => { delete_planner_pref(hive, &s(&body["id"]))?; json!({"ok": true}) }
            _ => { let p = add_planner_pref(hive, &s(&body["text"]), &s(&body["scope"]))?; json!({"ok": true, "pref": p}) }
        },
        "planner_checkin" => checkin_plan_item(hive, &s(&body["item_id"]), &s(&body["outcome"]))?,
        "planner_sync_proofs" => sync_planner_proofs(hive)?,
        "planner_verify_devices" => {
            let prompt = "Read-only closed-loop check for today's Life Plan: check my iPhone Apple Health / workouts & sleep (`phone_*`) and Mac Focus Fortress / Screen Time activity (`mac_input`/`mac_shell`) without stealing focus unless needed, then record a brief `life_signal` summary of today's real activity and sleep so Life Planner Check-In reflects reality.";
            let started = hive.start_direct_session(&json!({"title": "Life Planner Device Check", "prompt": prompt, "node": "life_os"}))?;
            json!({"ok": true, "task_id": started["id"]})
        }
        "planner_apply" => apply_life_plan(hive, ids().as_deref())?,
        "planner_undo" => undo_life_plan(hive, ids().as_deref())?,
        "planner_dismiss" => { dismiss_life_plan(hive, &s(&body["item_id"]))?; json!({"ok": true}) }
        k @ ("scout_life" | "generate_probes") => {
            let prompt = s(&body["prompt"]);
            if prompt.trim().is_empty() { return Err("Missing action prompt.".into()); }
            let title = if k == "scout_life" { "Life OS Opportunity Scout" } else { "Knowledge Tree Probes" };
            let started = hive.start_direct_session(&json!({"title": title, "prompt": prompt, "node": "life_os"}))?;
            json!({"ok": true, "task_id": started["id"]})
        }
        other => return Err(format!("Unknown Life OS action '{other}'.")),
    };
    res["snapshot"] = snapshot(hive);
    res["life_planner"] = planner_state(hive);
    Ok(res)
}

pub fn planner_config(hive: &Hive) -> Value {
    let cur = hive.db.get("select data_json from objects where kind='life_planner_config' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).unwrap_or_else(|| json!({}));
    let mode = match s(&cur["mode"]).trim().to_ascii_lowercase().as_str() { "off" => "off", "auto" => "auto", _ => "propose" };
    json!({"mode": mode, "weekly_day": cur["weekly_day"].as_i64().unwrap_or(1).clamp(1, 7), "evening_hour": cur["evening_hour"].as_i64().unwrap_or(20).clamp(17, 23), "interval_hours": cur["interval_hours"].as_i64().unwrap_or(12).clamp(2, 168), "last_run_at": cur["last_run_at"].as_i64().unwrap_or(0), "last_error": s(&cur["last_error"])})
}

pub fn save_planner_config(hive: &Hive, patch: &Value) -> Result<Value, String> {
    let mut cfg = planner_config(hive);
    let m = s(&patch["mode"]).trim().to_ascii_lowercase();
    if matches!(m.as_str(), "off" | "propose" | "auto") { cfg["mode"] = json!(m); }
    if let Some(d) = patch["weekly_day"].as_i64() { cfg["weekly_day"] = json!(d.clamp(1, 7)); }
    if let Some(eh) = patch["evening_hour"].as_i64() { cfg["evening_hour"] = json!(eh.clamp(17, 23)); }
    if let Some(h) = patch["interval_hours"].as_i64() { cfg["interval_hours"] = json!(h.clamp(2, 168)); }
    if let Some(t) = patch["last_run_at"].as_i64() { cfg["last_run_at"] = json!(t.max(0)); }
    if let Some(e) = patch["last_error"].as_str() { cfg["last_error"] = json!(short(e, 240)); }
    let pay = json!({"kind":"life_planner_config","scope":"","status":"open","title":"Life Planner","data":cfg});
    match hive.db.get("select id from objects where kind='life_planner_config' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) {
        Some(id) => ops::update_object(hive, id, &pay)?,
        None => ops::put_object(hive, &pay)?,
    };
    Ok(cfg)
}

pub fn planner_prefs(hive: &Hive) -> Vec<Value> {
    hive.db.get("select data_json from objects where kind='life_planner_prefs' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok())
        .and_then(|v| v["prefs"].as_array().cloned()).unwrap_or_default()
}

pub fn add_planner_pref(hive: &Hive, text: &str, scope: &str) -> Result<Value, String> {
    let t = short(text.trim(), 4000);
    if t.is_empty() { return Err("Preference text is empty.".into()); }
    let mut list = planner_prefs(hive);
    let pid = format!("p-{}", now());
    if !list.iter().any(|p| s(&p["text"]).eq_ignore_ascii_case(&t)) {
        let sc = if scope == "week" { "week" } else { "always" };
        list.insert(0, json!({"id": pid, "text": t, "scope": sc, "at": now()}));
        list.truncate(50);
        if sc == "always" {
            let _ = crate::memory::save_profile_with_origin(&hive.db, &format!("planner:{pid}"), &t, &json!({"category":"life_planner","source":"Life Planner steering"}));
        }
    }
    let pay = json!({"kind":"life_planner_prefs","scope":"","status":"open","title":"Life Planner Preferences","data":{"prefs": list}});
    match hive.db.get("select id from objects where kind='life_planner_prefs' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) {
        Some(id) => { ops::update_object(hive, id, &pay)?; }
        None => { ops::put_object(hive, &pay)?; }
    }
    hive.bump();
    Ok(list.into_iter().next().unwrap_or(json!({})))
}

pub fn delete_planner_pref(hive: &Hive, id: &str) -> Result<(), String> {
    let mut list = planner_prefs(hive);
    list.retain(|p| s(&p["id"]) != id.trim());
    let pay = json!({"kind":"life_planner_prefs","scope":"","status":"open","title":"Life Planner Preferences","data":{"prefs": list}});
    if let Some(oid) = hive.db.get("select id from objects where kind='life_planner_prefs' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) {
        ops::update_object(hive, oid, &pay)?;
    }
    hive.bump();
    Ok(())
}

pub fn planner_state(hive: &Hive) -> Value {
    let cfg = planner_config(hive);
    let plan = hive.db.get("select id, status, updated, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).map(|r| {
        let mut d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
        d["id"] = r["id"].clone(); d["status"] = r["status"].clone(); d["updated"] = r["updated"].clone();
        d
    });
    json!({"mode": cfg["mode"], "weekly_day": cfg["weekly_day"], "interval_hours": cfg["interval_hours"], "last_run_at": cfg["last_run_at"], "last_error": cfg["last_error"], "running": PLANNER_RUNNING.load(Ordering::SeqCst), "prefs": planner_prefs(hive), "plan": plan})
}

pub fn normalize_iso(raw: &str, tz_off: &str) -> String {
    let mut t = raw.trim().replace(' ', "T");
    if t.is_empty() { return t; }
    if t.len() == 10 { t.push_str("T09:00:00"); }
    if t.len() >= 16 && t.as_bytes().get(10) == Some(&b'T') && t.as_bytes().get(13) == Some(&b':')
        && matches!(t.as_bytes().get(16), None | Some(b'Z' | b'z' | b'+' | b'-')) { t.insert_str(16, ":00"); }
    let tail = t.get(11..).unwrap_or("");
    if !tail.ends_with('Z') && !tail.ends_with('z') && !tail.contains('+') && !tail.contains('-') { t.push_str(if tz_off.is_empty() { "Z" } else { tz_off }); }
    t
}

fn online_mac_node(hive: &Hive) -> Option<Value> {
    hive.db.get("select * from nodes where kind='mac' and seen>=? order by seen desc limit 1", args!(now() - 90_000))
}

fn save_plan_object(hive: &Hive, status: &str, data: &Value) -> Result<i64, String> {
    let pay = json!({"kind":"life_plan","scope":"apple","status":status,"title":"Life Plan","data":data});
    let v = match hive.db.get("select id from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) {
        Some(id) => ops::update_object(hive, id, &pay)?,
        None => ops::put_object(hive, &pay)?,
    };
    Ok(v["id"].as_i64().unwrap_or(0))
}

pub fn maybe_run_planner(hive: &Arc<Hive>) -> bool {
    let cfg = planner_config(hive);
    if s(&cfg["mode"]) == "off" || PLANNER_RUNNING.load(Ordering::SeqCst) || hive.is_stub() || online_mac_node(hive).is_none() { return false; }
    let goals = hive.db.get("select count(*) as n from objects where kind='life_goal' and status not in ('deleted','archived')", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    let mems = hive.db.get("select count(*) as n from memory where tier='profile' and coalesce(archived_at,0)=0", &[]).and_then(|r| r["n"].as_i64()).unwrap_or(0);
    if goals == 0 && mems < 5 { return false; }
    let (ts, last) = (now(), cfg["last_run_at"].as_i64().unwrap_or(0));
    let due_ms = cfg["interval_hours"].as_i64().unwrap_or(12).max(2) * 3_600_000;
    let idx_done = hive.db.get("select coalesce(max(updated),0) as t from tasks where status='done' and lower(title) like 'index my life%'", &[]).and_then(|r| r["t"].as_i64()).unwrap_or(0);
    if last > 0 && ts.saturating_sub(last) < due_ms && !(idx_done > last && ts.saturating_sub(last) >= 4 * 3_600_000) { return false; }
    let h = hive.clone(); std::thread::spawn(move || { let _ = run_planner_cycle(&h, false, "", ""); });
    true
}

pub fn balance_opportunities(opps: &[Value], max_admin: usize, limit: usize) -> Vec<Value> {
    let is_admin = |sc: &str, t: &str| matches!(sc, "finance_subs" | "housing_errands" | "obligations" | "travel_mobility" | "career_finance") || ["bill", "visa", "chase", "uwcu", "at&t", "citation", "insurance", "locker", "access card"].iter().any(|k| t.contains(k));
    let (mut out, mut admin_n) = (Vec::new(), 0usize);
    for o in opps.iter().filter(|o| !matches!(s(&o["status"]).as_str(), "done" | "dismissed")) {
        let (sc, tl) = (s(&o["scope"]).to_ascii_lowercase(), s(&o["title"]).to_ascii_lowercase());
        if out.iter().any(|u: &Value| title_overlap(&s(&u["title"]), &s(&o["title"])) >= 0.65) { continue; }
        if is_admin(&sc, &tl) { if admin_n >= max_admin { continue; } admin_n += 1; }
        out.push(json!({"title": o["title"], "scope": o["scope"], "action_kind": o["data"]["action_kind"], "why_now": o["data"]["why_now"], "rationale": o["data"]["rationale"]}));
        if out.len() >= limit { break; }
    }
    out
}

fn fmt_iso_with_offset(epoch_ms: i64, tz_off: &str) -> String {
    let off_secs = if tz_off.len() >= 6 && matches!(tz_off.as_bytes()[0], b'+' | b'-') && tz_off.as_bytes()[3] == b':' {
        let sgn = if tz_off.starts_with('-') { -1i64 } else { 1 };
        sgn * (tz_off[1..3].parse::<i64>().unwrap_or(0) * 3600 + tz_off[4..6].parse::<i64>().unwrap_or(0) * 60)
    } else { 0 };
    let loc = epoch_ms / 1000 + off_secs;
    let (days, sod) = (loc.div_euclid(86_400), loc.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:00{}", sod / 3600, (sod % 3600) / 60, if tz_off.is_empty() { "Z" } else { tz_off })
}

pub fn resolve_overlaps(items: &mut [Value], existing: &[Value], tz_off: &str) {
    let mut busy: Vec<(i64, i64)> = existing.iter().filter(|e| e["all_day"] != true).filter_map(|e| {
        let (a, b) = (Hive::parse_schedule_ms(&e["start"], 0), Hive::parse_schedule_ms(&e["end"], 0));
        (a > 0 && b > a).then_some((a, b))
    }).collect();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (mut st, mut en) = (Hive::parse_schedule_ms(&it["start"], 0), Hive::parse_schedule_ms(&it["end"], 0));
        if st <= 0 || en <= st { continue; }
        let dur = (en - st).clamp(15 * 60_000, 6 * 3_600_000);
        en = st + dur;
        for _ in 0..24 {
            if let Some(&(_, bend)) = busy.iter().find(|&&(bs, be)| st < be && en > bs) {
                st = ((bend + 14 * 60_000) / (15 * 60_000)) * (15 * 60_000);
                en = st + dur;
            } else { break; }
        }
        it["start"] = json!(fmt_iso_with_offset(st, tz_off));
        it["end"] = json!(fmt_iso_with_offset(en, tz_off));
        busy.push((st, en));
    }
}

pub fn planner_history(hive: &Hive) -> Vec<Value> {
    hive.db.get("select data_json from objects where kind='life_planner_history' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok())
        .and_then(|v| v["entries"].as_array().cloned()).unwrap_or_default()
}

pub fn record_checkin_history(hive: &Hive, item: &Value, outcome: &str, proof: &str) {
    let mut list = planner_history(hive);
    let id = s(&item["id"]);
    let start_hr = s(&item["start"]).get(11..13).and_then(|h| h.parse::<i64>().ok()).unwrap_or(-1);
    let rec = json!({"id": id, "title": short(&s(&item["title"]), 80), "pillar": s(&item["pillar"]), "start_hour": start_hr, "outcome": outcome, "proof": proof, "at": now()});
    list.retain(|e| !(s(&e["id"]) == id && now().saturating_sub(e["at"].as_i64().unwrap_or(0)) < 24 * 3_600_000));
    list.insert(0, rec);
    list.truncate(40);
    let pay = json!({"kind":"life_planner_history","scope":"","status":"open","title":"Life Planner Check-In History","data":{"entries": list}});
    match hive.db.get("select id from objects where kind='life_planner_history' and status!='deleted' order by id desc limit 1", &[]).and_then(|r| r["id"].as_i64()) {
        Some(oid) => { let _ = ops::update_object(hive, oid, &pay); }
        None => { let _ = ops::put_object(hive, &pay); }
    }
}

pub fn slippage_hints(history: &[Value]) -> Vec<String> {
    let mut buckets: std::collections::BTreeMap<(String, i64), (usize, usize)> = Default::default();
    for e in history {
        let (p, hr, oc) = (s(&e["pillar"]), e["start_hour"].as_i64().unwrap_or(-1), s(&e["outcome"]));
        if p.is_empty() || hr < 0 { continue; }
        let slot = buckets.entry((p, hr)).or_default();
        if oc == "done" { slot.0 += 1; } else if matches!(oc.as_str(), "moved" | "partial") { slot.1 += 1; }
    }
    buckets.into_iter().filter(|&(_, (d, slip))| slip >= 2 && slip > d)
        .map(|((p, hr), (d, slip))| format!("{p} around {hr:02}:00 slipped {slip}x ({d} done) — try a different time window")).collect()
}

fn next_local_day(local_now: &str, tz_off: &str, add_days: i64) -> String {
    let base_ms = Hive::parse_schedule_ms(&json!(local_now), now());
    fmt_iso_with_offset(base_ms + add_days * 86_400_000, tz_off).get(0..10).unwrap_or("").to_string()
}

pub fn run_planner_cycle(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    if PLANNER_RUNNING.swap(true, Ordering::SeqCst) { return json!({"ok": false, "error": "Life Planner is already running."}); }
    run_planner_cycle_claimed(hive, force, horizon_override, steer_instruction)
}

fn run_planner_cycle_claimed(hive: &Arc<Hive>, force: bool, horizon_override: &str, steer_instruction: &str) -> Value {
    struct Guard<'a>(&'a Hive);
    impl Drop for Guard<'_> { fn drop(&mut self) { PLANNER_RUNNING.store(false, Ordering::SeqCst); self.0.bump(); } }
    let _g = Guard(hive); hive.bump();
    let cfg = planner_config(hive);
    if !force && s(&cfg["mode"]) == "off" { return json!({"ok": false, "skipped": "off"}); }
    let Ok(eng) = hive.resolve_engine("") else { let _ = save_planner_config(hive, &json!({"last_error":"No AI provider signed in."})); return json!({"ok":false}); };
    let Ok(sel) = crate::hive::chat_selection_with_models(&eng, &json!({"effort":"medium"}), &hive.raw_provider_models(Hive::engine_id(&eng))) else { return json!({"ok":false}); };
    let (mut events_v, mut reminders_v, mut done_rems_v, mut tz, mut tz_off, mut local_now, mut weekday) = (json!([]), json!([]), json!([]), "UTC".to_string(), "Z".to_string(), String::new(), 0i64);
    if let Some(mac) = online_mac_node(hive) {
        if let Ok(p) = hive.call_node(&mac, "mac_apple", &json!({"action":"list_events","limit":80}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())) {
            if p["events"].is_array() { events_v = p["events"].clone(); }
            if !s(&p["tz"]).is_empty() { tz = s(&p["tz"]); }
            if let Some(off) = p["tz_offset_secs"].as_i64() { let a = off.unsigned_abs(); tz_off = format!("{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, a / 3600, (a % 3600) / 60); }
            if !s(&p["local_now"]).is_empty() { local_now = s(&p["local_now"]); }
            weekday = p["weekday"].as_i64().unwrap_or(0);
        }
        if let Ok(p) = hive.call_node(&mac, "mac_apple", &json!({"action":"list_reminders","include_completed":true,"limit":120}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())) {
            if let Some(arr) = p["reminders"].as_array() {
                reminders_v = Value::Array(arr.iter().filter(|r| r["completed"] != true).cloned().collect());
                done_rems_v = Value::Array(arr.iter().filter(|r| r["completed"] == true).take(16).cloned().collect());
            }
        }
    }
    let prev = planner_state(hive)["plan"].clone();
    let mut skip_titles: Vec<String> = prev["dismissed_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    for it in prev["items"].as_array().into_iter().flatten() {
        if matches!(s(&it["status"]).as_str(), "applied" | "dismissed") && !s(&it["title"]).is_empty() && !skip_titles.contains(&s(&it["title"])) { skip_titles.push(s(&it["title"])); }
    }
    skip_titles.truncate(40);
    let snap = snapshot(hive);
    let brief = crate::db::brief::compile_context_brief(hive, "", "", Some(2200));
    let contacts = hive.db.all("select title as name, substr(value,1,140) as info from memory where tier='contact' and coalesce(archived_at,0)=0 order by coalesce(acks,0) desc, updated desc limit 24", &[]);
    let learning: Vec<Value> = snap["knowledge"].as_array().into_iter().flatten().take(14).map(|k| json!({"title": k["title"], "scope": k["scope"], "mastery": k["data"]["mastery"]})).collect();
    let bal_opps = balance_opportunities(snap["opportunities"].as_array().map(Vec::as_slice).unwrap_or(&[]), 4, 20);
    let prefs = planner_prefs(hive);
    let history = planner_history(hive);
    let hints = slippage_hints(&history);
    let local_hr = local_now.get(11..13).and_then(|h| h.parse::<i64>().ok()).unwrap_or(18);
    let target_day = if horizon_override == "today" || (horizon_override.is_empty() && local_hr < 11) { next_local_day(&local_now, &tz_off, 0) } else { next_local_day(&local_now, &tz_off, 1) };
    let horizon = if horizon_override == "week" || horizon_override == "horizon" || (horizon_override.is_empty() && weekday > 0 && weekday == cfg["weekly_day"].as_i64().unwrap_or(1)) { "horizon" } else { "tomorrow" };
    let schema = json!({"type":"object","additionalProperties":false,"required":["summary","daily_budget_note","horizon_days","blocks","reminders"],"properties":{
        "summary":{"type":"string"}, "daily_budget_note":{"type":"string"},
        "horizon_days":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["date","theme","focus"],"properties":{"date":{"type":"string"},"theme":{"type":"string"},"focus":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","pillar","notes"],"properties":{"title":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"notes":{"type":"string"}}}}}}},
        "blocks":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","start","end","pillar","rationale","notes","reminder_titles"],"properties":{"title":{"type":"string"},"start":{"type":"string"},"end":{"type":"string"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"rationale":{"type":"string"},"notes":{"type":"string"},"reminder_titles":{"type":"array","items":{"type":"string"}}}}},
        "reminders":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["title","due","list","priority","pillar","rationale","notes"],"properties":{"title":{"type":"string"},"due":{"type":"string"},"list":{"type":"string"},"priority":{"type":"integer"},"pillar":{"type":"string","enum":["health","meals_sleep","club","projects","learning","social","admin"]},"rationale":{"type":"string"},"notes":{"type":"string"}}}}
    }});
    let steer_head = if steer_instruction.trim().is_empty() {
        String::new()
    } else {
        format!("HIGHEST-PRIORITY OWNER REVISION INSTRUCTION (MUST OBEY LITERALLY — DROP or MODIFY any contradicting items from `previous_plan_items` or `balanced_opportunities`):\n\"\"\"\n{}\n\"\"\"\n\n", steer_instruction.trim())
    };
    let prompt = format!("{steer_head}You are Hive's calm Personal Life Planner using a 2-rhythm model (NEVER overwhelm the owner with multi-day hour-by-hour micromanagement):\n0. **OBEY `planner_preferences` AND `steer_instruction` ABOVE ALL ELSE:** If the owner said a meeting/team/activity is paused for a break, REMOVE IT completely from blocks, reminders, and horizon_days. If the owner asked for more time on specific topics (learning, podcasts, long-term strategy, explicit friend names, shorter realistic durations for small tasks), make those concrete changes visibly in BOTH `{target_day}` blocks AND `horizon_days`.\n1. **`horizon_days` (Next 4–5 Days High-Level Focus, NO hourly times):** Emit 4–5 upcoming dates starting from `{target_day}` with a 2–3 word `theme` and ONLY 2–4 crisp high-level `focus` items per day (3–7 words each, concrete detail inside `notes`) spanning real priorities (`owner_notes_highest_priority`, `club`, `projects`, `learning`, `health`, `social`). Respect seasonal breaks in `planner_preferences` and keep `admin` to at most 1 lightweight focus item.\n2. **`blocks` (SINGLE DAY ONLY — `{target_day}`):** Plan ONLY `{target_day}` (the night-before schedule for tomorrow) with 5–8 clean, breathable blocks: realistic lunch/dinner (meal idea + estimated spend in `notes`), sleep wind-down anchor, solo movement, and 2–3 priority blocks drawn from `{target_day}`'s horizon focus (max 1 short consolidated `admin` block). Size every block realistically (never stretch a 15-minute chore into 3 hours) and put explicit concrete actions and specific people names from `contacts` in `notes`. For each block, populate `reminder_titles` with the exact titles from `reminders` that belong inside that time block (empty `[]` if none). Zero overlap with `existing_events`; emit ISO-8601 WITH seconds and exact `tz_offset` strictly on `{target_day}` (and optional wind-down past midnight).\n3. **`reminders` (3–6 ultra-crisp 3–6 word action titles):** Short scannable action titles — put the concrete cue -> first action inside `notes`, NEVER long titles.\n4. **Learn from `planner_preferences`, `steer_instruction`, and `slippage_hints`:** Never repeat corrected assumptions or time slots that consistently slipped. Keep `summary` under 140 chars and `daily_budget_note` under 90 chars.");
    let input = json!({"now_ms": now(), "local_now": local_now, "target_day": target_day, "tz": tz, "tz_offset": tz_off, "horizon": horizon, "steer_instruction": steer_instruction, "planner_preferences": prefs, "slippage_hints": hints, "checkin_history": history.iter().take(12).collect::<Vec<_>>(), "owner_notes_highest_priority": list_kind(hive, "note", 15), "personal_brief": brief["brief_text"], "goals": snap["goals"], "signals": snap["signals"], "learning_tree": learning, "contacts": contacts, "balanced_opportunities": bal_opps, "action_defaults": list_kind(hive, "action_default", 24), "existing_events": events_v, "existing_reminders": reminders_v, "previous_plan_items": if steer_instruction.is_empty() { json!([]) } else { prev["items"].clone() }, "skip_titles": skip_titles}).to_string();
    match runner::plan(&eng, hive.repo.as_deref().unwrap_or(&hive.state), &hive.state, runner::PlanOpts { prompt: &prompt, schema: &schema, input: &input, mcp_url: None, selection: (&sel.0, &sel.1), timeout_secs: 150, read_only: true }) {
        Ok((plan, _)) => {
            let mut items = Vec::new();
            for (i, b) in plan["blocks"].as_array().into_iter().flatten().take(10).enumerate() {
                let (title, start, end) = (s(&b["title"]).trim().to_string(), normalize_iso(&s(&b["start"]), &tz_off), normalize_iso(&s(&b["end"]), &tz_off));
                if !title.is_empty() && !start.is_empty() && !end.is_empty() {
                    let rts: Vec<String> = b["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(|x| x.trim().to_string())).filter(|x| !x.is_empty()).collect();
                    items.push(json!({"id": format!("cal-{}", i + 1), "kind": "calendar", "title": short(&title, 72), "start": start, "end": end, "calendar": "Hive", "pillar": s(&b["pillar"]), "category": s(&b["pillar"]), "rationale": short(&s(&b["rationale"]), 160), "notes": short(&s(&b["notes"]), 320), "reminder_titles": rts, "reminder_ids": [], "included": true, "status": "pending", "external_id": ""}));
                }
            }
            resolve_overlaps(&mut items, events_v.as_array().map(Vec::as_slice).unwrap_or(&[]), &tz_off);
            for (i, r) in plan["reminders"].as_array().into_iter().flatten().take(8).enumerate() {
                let title = s(&r["title"]).trim().to_string();
                if title.is_empty() { continue; }
                let due = { let d = s(&r["due"]); if d.trim().is_empty() { String::new() } else { normalize_iso(&d, &tz_off) } };
                items.push(json!({"id": format!("rem-{}", i + 1), "kind": "reminder", "title": short(&title, 64), "due": due, "list": s(&r["list"]).trim(), "priority": r["priority"].as_i64().unwrap_or(5).clamp(0, 9), "pillar": s(&r["pillar"]), "rationale": short(&s(&r["rationale"]), 160), "notes": short(&s(&r["notes"]), 320), "block_id": "", "included": true, "status": "pending", "external_id": ""}));
            }
            link_blocks_and_reminders(&mut items);
            let hdays: Vec<Value> = plan["horizon_days"].as_array().into_iter().flatten().take(7).enumerate().map(|(di, d)| {
                let focus: Vec<Value> = d["focus"].as_array().into_iter().flatten().take(5).enumerate().map(|(fi, f)| json!({"id": format!("f-{di}-{fi}"), "title": short(&s(&f["title"]), 72), "pillar": s(&f["pillar"]), "notes": short(&s(&f["notes"]), 240)})).collect();
                json!({"date": s(&d["date"]), "theme": short(&s(&d["theme"]), 36), "focus": focus})
            }).collect();
            let ts = now();
            let _ = save_plan_object(hive, "proposed", &json!({"horizon": horizon, "target_day": target_day, "summary": short(&s(&plan["summary"]), 180), "daily_budget_note": short(&s(&plan["daily_budget_note"]), 110), "tz": tz, "tz_offset": tz_off, "local_now": local_now, "generated_at": ts, "applied_at": 0, "horizon_days": hdays, "items": items, "existing_events": events_v, "existing_reminders": reminders_v, "completed_reminders": done_rems_v, "dismissed_titles": skip_titles}));
            let _ = save_planner_config(hive, &json!({"last_run_at": ts, "last_error": ""}));
            if s(&cfg["mode"]) == "auto" && steer_instruction.is_empty() && !items.is_empty() { let _ = apply_life_plan(hive, None); }
            json!({"ok": true, "count": items.len()})
        }
        Err(e) => { let _ = save_planner_config(hive, &json!({"last_error": e})); json!({"ok": false, "error": e}) }
    }
}

pub fn update_plan_items(hive: &Hive, body: &Value) -> Result<Value, String> {
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    if let Some(hdays) = body["horizon_days"].as_array() { data["horizon_days"] = Value::Array(hdays.clone()); }
    if let Some(items) = body["items"].as_array() { data["items"] = Value::Array(items.clone()); }
    else if let Some(it) = body["item"].as_object() {
        let id = it.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let arr = data["items"].as_array_mut().ok_or("Invalid plan items.")?;
        if let Some(ex) = arr.iter_mut().find(|x| s(&x["id"]) == id) { *ex = Value::Object(it.clone()); } else { arr.push(Value::Object(it.clone())); }
    } else if !s(&body["delete_id"]).is_empty() {
        let did = s(&body["delete_id"]);
        if let Some(arr) = data["items"].as_array_mut() { arr.retain(|x| s(&x["id"]) != did); }
    }
    let prev_st = s(&row["status"]);
    let st = if data["items"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["status"]) == "pending")) { "proposed" } else { prev_st.as_str() };
    let _ = save_plan_object(hive, st, &data)?;
    hive.bump();
    Ok(json!({"ok": true}))
}

pub fn checkin_plan_item(hive: &Hive, item_id: &str, outcome: &str) -> Result<Value, String> {
    let oc = match outcome.trim() { "done" | "partial" | "moved" => outcome.trim(), _ => return Err("Use done, partial, or moved.".into()) };
    let row = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut matched = None;
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["id"]) == item_id.trim() { it["checkin"] = json!(oc); it["checkin_at"] = json!(now()); matched = Some(it.clone()); }
    }
    if let Some(it) = matched { record_checkin_history(hive, &it, oc, "manual"); }
    let _ = save_plan_object(hive, &s(&row["status"]), &data)?;
    hive.bump();
    Ok(json!({"ok": true, "outcome": oc}))
}

pub fn reconcile_completed_reminders(hive: &Hive, data: &mut Value, completed: &[Value]) -> usize {
    let mut auto_done = 0usize;
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["kind"]) != "reminder" || !s(&it["checkin"]).is_empty() { continue; }
        let (ext, title) = (s(&it["external_id"]), s(&it["title"]));
        let hit = completed.iter().any(|r| (!ext.is_empty() && s(&r["external_id"]) == ext) || title_overlap(&s(&r["title"]), &title) >= 0.75);
        if hit {
            it["checkin"] = json!("done"); it["checkin_at"] = json!(now()); it["proof"] = json!("apple_reminders");
            record_checkin_history(hive, it, "done", "apple_reminders");
            auto_done += 1;
        }
    }
    auto_done
}

pub fn sync_planner_proofs(hive: &Arc<Hive>) -> Result<Value, String> {
    let Some(row) = hive.db.get("select status, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) else { return Ok(json!({"ok": true, "auto_done": 0})); };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut completed = Vec::new();
    if let Some(mac) = online_mac_node(hive) {
        if let Ok(p) = hive.call_node(&mac, "mac_apple", &json!({"action":"list_reminders","include_completed":true,"limit":120}), 0, 25).and_then(|r| serde_json::from_str::<Value>(&s(&r["text"])).map_err(|e| e.to_string())) {
            if let Some(arr) = p["reminders"].as_array() {
                data["existing_reminders"] = Value::Array(arr.iter().filter(|r| r["completed"] != true).cloned().collect());
                completed = arr.iter().filter(|r| r["completed"] == true).take(16).cloned().collect();
                data["completed_reminders"] = Value::Array(completed.clone());
            }
        }
    }
    let auto_done = reconcile_completed_reminders(hive, &mut data, &completed);
    let _ = save_plan_object(hive, &s(&row["status"]), &data)?;
    hive.bump();
    Ok(json!({"ok": true, "auto_done": auto_done, "proofs": passive_proofs(hive)}))
}

pub fn passive_proofs(hive: &Hive) -> Value {
    let pulse = hive.db.get("select data_json from objects where kind='life_pulse' order by updated desc limit 1", &[]).and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok()).and_then(|v| v["events"].as_array().cloned()).unwrap_or_default();
    let recent_pulse: Vec<Value> = pulse.into_iter().rev().take(6).collect();
    let done_tasks = hive.db.all("select title, updated from tasks where status='done' and updated>=? and lower(title) not like 'index my life%' order by updated desc limit 8", args!(now() - 2 * 86_400_000));
    let done_rems = hive.db.get("select data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[])
        .and_then(|r| serde_json::from_str::<Value>(&s(&r["data_json"])).ok())
        .and_then(|v| v["completed_reminders"].as_array().cloned()).unwrap_or_default();
    let health_focus = hive.db.all("select title, scope, substr(data_json,1,180) as detail, updated from objects where kind='life_signal' and status not in ('deleted','archived') order by updated desc limit 4", &[]);
    let history = planner_history(hive);
    let (mut d, mut p, mut m) = (0usize, 0usize, 0usize);
    for e in &history { match s(&e["outcome"]).as_str() { "done" => d += 1, "partial" => p += 1, "moved" => m += 1, _ => {} } }
    json!({"sleep_wake": recent_pulse, "completed_work": done_tasks, "completed_reminders": done_rems, "health_focus": health_focus, "history_stats": {"done": d, "partial": p, "moved": m}, "slippage_hints": slippage_hints(&history)})
}

pub fn apply_life_plan(hive: &Arc<Hive>, selected_ids: Option<&[String]>) -> Result<Value, String> {
    let mac = online_mac_node(hive).ok_or("Connect your Mac so Hive can write to Apple Calendar & Reminders.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No active Life Plan to apply.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let (mut applied_cal, mut applied_rem, mut failed) = (0usize, 0usize, 0usize);
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["status"]) != "pending" || it["included"] == false { continue; }
        if selected_ids.is_some_and(|w| !w.iter().any(|x| x == &s(&it["id"]))) { it["status"] = json!("skipped"); continue; }
        let req = if s(&it["kind"]) == "calendar" {
            json!({"action":"create_event","title":s(&it["title"]),"calendar":if s(&it["calendar"]).is_empty() { "Hive".into() } else { s(&it["calendar"]) },"start":s(&it["start"]),"end":s(&it["end"]),"notes":s(&it["notes"])})
        } else {
            json!({"action":"create_reminder","title":s(&it["title"]),"list":s(&it["list"]),"due":s(&it["due"]),"priority":it["priority"].as_i64().unwrap_or(5),"notes":s(&it["notes"])})
        };
        match hive.call_node(&mac, "mac_apple", &req, 0, 25) {
            Ok(r) if r["error"].is_null() => { it["status"] = json!("applied"); it["external_id"] = json!(s(&r["external_id"])); if s(&it["kind"]) == "calendar" { applied_cal += 1; } else { applied_rem += 1; } }
            Ok(r) => { it["error"] = json!(short(&s(&r["error"]), 160)); failed += 1; }
            Err(e) => { it["error"] = json!(short(&e, 160)); failed += 1; }
        }
    }
    data["applied_at"] = json!(now());
    let _ = save_plan_object(hive, if applied_cal + applied_rem > 0 { "applied" } else { "proposed" }, &data)?;
    hive.bump();
    Ok(json!({"ok": true, "applied_calendar": applied_cal, "applied_reminders": applied_rem, "failed": failed}))
}

pub fn undo_life_plan(hive: &Arc<Hive>, item_ids: Option<&[String]>) -> Result<Value, String> {
    let mac = online_mac_node(hive).ok_or("Connect your Mac to undo synced Calendar & Reminders items.")?;
    let row = hive.db.get("select id, data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]).ok_or("No Life Plan to undo.")?;
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut deleted = 0usize;
    for it in data["items"].as_array_mut().into_iter().flatten() {
        let ext = s(&it["external_id"]);
        if s(&it["status"]) != "applied" || ext.is_empty() || item_ids.is_some_and(|w| !w.iter().any(|x| x == &s(&it["id"]))) { continue; }
        let act = if s(&it["kind"]) == "calendar" { "delete_event" } else { "delete_reminder" };
        if hive.call_node(&mac, "mac_apple", &json!({"action": act, "external_id": ext}), 0, 25).is_ok() { it["status"] = json!("undone"); it["external_id"] = json!(""); deleted += 1; }
    }
    let left = data["items"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["status"]) == "applied"));
    let _ = save_plan_object(hive, if left { "applied" } else { "dismissed" }, &data)?;
    hive.bump();
    Ok(json!({"ok": true, "deleted": deleted}))
}

pub fn dismiss_life_plan(hive: &Hive, item_id: &str) -> Result<(), String> {
    let Some(row) = hive.db.get("select data_json from objects where kind='life_plan' and status!='deleted' order by id desc limit 1", &[]) else { return Ok(()); };
    let mut data: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
    let mut dis: Vec<String> = data["dismissed_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let w = item_id.trim();
    for it in data["items"].as_array_mut().into_iter().flatten() {
        if s(&it["status"]) == "pending" && (w.is_empty() || s(&it["id"]) == w) {
            it["status"] = json!("dismissed");
            if !s(&it["title"]).is_empty() && !dis.contains(&s(&it["title"])) { dis.push(s(&it["title"])); }
        }
    }
    dis.truncate(40); data["dismissed_titles"] = json!(dis);
    let pending = data["items"].as_array().is_some_and(|a| a.iter().any(|x| s(&x["status"]) == "pending"));
    let _ = save_plan_object(hive, if pending { "proposed" } else { "dismissed" }, &data)?;
    hive.bump();
    Ok(())
}

pub fn link_blocks_and_reminders(items: &mut [Value]) {
    let rems: Vec<(String, String, String)> = items.iter().filter(|i| s(&i["kind"]) == "reminder")
        .map(|r| (s(&r["id"]), s(&r["title"]), s(&r["pillar"]))).collect();
    let mut rem_to_block: std::collections::HashMap<String, String> = Default::default();
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "calendar") {
        let (bid, blob, bp) = (s(&it["id"]), format!("{} {}", s(&it["title"]), s(&it["notes"])), s(&it["pillar"]));
        let explicit: Vec<String> = it["reminder_titles"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let mut rids = Vec::new();
        for (rid, rtitle, rp) in &rems {
            let hit = explicit.iter().any(|et| et.eq_ignore_ascii_case(rtitle) || title_overlap(et, rtitle) >= 0.6)
                || title_overlap(&blob, rtitle) >= 0.5
                || (!bp.is_empty() && bp == *rp && title_overlap(&blob, rtitle) >= 0.34);
            if hit && !rids.contains(rid) { rids.push(rid.clone()); rem_to_block.entry(rid.clone()).or_insert_with(|| bid.clone()); }
        }
        it["reminder_ids"] = json!(rids);
    }
    for it in items.iter_mut().filter(|i| s(&i["kind"]) == "reminder") {
        if let Some(bid) = rem_to_block.get(&s(&it["id"])) { it["block_id"] = json!(bid); }
    }
}

pub fn title_overlap(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::HashSet<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(|w| w.to_ascii_lowercase()).collect() };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() { 0.0 } else { wa.intersection(&wb).count() as f64 / (wa.len().min(wb.len()) as f64) }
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
        assert_eq!(planner_config(&hive)["mode"], json!("propose"));
        let c1 = handle_action(&hive, &json!({"kind": "planner_config", "mode": "auto", "interval_hours": 8})).unwrap();
        assert_eq!((&c1["config"]["mode"], &c1["life_planner"]["interval_hours"]), (&json!("auto"), &json!(8)));
        assert_eq!(normalize_iso("2026-12-18T08:30", "-06:00"), "2026-12-18T08:30:00-06:00");
        save_plan_object(&hive, "proposed", &json!({"summary":"Gym + bill","generated_at":now(),"applied_at":0,"items":[{"id":"cal-1","kind":"calendar","title":"Gym","start":"2026-12-18T08:00:00-06:00","end":"2026-12-18T09:00:00-06:00","status":"pending","external_id":""}],"dismissed_titles":[]})).unwrap();
        assert_eq!(planner_state(&hive)["plan"]["status"], json!("proposed"));
        dismiss_life_plan(&hive, "cal-1").unwrap();
        assert_eq!(planner_state(&hive)["plan"]["status"], json!("dismissed"));
        assert!(title_overlap("Clear Urgent Legal, Insurance & Billing Alerts (UWCU, PA MDJ)", "Clear P99 Legal, Insurance & Billing Alerts (UWCU, PA MDJ)") >= 0.70);
        // Deterministic conflict solver shifts colliding blocks cleanly past existing Apple Calendar events.
        let mut blks = vec![json!({"id":"cal-1","kind":"calendar","title":"Gym","start":"2026-12-18T10:00:00-06:00","end":"2026-12-18T11:00:00-06:00"})];
        resolve_overlaps(&mut blks, &[json!({"start":"2026-12-18T09:30:00-06:00","end":"2026-12-18T10:30:00-06:00"})], "-06:00");
        assert!(s(&blks[0]["start"]).starts_with("2026-12-18T10:30") || s(&blks[0]["start"]).starts_with("2026-12-18T10:45"), "got {}", blks[0]["start"]);
        // Anti-urgency-hijack: admin alerts capped so club & health stay visible.
        let raw_opps = vec![json!({"status":"open","scope":"finance_subs","title":"Pay bill A","data":{}}), json!({"status":"open","scope":"finance_subs","title":"Pay bill B","data":{}}), json!({"status":"open","scope":"club_campus","title":"Post winter club kickoff","data":{}})];
        let bal = balance_opportunities(&raw_opps, 1, 10);
        assert_eq!(bal.len(), 2);
        assert!(bal.iter().any(|o| s(&o["scope"]) == "club_campus"));
        let pref = add_planner_pref(&hive, "Semester ended: drop WiTri, use solo gym & swim", "always").unwrap();
        assert_eq!(planner_prefs(&hive).len(), 1);
        delete_planner_pref(&hive, &s(&pref["id"])).unwrap();
        assert_eq!(planner_prefs(&hive).len(), 0);
        checkin_plan_item(&hive, "cal-1", "done").unwrap();
        // Slippage feedback loop learns recurring moved/partial slots and feeds hints into future plans.
        let hist = vec![
            json!({"pillar":"health","start_hour":19,"outcome":"moved"}),
            json!({"pillar":"health","start_hour":19,"outcome":"partial"}),
            json!({"pillar":"club","start_hour":14,"outcome":"done"}),
        ];
        let hints = slippage_hints(&hist);
        assert_eq!(hints.len(), 1);
        assert!(hints[0].contains("health around 19:00"));
        // Passive triangulation reconciles completed Apple Reminders automatically.
        let mut pdata = json!({"items":[{"id":"rem-1","kind":"reminder","title":"Pay UWCU Visa","external_id":"ek-1","status":"applied"}]});
        assert_eq!(reconcile_completed_reminders(&hive, &mut pdata, &[json!({"external_id":"ek-1","title":"Pay UWCU Visa","completed":true})]), 1);
        assert_eq!((&pdata["items"][0]["checkin"], &pdata["items"][0]["proof"]), (&json!("done"), &json!("apple_reminders")));
        assert!(passive_proofs(&hive)["history_stats"]["done"].as_u64().unwrap_or(0) >= 1);
        // Bidirectional block <-> reminder linking resolves both explicit reminder_titles and text/pillar overlap.
        let mut linked = vec![
            json!({"id":"cal-1","kind":"calendar","title":"Free-Window Banking & Bills","pillar":"admin","notes":"Pay UWCU Visa and check Chase payment letter","reminder_titles":["Pay UWCU Visa"]}),
            json!({"id":"rem-1","kind":"reminder","title":"Pay UWCU Visa","pillar":"admin"}),
            json!({"id":"rem-2","kind":"reminder","title":"Check Chase payment letter","pillar":"admin"}),
        ];
        link_blocks_and_reminders(&mut linked);
        assert_eq!(linked[0]["reminder_ids"], json!(["rem-1", "rem-2"]));
        assert_eq!((&linked[1]["block_id"], &linked[2]["block_id"]), (&json!("cal-1"), &json!("cal-1")));
        // Durable planner pref saves untruncated (>240 chars) AND syncs into Knowledge Base profile memory.
        let long_pref = "Future break plan: ".to_string() + &"record podcast episodes, reach out to club leads, visit friends in Chicago, ".repeat(5);
        let saved_p = add_planner_pref(&hive, &long_pref, "always").unwrap();
        assert!(s(&saved_p["text"]).len() > 260);
        assert!(!crate::memory::search(&hive.db, "visit friends Chicago podcast", "profile", 4).is_empty());
    }
}
