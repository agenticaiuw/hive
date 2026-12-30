//! Task workspace decision banner rendering and custom task view resolution.

use crate::{args, hive::Hive, ops};
use hive_protocol::str_val as s;
use serde_json::{json, Value};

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
