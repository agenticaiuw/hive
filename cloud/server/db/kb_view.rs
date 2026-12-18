//! Auto-ranked, inline-editable interactive HTML Knowledge Base + Always-On System Services view.
use crate::{db::manager, hive::Hive, memory, ops};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};
use std::sync::Arc;

fn goal_terms(hive: &Hive) -> Vec<String> {
    hive.db.all("select title, scope from objects where kind='life_goal' and status not in ('deleted','archived') limit 24", &[])
        .into_iter().flat_map(|r| format!("{} {}", s(&r["title"]), s(&r["scope"])).split(|c: char| !c.is_ascii_alphanumeric()).map(|w| w.to_ascii_lowercase()).filter(|w| w.len() >= 4).collect::<Vec<_>>()).collect()
}

fn rank_score(blob: &str, acks: i64, exposures: i64, pinned: bool, hidden: bool, gterms: &[String]) -> i64 {
    if hidden { return -1000; }
    let low = blob.to_ascii_lowercase();
    let ghit = gterms.iter().filter(|t| low.contains(t.as_str())).take(3).count() as i64;
    (if pinned { 1000 } else { 0 }) + acks * 40 + exposures.min(10) * 2 + ghit * 15
}

fn human_val(v: &Value, depth: u8) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(x) => x.trim().into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(arr) => arr.iter().filter_map(|x| { let t = human_val(x, depth + 1); (!t.is_empty()).then_some(t) }).take(6).collect::<Vec<_>>().join(", "),
        Value::Object(map) => {
            if depth > 2 { return String::new(); }
            map.iter().filter(|(k, _)| !k.starts_with('_')).filter_map(|(k, val)| {
                let t = human_val(val, depth + 1);
                (!t.is_empty()).then(|| format!("{}: {t}", k.replace('_', " ")))
            }).take(6).collect::<Vec<_>>().join(" · ")
        }
    }
}

pub fn snapshot(hive: &Hive) -> Value {
    let gterms = goal_terms(hive);
    let inf_map = crate::db::catchup_view::memory_influences_map(hive);
    let mut contacts = Vec::new();
    let mut profiles = Vec::new();
    let mut playbooks = Vec::new();
    for r in hive.db.all("select * from memory where coalesce(archived_at,0)=0 and not (tier='profile' and key='chat.selection') order by updated desc limit 500", &[]) {
        let tier = s(&r["tier"]);
        let m: Value = serde_json::from_str(&s(&r["meta"])).unwrap_or_else(|_| json!({}));
        let (id, acks, exps, pin, hid) = (r["id"].as_i64().unwrap_or(0), r["acks"].as_i64().unwrap_or(0), r["exposures"].as_i64().unwrap_or(0), m["pinned"] == true, m["hidden"] == true);
        let blob = format!("{} {} {} {}", s(&r["key"]), s(&r["title"]), s(&r["value"]), s(&m["org"]));
        let score = rank_score(&blob, acks, exps, pin, hid, &gterms);
        let item = json!({
            "id": id, "kind": tier, "tier": tier, "key": s(&r["key"]), "title": s(&r["title"]), "value": s(&r["value"]),
            "category": s(&m["category"]), "org": s(&m["org"]), "email": s(&m["email"]), "phone": s(&m["phone"]),
            "selectors": s(&m["selectors"]), "acks": acks, "exposures": exps, "pinned": pin, "hidden": hid,
            "score": score, "updated": r["updated"], "origin": m["_origin"],
            "influences": inf_map.get(&id).cloned().unwrap_or_default()
        });
        match tier.as_str() { "contact" => contacts.push(item), "playbook" => playbooks.push(item), _ => profiles.push(item) }
    }
    let sort_by_score = |v: &mut Vec<Value>| v.sort_by(|a, b| b["score"].as_i64().cmp(&a["score"].as_i64()).then_with(|| b["updated"].as_i64().cmp(&a["updated"].as_i64())));
    sort_by_score(&mut contacts); sort_by_score(&mut profiles); sort_by_score(&mut playbooks);
    let mut defaults: Vec<Value> = hive.db.all("select id, kind, scope, status, title, data_json, updated from objects where kind='action_default' and status not in ('deleted','archived') order by updated desc limit 200", &[])
        .into_iter().map(|r| {
            let d: Value = serde_json::from_str(&s(&r["data_json"])).unwrap_or_else(|_| json!({}));
            let (pin, hid) = (d["_pinned"] == true, d["_hidden"] == true);
            let score = rank_score(&format!("{} {} {}", s(&r["title"]), s(&r["scope"]), s(&r["data_json"])), d["evidence_count"].as_i64().unwrap_or(0).min(5), 0, pin, hid, &gterms);
            let summary_text = [human_val(&d["items_or_params"], 0), human_val(&d["summary"], 0), human_val(&d, 0)].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
            json!({"id":r["id"],"scope":r["scope"],"title":r["title"],"data":d,"summary_text":summary_text,"pinned":pin,"hidden":hid,"score":score,"updated":r["updated"]})
        }).collect();
    sort_by_score(&mut defaults);
    let health = manager::health_report(hive);
    let brief = json!({"personal": crate::db::brief::compile_context_brief(hive, "", "", None), "workspace": crate::db::brief::compile_context_brief(hive, "/workspace", "", None)});
    json!({
        "summary": {
            "total_contacts": contacts.len(), "total_defaults": defaults.len(),
            "total_profiles": profiles.len(), "playbooks": playbooks.len(),
            "open_decisions": health["open_decisions"].as_array().map(Vec::len).unwrap_or(0)
        },
        "contacts": contacts, "defaults": defaults, "profiles": profiles, "playbooks": playbooks,
        "always_on": health["always_on_agents"], "decisions": health["open_decisions"], "archived": health["archived"], "brief": brief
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
            if let Some(v) = body["summary"].as_str() {
                if d["items_or_params"].is_object() || d["items_or_params"].is_array() { d["summary"] = json!(short(v.trim(), 500)); }
                else { d["items_or_params"] = json!(short(v.trim(), 500)); }
            }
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
        "toggle_index_life" => manager::save_index_life_config(hive, &json!({"enabled": body["enabled"] == true}))?,
        "save_brief" => crate::db::brief::save_config_or_override(hive, &json!({"mode": s(&body["mode"]), "brief_text": s(&body["brief_text"])}))?,
        "reset_brief" => crate::db::brief::save_config_or_override(hive, &json!({"mode": s(&body["mode"]), "reset": true}))?,
        other => return Err(format!("Unknown knowledge action '{other}'.")),
    };
    hive.bump();
    if let Some(o) = res.as_object_mut() { o.insert("snapshot".into(), snapshot(hive)); }
    Ok(res)
}

pub fn render_html(snap: &Value, initial_tab: &str) -> String {
    let tab = match initial_tab.trim() {
        "people" | "defaults" | "prefs" | "playbooks" | "brief" | "agents" => initial_tab.trim(),
        _ => "overview",
    };
    let init = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into()).replace("</", "<\\/");
    format!(r#"<style>html,body{{margin:0!important;padding:0!important;background:#14110F}}#kb{{--bg:#14110F;--card:#1C1916;--hov:#25211D;--line:#2D2924;--fg:#F6F1E6;--mut:#B5ADA2;--fnt:#8A8277;--honey:#F0B43A;--good:#8FC79A;--alert:#F08A6C;max-width:1080px;margin:0 auto;padding:0 18px 56px;color:var(--fg);font-size:14px;line-height:1.5;font-family:Inter,-apple-system,BlinkMacSystemFont,system-ui,sans-serif;-webkit-font-smoothing:antialiased}}:where(#kb) button{{all:unset;box-sizing:border-box;cursor:pointer;transition:background .15s,color .15s}}:where(#kb) button:focus-visible,.kb-it:focus-visible{{outline:2px solid var(--honey);outline-offset:2px}}.kb-bar{{position:sticky;top:0;z-index:5;display:flex;align-items:center;gap:10px;flex-wrap:nowrap;padding:12px 0 14px;border-bottom:1px solid var(--line);margin-bottom:8px;background:var(--bg)}}.kb-seg{{display:flex;gap:2px;padding:2px;border-radius:9px;background:var(--card);border:1px solid var(--line);overflow-x:auto;scrollbar-width:none;min-width:0}}.kb-seg button{{padding:5px 10px;border-radius:6px;font-size:12.5px;font-weight:500;color:var(--mut);white-space:nowrap;display:inline-flex;align-items:center;gap:5px}}.kb-seg button:hover{{color:var(--fg)}}.kb-seg button.on{{background:var(--hov);color:var(--fg);font-weight:600}}.kb-seg i{{font-style:normal;color:var(--fnt);font-variant-numeric:tabular-nums}}.kb-seg i.hi{{color:var(--honey)}}.kb-q{{flex:1;min-width:150px;max-width:260px;margin-left:auto;display:flex;align-items:center;gap:7px;height:30px;padding:0 10px;border-radius:8px;background:var(--card);border:1px solid var(--line);color:var(--fnt);cursor:text}}.kb-q input{{all:unset;flex:1;min-width:0;color:var(--fg);font-size:13px}}.kb-q input::placeholder{{color:var(--fnt)}}.kb-note{{display:flex;align-items:center;gap:12px;margin:8px 0;padding:9px 12px;border-radius:9px;background:rgba(240,180,58,.08);font-size:13px;color:var(--mut);text-wrap:balance}}.kb-note b{{color:var(--fg);font-weight:600}}.kb-note button{{margin-left:auto;color:var(--honey);font-weight:500}}.kb-sec{{display:flex;align-items:baseline;gap:8px;margin:20px 6px 4px;font-size:12px;font-weight:600;letter-spacing:.02em;color:var(--fnt)}}.kb-sec span{{font-weight:500;font-variant-numeric:tabular-nums;opacity:.8}}.kb-sec button{{margin-left:auto;font-weight:500;color:var(--fnt)}}.kb-sec button:hover{{color:var(--honey)}}.kb-list{{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 18px}}.kb-it{{position:relative;padding:10px 8px;border-bottom:1px solid rgba(255,255,255,.045);border-radius:0;cursor:pointer;outline:none;transition:background .12s}}.kb-it:hover{{background:rgba(255,255,255,.025)}}.kb-it.open{{grid-column:1/-1;background:var(--card);border-radius:10px;padding:12px 14px;margin:6px 0;border-bottom-color:transparent;cursor:default}}.kb-hd{{display:flex;align-items:center;gap:8px;min-height:20px}}.kb-nm{{flex:1;min-width:0;font-size:13.5px;font-weight:560;letter-spacing:-.005em;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}.kb-dot,.kb-st{{flex:none;width:6px;height:6px;border-radius:50%;background:var(--honey)}}.kb-st.ok{{background:var(--good)}}.kb-st.bad{{background:var(--alert)}}.kb-cue{{flex:none;font-size:11.5px;color:var(--fnt);font-variant-numeric:tabular-nums}}.kb-cue.ok{{color:var(--good)}}.kb-cue.hi{{color:var(--honey)}}.kb-chev{{flex:none;color:var(--fnt);opacity:0;transition:opacity .12s,transform .12s}}.kb-it:hover .kb-chev{{opacity:1}}.kb-it.open .kb-chev{{opacity:1;transform:rotate(90deg)}}.kb-mt{{margin-top:2px;font-size:12px;color:var(--fnt);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}.kb-sm{{margin-top:3px;font-size:12.5px;color:var(--mut);display:-webkit-box;-webkit-line-clamp:1;-webkit-box-orient:vertical;overflow:hidden;overflow-wrap:anywhere}}.kb-it.open .kb-sm{{display:block;white-space:pre-wrap}}.kb-it.open .kb-mt{{white-space:normal}}.kb-dt{{margin-top:10px;display:flex;flex-direction:column;gap:8px}}.kb-sub{{padding-top:8px;border-top:1px solid var(--line)}}.kb-subh{{font-size:11px;font-weight:600;letter-spacing:.03em;color:var(--fnt);margin-bottom:4px;text-transform:uppercase}}.kb-kv{{display:grid;grid-template-columns:minmax(110px,170px) 1fr;gap:4px 12px;font-size:12.5px}}.kb-kv b{{font-weight:500;color:var(--fnt)}}.kb-kv span{{color:var(--fg);overflow-wrap:anywhere}}.kb-rows{{display:flex;flex-direction:column}}.kb-row{{border-top:1px solid rgba(255,255,255,.045)}}.kb-row:first-child{{border-top:0}}.kb-row>summary{{list-style:none;cursor:pointer;padding:6px 2px;display:flex;align-items:baseline;gap:8px;flex-wrap:wrap}}.kb-row>summary::-webkit-details-marker{{display:none}}.kb-row>summary strong{{font-size:13px;font-weight:560;color:var(--fg)}}.kb-row>summary::before{{content:'›';color:var(--fnt);transition:transform .15s;display:inline-block}}.kb-row[open]>summary::before{{transform:rotate(90deg)}}.kb-rowb{{padding:0 4px 8px 16px}}.kb-amt{{color:var(--honey);font-weight:600;font-variant-numeric:tabular-nums}}.kb-lnk{{color:var(--honey);text-decoration:none;cursor:pointer}}.kb-lnk:hover{{text-decoration:underline}}.kb-orig{{margin-top:8px;padding-top:8px;border-top:1px solid var(--line);display:flex;align-items:center;gap:8px;flex-wrap:wrap;font-size:12px;color:var(--fnt)}}.kb-acts{{display:flex;flex-wrap:wrap;gap:2px;margin:10px -8px -4px}}.kb-acts button,.kb-mg{{padding:5px 8px;border-radius:7px;font-size:12.5px;font-weight:500;color:var(--mut)}}.kb-acts button:hover,.kb-mg:hover{{background:var(--hov);color:var(--fg)}}.kb-acts .go,.kb-mg{{color:var(--honey)}}.kb-hd .kb-mg{{margin:-5px 0}}.kb-edit .kb-acts{{margin:12px 0 0}}.kb-acts .warn:hover{{color:var(--alert)}}.kb-acts .kb-save{{background:var(--honey);color:#14110F;font-weight:600}}.kb-acts .kb-save:hover{{background:var(--honey);color:#14110F;filter:brightness(1.08)}}.kb-ed{{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px 12px}}.kb-ed label{{display:flex;flex-direction:column;gap:4px;font-size:11.5px;font-weight:500;color:var(--fnt)}}.kb-ed .w{{grid-column:1/-1}}.kb-ed input,.kb-ed textarea{{all:unset;box-sizing:border-box;width:100%;padding:8px 10px;border-radius:8px;background:var(--bg);box-shadow:inset 0 0 0 1px var(--line);color:var(--fg);font-size:13.5px;line-height:1.5;cursor:text}}.kb-ed textarea{{min-height:92px;white-space:pre-wrap;overflow:auto;resize:vertical}}.kb-ed input:focus,.kb-ed textarea:focus{{box-shadow:inset 0 0 0 1px var(--honey)}}.kb-more{{display:flex;width:100%;margin-top:4px;padding:9px 8px;border-radius:8px;font-size:12.5px;color:var(--fnt)}}.kb-more:hover{{background:var(--card);color:var(--mut)}}.kb-empty{{padding:56px 0;text-align:center;font-size:13.5px;color:var(--fnt);text-wrap:balance}}#kb.busy main{{opacity:.55;pointer-events:none;transition:opacity .2s}}@media (max-width:720px){{.kb-list,.kb-ed{{grid-template-columns:1fr}}.kb-bar{{flex-wrap:wrap}}.kb-q{{max-width:none;margin-left:0}}}}</style><div id="kb"></div>
<script>let D={init},tab='{tab}',q='',open='',edit='',merge=0,busy=false,bMode='personal',bEdit=false;const more=new Set(),$=i=>document.getElementById(i);
const fmt=v=>{{if(v==null)return'';if(typeof v==='string')return v.trim();if(Array.isArray(v))return v.map(fmt).filter(Boolean).slice(0,6).join(', ');if(typeof v==='object')return Object.entries(v).filter(([a,b])=>!a.startsWith('_')&&b!=null&&b!=='').slice(0,6).map(([a,b])=>`${{a.replace(/_/g,' ')}}: ${{fmt(b)}}`).filter(Boolean).join(' · ');return String(v);}};
const E=s=>fmt(s).replace(/[&<>"']/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c]));
const pretty=s=>{{const t=String(s||'');return t.includes('_')&&!t.includes(' ')?t.replace(/_/g,' ').replace(/^\w/,c=>c.toUpperCase()):t;}};
const ago=ms=>{{if(!ms)return'never';const s=Math.max(1,Math.floor((Date.now()-ms)/1000));return s<60?s+'s ago':s<3600?Math.floor(s/60)+'m ago':s<86400?Math.floor(s/3600)+'h ago':Math.floor(s/86400)+'d ago';}};
const act=p=>{{busy=true;render();return Promise.resolve(window.hive?.action?.(Object.assign({{direct:true}},p))).then(r=>r&&typeof r.json==='function'?r.json():r).then(j=>{{if(j?.snapshot)D=j.snapshot;}}).catch(()=>{{}}).finally(()=>{{busy=false;edit='';merge=0;render();}});}};
const txtDef=x=>{{const d=x.data||{{}};return fmt(x.summary_text)||fmt(d.items_or_params)||fmt(d.summary)||fmt(d);}};
const linkify=s=>E(s).replace(/https?:\/\/[^\s<)"']+/g,u=>`<a class="kb-lnk" href="${{u}}" data-nav="${{u}}" target="_blank" rel="noopener">${{u.replace(/^https?:\/\/(www\.)?/,'').slice(0,48)}} ↗</a>`).replace(/((?:US|NT)?\$\d[\d,.]*(?:[–-](?:US|NT)?\$\d[\d,.]*)?)/g,'<span class="kb-amt">$1</span>');
const origBar=o=>{{if(!o||(!o.task_id&&!o.source&&!o.session_title))return'';const bits=[o.source,o.session_title].filter((v,i,a)=>v&&a.indexOf(v)===i).join(' · ');return `<div class="kb-orig">${{bits?`<span>Source: ${{linkify(bits)}}</span>`:''}}${{o.task_id>0?`<a class="kb-lnk" href="hive://task/${{o.task_id}}" data-nav="hive://task/${{o.task_id}}" style="margin-left:auto">Open source session ›</a>`:''}}</div>`;}};
const infBar=list=>{{if(!list||!list.length)return'';return `<div class="kb-sub"><div class="kb-subh">How this shaped agents (${{list.length}})</div><div class="kb-rows">${{list.map(x=>`<div class="kb-row" style="padding:6px 2px;font-size:12px;color:var(--mut)"><div style="display:flex;gap:8px;align-items:baseline"><span style="flex:1;color:var(--fg)">Would have: <span style="color:var(--mut)">${{E(x.default_action||'default')}}</span> <span style="color:var(--honey)">→</span> ${{E(x.changed_to||'')}}</span>${{x.task_id>0?`<a class="kb-lnk" href="hive://task/${{x.task_id}}" data-nav="hive://task/${{x.task_id}}" style="white-space:nowrap">${{E(x.session_title||'Session')}} ›</a>`:''}}</div></div>`).join('')}}</div></div>`;}};
const pickAmt=es=>{{const k=es.find(([a])=>/total|price|cost|amount|spent|spend|fee|rate/i.test(a));if(k)return String(k[1]);for(const[,b]of es){{const m=fmt(b).match(/(?:US|NT)?\$\d[\d,.]*(?:[–-](?:US|NT)?\$\d[\d,.]*)?/);if(m)return m[0];}}return'';}};
function renderObj(v,d=0){{if(v==null)return'';if(typeof v!=='object')return linkify(v);if(Array.isArray(v)){{if(!v.length)return'';if(typeof v[0]==='object'&&v[0]!==null)return `<div class="kb-rows">${{v.map((r,idx)=>{{const es=Object.entries(r).filter(([a,b])=>!a.startsWith('_')&&b!=null&&b!=='');const pk=es.find(([a])=>/restaurant|merchant|vendor|name|title|service|provider|item|store|place|event|course|room|carrier/i.test(a))||es[0];const ak=es.find(([a])=>/total|price|cost|amount|spent|spend|fee|rate/i.test(a));const amt=ak?fmt(ak[1]):pickAmt(es);const dk=es.find(([a])=>/date|ordered|observed|time|when|renew|cadence|billing/i.test(a));const rest=es.filter(([a])=>a!==pk?.[0]&&a!==ak?.[0]&&a!==dk?.[0]);return `<details class="kb-row"${{v.length<=3&&idx===0?' open':''}}><summary>${{pk?`<strong>${{E(pk[1])}}</strong>`:''}}${{amt?`<span class="kb-amt">${{E(amt)}}</span>`:''}}${{dk?`<span class="kb-cue" style="margin-left:auto">${{E(dk[1])}}</span>`:''}}</summary>${{rest.length?`<div class="kb-rowb"><div class="kb-kv">${{rest.map(([a,b])=>`<b>${{E(pretty(a))}}</b><span>${{renderObj(b,d+1)}}</span>`).join('')}}</div></div>`:''}}</details>`;}}).join('')}}</div>`;return v.map(x=>linkify(x)).join(', ');}}const skip=d===0?new Set(['domain','platform','entity','frequency_rank']):new Set();let flat=v;if(d===0&&v.items_or_params&&typeof v.items_or_params==='object'&&!Array.isArray(v.items_or_params)){{flat=Object.assign({{}},v.items_or_params);Object.entries(v).forEach(([a,b])=>{{if(a!=='items_or_params'&&!a.startsWith('_')&&!skip.has(a))flat[a]=b;}});}}const es=Object.entries(flat).filter(([a,b])=>!a.startsWith('_')&&!skip.has(a)&&b!=null&&b!=='');if(!es.length)return'';const prim=es.filter(([,b])=>typeof b!=='object'||(Array.isArray(b)&&(!b.length||typeof b[0]!=='object')));const nest=es.filter(([,b])=>b&&typeof b==='object'&&(!Array.isArray(b)||(b.length&&typeof b[0]==='object')));return nest.map(([a,b])=>{{const subAmt=!Array.isArray(b)?pickAmt(Object.entries(b)):'' ;return `<details class="kb-sub" open><summary class="kb-subh" style="cursor:pointer;display:flex;gap:8px;align-items:baseline;list-style:none">${{E(pretty(a))}}${{Array.isArray(b)?`<span class="kb-cue">${{b.length}}</span>`:''}}${{subAmt?`<span class="kb-amt" style="margin-left:auto">${{E(subAmt)}}</span>`:''}}</summary>${{renderObj(b,d+1)}}</details>`;}}).join('')+(prim.length?`<div class="kb-sub"><div class="kb-kv">${{prim.map(([a,b])=>`<b>${{E(pretty(a))}}</b><span>${{renderObj(b,d+1)}}</span>`).join('')}}</div></div>`:'');}}
function item(o){{const op=open===o.k,lead=o.pin?'<i class="kb-dot" title="Pinned"></i>':(o.lead||'');return `<div class="kb-it${{op?' open':''}}" data-open="${{o.k}}" tabindex="0"><div class="kb-hd" data-toggle="${{o.k}}">${{lead}}<span class="kb-nm">${{E(o.name)}}</span>${{o.cue||''}}<span class="kb-chev">›</span></div>${{o.meta?`<div class="kb-mt">${{op?linkify(o.meta):E(o.meta)}}</div>`:''}}${{op&&o.body?`<div class="kb-dt">${{o.body}}</div>`:(o.sum?`<div class="kb-sm">${{op?linkify(o.sum):E(o.sum)}}</div>`:'')}}${{op&&o.extra?`<div class="kb-mt">${{linkify(o.extra)}}</div>`:''}}${{op&&o.infs?infBar(o.infs):''}}${{op&&o.orig?origBar(o.orig):''}}${{(op||o.always)&&o.acts?`<div class="kb-acts">${{o.acts}}</div>`:''}}</div>`;}}
function form(k,id,kind,fields,val){{return `<div class="kb-it open kb-edit" data-k="${{k}}"><div class="kb-ed">${{fields.map(([i,l,v])=>`<label>${{l}}<input id="${{i}}" value="${{E(v)}}"></label>`).join('')}}<label class="w">${{kind==='save'?'Details':'Summary'}}<textarea id="e-v">${{E(val)}}</textarea></label></div><div class="kb-acts"><button class="kb-save" data-${{kind}}="${{id}}">Save</button><button data-cancel="1">Cancel</button></div></div>`;}}
function mem(x){{const k='m:'+x.id,c=x.tier==='contact';if(edit===k)return form(k,x.id,'save',c?[['e-k','Name',x.key],['e-t','Relation',x.title],['e-o','Group / Org',x.org],['e-e','Email',x.email],['e-p','Phone',x.phone]]:[['e-k','Key',x.key],['e-c','Category',x.category]],x.value);const meta=c?[x.title,x.org].filter(Boolean).join(' · ')||[x.email,x.phone].filter(Boolean).join(' · '):[pretty(x.category||x.tier),x.selectors].filter(Boolean).join(' · '),mg=c&&merge?(merge===x.id?'<span class="kb-cue hi">Merging…</span>':`<button class="kb-mg" data-minto="${{x.id}}">Merge here</button>`):'',cue=(x.acks>0?`<span class="kb-cue ok" title="${{x.acks}} acknowledgements">✓ ${{x.acks}}</span>`:'')+(x.hidden?'<span class="kb-cue">Hidden</span>':'')+mg;return item({{k,name:c?x.key:pretty(x.key),meta,sum:x.value,pin:x.pinned,cue,orig:x.origin,infs:x.influences,extra:c?[x.email,x.phone].filter(Boolean).join(' · '):'',acts:`<button data-edit="${{k}}">Edit</button><button data-pin="m:${{x.id}}:${{x.pinned?0:1}}">${{x.pinned?'Unpin':'Pin'}}</button><button data-hide="m:${{x.id}}:${{x.hidden?0:1}}">${{x.hidden?'Show':'Hide'}}</button>${{c?`<button data-mstart="${{x.id}}">Merge…</button>`:''}}<button class="warn" data-arch="${{x.id}}">Archive</button>`}});}}
function def(x){{const k='o:'+x.id,d=x.data||{{}},t=txtDef(x);if(edit===k)return form(k,x.id,'savedef',[['e-t','Title',x.title],['e-s','Domain',x.scope],['e-p','Platform',d.platform||'']],t);return item({{k,name:x.title,meta:[pretty(x.scope||'default'),d.platform].filter(Boolean).join(' · '),sum:t,body:renderObj(d),orig:d._origin,pin:x.pinned,cue:x.hidden?'<span class="kb-cue">Hidden</span>':'',acts:`<button data-edit="${{k}}">Edit</button><button data-pin="o:${{x.id}}:${{x.pinned?0:1}}">${{x.pinned?'Unpin':'Pin'}}</button><button data-hide="o:${{x.id}}:${{x.hidden?0:1}}">${{x.hidden?'Show':'Hide'}}</button>`}});}}
function sec(id,title,items,fn,lim,go){{if(!items.length)return'';const vis=q?items:items.filter(x=>!x.hidden),hid=q?[]:items.filter(x=>x.hidden),page=lim||24,op=more.has(id),shown=lim?vis.slice(0,lim):(op?vis:vis.slice(0,page)),rest=lim?0:(vis.length-shown.length)+hid.length;if(lim&&!shown.length)return'';let h=`<div class="kb-sec">${{E(title)}}<span>${{vis.length}}</span>${{go&&items.length>shown.length?`<button data-tab="${{go}}">See all ${{items.length}} ›</button>`:''}}</div>`;if(shown.length)h+=`<div class="kb-list">${{shown.map(fn).join('')}}</div>`;if(!lim&&rest>0)h+=(op&&hid.length?`<div class="kb-list">${{hid.slice(0,150).map(fn).join('')}}</div>`:'')+`<button class="kb-more" data-more="${{id}}">${{op?'Show less ▴':`Show ${{rest}} more ▾`}}</button>`;return h;}}
function agents(){{const ag=D.always_on||[],dec=D.decisions||[],mm=(D.archived||{{}}).memories||[],st=s=>/watch|live|index|consolid|activ|run|ok/i.test(s||'')?'ok':/err|fail|stuck/i.test(s||'')?'bad':'';const svcBody=a=>{{if(a.id==='consolidation_manager'){{const hs=a.history||[];return hs.length?`<div class="kb-sub"><div class="kb-subh">Recent consolidation passes</div><div class="kb-rows">${{hs.map(x=>`<div class="kb-row" style="padding:8px 10px;display:flex;gap:10px;align-items:baseline"><span style="font-size:13px;color:var(--fg);flex:1">${{E(x.summary_text||'Pass completed')}}${{x.llm_error?` <span style="color:var(--alert)">(${{E(x.llm_error)}})</span>`:''}}</span><span class="kb-cue">${{ago(x.at)}}</span></div>`).join('')}}</div></div>`:'';}}const runs=a.recent_runs||[],gaps=a.gaps||[];return (runs.length?`<div class="kb-sub"><div class="kb-subh">Recent indexing sessions</div><div class="kb-rows">${{runs.map(r=>`<div class="kb-row" style="padding:8px 10px;display:flex;gap:10px;align-items:center"><div style="flex:1;min-width:0"><strong style="font-size:13px;display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${{E(r.title)}}</strong>${{r.summary?`<span style="font-size:12px;color:var(--mut);display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${{E(r.summary)}}</span>`:''}}</div><span class="kb-cue">${{E(r.status)}} · ${{ago(r.updated)}}</span><a class="kb-lnk" href="hive://task/${{r.id}}" data-nav="hive://task/${{r.id}}" style="font-size:12.5px;white-space:nowrap">Open logs ›</a></div>`).join('')}}</div></div>`:'')+(gaps.length?`<div class="kb-sub"><div class="kb-subh">Open gaps</div><div class="kb-rows">${{gaps.map(g=>`<div class="kb-row" style="padding:8px 10px;display:flex;gap:8px;align-items:baseline"><strong style="font-size:12.5px;color:var(--honey)">${{E(pretty(g.scope||'general'))}}</strong><span style="font-size:12.5px;color:var(--mut);flex:1">${{E(g.summary)}}</span><span class="kb-cue">${{ago(g.updated)}}</span></div>`).join('')}}</div></div>`:'');}};const svcActs=a=>a.id==='consolidation_manager'?'<button class="go" data-runm="1">Run pass now</button>':`<button class="go" data-idxtog="${{a.enabled?0:1}}">${{a.enabled?'Pause continuous sync':'Resume continuous sync'}}</button>${{(a.recent_runs||[])[0]?`<a class="kb-lnk" href="hive://task/${{a.recent_runs[0].id}}" data-nav="hive://task/${{a.recent_runs[0].id}}" style="padding:5px 8px;font-size:12.5px">Open latest session ›</a>`:''}}`;let h=dec.length?`<div class="kb-sec">Needs your decision<span>${{dec.length}}</span></div><div class="kb-list">${{dec.map(d=>item({{k:'d:'+d.id,name:d.title,sum:d.data?.summary,lead:'<i class="kb-dot"></i>',acts:`<button class="go" data-dec="${{d.id}}:keep_newer">Keep newer</button><button data-dec="${{d.id}}:keep_older">Keep older</button><button data-dec="${{d.id}}:keep_both">Keep both</button>`}})).join('')}}</div>`:'';h+=`<div class="kb-sec">Always-On system services<span>${{ag.length}}</span></div><div class="kb-list">${{ag.map(a=>{{const m=[a.status_label||a.status,a.last_run_at?'last pass '+ago(a.last_run_at):'',a.pending_events?`${{a.pending_events}} queued`:'',a.open_gaps?`${{a.open_gaps}} open gaps`:''].filter(Boolean).join(' · ');return item({{k:'a:'+a.id,name:a.name,lead:`<i class="kb-st ${{st(a.status_label||a.status)}}"></i>`,meta:m,sum:a.summary&&!m.toLowerCase().includes(String(a.summary).toLowerCase())?a.summary:'',body:svcBody(a),acts:svcActs(a)}});}}).join('')}}</div>`;if(mm.length)h+=`<div class="kb-sec">Recently archived<span>${{mm.length}}</span></div><div class="kb-list">${{mm.slice(0,12).map(m=>item({{k:'r:'+m.id,name:pretty(m.key||m.title),meta:pretty(m.category||m.tier),sum:m.value,cue:`<button class="kb-mg" data-rest="memory:${{m.id}}">Restore</button>`}})).join('')}}</div>`;return h;}}
function briefView(){{const B=(D.brief||{{}})[bMode]||{{}},txt=B.brief_text||'',tok=B.token_estimate||0,raw=B.raw_kb_tokens||0,cmp=B.compression_pct||0,src=B.source==='owner_edited'?'Owner override':B.source==='synthesized'?'Manager synthesized':'Auto-compiled';return `<div class="kb-sec">Session Brief<span>${{tok.toLocaleString()}} / ${{raw.toLocaleString()}} tok · ${{cmp}}% compressed · ${{src}}</span><button data-bmode="${{bMode==='personal'?'workspace':'personal'}}">Switch to ${{bMode==='personal'?'Workspace':'Personal'}} ›</button></div><div class="kb-it open">${{bEdit?`<div class="kb-ed"><label class="w">Compiled ${{bMode}} brief (injected once at session start)<textarea id="e-bf" style="min-height:280px">${{E(txt)}}</textarea></label></div><div class="kb-acts"><button class="kb-save" data-bsave="1">Save override</button><button data-breset="1">Reset to auto-compiled</button><button data-bcancel="1">Cancel</button></div>`:`<pre style="margin:0;white-space:pre-wrap;font:12.5px/1.6 ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--mut);overflow-wrap:anywhere">${{E(txt||'Empty — add facts to Knowledge Base to compile a session brief.')}}</pre><div class="kb-acts"><button class="go" data-bedit="1">Edit brief</button>${{B.manual_override?'<button data-breset="1">Reset to auto-compiled</button>':''}}</div>`}}</div>`;}}
function render(){{const S=D.summary||{{}},ql=q.trim().toLowerCase(),f=a=>!ql?(a||[]):(a||[]).filter(x=>JSON.stringify(x).toLowerCase().includes(ql)),n=v=>v?`<i>${{v}}</i>`:'';const tabs=[['overview','Overview',''],['people','People',n(S.total_contacts)],['defaults','Defaults',n(S.total_defaults)],['prefs','Knowledge',n(S.total_profiles)],['playbooks','Playbooks',n(S.playbooks)],['brief','Brief',''],['agents','<i class="kb-st ok"></i>Always-On',S.open_decisions?`<i class="hi">${{S.open_decisions}}</i>`:'']];$('kb-tabs').innerHTML=tabs.map(([id,l,c])=>`<button class="${{tab===id?'on':''}}" data-tab="${{id}}">${{l}}${{c}}</button>`).join('');const mc=merge&&(D.contacts||[]).find(x=>x.id===merge);$('kb-note').innerHTML=merge?`<div class="kb-note"><span>Pick the contact to keep — <b>${{E(mc?.key||'this contact')}}</b> will merge into it.</span><button data-mstart="0">Cancel</button></div>`:'';$('kb').classList.toggle('busy',busy);const C=f(D.contacts),A=f(D.defaults),P=f(D.profiles),B=f(D.playbooks),L=ql?0:6;let h;if(tab==='overview')h=sec('c','People',C,mem,L,'people')+sec('d','Action defaults',A,def,L,'defaults')+sec('p','Knowledge & preferences',P,mem,L,'prefs')+(ql?sec('b','Playbooks',B,mem):'');else if(tab==='people')h=sec('c','People',C,mem);else if(tab==='defaults')h=sec('d','Action defaults',A,def);else if(tab==='prefs')h=sec('p','Knowledge & preferences',P,mem);else if(tab==='playbooks')h=sec('b','Site playbooks',B,mem);else if(tab==='brief')h=briefView();else h=agents();$('kb-body').innerHTML=h||`<div class="kb-empty">${{ql?'Nothing matches “'+E(q)+'”.':'Nothing here yet — Hive fills this in as it learns.'}}</div>`;}}
$('kb').innerHTML=`<header class="kb-bar"><nav class="kb-seg" id="kb-tabs"></nav><label class="kb-q"><svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="7" cy="7" r="4.75"/><path d="m10.5 10.5 3 3"/></svg><input id="kb-q" type="search" placeholder="Search" autocomplete="off"></label></header><div id="kb-note"></div><main id="kb-body"></main>`;
$('kb-q').oninput=e=>{{q=e.target.value;more.clear();open='';render();}};
$('kb').onclick=e=>{{const a=e.target.closest('a[data-nav]');if(a){{e.preventDefault();if(window.hive?.openNative)window.hive.openNative(a.dataset.nav);else if(/^https?:/.test(a.dataset.nav))window.open(a.dataset.nav,'_blank','noopener');return;}}if(e.target.closest('summary,input,textarea'))return;const b=e.target.closest('button'),d=b?b.dataset:{{}};if(!b){{const hd=e.target.closest('[data-toggle]'),it=e.target.closest('[data-open]');if(it&&!String(getSelection())){{const k=it.dataset.open;if(open!==k){{open=k;render();}}else if(hd){{open='';render();}}}}return;}}if(d.tab){{tab=d.tab;open=edit='';bEdit=false;more.clear();window.hive?.setState?.({{tab}});render();return;}}if(d.bmode){{bMode=d.bmode;bEdit=false;render();return;}}if(d.bedit){{bEdit=true;render();document.getElementById('e-bf')?.focus();return;}}if(d.bcancel){{bEdit=false;render();return;}}if(d.bsave){{bEdit=false;return act({{kind:'save_brief',mode:bMode,brief_text:document.getElementById('e-bf')?.value||''}});}}if(d.breset){{bEdit=false;return act({{kind:'reset_brief',mode:bMode}});}}if(d.runm)return act({{kind:'consolidate'}});if(d.idxtog!==undefined)return act({{kind:'toggle_index_life',enabled:d.idxtog==='1'}});if(d.edit){{edit=d.edit;render();document.querySelector('.kb-edit input,.kb-edit textarea')?.focus();return;}}if(d.cancel){{edit='';render();return;}}if(d.more){{more.has(d.more)?more.delete(d.more):more.add(d.more);render();return;}}if(d.mstart!==undefined){{merge=+d.mstart;open='';render();return;}}if(d.minto)return act({{kind:'merge_contacts',keep_id:+d.minto,drop_id:merge}});if(d.pin){{const[t,id,v]=d.pin.split(':');return act({{kind:'pin',obj:t==='o',id:+id,pinned:v==='1'}});}}if(d.hide){{const[t,id,v]=d.hide.split(':');return act({{kind:'hide',obj:t==='o',id:+id,hidden:v==='1'}});}}if(d.arch)return act({{kind:'archive_memory',id:+d.arch}});if(d.rest){{const[k,id]=d.rest.split(':');return act({{kind:'restore',item_kind:k,id:+id}});}}if(d.dec){{const[id,ch]=d.dec.split(':');return act({{kind:'resolve_decision',id:+id,choice:ch}});}}const g=i=>b.closest('.kb-it')?.querySelector('#'+i)?.value;if(d.save)return act({{kind:'edit_memory',id:+d.save,key:g('e-k'),title:g('e-t'),org:g('e-o'),email:g('e-e'),phone:g('e-p'),category:g('e-c'),value:g('e-v')}});if(d.savedef)return act({{kind:'edit_default',id:+d.savedef,title:g('e-t'),scope:g('e-s'),platform:g('e-p'),summary:g('e-v')}});}};
addEventListener('keydown',e=>{{const t=document.activeElement?.tagName;if(e.key==='/'&&!/INPUT|TEXTAREA/.test(t)){{e.preventDefault();$('kb-q').focus();}}else if(e.key==='Escape'&&(edit||merge||open)){{edit=open='';merge=0;render();}}else if(e.key==='Enter'&&e.target.dataset?.open)e.target.click();}});
render();</script>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Db, hive::Engine};
    #[test]
    fn contact_dedup_org_canonicalization_kb_view_inline_edit_and_always_on_manager() {
        let hive = Hive::new(Db::open(":memory:"), std::env::temp_dir(), None, Engine::Codex { cmd: String::new(), env: vec![] }, String::new(), String::new());
        memory::save_contact(&hive.db, &json!({"name":"Sister (Alex Chen)","relation":"Younger Sister","email":"alex@example.com","phone":"+1 555-010-2030","org":"Chen Family","notes":"Primary channel: Messaging"})).unwrap();
        memory::save_contact(&hive.db, &json!({"name":"Alex Chen","email":"alex@example.com","org":"Chen Family (North District)","notes":"Short stub"})).unwrap();
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Dad (Sam)','Father','Chat',?,1)", args!(json!({"phone":"+15550109988","org":"Chen Family (North District)"}).to_string()));
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Sam','Father','Calls',?,1)", args!(json!({"phone":"555-010-9988","org":"Chen Family"}).to_string()));
        hive.db.run("insert into memory(tier,key,title,value,meta,updated) values('contact','Mom (Lin)','Mother','Calls',?,1)", args!(json!({"org":"Chen Family (North District)"}).to_string()));
        memory::save_contact(&hive.db, &json!({"name":"Random Call","relation":"Call contact","notes":"FaceTime contact · Outgoing audio call."})).unwrap();
        ops::put_object(&hive, &json!({"kind":"action_default","scope":"travel","title":"Flight Defaults","data":{"items_or_params":{"airline":"EVA Air","seat":"window"},"platform":"Web"}})).unwrap();
        let cyc = manager::run_manager_cycle(&hive);
        assert_eq!(cyc["hygiene"]["contacts_merged"].as_u64(), Some(1));
        assert!(cyc["hygiene"]["orgs_unified"].as_u64().unwrap_or(0) >= 1);
        let snap = snapshot(&hive);
        assert_eq!(snap["contacts"].as_array().unwrap().len(), 4);
        let def = snap["defaults"].as_array().unwrap().iter().find(|d| s(&d["title"]) == "Flight Defaults").unwrap();
        assert!(s(&def["summary_text"]).contains("EVA Air") && !s(&def["summary_text"]).contains("[object Object]"));
        let sis = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["email"]) == "alex@example.com").unwrap();
        let rand = snap["contacts"].as_array().unwrap().iter().find(|c| s(&c["key"]) == "Random Call").unwrap();
        assert_eq!(s(&sis["org"]), "Chen Family");
        let sid = sis["id"].as_i64().unwrap();
        let _ = handle_action(&hive, &json!({"kind":"pin","obj":false,"id":sid,"pinned":true})).unwrap();
        let ed = handle_action(&hive, &json!({"kind":"edit_memory","id":sid,"org":"Chen Family","value":"Primary channel: Messaging + Email"})).unwrap();
        let sis2 = ed["snapshot"]["contacts"].as_array().unwrap().iter().find(|c| c["id"] == sid).unwrap();
        assert!(sis2["score"].as_i64().unwrap_or(0) > rand["score"].as_i64().unwrap_or(0));
        assert!(s(&sis2["value"]).contains("Email"));
        assert!(ed["snapshot"]["always_on"].as_array().unwrap().iter().any(|a| a["id"] == "consolidation_manager" && a["last_run_at"].as_i64().unwrap_or(0) > 0));
        let html = render_html(&ed["snapshot"], "overview");
        assert!(html.contains("Always-On") && html.contains("Merge") && html.contains("EVA Air") && html.contains("renderObj") && html.contains("kb-amt") && !html.contains("[object Object]") && html.contains("tab='overview'"));
        assert!(render_html(&ed["snapshot"], "agents").contains("tab='agents'"));
    }
}
