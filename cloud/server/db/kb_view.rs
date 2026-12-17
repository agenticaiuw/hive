//! Tiered, auto-ranked, inline-editable interactive HTML Knowledge Base + Always-On System Agents view.
use crate::{args, db::manager, hive::Hive, memory, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

fn goal_terms(hive: &Hive) -> Vec<String> {
    hive.db.all("select title, scope from objects where kind='life_goal' and status not in ('deleted','archived') limit 24", &[])
        .into_iter().flat_map(|r| format!("{} {}", s(&r["title"]), s(&r["scope"])).split(|c: char| !c.is_ascii_alphanumeric()).map(|w| w.to_ascii_lowercase()).filter(|w| w.len() >= 4).collect::<Vec<_>>()).collect()
}

fn rank_score(blob: &str, acks: i64, exposures: i64, pinned: bool, hidden: bool, is_default: bool, gterms: &[String]) -> i64 {
    if hidden { return -1000; }
    let low = blob.to_ascii_lowercase();
    let mut sc = if pinned { 1000 } else { 0 } + acks * 45 + (exposures.min(10)) * 3 + if is_default { 55 } else { 0 };
    if ["mother", "father", "sister", "brother", "family", "mom", "dad", "president", "head of", "lead", "advisor", "exec", "direct report", "founder", "co-founder", "partner", "spouse"].iter().any(|k| low.contains(k)) { sc += 70; }
    if low.contains("primary channel") || low.contains("tone:") || low.contains("usual") { sc += 25; }
    if low.contains("facetime contact") && low.len() < 120 { sc -= 40; }
    let ghit = gterms.iter().filter(|t| low.contains(t.as_str())).take(3).count() as i64;
    sc + ghit * 18
}

pub fn snapshot(hive: &Hive) -> Value {
    let gterms = goal_terms(hive);
    let mut contacts = Vec::new();
    let mut profiles = Vec::new();
    let mut playbooks = Vec::new();
    for r in hive.db.all("select * from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by updated desc limit 500", &[]) {
        let tier = s(&r["tier"]);
        let m: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        let (id, acks, exps, pin, hid) = (r["id"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0), r["exposures"].as_i64().unwrap_or(0), m["pinned"] == true, m["hidden"] == true);
        let blob = format!("{} {} {} {}", s(&r["key"]), s(&r["title"]), s(&r["value"]), s(&m["org"]));
        let score = rank_score(&blob, acks, exps, pin, hid, false, &gterms);
        let core = !hid && (pin || score >= 60);
        let item = json!({
            "id": id, "tier": tier, "key": s(&r["key"]), "title": s(&r["title"]), "value": s(&r["value"]),
            "category": s(&m["category"]), "org": s(&m["org"]), "email": s(&m["email"]), "phone": s(&m["phone"]),
            "selectors": s(&m["selectors"]), "acks": acks, "exposures": exps, "pinned": pin, "hidden": hid,
            "score": score, "core": core, "updated": r["updated"], "origin": m["_origin"]
        });
        match tier.as_str() { "contact" => contacts.push(item), "playbook" => playbooks.push(item), _ => profiles.push(item) }
    }
    let sort_by_score = |v: &mut Vec<Value>| v.sort_by(|a, b| b["score"].as_i64().cmp(&a["score"].as_i64()).then_with(|| b["updated"].as_i64().cmp(&a["updated"].as_i64())));
    sort_by_score(&mut contacts); sort_by_score(&mut profiles); sort_by_score(&mut playbooks);
    let mut defaults: Vec<Value> = hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where kind='action_default' and status not in ('deleted','archived') order by updated desc limit 200", &[])
        .into_iter().map(|r| {
            let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
            let (pin, hid) = (d["_pinned"] == true, d["_hidden"] == true);
            let score = rank_score(&format!("{} {} {}", s(&r["title"]), s(&r["scope"]), s(&r["data_json"])), d["evidence_count"].as_i64().unwrap_or(0).min(5), 0, pin, hid, true, &gterms);
            json!({"id":r["id"],"scope":r["scope"],"title":r["title"],"data":d,"pinned":pin,"hidden":hid,"score":score,"core":!hid&&(pin||score>=55),"updated":r["updated"]})
        }).collect();
    sort_by_score(&mut defaults);
    let health = manager::health_report(hive);
    json!({
        "summary": {
            "core_contacts": contacts.iter().filter(|x| x["core"] == true).count(), "total_contacts": contacts.len(),
            "core_defaults": defaults.iter().filter(|x| x["core"] == true).count(), "total_defaults": defaults.len(),
            "core_profiles": profiles.iter().filter(|x| x["core"] == true).count(), "total_profiles": profiles.len(),
            "playbooks": playbooks.len(), "open_decisions": health["open_decisions"].as_array().map(Vec::len).unwrap_or(0)
        },
        "contacts": contacts, "defaults": defaults, "profiles": profiles, "playbooks": playbooks,
        "always_on": health["always_on_agents"], "decisions": health["open_decisions"], "archived": health["archived"]
    })
}

pub fn handle_action(hive: &Arc<Hive>, body: &Value) -> Result<Value, String> {
    let kind = s(&body["kind"]);
    let mut res = match kind.trim() {
        "edit_memory" => memory::update_entry(&hive.db, body["id"].as_i64().unwrap_or(0), body)?,
        "pin" => {
            if body["obj"] == true {
                let id = body["id"].as_i64().unwrap_or(0);
                let row = hive.db.get("select data_json from objects where id=?", args!(id)).ok_or("Object not found.")?;
                let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
                let p = body["pinned"] == true;
                d["_pinned"] = json!(p); if p { d["_hidden"] = json!(false); }
                ops::update_object(hive, id, &json!({"data": d}))?;
                json!({"ok": true})
            } else { memory::update_entry(&hive.db, body["id"].as_i64().unwrap_or(0), &json!({"pinned": body["pinned"] == true}))? }
        }
        "hide" => {
            if body["obj"] == true {
                let id = body["id"].as_i64().unwrap_or(0);
                let row = hive.db.get("select data_json from objects where id=?", args!(id)).ok_or("Object not found.")?;
                let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
                let h = body["hidden"] == true;
                d["_hidden"] = json!(h); if h { d["_pinned"] = json!(false); }
                ops::update_object(hive, id, &json!({"data": d}))?;
                json!({"ok": true})
            } else { memory::update_entry(&hive.db, body["id"].as_i64().unwrap_or(0), &json!({"hidden": body["hidden"] == true}))? }
        }
        "edit_default" => {
            let id = body["id"].as_i64().unwrap_or(0);
            let row = hive.db.get("select data_json, title, scope from objects where id=?", args!(id)).ok_or("Default not found.")?;
            let mut d: Value = serde_json::from_str(&s(&row["data_json"])).unwrap_or_else(|_| json!({}));
            if let Some(v) = body["summary"].as_str() { d["items_or_params"] = json!(short(v.trim(), 500)); }
            if let Some(v) = body["platform"].as_str() { d["platform"] = json!(v.trim()); }
            let title = { let t = s(&body["title"]); if t.trim().is_empty() { s(&row["title"]) } else { t.trim().into() } };
            ops::update_object(hive, id, &json!({"title": title, "scope": if s(&body["scope"]).is_empty() { s(&row["scope"]) } else { s(&body["scope"]) }, "data": d}))?;
            json!({"ok": true})
        }
        "merge_contacts" => memory::merge_contacts(&hive.db, body["keep_id"].as_i64().unwrap_or(0), body["drop_id"].as_i64().unwrap_or(0))?,
        "archive_memory" => memory::archive_row(&hive.db, body["id"].as_i64().unwrap_or(0), 0, "owner archived")?,
        "restore" => manager::restore_item(hive, &s(&body["item_kind"]), body["id"].as_i64().unwrap_or(0))?,
        "resolve_decision" => manager::resolve_decision(hive, body["id"].as_i64().unwrap_or(0), &s(&body["choice"]))?,
        "consolidate" => manager::run_manager_cycle(hive),
        other => return Err(format!("Unknown knowledge action '{other}'.")),
    };
    hive.bump();
    if let Some(o) = res.as_object_mut() { o.insert("snapshot".into(), snapshot(hive)); }
    Ok(res)
}

pub fn render_html(snap: &Value) -> String {
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(r#"<style>.kb-top{{display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin:0 0 12px}}.kb-top input{{flex:1;min-width:180px;background:var(--surface);color:var(--fg);border:1px solid var(--line);border-radius:10px;padding:7px 11px;font:13px inherit}}.kb-tabs{{display:flex;gap:6px;flex-wrap:wrap;margin:0 0 14px}}.kb-tab{{padding:6px 12px;border-radius:999px;border:1px solid var(--line);background:var(--surface);color:var(--muted);font:600 12.5px inherit;cursor:pointer}}.kb-tab.on{{background:var(--honey);color:#14110f;border-color:transparent}}.kb-grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(285px,1fr));gap:10px}}.kb-card{{padding:12px 13px;border-radius:12px;background:var(--surface);border:1px solid var(--line);display:flex;flex-direction:column;gap:6px}}.kb-card.pin{{border-color:rgba(240,180,58,.48)}}.kb-row{{display:flex;gap:6px;flex-wrap:wrap;align-items:center}}.kb-tag{{padding:2px 7px;border-radius:999px;font:600 10.5px inherit;background:var(--surface-2);color:var(--muted)}}.kb-tag.hi{{background:rgba(240,180,58,.18);color:var(--honey)}}.kb-tag.ok{{background:rgba(78,201,133,.16);color:var(--good)}}.kb-muted{{font-size:12.5px;color:var(--muted);line-height:1.45;word-break:break-word}}.kb-acts{{display:flex;gap:6px;flex-wrap:wrap;margin-top:4px}}.kb-acts button,.kb-btn{{padding:4px 9px;border-radius:999px;border:1px solid var(--line);background:var(--bg);color:var(--muted);font:600 11px inherit;cursor:pointer}}.kb-acts button:hover,.kb-btn:hover{{color:var(--fg);border-color:var(--honey)}}.kb-acts button.go{{background:var(--honey);color:#14110f;border-color:transparent}}.kb-ed{{display:flex;flex-direction:column;gap:6px;margin-top:4px}}.kb-ed input,.kb-ed textarea{{width:100%;background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:6px 8px;font:12.5px inherit}}.kb-ed textarea{{min-height:68px;resize:vertical}}.kb-drawer{{margin-top:16px;border-top:1px solid var(--line);padding-top:12px}}.kb-sec{{font:600 11.5px inherit;text-transform:uppercase;letter-spacing:.04em;color:var(--muted);margin:14px 0 8px;display:flex;align-items:center;gap:8px}}</style>
<div class="hive-kpis" id="kb-kpis"></div>
<div class="kb-top"><input id="kb-q" type="search" placeholder="Search people, defaults, preferences, playbooks…"><button class="kb-btn" id="kb-run" type="button">Run Consolidation</button></div>
<div class="kb-tabs" id="kb-tabs"></div>
<div id="kb-body"></div>
<script>let D={init},tab='core',q='',editKey='',mergeFrom=0,showTail=false,busy=false;
const E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c]));
const ago=ms=>{{if(!ms)return'never';const s=Math.max(1,Math.floor((Date.now()-ms)/1000));return s<60?s+'s ago':s<3600?Math.floor(s/60)+'m ago':s<86400?Math.floor(s/3600)+'h ago':Math.floor(s/86400)+'d ago';}};
const act=p=>{{busy=true;render();return Promise.resolve(window.hive?.action?.(Object.assign({{direct:true}},p))).then(r=>r&&typeof r.json==='function'?r.json():null).then(j=>{{if(j?.snapshot)D=j.snapshot;}}).finally(()=>{{busy=false;editKey='';mergeFrom=0;render();}});}};
function cardMem(x){{const k='m:'+x.id,ed=editKey===k,isC=x.tier==='contact';
if(ed)return `<div class="kb-card pin"><div class="kb-ed"><input id="e-k" value="${{E(x.key)}}" placeholder="${{isC?'Name':'Key'}}">${{isC?`<input id="e-t" value="${{E(x.title)}}" placeholder="Relation"><input id="e-o" value="${{E(x.org)}}" placeholder="Group / Org"><input id="e-e" value="${{E(x.email)}}" placeholder="Email"><input id="e-p" value="${{E(x.phone)}}" placeholder="Phone">`:`<input id="e-c" value="${{E(x.category)}}" placeholder="Category">`}}<textarea id="e-v">${{E(x.value)}}</textarea><div class="kb-acts"><button class="go" data-save="${{x.id}}">Save</button><button data-cancel="1">Cancel</button></div></div></div>`;
const meta=isC?[x.title,x.org,x.email,x.phone].filter(Boolean).join(' · '):(x.category||x.tier);
const mBtn=isC?(mergeFrom===x.id?`<button data-mstart="0">Cancel merge</button>`:mergeFrom?`<button class="go" data-minto="${{x.id}}">Merge here</button>`:`<button data-mstart="${{x.id}}">Merge…</button>`):'';
return `<div class="kb-card${{x.pinned?' pin':''}}"><div class="kb-row"><strong style="flex:1;font-size:13.5px">${{E(x.key)}}</strong>${{x.pinned?'<span class="kb-tag hi">Pinned</span>':''}}${{x.acks>0?`<span class="kb-tag ok">${{x.acks}} acks</span>`:''}}</div>${{meta?`<div class="kb-muted" style="font-size:11.5px;color:var(--honey)">${{E(meta)}}</div>`:''}}<div class="kb-muted">${{E(x.value)}}</div><div class="kb-acts"><button data-edit="${{k}}">Edit</button><button data-pin="m:${{x.id}}:${{x.pinned?0:1}}">${{x.pinned?'Unpin':'Pin'}}</button><button data-hide="m:${{x.id}}:${{x.hidden?0:1}}">${{x.hidden?'Show':'Hide'}}</button>${{mBtn}}<button data-arch="${{x.id}}">Archive</button></div></div>`;}}
function cardDef(x){{const k='o:'+x.id,ed=editKey===k,d=x.data||{{}},txt=d.items_or_params||d.summary||Object.entries(d).filter(([a])=>!a.startsWith('_')).slice(0,4).map(([a,b])=>`${{a}}: ${{typeof b==='string'?b:JSON.stringify(b)}}`).join(' · ');
if(ed)return `<div class="kb-card pin"><div class="kb-ed"><input id="e-t" value="${{E(x.title)}}" placeholder="Title"><input id="e-s" value="${{E(x.scope)}}" placeholder="Domain"><input id="e-p" value="${{E(d.platform||'')}}" placeholder="Platform"><textarea id="e-v">${{E(txt)}}</textarea><div class="kb-acts"><button class="go" data-savedef="${{x.id}}">Save</button><button data-cancel="1">Cancel</button></div></div></div>`;
return `<div class="kb-card${{x.pinned?' pin':''}}"><div class="kb-row"><strong style="flex:1;font-size:13.5px">${{E(x.title)}}</strong><span class="kb-tag hi">${{E(x.scope||'default')}}</span></div><div class="kb-muted">${{E(txt)}}</div><div class="kb-acts"><button data-edit="${{k}}">Edit</button><button data-pin="o:${{x.id}}:${{x.pinned?0:1}}">${{x.pinned?'Unpin':'Pin'}}</button><button data-hide="o:${{x.id}}:${{x.hidden?0:1}}">${{x.hidden?'Show':'Hide'}}</button></div></div>`;}}
function section(title,items,fn){{if(!items.length)return'';const core=q?items:items.filter(x=>x.core),tail=q?[]:items.filter(x=>!x.core);let h=`<div class="kb-sec">${{E(title)}} <span class="kb-tag">${{core.length}}</span></div><div class="kb-grid">${{core.slice(0,24).map(fn).join('')}}</div>`;if(tail.length)h+=`<div class="kb-drawer"><button class="kb-btn" data-tail="1">${{showTail?'▾ Hide':'▸ Show'}} ${{tail.length}} long-tail / secondary</button>${{showTail?`<div class="kb-grid" style="margin-top:10px">${{tail.slice(0,80).map(fn).join('')}}</div>`:''}}</div>`;return h;}}
function render(){{const S=D.summary||{{}};document.getElementById('kb-kpis').innerHTML=`<div class="hive-kpi"><b>${{S.core_contacts||0}} <small style="font-weight:400">/ ${{S.total_contacts||0}}</small></b><small>Core people</small></div><div class="hive-kpi"><b>${{S.core_defaults||0}}</b><small>Action defaults</small></div><div class="hive-kpi"><b>${{S.core_profiles||0}} <small style="font-weight:400">/ ${{S.total_profiles||0}}</small></b><small>Core knowledge</small></div><div class="hive-kpi"><b>${{S.playbooks||0}}</b><small>Playbooks</small></div>`;
const tabs=[['core','Core Overview'],['people',`People (${{S.total_contacts||0}})`],['defaults',`Action Defaults (${{S.total_defaults||0}})`],['prefs',`Knowledge (${{S.total_profiles||0}})`],['playbooks',`Playbooks (${{S.playbooks||0}})`],['agents',`Always-On Agents${{S.open_decisions?` · ${{S.open_decisions}}`:''}}`]];
document.getElementById('kb-tabs').innerHTML=tabs.map(([id,l])=>`<button class="kb-tab${{tab===id?' on':''}}" data-tab="${{id}}">${{E(l)}}</button>`).join('');
document.getElementById('kb-run').textContent=busy?'Consolidating…':'Run Consolidation';document.getElementById('kb-run').disabled=busy;
const ql=q.trim().toLowerCase(),f=a=>!ql?a:a.filter(x=>JSON.stringify(x).toLowerCase().includes(ql));
const C=f(D.contacts||[]),A=f(D.defaults||[]),P=f(D.profiles||[]),B=f(D.playbooks||[]),el=document.getElementById('kb-body');
if(tab==='core'){{el.innerHTML=section('Key People (Inner Circle & Leads)',C.filter(x=>x.core||ql).slice(0,12),cardMem)+section('Top Action Defaults',A.filter(x=>x.core||ql).slice(0,12),cardDef)+section('Core Preferences & Context',P.filter(x=>x.core||ql).slice(0,12),cardMem)||'<div class="kb-muted">No core entries match yet.</div>';}}
else if(tab==='people'){{const core=q?C:C.filter(x=>x.core),tail=q?[]:C.filter(x=>!x.core),grp=new Map();core.forEach(x=>{{const g=x.org||'Other';if(!grp.has(g))grp.set(g,[]);grp.get(g).push(x);}});let h=[...grp.entries()].sort((a,b)=>b[1].length-a[1].length).map(([g,ls])=>`<div class="kb-sec">${{E(g)}} <span class="kb-tag">${{ls.length}}</span></div><div class="kb-grid">${{ls.map(cardMem).join('')}}</div>`).join('');if(tail.length)h+=`<div class="kb-drawer"><button class="kb-btn" data-tail="1">${{showTail?'▾ Hide':'▸ Show'}} ${{tail.length}} long-tail contacts</button>${{showTail?`<div class="kb-grid" style="margin-top:10px">${{tail.slice(0,120).map(cardMem).join('')}}</div>`:''}}</div>`;el.innerHTML=h||'<div class="kb-muted">No contacts match.</div>';}}
else if(tab==='defaults')el.innerHTML=section('Executable Action Defaults',A,cardDef)||'<div class="kb-muted">No action defaults yet.</div>';
else if(tab==='prefs')el.innerHTML=section('Knowledge & Preferences',P,cardMem)||'<div class="kb-muted">No profile entries match.</div>';
else if(tab==='playbooks')el.innerHTML=section('Site Playbooks',B,cardMem)||'<div class="kb-muted">No playbooks yet.</div>';
else{{const ag=D.always_on||[],dec=D.decisions||[],ar=D.archived||{{}};el.innerHTML=`<div class="kb-sec">Always-On System Agents</div><div class="kb-grid">${{ag.map(a=>`<div class="kb-card"><div class="kb-row"><strong style="flex:1">${{E(a.name)}}</strong><span class="kb-tag ${{a.status==='running'||a.status==='active'?'ok':'hi'}}">${{E(a.status)}}</span></div><div class="kb-muted">Last run: ${{ago(a.last_run_at)}}${{a.pending_events!=null?` · ${{a.pending_events}} queued events`:''}}${{a.interval_hours?` · every ${{a.interval_hours}}h`:''}}</div>${{a.last_summary?`<div class="kb-muted" style="font-size:11.5px">${{E(JSON.stringify(a.last_summary).slice(0,180))}}</div>`:''}}</div>`).join('')}}</div>`+(dec.length?`<div class="kb-sec">Needs Your Decision (${{dec.length}})</div><div class="kb-grid">${{dec.map(d=>`<div class="kb-card pin"><strong>${{E(d.title)}}</strong><div class="kb-muted">${{E(d.data?.summary||'')}}</div><div class="kb-acts"><button class="go" data-dec="${{d.id}}:keep_newer">Keep newer</button><button data-dec="${{d.id}}:keep_older">Keep older</button><button data-dec="${{d.id}}:keep_both">Keep both</button></div></div>`).join('')}}</div>`:'')+((ar.memories?.length||ar.rules?.length)?`<div class="kb-sec">Recently Consolidated / Archived (1-click Undo)</div><div class="kb-grid">${{(ar.memories||[]).slice(0,12).map(m=>`<div class="kb-card"><strong>${{E(m.key||m.title)}}</strong><div class="kb-muted">${{E(String(m.value||'').slice(0,120))}}</div><div class="kb-acts"><button data-rest="memory:${{m.id}}">Restore</button></div></div>`).join('')}}</div>`:'');}}}}
document.getElementById('kb-q').oninput=e=>{{q=e.target.value;render();}};
document.getElementById('kb-run').onclick=()=>act({{kind:'consolidate'}});
document.getElementById('kb-tabs').onclick=e=>{{const b=e.target.closest('button[data-tab]');if(!b)return;tab=b.dataset.tab;showTail=false;render();}};
document.getElementById('kb-body').onclick=e=>{{const b=e.target.closest('button');if(!b)return;
if(b.dataset.edit){{editKey=b.dataset.edit;render();return;}}
if(b.dataset.cancel){{editKey='';render();return;}}
if(b.dataset.tail){{showTail=!showTail;render();return;}}
if(b.dataset.mstart!==undefined){{mergeFrom=+b.dataset.mstart;render();return;}}
if(b.dataset.minto){{act({{kind:'merge_contacts',keep_id:+b.dataset.minto,drop_id:mergeFrom}});return;}}
if(b.dataset.pin){{const[t,id,v]=b.dataset.pin.split(':');act({{kind:'pin',obj:t==='o',id:+id,pinned:v==='1'}});return;}}
if(b.dataset.hide){{const[t,id,v]=b.dataset.hide.split(':');act({{kind:'hide',obj:t==='o',id:+id,hidden:v==='1'}});return;}}
if(b.dataset.arch){{act({{kind:'archive_memory',id:+b.dataset.arch}});return;}}
if(b.dataset.rest){{const[k,id]=b.dataset.rest.split(':');act({{kind:'restore',item_kind:k,id:+id}});return;}}
if(b.dataset.dec){{const[id,ch]=b.dataset.dec.split(':');act({{kind:'resolve_decision',id:+id,choice:ch}});return;}}
if(b.dataset.save){{const card=b.closest('.kb-card'),gv=i=>card.querySelector('#'+i)?.value;act({{kind:'edit_memory',id:+b.dataset.save,key:gv('e-k'),title:gv('e-t'),org:gv('e-o'),email:gv('e-e'),phone:gv('e-p'),category:gv('e-c'),value:gv('e-v')}});return;}}
if(b.dataset.savedef){{const card=b.closest('.kb-card'),gv=i=>card.querySelector('#'+i)?.value;act({{kind:'edit_default',id:+b.dataset.savedef,title:gv('e-t'),scope:gv('e-s'),platform:gv('e-p'),summary:gv('e-v')}});}}}};
render();</script>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn contact_dedup_org_canonicalization_tiered_kb_inline_edit_and_always_on_manager() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        memory::save_contact(&hive.db, &json!({"name":"Sister (Alex Chen)","relation":"Younger Sister","email":"alex@example.com","phone":"+1 555-010-2030","org":"Chen Family","notes":"Primary channel: Messaging"})).unwrap();
        memory::save_contact(&hive.db, &json!({"name":"Alex Chen","email":"alex@example.com","org":"Chen Family (North District)","notes":"Short stub"})).unwrap();
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Dad (Sam)','Father','Chat',?,1)", args!(json!({"phone":"+15550109988","org":"Chen Family (North District)"}).to_string()));
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Sam','Father','Calls',?,1)", args!(json!({"phone":"555-010-9988","org":"Chen Family"}).to_string()));
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Mom (Lin)','Mother','Calls',?,1)", args!(json!({"org":"Chen Family (North District)"}).to_string()));
        memory::save_contact(&hive.db, &json!({"name":"Random Call","relation":"Call contact","notes":"FaceTime contact · Outgoing audio call."})).unwrap();
        let cyc = manager::run_manager_cycle(&hive);
        assert_eq!(cyc["hygiene"]["contacts_merged"].as_u64(), Some(1));
        assert!(cyc["hygiene"]["orgs_unified"].as_u64().unwrap_or(0) >= 1);
        let snap = snapshot(&hive);
        assert_eq!(snap["contacts"].as_array().unwrap().len(), 4);
        let sis = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["email"]) == "alex@example.com").unwrap();
        let rand = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["key"]) == "Random Call").unwrap();
        assert_eq!((sis["core"].as_bool(), rand["core"].as_bool()), (Some(true), Some(false)));
        assert_eq!(s(&sis["org"]), "Chen Family");
        let sid = sis["id"].as_i64().unwrap();
        let ed = handle_action(&hive, &json!({"kind":"edit_memory","id":sid,"org":"Chen Family","value":"Primary channel: Messaging + Email"})).unwrap();
        assert!(ed["snapshot"]["contacts"].as_array().unwrap().iter().any(|c| c["id"] == sid && s(&c["value"]).contains("Email")));
        assert!(ed["snapshot"]["always_on"].as_array().unwrap().iter().any(|a| a["id"] == "consolidation_manager" && a["last_run_at"].as_i64().unwrap_or(0) > 0));
        let html = render_html(&ed["snapshot"]);
        assert!(html.contains("Always-On") && html.contains("Run Consolidation") && html.contains("Merge"));
    }
}
