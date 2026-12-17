//! Interactive Apple-Calendar + Apple-Reminders Life Planner Staging Studio (dark-mode, direct drag/resize/edit, steering & proof).
use crate::{db::life_os, hive::Hive};
use serde_json::json;

pub fn render_html(hive: &Hive) -> String {
    let init = serde_json::to_string(&json!({"lp": life_os::planner_state(hive), "proofs": life_os::passive_proofs(hive)}))
        .unwrap_or_else(|_| "{}".into())
        .replace("</", "<\\/");
    format!(
        r#"<style>
:root{{--h-px:46px}}
.lp{{display:flex;flex-direction:column;height:calc(100vh - 16px);min-height:640px;gap:10px;color:var(--fg)}}
.lp-top,.lp-pills,.lp-row{{display:flex;flex-wrap:wrap;gap:7px;align-items:center}}
.lp-chip{{display:inline-flex;align-items:center;gap:5px;padding:3px 9px;border-radius:999px;font:600 11px/1.3 inherit;background:var(--surface);border:1px solid var(--line);color:var(--muted)}}
.lp-chip i{{width:7px;height:7px;border-radius:50%;display:inline-block}}
.lp-main{{display:grid;grid-template-columns:minmax(0,2.15fr) minmax(270px,1fr);gap:12px;flex:1;min-height:0}}
@media(max-width:860px){{.lp-main{{grid-template-columns:1fr}}}}
.lp-cal,.lp-side{{display:flex;flex-direction:column;background:var(--surface);border:1px solid var(--line);border-radius:14px;overflow:hidden;min-height:0}}
.lp-head{{display:grid;border-bottom:1px solid var(--line);background:var(--surface-2)}}
.lp-dh{{padding:8px 6px;text-align:center;font:600 12px/1.2 inherit;color:var(--muted);border-left:1px solid var(--line)}}.lp-dh.now{{color:var(--honey)}}
.lp-grid-scroll{{flex:1;overflow:auto;position:relative}}.lp-grid{{display:grid;position:relative;min-height:calc(var(--h-px) * 18)}}
.lp-hours{{display:flex;flex-direction:column}}.lp-hr{{height:var(--h-px);padding:2px 6px 0 0;text-align:right;font:500 10px/1 var(--mono);color:var(--faint);box-sizing:border-box}}
.lp-col{{position:relative;border-left:1px solid var(--line);background:repeating-linear-gradient(to bottom,transparent 0,transparent calc(var(--h-px) - 1px),rgba(255,255,255,.045) calc(var(--h-px) - 1px),rgba(255,255,255,.045) var(--h-px));cursor:crosshair}}
.lp-ev{{position:absolute;left:4px;right:4px;border-radius:8px;padding:4px 7px;overflow:hidden;box-sizing:border-box;font-size:11.5px;line-height:1.25;user-select:none}}
.lp-ev.real{{background:rgba(148,163,184,.16);border:1px solid rgba(148,163,184,.28);border-left:3px solid #94a3b8;color:var(--muted);cursor:default}}
.lp-ev.prop{{border:1px dashed var(--pc);border-left:3px solid var(--pc);background:var(--pbg);color:var(--fg);cursor:grab}}.lp-ev.prop.off{{opacity:.38}}.lp-ev.prop.sync{{border-style:solid}}
.lp-ev strong,.lp-ev small{{display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}.lp-ev strong{{font-weight:600}}.lp-ev small{{font-size:10.5px;color:var(--muted)}}
.lp-rsz{{position:absolute;left:0;right:0;bottom:0;height:7px;cursor:ns-resize}}.lp-nowline{{position:absolute;left:0;right:0;height:2px;background:var(--honey);pointer-events:none;z-index:5}}
.lp-stabs{{display:flex;gap:4px;padding:8px;border-bottom:1px solid var(--line);background:var(--surface-2)}}
.lp-stab{{flex:1;padding:6px 8px;border-radius:9px;border:1px solid transparent;background:transparent;color:var(--muted);font:600 12px/1 inherit;cursor:pointer}}.lp-stab.on{{background:var(--surface);border-color:var(--line);color:var(--fg)}}
.lp-sbody{{flex:1;overflow:auto;padding:10px;display:flex;flex-direction:column;gap:8px}}
.lp-rem{{display:flex;gap:8px;align-items:flex-start;padding:8px 10px;border-radius:10px;background:var(--bg);border:1px solid var(--line);cursor:pointer}}.lp-rem.off{{opacity:.45}}
.lp-rem-chk{{width:16px;height:16px;border-radius:50%;border:1.5px solid var(--honey);margin-top:2px;flex:none;display:grid;place-items:center;cursor:pointer;background:transparent;color:#14110f;font-size:10px;font-weight:700}}.lp-rem-chk.on{{background:var(--honey)}}
.lp-steer{{display:flex;gap:8px;align-items:center;padding:9px 12px;border-radius:14px;background:var(--surface);border:1px solid var(--line)}}
.lp-steer input,.lp-modal input,.lp-modal select,.lp-modal textarea{{width:100%;box-sizing:border-box;background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:7px 10px;font:12.5px/1.35 inherit}}.lp-steer input{{flex:1;width:auto}}
.lp-modal-bg{{position:fixed;inset:0;background:rgba(0,0,0,.55);display:grid;place-items:center;z-index:20}}
.lp-modal{{width:min(440px,92vw);background:var(--surface);border:1px solid var(--line);border-radius:14px;padding:16px;display:flex;flex-direction:column;gap:9px}}
.lp-mut{{font-size:12px;color:var(--muted);line-height:1.4}}
</style>
<div class="lp">
  <div class="lp-top" id="lp-top"></div>
  <div class="lp-pills" id="lp-pills"></div>
  <div class="lp-main">
    <div class="lp-cal"><div class="lp-head" id="lp-head"></div><div class="lp-grid-scroll" id="lp-scroll"><div class="lp-grid" id="lp-grid"></div></div></div>
    <div class="lp-side"><div class="lp-stabs" id="lp-stabs"></div><div class="lp-sbody" id="lp-sbody"></div></div>
  </div>
  <div class="lp-steer" id="lp-steer"></div>
</div>
<div id="lp-pop"></div>
<script>
const BOOT={init};
const PILLARS={{health:['Health','#34d399','rgba(52,211,153,.16)'],meals_sleep:['Meals & Sleep','#818cf8','rgba(129,140,248,.16)'],club:['Club','#f0b43a','rgba(240,180,58,.18)'],projects:['Projects','#38bdf8','rgba(56,189,248,.16)'],learning:['Learning & Media','#c084fc','rgba(192,132,252,.16)'],social:['Friends & Social','#fb7185','rgba(251,113,133,.16)'],admin:['Admin','#94a3b8','rgba(148,163,184,.14)']}};
const E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),START_HR=6,END_HR=24,H_PX=46,pad2=n=>String(n).padStart(2,'0');
let LP=BOOT.lp||{{}},PROOFS=BOOT.proofs||{{}},PLAN=LP.plan||{{}},ITEMS=(PLAN.items||[]).map(x=>({{included:x.included!==false,...x}})),daysMode=(PLAN.horizon==='week')?7:3,sideTab='rem',remember=true,editId=null,drag=null;
const act=p=>window.hive?.action?.({{state:{{tab:'plan'}},...p}}),tzOff=()=>PLAN.tz_offset||'-06:00',ymd=d=>`${{d.getFullYear()}}-${{pad2(d.getMonth()+1)}}-${{pad2(d.getDate())}}`;
const parseMin=iso=>{{const d=new Date(iso);if(!isNaN(d))return d.getHours()*60+d.getMinutes();const m=String(iso||'').match(/T(\d{{2}}):(\d{{2}})/);return m?(+m[1]*60+ +m[2]):null;}};
const parseDay=iso=>{{const d=new Date(iso);return !isNaN(d)?ymd(d):String(iso||'').slice(0,10);}};
const fmtHm=mins=>`${{(Math.floor(mins/60)%12)||12}}:${{pad2(mins%60)}}${{Math.floor(mins/60)>=12?'p':'a'}}`,mkIso=(day,mins)=>`${{day}}T${{pad2(Math.floor(mins/60))}}:${{pad2(mins%60)}}:00${{tzOff()}}`;
const dayList=()=>{{const base=PLAN.local_now?new Date(PLAN.local_now):new Date();base.setHours(0,0,0,0);return Array.from({{length:daysMode}},(_,i)=>{{const d=new Date(base.getTime()+i*86400000);return{{key:ymd(d),label:d.toLocaleDateString([],{{weekday:'short',month:'short',day:'numeric'}}),isToday:i===0}};}});}};
const saveQuiet=()=>act({{kind:'planner_update_items',items:ITEMS,silent:true}});
function renderTop(){{
  const pend=ITEMS.filter(i=>i.status==='pending'&&i.included!==false),app=ITEMS.filter(i=>i.status==='applied'&&i.external_id);
  const hzLbl=PLAN.horizon==='week'?'Weekly Life Plan':'Daily Life Plan';
  document.getElementById('lp-top').innerHTML=`<strong style="font-size:15px">${{hzLbl}}</strong>`
    +(LP.running?'<span class="lp-chip" style="color:var(--honey)">Planning…</span>':'')
    +(PLAN.daily_budget_note?`<span class="lp-chip">${{E(PLAN.daily_budget_note)}}</span>`:'')
    +`<span style="flex:1"></span>`
    +`<button class="btn${{daysMode===3?' primary':''}}" id="b-3d" type="button">3-Day</button><button class="btn${{daysMode===7?' primary':''}}" id="b-7d" type="button">Week</button>`
    +`<button class="btn" id="b-rday" type="button" ${{LP.running?'disabled':''}}>Re-plan Day</button><button class="btn" id="b-rwk" type="button" ${{LP.running?'disabled':''}}>Re-plan Week</button>`
    +(pend.length?`<button class="btn primary" id="b-apply" type="button">Confirm &amp; Add ${{pend.length}} to Apple Calendar &amp; Reminders</button>`:'')
    +(app.length?`<button class="btn" id="b-undo" type="button">Undo Sync (${{app.length}})</button>`:'')
    +(pend.length?`<button class="btn" id="b-dis" type="button">Dismiss</button>`:'');
  document.getElementById('b-3d').onclick=()=>{{daysMode=3;render();}};
  document.getElementById('b-7d').onclick=()=>{{daysMode=7;render();}};
  document.getElementById('b-rday').onclick=()=>act({{kind:'planner_run',horizon:'day'}});
  document.getElementById('b-rwk').onclick=()=>act({{kind:'planner_run',horizon:'week'}});
  const ap=document.getElementById('b-apply');if(ap)ap.onclick=()=>act({{kind:'planner_apply',item_ids:pend.map(i=>i.id)}});
  const un=document.getElementById('b-undo');if(un)un.onclick=()=>act({{kind:'planner_undo'}});
  const ds=document.getElementById('b-dis');if(ds)ds.onclick=()=>act({{kind:'planner_dismiss'}});
  const hrs={{}};let remN=0;
  for(const it of ITEMS){{if(it.status==='dismissed'||it.included===false)continue;if(it.kind==='calendar'){{const a=parseMin(it.start),b=parseMin(it.end);if(a!=null&&b>a){{const p=PILLARS[it.pillar||it.category]? (it.pillar||it.category):'projects';hrs[p]=(hrs[p]||0)+(b-a)/60;}}}}else if(it.status==='pending')remN++;}}
  document.getElementById('lp-pills').innerHTML=(PLAN.summary?`<span class="lp-mut" style="width:100%;margin-bottom:2px">${{E(PLAN.summary)}}</span>`:'')
    +Object.entries(PILLARS).filter(([k])=>hrs[k]>0).map(([k,[lbl,c]])=>`<span class="lp-chip"><i style="background:${{c}}"></i>${{lbl}} ${{hrs[k].toFixed(1).replace(/\.0$/,'')}}h</span>`).join('')
    +`<span class="lp-chip">${{remN}} reminder${{remN===1?'':'s'}}</span><span class="lp-mut" style="margin-left:auto">Drag to move · drag bottom to resize · click to edit · double-click empty slot to add</span>`;
}}
function renderCal(){{
  const days=dayList(),cols=`54px repeat(${{days.length}}, minmax(0,1fr))`;
  const H=document.getElementById('lp-head'),G=document.getElementById('lp-grid');
  H.style.gridTemplateColumns=cols;G.style.gridTemplateColumns=cols;
  H.innerHTML='<div></div>'+days.map(d=>`<div class="lp-dh${{d.isToday?' now':''}}">${{E(d.label)}}</div>`).join('');
  const hrsHtml=Array.from({{length:END_HR-START_HR}},(_,i)=>`<div class="lp-hr">${{fmtHm((START_HR+i)*60)}}</div>`).join('');
  const realEvs=(PLAN.existing_events||[]).filter(e=>!e.all_day);
  const calItems=ITEMS.filter(i=>i.kind==='calendar'&&i.status!=='dismissed'&&i.status!=='undone');
  const nowMin=parseMin(PLAN.local_now);
  G.innerHTML=`<div class="lp-hours">${{hrsHtml}}</div>`+days.map((d,di)=>{{
    let inner='';
    if(d.isToday&&nowMin>=START_HR*60&&nowMin<=END_HR*60)inner+=`<div class="lp-nowline" style="top:${{(nowMin-START_HR*60)/60*H_PX}}px"></div>`;
    for(const ev of realEvs){{if(parseDay(ev.start)!==d.key)continue;const a=parseMin(ev.start),b=parseMin(ev.end);if(a==null||b<=a)continue;const top=Math.max(0,(a-START_HR*60)/60*H_PX),h=Math.max(20,(b-a)/60*H_PX);inner+=`<div class="lp-ev real" style="top:${{top}}px;height:${{h}}px" title="Existing Apple Calendar event"><strong>🔒 ${{E(ev.title)}}</strong><small>${{fmtHm(a)}}–${{fmtHm(b)}} · ${{E(ev.calendar||'')}}</small></div>`;}}
    for(const it of calItems){{if(parseDay(it.start)!==d.key)continue;const a=parseMin(it.start),b=parseMin(it.end);if(a==null||b<=a)continue;const p=PILLARS[it.pillar||it.category]||PILLARS.projects,top=Math.max(0,(a-START_HR*60)/60*H_PX),h=Math.max(26,(b-a)/60*H_PX);inner+=`<div class="lp-ev prop${{it.included===false?' off':''}}${{it.status==='applied'?' sync':''}}" data-id="${{E(it.id)}}" data-di="${{di}}" style="top:${{top}}px;height:${{h}}px;--pc:${{p[1]}};--pbg:${{p[2]}}" title="${{E(it.rationale||it.notes||'')}}"><strong>${{it.included===false?'○ ':''}}${{E(it.title)}}</strong><small>${{fmtHm(a)}}–${{fmtHm(b)}} · ${{p[0]}}</small><div class="lp-rsz" data-rsz="${{E(it.id)}}"></div></div>`;}}
    return `<div class="lp-col" data-day="${{d.key}}" data-di="${{di}}">${{inner}}</div>`;
  }}).join('');
  G.querySelectorAll('.lp-col').forEach(col=>{{
    col.ondblclick=e=>{{if(e.target.closest('.lp-ev'))return;const r=col.getBoundingClientRect(),m=Math.max(START_HR*60,Math.min((END_HR-1)*60,Math.round((START_HR*60+(e.clientY-r.top)/H_PX*60)/15)*15));const nid='cal-u'+Date.now().toString(36);ITEMS.push({{id:nid,kind:'calendar',title:'New block',start:mkIso(col.dataset.day,m),end:mkIso(col.dataset.day,m+60),calendar:'Hive',pillar:'projects',rationale:'',notes:'',included:true,status:'pending',external_id:''}});editId=nid;saveQuiet();render();}};
  }});
  G.querySelectorAll('.lp-ev.prop').forEach(el=>{{
    el.onpointerdown=e=>{{
      const id=el.dataset.id,it=ITEMS.find(x=>x.id===id);if(!it)return;
      const isRsz=!!e.target.closest('.lp-rsz'),st=parseMin(it.start),en=parseMin(it.end);
      drag={{id,isRsz,x0:e.clientX,y0:e.clientY,st,en,day:parseDay(it.start),moved:false}};
      el.setPointerCapture(e.pointerId);
    }};
    el.onpointermove=e=>{{
      if(!drag||drag.id!==el.dataset.id)return;
      const dy=e.clientY-drag.y0,dx=e.clientX-drag.x0;
      if(Math.abs(dy)>4||Math.abs(dx)>8)drag.moved=true;
      if(!drag.moved)return;
      const it=ITEMS.find(x=>x.id===drag.id);if(!it)return;
      const dm=Math.round((dy/H_PX*60)/15)*15;
      if(drag.isRsz){{const ne=Math.max(drag.st+15,Math.min(END_HR*60,drag.en+dm));it.end=mkIso(drag.day,ne);el.style.height=`${{Math.max(26,(ne-drag.st)/60*H_PX)}}px`;}}
      else{{const dur=drag.en-drag.st,ns=Math.max(START_HR*60,Math.min(END_HR*60-dur,drag.st+dm));const cols=[...G.querySelectorAll('.lp-col')];const hit=cols.find(c=>{{const r=c.getBoundingClientRect();return e.clientX>=r.left&&e.clientX<=r.right;}});const nd=hit?hit.dataset.day:drag.day;it.start=mkIso(nd,ns);it.end=mkIso(nd,ns+dur);el.style.top=`${{(ns-START_HR*60)/60*H_PX}}px`;}}
    }};
    el.onpointerup=()=>{{if(!drag||drag.id!==el.dataset.id)return;const wasMoved=drag.moved,id=drag.id;drag=null;if(wasMoved){{saveQuiet();render();}}else{{editId=id;renderModal();}}}};
  }});
}}
function renderSide(){{
  const prefs=LP.prefs||[];
  document.getElementById('lp-stabs').innerHTML=`<button class="lp-stab${{sideTab==='rem'?' on':''}}" data-st="rem">Reminders</button><button class="lp-stab${{sideTab==='chk'?' on':''}}" data-st="chk">Check-In</button><button class="lp-stab${{sideTab==='prf'?' on':''}}" data-st="prf">Rules (${{prefs.length}})</button>`;
  document.querySelectorAll('[data-st]').forEach(b=>b.onclick=()=>{{sideTab=b.dataset.st;renderSide();}});
  const B=document.getElementById('lp-sbody');
  if(sideTab==='rem'){{
    const rems=ITEMS.filter(i=>i.kind==='reminder'&&i.status!=='dismissed'&&i.status!=='undone');
    const ex=PLAN.existing_reminders||[];
    B.innerHTML=`<div class="lp-row" style="justify-content:space-between"><strong style="font-size:12.5px">Proposed (${{rems.length}})</strong><button class="btn" id="b-addrem" type="button" style="height:24px;padding:0 9px">+ Add</button></div>`
      +(rems.length?rems.map(r=>{{const p=PILLARS[r.pillar]||PILLARS.admin;return `<div class="lp-rem${{r.included===false?' off':''}}" data-rid="${{E(r.id)}}"><button type="button" class="lp-rem-chk${{r.included!==false?' on':''}}" data-rchk="${{E(r.id)}}">${{r.included!==false?'✓':''}}</button><div style="flex:1;min-width:0"><strong style="font-size:12.5px;display:block">${{E(r.title)}}</strong><div class="lp-mut">${{E([r.due?parseDay(r.due):'',r.list||'Reminders',p[0]].filter(Boolean).join(' · '))}}</div>${{r.rationale?`<div class="lp-mut" style="color:var(--faint)">${{E(r.rationale)}}</div>`:''}}</div></div>`;}}).join(''):'<div class="lp-mut">No proposed reminders.</div>')
      +(ex.length?`<div style="margin-top:8px;font:600 11.5px/1 inherit;color:var(--faint)">EXISTING APPLE REMINDERS (${{ex.length}})</div>`+ex.slice(0,12).map(r=>`<div class="lp-rem" style="opacity:.65;cursor:default"><div style="flex:1;min-width:0"><strong style="font-size:12px;display:block">${{E(r.title)}}</strong><div class="lp-mut">${{E([r.list,r.due?parseDay(r.due):''].filter(Boolean).join(' · '))}}</div></div></div>`).join(''):'');
    document.getElementById('b-addrem').onclick=()=>{{const nid='rem-u'+Date.now().toString(36);ITEMS.push({{id:nid,kind:'reminder',title:'New reminder',due:'',list:'',priority:5,pillar:'projects',rationale:'',notes:'',included:true,status:'pending',external_id:''}});editId=nid;saveQuiet();render();}};
    B.querySelectorAll('[data-rchk]').forEach(b=>b.onclick=e=>{{e.stopPropagation();const it=ITEMS.find(x=>x.id===b.dataset.rchk);if(it){{it.included=it.included===false;saveQuiet();render();}}}});
    B.querySelectorAll('[data-rid]').forEach(el=>el.onclick=()=>{{editId=el.dataset.rid;renderModal();}});
  }}else if(sideTab==='chk'){{
    const synced=ITEMS.filter(i=>i.status==='applied'||i.checkin);
    const work=PROOFS.completed_work||[],pulse=PROOFS.sleep_wake||[];
    B.innerHTML=`<div class="lp-mut"><strong>Passive signals observed:</strong> ${{work.length}} completed sessions · ${{pulse.length}} Mac wake/sleep pulses · Apple Reminders sync automatically when ticked off.</div>`
      +(synced.length?synced.map(it=>`<div class="lp-rem" style="cursor:default;flex-direction:column"><strong style="font-size:12.5px">${{E(it.title)}}</strong><div class="lp-row">${{['done','partial','moved'].map(oc=>`<button type="button" class="btn${{it.checkin===oc?' primary':''}}" data-ck="${{E(it.id)}}" data-oc="${{oc}}" style="height:24px;padding:0 9px;font-size:11.5px">${{oc==='done'?'Done':oc==='partial'?'Partial':'Move'}}</button>`).join('')}}</div></div>`).join(''):'<div class="lp-mut">Once you confirm &amp; sync blocks to Apple Calendar, 1-tap evening check-ins appear here alongside passive proofs.</div>');
    B.querySelectorAll('[data-ck]').forEach(b=>b.onclick=()=>{{const it=ITEMS.find(x=>x.id===b.dataset.ck);if(it)it.checkin=b.dataset.oc;act({{kind:'planner_checkin',item_id:b.dataset.ck,outcome:b.dataset.oc,silent:true}});renderSide();}});
  }}else{{
    B.innerHTML=`<div class="lp-mut">Saved corrections steer every future Sunday &amp; daily plan (PRELUDE memory).</div><div class="lp-row"><input id="p-new" placeholder="Add permanent planner rule…" style="flex:1;background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:6px 9px;font:12px inherit"><button class="btn primary" id="p-add" type="button" style="height:28px">Save</button></div>`
      +(prefs.length?prefs.map(p=>`<div class="lp-rem" style="cursor:default"><div style="flex:1;min-width:0"><div style="font-size:12.5px">${{E(p.text)}}</div><div class="lp-mut">${{p.scope==='week'?'This week':'Always'}}</div></div><button class="btn" data-pdel="${{E(p.id)}}" type="button" style="height:24px;padding:0 8px">×</button></div>`).join(''):'<div class="lp-mut">No custom rules yet — steer the plan below to teach it.</div>');
    document.getElementById('p-add').onclick=()=>{{const v=document.getElementById('p-new')?.value.trim();if(v)act({{kind:'planner_pref',action:'add',text:v,scope:'always'}});}};
    B.querySelectorAll('[data-pdel]').forEach(b=>b.onclick=()=>act({{kind:'planner_pref',action:'delete',id:b.dataset.pdel}}));
  }}
}}
function renderSteer(){{
  document.getElementById('lp-steer').innerHTML=`<input id="s-in" placeholder="Steer or correct this plan… (e.g. 'Semester over — drop WiTri, add solo gym & swim, lunch/dinner, club winter plan, podcast & friends')"><button type="button" class="btn${{remember?' primary':''}}" id="s-rem" title="Save correction for future plans">${{remember?'Always remember':'Just this plan'}}</button><button type="button" class="btn primary" id="s-go" ${{LP.running?'disabled':''}}>${{LP.running?'Revising…':'Revise Plan'}}</button>`;
  document.getElementById('s-rem').onclick=()=>{{remember=!remember;renderSteer();}};
  const go=()=>{{const v=document.getElementById('s-in')?.value.trim();if(!v||LP.running)return;LP.running=true;renderTop();renderSteer();act({{kind:'planner_steer',instruction:v,remember,horizon:daysMode===7?'week':'day'}});}};
  document.getElementById('s-go').onclick=go;
  document.getElementById('s-in').onkeydown=e=>{{if(e.key==='Enter')go();}};
}}
function renderModal(){{
  const P=document.getElementById('lp-pop'),it=editId?ITEMS.find(x=>x.id===editId):null;
  if(!it){{P.innerHTML='';return;}}
  const isCal=it.kind==='calendar',stM=parseMin(it.start)||540,enM=parseMin(it.end)||600;
  const toTm=m=>`${{pad2(Math.floor(m/60))}}:${{pad2(m%60)}}`;
  P.innerHTML=`<div class="lp-modal-bg" id="m-bg"><div class="lp-modal"><div class="lp-row" style="justify-content:space-between"><strong>Edit ${{isCal?'Calendar Block':'Reminder'}}</strong><button class="btn" id="m-x" type="button">×</button></div>`
    +`<input id="m-t" value="${{E(it.title)}}" placeholder="Title">`
    +`<select id="m-p">${{Object.entries(PILLARS).map(([k,[l]])=>`<option value="${{k}}"${{(it.pillar||it.category)===k?' selected':''}}>${{l}}</option>`).join('')}}</select>`
    +(isCal?`<div class="lp-row"><input id="m-d" type="date" value="${{parseDay(it.start)}}" style="flex:1"><input id="m-s" type="time" value="${{toTm(stM)}}" style="width:110px"><input id="m-e" type="time" value="${{toTm(enM)}}" style="width:110px"></div>`
      :`<div class="lp-row"><input id="m-due" value="${{E(it.due||'')}}" placeholder="Due ISO (optional)" style="flex:1"><input id="m-lst" value="${{E(it.list||'')}}" placeholder="List (e.g. Reminders)" style="width:140px"></div>`)
    +`<textarea id="m-n" rows="3" placeholder="Notes, meal/budget, or concrete first action…">${{E(it.notes||it.rationale||'')}}</textarea>`
    +`<div class="lp-row"><label class="lp-mut" style="display:flex;gap:6px;align-items:center;cursor:pointer"><input type="checkbox" id="m-inc" ${{it.included!==false?'checked':''}} style="width:auto">Include when confirming</label><span style="flex:1"></span><button class="btn" id="m-del" type="button" style="color:var(--alert)">Delete</button><button class="btn primary" id="m-sv" type="button">Save</button></div></div></div>`;
  const close=()=>{{editId=null;renderModal();}};
  document.getElementById('m-bg').onclick=e=>{{if(e.target.id==='m-bg')close();}};
  document.getElementById('m-x').onclick=close;
  document.getElementById('m-del').onclick=()=>{{ITEMS=ITEMS.filter(x=>x.id!==it.id);saveQuiet();close();render();}};
  document.getElementById('m-sv').onclick=()=>{{
    it.title=document.getElementById('m-t').value.trim()||it.title;
    it.pillar=it.category=document.getElementById('m-p').value;
    it.notes=document.getElementById('m-n').value.trim();
    it.included=document.getElementById('m-inc').checked;
    if(isCal){{const d=document.getElementById('m-d').value,sv=document.getElementById('m-s').value,ev=document.getElementById('m-e').value;if(d&&sv&&ev){{it.start=`${{d}}T${{sv}}:00${{tzOff()}}`;it.end=`${{d}}T${{ev}}:00${{tzOff()}}`;}}}}
    else{{it.due=document.getElementById('m-due').value.trim();it.list=document.getElementById('m-lst').value.trim();}}
    saveQuiet();close();render();
  }};
}}
function render(){{renderTop();renderCal();renderSide();renderSteer();}}
render();
document.getElementById('lp-scroll').scrollTop=Math.max(0,((parseMin(PLAN.local_now)||480)-START_HR*60)/60*H_PX-80);
</script>"#
    )
}
