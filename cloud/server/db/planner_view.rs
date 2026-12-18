//! Calm Apple-Calendar + Things-3 Life Planner Staging Studio:
//! Two-rhythm model (high-level Next Few Days horizon + single-day Night-Before Tomorrow schedule),
//! >=85% canvas-to-chrome ratio, 1 compact toolbar, 1 sole honey CTA, bidirectional Block <-> Reminders links,
//! read-first inspector with inline agent steering, and closed-loop Check-In.
use crate::{db::life_os, hive::Hive};
use serde_json::json;

pub fn render_html(hive: &Hive) -> String {
    let init = serde_json::to_string(&json!({"lp": life_os::planner_state(hive), "proofs": life_os::passive_proofs(hive)}))
        .unwrap_or_else(|_| "{}".into())
        .replace("</", "<\\/");
    format!(
        r#"<style>
:root{{--h-px:54px}}
body{{margin:0!important;padding:0!important;overflow:hidden}}
.lp{{display:flex;flex-direction:column;height:100vh;background:var(--bg);color:var(--fg)}}
.lp-bar{{height:44px;flex:none;display:flex;align-items:center;gap:10px;padding:0 14px;border-bottom:1px solid var(--line);background:var(--surface)}}
.lp-seg{{display:inline-flex;padding:2px;border-radius:8px;background:var(--bg);border:1px solid var(--line)}}
.lp-seg button{{height:26px;min-height:0;padding:0 11px;border:0;border-radius:6px;background:transparent;color:var(--muted);font:500 12px/1 inherit;cursor:pointer}}
.lp-seg button.on{{background:var(--surface-2);color:var(--fg);font-weight:600}}
.lp-date{{font:500 12.5px/1 inherit;color:var(--muted)}}
.lp-ibtn{{width:26px;height:26px;min-height:0;min-width:0;padding:0;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--muted);display:grid;place-items:center;font:600 12.5px/1 inherit;cursor:pointer}}
.lp-ibtn:hover,.lp-ibtn.on{{background:var(--surface-2);color:var(--fg);border-color:var(--line)}}
.lp-main{{display:grid;grid-template-columns:minmax(0,1fr) 304px;flex:1;min-height:0}}
@media(max-width:780px){{.lp-main{{grid-template-columns:1fr}}}}
.lp-stage{{display:flex;flex-direction:column;min-height:0;overflow:hidden;border-right:1px solid var(--line)}}
.lp-grid-scroll{{flex:1;overflow:auto;position:relative}}
.lp-grid{{display:grid;grid-template-columns:52px minmax(0,1fr);position:relative;min-height:calc(var(--h-px) * 18)}}
.lp-hr{{height:var(--h-px);padding:3px 8px 0 0;text-align:right;font:500 10.5px/1 var(--mono);color:var(--faint);box-sizing:border-box;font-variant-numeric:tabular-nums}}
.lp-col{{position:relative;border-left:1px solid var(--line);background:repeating-linear-gradient(to bottom,transparent 0,transparent calc(var(--h-px) - 1px),rgba(255,255,255,.04) calc(var(--h-px) - 1px),rgba(255,255,255,.04) var(--h-px));cursor:crosshair}}
.lp-ev{{position:absolute;left:8px;right:12px;border-radius:7px;padding:3px 9px;overflow:hidden;box-sizing:border-box;user-select:none;transition:opacity .12s,box-shadow .12s}}
.lp-ev.real{{background:rgba(255,255,255,.045);border:1px solid rgba(255,255,255,.06);border-left:2.5px solid var(--faint);color:var(--muted);cursor:default}}
.lp-ev.prop{{background:var(--pbg);border:1px solid rgba(255,255,255,.07);border-left:2.5px solid var(--pc);color:var(--fg);cursor:grab}}
.lp-ev.prop.off{{opacity:.35}}.lp-ev.hi{{box-shadow:0 0 0 1.5px var(--honey)}}
.lp-ev-1l{{display:flex;align-items:baseline;gap:8px;height:100%}}.lp-ev-1l strong{{flex:1;min-width:0}}.lp-ev-1l span{{font:500 10.5px/1 var(--mono);color:var(--muted);flex:none;font-variant-numeric:tabular-nums}}
.lp-ev strong,.lp-ev small{{display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.lp-ev strong{{font:600 12px/1.3 inherit}}.lp-ev small{{font:500 10.5px/1.2 var(--mono);color:var(--muted);font-variant-numeric:tabular-nums}}
.lp-rsz{{position:absolute;left:0;right:0;bottom:0;height:7px;cursor:ns-resize}}.lp-nowline{{position:absolute;left:0;right:0;height:1.5px;background:var(--honey);pointer-events:none;z-index:5}}
.lp-hboard{{display:grid;grid-auto-flow:column;grid-auto-columns:minmax(185px,1fr);flex:1;min-height:0;overflow-x:auto}}
.lp-hcol{{display:flex;flex-direction:column;border-right:1px solid var(--line);min-height:0;overflow:auto}}
.lp-hcol:last-child{{border-right:0}}
.lp-hhead{{min-height:56px;flex:none;padding:10px 14px;border-bottom:1px solid var(--line);display:flex;flex-direction:column;justify-content:center;gap:3px;box-sizing:border-box}}
.lp-hhead-top{{display:flex;align-items:center;justify-content:space-between;gap:6px;min-height:20px}}
.lp-hhead strong{{font:600 13px/1.3 inherit}}.lp-hhead span{{flex:none;font:500 11.5px/1.35 inherit;color:var(--faint);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.lp-hlist{{display:flex;flex-direction:column;padding:4px 0}}
.lp-frow{{display:flex;align-items:flex-start;gap:9px;padding:9px 14px;cursor:pointer;font:500 12.5px/1.38 inherit;color:var(--fg);border-bottom:1px solid rgba(255,255,255,.03)}}
.lp-frow:hover{{background:rgba(255,255,255,.035)}}.lp-frow .lp-dot{{margin-top:5px}}
.lp-ftitle{{flex:1;min-width:0;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}}
.lp-dot{{width:6px;height:6px;border-radius:50%;flex:none;display:inline-block}}
.lp-side{{display:flex;flex-direction:column;min-height:0;background:var(--bg)}}
.lp-stabs{{height:38px;flex:none;display:flex;align-items:center;gap:14px;padding:0 12px;border-bottom:1px solid var(--line)}}
.lp-stab{{height:38px;min-height:0;padding:0;border:0;border-radius:0;border-bottom:2px solid transparent;background:transparent;color:var(--faint);font:500 12px/1 inherit;cursor:pointer}}
.lp-stab.on{{color:var(--fg);font-weight:600;border-bottom-color:var(--honey)}}
.lp-sbody{{flex:1;overflow:auto;display:flex;flex-direction:column}}
.lp-rrow{{display:flex;align-items:center;gap:9px;min-height:36px;padding:7px 12px;border-bottom:1px solid rgba(255,255,255,.045);cursor:pointer;transition:background .1s}}
.lp-rrow:hover,.lp-rrow.hi{{background:rgba(235,184,82,.08)}}.lp-rrow.off{{opacity:.4}}
.lp-rtitle{{flex:1;min-width:0;font:500 12.5px/1.3 inherit;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.lp-rmeta{{font:500 11px/1 var(--mono);color:var(--faint);flex:none;font-variant-numeric:tabular-nums}}
.lp-chk{{width:16px;height:16px;min-width:16px;min-height:16px;border-radius:50%;border:1.5px solid var(--line-strong);flex:none;display:inline-flex;align-items:center;justify-content:center;cursor:pointer;background:transparent;color:#14110f;font-size:10px;line-height:1;font-weight:700;padding:0}}
.lp-chk.on{{border-color:var(--honey);background:var(--honey)}}
.lp-disc{{display:flex;align-items:center;gap:6px;min-height:0;padding:9px 12px;border:0;border-radius:0;background:transparent;color:var(--faint);font:500 11.5px/1 inherit;cursor:pointer;text-align:left}}
.lp-disc:hover{{color:var(--muted)}}
.lp-steer{{flex:none;display:flex;align-items:flex-end;gap:8px;padding:8px 12px;border-top:1px solid var(--line);background:var(--surface)}}
.lp-steer-box{{flex:1;min-width:0;display:flex;align-items:flex-end;gap:8px;padding:8px 10px 8px 13px;border-radius:11px;border:1px solid var(--line-strong);background:var(--bg);transition:border-color .12s}}
.lp-steer-box:focus-within{{border-color:var(--honey)}}
.lp-steer-box textarea{{flex:1;min-width:0;min-height:22px;max-height:110px;padding:2px 0;border:0;outline:0;resize:none;background:transparent;color:var(--fg);font:13px/1.4 inherit}}
.lp-steer-box textarea::placeholder{{color:var(--faint)}}
.lp-tog{{display:inline-flex;align-items:center;gap:6px;min-height:0;height:24px;padding:0 8px;border-radius:6px;border:1px solid var(--line);background:transparent;color:var(--muted);font:500 11.5px/1 inherit;cursor:pointer}}
.lp-tog.on{{border-color:rgba(235,184,82,.45);background:rgba(235,184,82,.12);color:var(--fg)}}
.lp-pop{{position:fixed;top:48px;z-index:25;width:min(320px,92vw);background:var(--surface);border:1px solid var(--line-strong);border-radius:11px;padding:12px 14px;box-shadow:0 14px 36px rgba(0,0,0,.55);display:flex;flex-direction:column;gap:8px}}
.lp-menu{{position:fixed;top:48px;right:14px;z-index:25;min-width:190px;background:var(--surface);border:1px solid var(--line-strong);border-radius:10px;padding:5px;box-shadow:0 14px 36px rgba(0,0,0,.55);display:flex;flex-direction:column;gap:2px}}
.lp-menu button{{text-align:left;min-height:0;padding:7px 10px;border:0;border-radius:7px;background:transparent;color:var(--fg);font:500 12.5px/1.2 inherit;cursor:pointer}}
.lp-menu button:hover{{background:var(--surface-2)}}
.lp-modal-bg{{position:fixed;inset:0;background:rgba(0,0,0,.5);display:grid;place-items:center;z-index:30}}
.lp-card{{width:min(420px,92vw);background:var(--surface);border:1px solid var(--line-strong);border-radius:12px;overflow:hidden;box-shadow:0 18px 48px rgba(0,0,0,.6);display:flex;flex-direction:column}}
.lp-chd{{padding:13px 15px 10px;display:flex;align-items:flex-start;gap:9px;border-bottom:1px solid var(--line)}}
.lp-cbd{{padding:12px 15px;display:flex;flex-direction:column;gap:10px}}
.lp-csec{{font:600 11px/1 inherit;letter-spacing:.03em;text-transform:uppercase;color:var(--faint)}}
.lp-clink{{display:flex;align-items:center;gap:8px;padding:7px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);cursor:pointer;font:500 12.5px/1.3 inherit;color:var(--fg)}}
.lp-clink:hover{{border-color:var(--line-strong)}}
.lp-csteer{{display:flex;align-items:center;gap:6px;padding:7px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line)}}
.lp-csteer input{{flex:1;min-width:0;border:0;outline:0;background:transparent;color:var(--fg);font:12.5px/1.3 inherit}}
.lp-csteer input::placeholder{{color:var(--faint)}}
.lp-cft{{padding:9px 15px;border-top:1px solid var(--line);display:flex;align-items:center;gap:8px;background:rgba(0,0,0,.12)}}
.lp-card input:not(.lp-bare),.lp-card select,.lp-card textarea{{width:100%;box-sizing:border-box;background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:8px;padding:7px 9px;font:12.5px/1.35 inherit}}
.lp-row{{display:flex;align-items:center;gap:7px}}.lp-mut{{font:12.5px/1.45 inherit;color:var(--muted)}}
.lp-oc{{height:24px;min-height:0;padding:0 8px;border-radius:6px;border:1px solid var(--line);background:transparent;color:var(--muted);font:500 11px/1 inherit;cursor:pointer}}
.lp-oc.on{{background:var(--surface-2);border-color:var(--honey);color:var(--fg)}}
</style>
<div class="lp">
  <div class="lp-bar" id="lp-bar"></div>
  <div class="lp-main">
    <div class="lp-stage" id="lp-stage"></div>
    <div class="lp-side"><div class="lp-stabs" id="lp-stabs"></div><div class="lp-sbody" id="lp-sbody"></div></div>
  </div>
  <div class="lp-steer" id="lp-steer"></div>
</div>
<div id="lp-pop"></div>
<script>
const BOOT={init};
const PILLARS={{health:['Health','#34d399','rgba(52,211,153,.11)'],meals_sleep:['Meals & Sleep','#818cf8','rgba(129,140,248,.11)'],club:['Club','#ebb852','rgba(235,184,82,.12)'],projects:['Projects','#38bdf8','rgba(56,189,248,.11)'],learning:['Learning','#c084fc','rgba(192,132,252,.11)'],social:['Social','#fb7185','rgba(251,113,133,.11)'],admin:['Admin','#94a3b8','rgba(148,163,184,.10)']}};
const E=s=>String(s||'').replace(/[&<>"]/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c])),START_HR=6,END_HR=24,H_PX=54,pad2=n=>String(n).padStart(2,'0');
let LP=BOOT.lp||{{}},PROOFS=BOOT.proofs||{{}},PLAN=LP.plan||{{}},ITEMS=(PLAN.items||[]).map(x=>({{included:x.included!==false,...x}}));
let viewMode=PLAN.horizon==='horizon'?'horizon':'tomorrow',sideTab='rem',remember=true,showEx=false,openMenu=null,editObj=null,editingForm=false,drag=null,scrolled=false,steerDraft=(window.hive?.draft?.('planner:steer')||'');
const act=p=>window.hive?.action?.({{state:{{tab:'plan'}},...p}}),tzOff=()=>PLAN.tz_offset||'-06:00',ymd=d=>`${{d.getFullYear()}}-${{pad2(d.getMonth()+1)}}-${{pad2(d.getDate())}}`;
const parseMin=iso=>{{const d=new Date(iso);if(!isNaN(d))return d.getHours()*60+d.getMinutes();const m=String(iso||'').match(/T(\d{{2}}):(\d{{2}})/);return m?(+m[1]*60+ +m[2]):null;}};
const parseDay=iso=>{{const d=new Date(iso);return !isNaN(d)?ymd(d):String(iso||'').slice(0,10);}};
const fmtHm=m=>`${{(Math.floor(m/60)%12)||12}}:${{pad2(m%60)}}${{Math.floor(m/60)>=12?'p':'a'}}`,mkIso=(day,m)=>`${{day}}T${{pad2(Math.floor(m/60))}}:${{pad2(m%60)}}:00${{tzOff()}}`;
const fmtDay=iso=>{{const p=String(iso||'').slice(0,10).split('-').map(Number);if(p.length!==3||!p[0])return iso||'';return new Date(p[0],p[1]-1,p[2]).toLocaleDateString([],{{weekday:'short',month:'short',day:'numeric'}});}};
const targetDay=()=>{{if(PLAN.target_day)return PLAN.target_day;const c=ITEMS.find(i=>i.kind==='calendar'&&i.start);if(c)return parseDay(c.start);const b=PLAN.local_now?new Date(PLAN.local_now):new Date();b.setDate(b.getDate()+1);return ymd(b);}};
const toks=s=>new Set(String(s||'').toLowerCase().split(/[^a-z0-9]+/).filter(w=>w.length>=3));
const overlap=(a,b)=>{{const A=toks(a),B=toks(b);if(!A.size||!B.size)return 0;let n=0;A.forEach(x=>{{if(B.has(x))n++;}});return n/Math.min(A.size,B.size);}};
function linkedRems(blk){{
  const rems=ITEMS.filter(i=>i.kind==='reminder'&&i.status!=='dismissed'&&i.status!=='undone');
  const ids=new Set(blk.reminder_ids||[]);
  const blob=`${{blk.title||''}} ${{blk.notes||''}}`;
  return rems.filter(r=>ids.has(r.id)||r.block_id===blk.id||overlap(blob,r.title)>=0.5||(blk.pillar&&blk.pillar===r.pillar&&overlap(blob,r.title)>=0.34));
}}
function linkedBlock(rem){{
  const blks=ITEMS.filter(i=>i.kind==='calendar'&&i.status!=='dismissed'&&i.status!=='undone');
  return blks.find(b=>b.id===rem.block_id||(b.reminder_ids||[]).includes(rem.id)||overlap(`${{b.title}} ${{b.notes}}`,rem.title)>=0.5||(b.pillar&&b.pillar===rem.pillar&&overlap(`${{b.title}} ${{b.notes}}`,rem.title)>=0.34))||null;
}}
function deriveHorizon(){{
  if(Array.isArray(PLAN.horizon_days)&&PLAN.horizon_days.length)return PLAN.horizon_days;
  const map=new Map();
  for(const it of ITEMS.filter(i=>i.kind==='calendar'&&i.status!=='dismissed')){{
    const dk=parseDay(it.start);if(!map.has(dk))map.set(dk,[]);
    if(it.pillar!=='meals_sleep')map.get(dk).push({{id:it.id,title:it.title,pillar:it.pillar||'projects',notes:it.notes||''}});
  }}
  return [...map.entries()].slice(0,5).map(([date,focus])=>({{date,theme:'',focus:focus.slice(0,4)}}));
}}
let HDAYS=deriveHorizon();
const saveQuiet=()=>act({{kind:'planner_update_items',items:ITEMS,horizon_days:HDAYS,silent:true}});
const runSteer=(text,draftKey='planner:steer')=>{{if(!text||LP.running)return;LP.running=true;if(draftKey==='planner:steer')steerDraft='';window.hive?.clearDraft?.(draftKey);editObj=null;editingForm=false;render();act({{kind:'planner_steer',instruction:text,remember,horizon:viewMode}});}};

function renderBar(){{
  const td=targetDay(),pend=ITEMS.filter(i=>i.status==='pending'&&i.included!==false),app=ITEMS.filter(i=>i.status==='applied'&&i.external_id);
  const span=viewMode==='tomorrow'?fmtDay(td):(HDAYS.length?`${{fmtDay(HDAYS[0].date)}} – ${{fmtDay(HDAYS[HDAYS.length-1].date)}}`:'Next Few Days');
  document.getElementById('lp-bar').innerHTML=`<div class="lp-seg"><button type="button" class="${{viewMode==='tomorrow'?'on':''}}" id="v-tmr">Tomorrow</button><button type="button" class="${{viewMode==='horizon'?'on':''}}" id="v-hrz">Next Few Days</button></div>`
    +`<span class="lp-date">${{E(span)}}</span>`
    +`<button type="button" class="lp-ibtn${{openMenu==='info'?' on':''}}" id="b-info" title="Plan summary & budget">ⓘ</button>`
    +(LP.running?`<span class="lp-date" style="color:var(--honey)">Revising your plan…</span>`:'')
    +`<span style="flex:1"></span>`
    +`<button type="button" class="lp-ibtn${{openMenu==='more'?' on':''}}" id="b-more" title="More actions">···</button>`
    +(LP.running?`<button type="button" class="btn primary" disabled style="height:28px;padding:0 12px">Planning…</button>`
      :pend.length?`<button type="button" class="btn primary" id="b-sync" style="height:28px;padding:0 13px">Sync ${{pend.length}}</button>`
      :app.length?`<button type="button" class="btn" id="b-undo" style="height:28px;padding:0 11px">Undo (${{app.length}})</button>`:'');
  document.getElementById('v-tmr').onclick=()=>{{viewMode='tomorrow';openMenu=null;scrolled=false;render();}};
  document.getElementById('v-hrz').onclick=()=>{{viewMode='horizon';openMenu=null;render();}};
  document.getElementById('b-info').onclick=e=>{{e.stopPropagation();openMenu=openMenu==='info'?null:'info';renderPop();renderBar();}};
  document.getElementById('b-more').onclick=e=>{{e.stopPropagation();openMenu=openMenu==='more'?null:'more';renderPop();renderBar();}};
  const sy=document.getElementById('b-sync');if(sy)sy.onclick=()=>act({{kind:'planner_apply',item_ids:pend.map(i=>i.id)}});
  const un=document.getElementById('b-undo');if(un)un.onclick=()=>act({{kind:'planner_undo'}});
}}

function setHi(bid,rids){{
  document.querySelectorAll('.lp-ev.hi,.lp-rrow.hi').forEach(el=>el.classList.remove('hi'));
  if(bid){{const b=document.querySelector(`.lp-ev[data-id="${{bid}}"]`);if(b)b.classList.add('hi');}}
  for(const rid of (rids||[])){{const r=document.querySelector(`.lp-rrow[data-rid="${{rid}}"]`);if(r)r.classList.add('hi');}}
}}

function renderStage(){{
  const S=document.getElementById('lp-stage'),td=targetDay();
  if(viewMode==='horizon'){{
    if(!HDAYS.length){{S.innerHTML='<div class="lp-mut" style="padding:24px">No upcoming focus items yet. Use ··· → Refresh Next Few Days.</div>';return;}}
    S.innerHTML=`<div class="lp-hboard">${{HDAYS.map((d,di)=>`<div class="lp-hcol"><div class="lp-hhead"><div class="lp-hhead-top"><strong>${{E(fmtDay(d.date))}}</strong>${{d.date===td?`<button type="button" class="lp-disc" style="padding:0;height:auto;line-height:1.2;color:var(--honey)" data-go-tmr="1">Hours ›</button>`:''}}</div><span>${{E(d.theme||'Focus')}}</span></div><div class="lp-hlist">${{(d.focus||[]).map((f,fi)=>{{const p=PILLARS[f.pillar]||PILLARS.projects;return `<div class="lp-frow" data-fdi="${{di}}" data-ffi="${{fi}}"><i class="lp-dot" style="background:${{p[1]}}"></i><span class="lp-ftitle">${{E(f.title)}}</span></div>`;}}).join('')}}<button type="button" class="lp-disc" data-fadd="${{di}}">+ Add focus</button></div></div>`).join('')}}</div>`;
    S.querySelectorAll('[data-go-tmr]').forEach(b=>b.onclick=()=>{{viewMode='tomorrow';scrolled=false;render();}});
    S.querySelectorAll('[data-fdi]').forEach(el=>el.onclick=()=>{{editObj={{kind:'focus',di:+el.dataset.fdi,fi:+el.dataset.ffi}};editingForm=false;renderPop();}});
    S.querySelectorAll('[data-fadd]').forEach(b=>b.onclick=()=>{{const di=+b.dataset.fadd;HDAYS[di].focus=HDAYS[di].focus||[];HDAYS[di].focus.push({{id:'f-'+Date.now().toString(36),title:'New focus',pillar:'projects',notes:''}});editObj={{kind:'focus',di,fi:HDAYS[di].focus.length-1}};editingForm=true;saveQuiet();render();}});
    return;
  }}
  const hrsHtml=Array.from({{length:END_HR-START_HR}},(_,i)=>`<div class="lp-hr">${{fmtHm((START_HR+i)*60)}}</div>`).join('');
  const realEvs=(PLAN.existing_events||[]).filter(e=>!e.all_day&&parseDay(e.start)===td);
  const calItems=ITEMS.filter(i=>i.kind==='calendar'&&i.status!=='dismissed'&&i.status!=='undone'&&parseDay(i.start)===td);
  let inner='',firstMin=null;
  if(parseDay(PLAN.local_now)===td){{const nm=parseMin(PLAN.local_now);if(nm>=START_HR*60&&nm<=END_HR*60)inner+=`<div class="lp-nowline" style="top:${{(nm-START_HR*60)/60*H_PX}}px"></div>`;}}
  for(const ev of realEvs){{const a=parseMin(ev.start),b=parseMin(ev.end);if(a==null||b<=a)continue;if(firstMin===null||a<firstMin)firstMin=a;const top=Math.max(0,(a-START_HR*60)/60*H_PX),h=Math.max(26,(b-a)/60*H_PX);inner+=`<div class="lp-ev real" style="top:${{top}}px;height:${{h}}px">${{h>=42?`<strong>${{E(ev.title)}}</strong><small>${{fmtHm(a)}}–${{fmtHm(b)}}</small>`:`<div class="lp-ev-1l"><strong>${{E(ev.title)}}</strong><span>${{fmtHm(a)}}–${{fmtHm(b)}}</span></div>`}}</div>`;}}
  for(const it of calItems){{const a=parseMin(it.start),b=parseMin(it.end);if(a==null||b<=a)continue;if(firstMin===null||a<firstMin)firstMin=a;const p=PILLARS[it.pillar||it.category]||PILLARS.projects,top=Math.max(0,(a-START_HR*60)/60*H_PX),h=Math.max(26,(b-a)/60*H_PX),lrems=linkedRems(it),rc=lrems.length?` · ${{lrems.length}} reminder${{lrems.length===1?'':'s'}}`:'';inner+=`<div class="lp-ev prop${{it.included===false?' off':''}}" data-id="${{E(it.id)}}" style="top:${{top}}px;height:${{h}}px;--pc:${{p[1]}};--pbg:${{p[2]}}">${{h>=42?`<strong>${{E(it.title)}}</strong><small>${{fmtHm(a)}}–${{fmtHm(b)}}${{rc}}</small>`:`<div class="lp-ev-1l"><strong>${{E(it.title)}}</strong><span>${{fmtHm(a)}}–${{fmtHm(b)}}${{rc}}</span></div>`}}<div class="lp-rsz" data-rsz="${{E(it.id)}}"></div></div>`;}}
  S.innerHTML=`<div class="lp-grid-scroll" id="lp-scroll"><div class="lp-grid"><div class="lp-hours">${{hrsHtml}}</div><div class="lp-col" id="lp-col">${{inner}}</div></div></div>`;
  const col=document.getElementById('lp-col');
  col.ondblclick=e=>{{if(e.target.closest('.lp-ev'))return;const r=col.getBoundingClientRect(),m=Math.max(START_HR*60,Math.min((END_HR-1)*60,Math.round((START_HR*60+(e.clientY-r.top)/H_PX*60)/15)*15));const nid='cal-u'+Date.now().toString(36);ITEMS.push({{id:nid,kind:'calendar',title:'New block',start:mkIso(td,m),end:mkIso(td,m+60),calendar:'Hive',pillar:'projects',rationale:'',notes:'',reminder_ids:[],included:true,status:'pending',external_id:''}});editObj={{kind:'item',id:nid}};editingForm=true;saveQuiet();render();}};
  col.querySelectorAll('.lp-ev.prop').forEach(el=>{{
    el.onmouseenter=()=>{{const it=ITEMS.find(x=>x.id===el.dataset.id);if(it)setHi(it.id,linkedRems(it).map(r=>r.id));}};
    el.onmouseleave=()=>setHi(null,[]);
    el.onpointerdown=e=>{{const id=el.dataset.id,it=ITEMS.find(x=>x.id===id);if(!it)return;drag={{id,isRsz:!!e.target.closest('.lp-rsz'),y0:e.clientY,st:parseMin(it.start),en:parseMin(it.end),moved:false}};el.setPointerCapture(e.pointerId);}};
    el.onpointermove=e=>{{if(!drag||drag.id!==el.dataset.id)return;const dy=e.clientY-drag.y0;if(Math.abs(dy)>4)drag.moved=true;if(!drag.moved)return;const it=ITEMS.find(x=>x.id===drag.id);if(!it)return;const dm=Math.round((dy/H_PX*60)/15)*15;if(drag.isRsz){{const ne=Math.max(drag.st+15,Math.min(END_HR*60,drag.en+dm));it.end=mkIso(td,ne);el.style.height=`${{Math.max(26,(ne-drag.st)/60*H_PX)}}px`;}}else{{const dur=drag.en-drag.st,ns=Math.max(START_HR*60,Math.min(END_HR*60-dur,drag.st+dm));it.start=mkIso(td,ns);it.end=mkIso(td,ns+dur);el.style.top=`${{(ns-START_HR*60)/60*H_PX}}px`;}}}};
    el.onpointerup=()=>{{if(!drag||drag.id!==el.dataset.id)return;const mv=drag.moved,id=drag.id;drag=null;if(mv){{saveQuiet();render();}}else{{editObj={{kind:'item',id}};editingForm=false;renderPop();}}}};
  }});
  if(!scrolled){{scrolled=true;const target=firstMin!==null?Math.max(START_HR*60,firstMin-30):540;document.getElementById('lp-scroll').scrollTop=(target-START_HR*60)/60*H_PX;}}
}}

function renderSide(){{
  const prefs=LP.prefs||[],rems=ITEMS.filter(i=>i.kind==='reminder'&&i.status!=='dismissed'&&i.status!=='undone');
  document.getElementById('lp-stabs').innerHTML=`<button class="lp-stab${{sideTab==='rem'?' on':''}}" data-st="rem">Reminders ${{rems.length?`(${{rems.length}})`:''}}</button><button class="lp-stab${{sideTab==='chk'?' on':''}}" data-st="chk">Check-In</button><button class="lp-stab${{sideTab==='prf'?' on':''}}" data-st="prf">Rules${{prefs.length?` (${{prefs.length}})`:''}}</button><span style="flex:1"></span>`+(sideTab==='rem'?`<button type="button" class="lp-ibtn" id="b-addrem" title="Add reminder">+</button>`:'');
  document.querySelectorAll('[data-st]').forEach(b=>b.onclick=()=>{{sideTab=b.dataset.st;renderSide();}});
  const ar=document.getElementById('b-addrem');if(ar)ar.onclick=()=>{{const nid='rem-u'+Date.now().toString(36);ITEMS.push({{id:nid,kind:'reminder',title:'New reminder',due:targetDay(),list:'',priority:5,pillar:'projects',rationale:'',notes:'',block_id:'',included:true,status:'pending',external_id:''}});editObj={{kind:'item',id:nid}};editingForm=true;saveQuiet();render();}};
  const B=document.getElementById('lp-sbody');
  if(sideTab==='rem'){{
    const ex=PLAN.existing_reminders||[];
    B.innerHTML=(rems.length?rems.map(r=>{{const p=PILLARS[r.pillar]||PILLARS.admin,d=r.due?fmtDay(r.due).split(',')[0]:'';return `<div class="lp-rrow${{r.included===false?' off':''}}" data-rid="${{E(r.id)}}"><button type="button" class="lp-chk${{r.included!==false?' on':''}}" data-rchk="${{E(r.id)}}">${{r.included!==false?'✓':''}}</button><span class="lp-rtitle">${{E(r.title)}}</span>${{d?`<span class="lp-rmeta">${{E(d)}}</span>`:''}}<i class="lp-dot" style="background:${{p[1]}}"></i></div>`;}}).join(''):'<div class="lp-mut" style="padding:14px 12px">No proposed reminders.</div>')
      +(ex.length?`<button type="button" class="lp-disc" id="b-ex">${{showEx?'▾':'▸'}} ${{ex.length}} in Apple Reminders</button>`+(showEx?ex.slice(0,16).map(r=>`<div class="lp-rrow" style="opacity:.55;cursor:default"><span class="lp-rtitle">${{E(r.title)}}</span><span class="lp-rmeta">${{E(r.list||'')}}</span></div>`).join(''):''):'');
    B.querySelectorAll('[data-rchk]').forEach(b=>b.onclick=e=>{{e.stopPropagation();const it=ITEMS.find(x=>x.id===b.dataset.rchk);if(it){{it.included=it.included===false;saveQuiet();render();}}}});
    B.querySelectorAll('[data-rid]').forEach(el=>{{
      el.onmouseenter=()=>{{const r=ITEMS.find(x=>x.id===el.dataset.rid),b=r&&linkedBlock(r);if(b)setHi(b.id,[r.id]);}};
      el.onmouseleave=()=>setHi(null,[]);
      el.onclick=()=>{{editObj={{kind:'item',id:el.dataset.rid}};editingForm=false;renderPop();}};
    }});
    const bx=document.getElementById('b-ex');if(bx)bx.onclick=()=>{{showEx=!showEx;renderSide();}};
  }}else if(sideTab==='chk'){{
    const synced=ITEMS.filter(i=>i.status==='applied'||i.checkin),w=(PROOFS.completed_work||[]).length,pu=(PROOFS.sleep_wake||[]).length,cr=(PROOFS.completed_reminders||[]).length,hints=PROOFS.slippage_hints||[];
    B.innerHTML=`<div style="padding:10px 12px;border-bottom:1px solid var(--line);display:flex;flex-direction:column;gap:7px"><div class="lp-mut">${{w}} tasks · ${{cr}} reminders done · ${{pu}} sleep pulses</div><div class="lp-row"><button type="button" class="lp-oc" id="c-sync">Refresh proofs</button><button type="button" class="lp-oc" id="c-dev">Check Mac &amp; iPhone</button></div>${{hints.length?`<div class="lp-mut" style="color:var(--honey)">${{E(hints[0])}}</div>`:''}}</div>`
      +(synced.length?synced.map(it=>`<div class="lp-rrow" style="cursor:default;flex-direction:column;align-items:stretch;gap:6px"><span class="lp-rtitle">${{E(it.title)}}</span><div class="lp-row">${{['done','partial','moved'].map(oc=>`<button type="button" class="lp-oc${{it.checkin===oc?' on':''}}" data-ck="${{E(it.id)}}" data-oc="${{oc}}">${{oc==='done'?'Done':oc==='partial'?'Partial':'Move'}}</button>`).join('')}}${{it.proof?`<span class="lp-rmeta" style="margin-left:auto">${{E(it.proof.replace('_',' '))}}</span>`:''}}</div></div>`).join(''):'<div class="lp-mut" style="padding:14px 12px">Sync tomorrow’s plan to unlock 1-tap evening check-ins here.</div>');
    document.getElementById('c-sync').onclick=()=>act({{kind:'planner_sync_proofs'}});
    document.getElementById('c-dev').onclick=()=>act({{kind:'planner_verify_devices'}});
    B.querySelectorAll('[data-ck]').forEach(b=>b.onclick=()=>{{const it=ITEMS.find(x=>x.id===b.dataset.ck);if(it)it.checkin=b.dataset.oc;act({{kind:'planner_checkin',item_id:b.dataset.ck,outcome:b.dataset.oc,silent:true}});renderSide();}});
  }}else{{
    B.innerHTML=`<div class="lp-rrow" style="cursor:default"><input id="p-new" data-draft="planner:rule" placeholder="Add planner rule or future goal…" style="flex:1;border:0;outline:0;background:transparent;color:var(--fg);font:12.5px inherit"><button class="lp-oc" id="p-add" type="button">Add</button></div>`
      +(prefs.length?prefs.map(p=>`<div class="lp-rrow" style="cursor:default;align-items:flex-start"><span style="flex:1;font:12.5px/1.38 inherit">${{E(p.text)}}</span><button class="lp-ibtn" style="width:22px;height:22px" data-pdel="${{E(p.id)}}" type="button">×</button></div>`).join(''):'<div class="lp-mut" style="padding:14px 12px">No saved rules yet.</div>');
    const pn=document.getElementById('p-new');if(pn)pn.value=window.hive?.draft?.('planner:rule')||'';
    const add=()=>{{const v=pn?.value.trim();if(v){{window.hive?.clearDraft?.('planner:rule');act({{kind:'planner_pref',action:'add',text:v,scope:'always'}});}}}};
    document.getElementById('p-add').onclick=add;
    pn.onkeydown=e=>{{if(e.key==='Enter')add();}};
    B.querySelectorAll('[data-pdel]').forEach(b=>b.onclick=()=>act({{kind:'planner_pref',action:'delete',id:b.dataset.pdel}}));
  }}
}}

function renderSteer(){{
  const host=document.getElementById('lp-steer'),curEl=document.getElementById('s-in');
  if(curEl)steerDraft=curEl.value;
  host.innerHTML=`<div class="lp-steer-box"><textarea id="s-in" data-draft="planner:steer" rows="1" placeholder="Tell Hive what to change or remember for future plans…"></textarea><button type="button" class="lp-tog${{remember?' on':''}}" id="s-rem" title="Saves for all future plans & Hive Knowledge Base">${{remember?'✓ Remember':'This plan only'}}</button><button type="button" class="btn" id="s-go" style="height:26px;padding:0 11px" ${{LP.running?'disabled':''}}>${{LP.running?'Revising…':'Revise'}}</button></div>`;
  const ta=document.getElementById('s-in');ta.value=steerDraft;
  const grow=()=>{{ta.style.height='22px';ta.style.height=Math.min(ta.scrollHeight,110)+'px';}};grow();
  ta.oninput=()=>{{steerDraft=ta.value;window.hive?.saveDraft?.('planner:steer',steerDraft);grow();}};
  document.getElementById('s-rem').onclick=()=>{{remember=!remember;renderSteer();}};
  const go=()=>{{const v=ta.value.trim();if(!v){{editObj={{kind:'revise'}};renderPop();return;}}runSteer(v,'planner:steer');}};
  document.getElementById('s-go').onclick=go;
  ta.onkeydown=e=>{{if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing){{e.preventDefault();go();}}}};
}}

function renderPop(){{
  const P=document.getElementById('lp-pop');
  if(editObj){{
    const cl=()=>{{editObj=null;editingForm=false;renderPop();}};
    if(editObj.kind==='revise'){{
      P.innerHTML=`<div class="lp-modal-bg" id="m-bg"><div class="lp-card"><div class="lp-chd"><strong style="flex:1;min-width:0;font:600 14px/1.3 inherit">Revise ${{viewMode==='horizon'?'Next Few Days':'Tomorrow'}}</strong><button class="lp-ibtn" id="m-x" type="button">×</button></div><div class="lp-cbd"><textarea id="m-rv" data-draft="planner:steer" rows="4" placeholder="Tell Hive what to move, add, drop, or remember for future plans…"></textarea></div><div class="lp-cft"><button type="button" class="lp-tog${{remember?' on':''}}" id="m-rem">${{remember?'✓ Remember for future plans':'This plan only'}}</button><span style="flex:1"></span><button class="btn primary" id="m-rv-go" type="button" style="height:28px;padding:0 13px" ${{LP.running?'disabled':''}}>${{LP.running?'Revising…':'Revise Plan'}}</button></div></div></div>`;
      const rv=document.getElementById('m-rv');rv.value=steerDraft;rv.focus();
      rv.oninput=()=>{{steerDraft=rv.value;window.hive?.saveDraft?.('planner:steer',steerDraft);const s=document.getElementById('s-in');if(s)s.value=steerDraft;}};
      document.getElementById('m-bg').onclick=e=>{{if(e.target.id==='m-bg')cl();}};document.getElementById('m-x').onclick=cl;
      document.getElementById('m-rem').onclick=()=>{{remember=!remember;renderSteer();renderPop();}};
      const send=()=>{{const v=rv.value.trim();if(v)runSteer(v,'planner:steer');else rv.focus();}};
      document.getElementById('m-rv-go').onclick=send;
      rv.onkeydown=e=>{{if(e.key==='Enter'&&(e.metaKey||e.ctrlKey||!e.shiftKey)&&!e.isComposing){{e.preventDefault();send();}}}};
      return;
    }}
    if(editObj.kind==='focus'){{
      const d=HDAYS[editObj.di],f=d?.focus?.[editObj.fi];if(!f){{cl();return;}}
      const p=PILLARS[f.pillar]||PILLARS.projects;
      P.innerHTML=`<div class="lp-modal-bg" id="m-bg"><div class="lp-card"><div class="lp-chd"><i class="lp-dot" style="background:${{p[1]}};margin-top:6px"></i><div style="flex:1;min-width:0"><strong style="display:block;font:600 14px/1.3 inherit">${{E(f.title)}}</strong><span class="lp-rmeta">${{E(fmtDay(d.date))}} · ${{E(p[0])}}</span></div><button class="lp-oc" id="m-ed" type="button">${{editingForm?'Done':'Edit'}}</button><button class="lp-ibtn" id="m-x" type="button">×</button></div>`
        +(editingForm?`<div class="lp-cbd"><input id="m-t" value="${{E(f.title)}}"><select id="m-p">${{Object.entries(PILLARS).map(([k,[l]])=>`<option value="${{k}}"${{f.pillar===k?' selected':''}}>${{l}}</option>`).join('')}}</select><textarea id="m-n" rows="3">${{E(f.notes||'')}}</textarea></div><div class="lp-cft"><button class="lp-oc" id="m-del" type="button" style="color:var(--alert)">Remove</button><span style="flex:1"></span><button class="btn primary" id="m-sv" type="button" style="height:26px;padding:0 12px">Save</button></div>`
          :`<div class="lp-cbd">${{f.notes?`<div class="lp-mut">${{E(f.notes)}}</div>`:''}}<div class="lp-csteer"><input class="lp-bare" id="m-st" placeholder="Ask Hive to adjust or move this focus…"><button class="lp-oc" id="m-go" type="button">Ask</button></div></div><div class="lp-cft"><button class="lp-oc" id="m-del" type="button" style="color:var(--alert)">Remove</button></div>`)
        +`</div></div>`;
      document.getElementById('m-bg').onclick=e=>{{if(e.target.id==='m-bg')cl();}};document.getElementById('m-x').onclick=cl;
      document.getElementById('m-ed').onclick=()=>{{editingForm=!editingForm;renderPop();}};
      document.getElementById('m-del').onclick=()=>{{d.focus.splice(editObj.fi,1);saveQuiet();cl();render();}};
      const sv=document.getElementById('m-sv');if(sv)sv.onclick=()=>{{f.title=document.getElementById('m-t').value.trim()||f.title;f.pillar=document.getElementById('m-p').value;f.notes=document.getElementById('m-n').value.trim();saveQuiet();cl();render();}};
      const go=document.getElementById('m-go');if(go){{const send=()=>{{const v=document.getElementById('m-st')?.value.trim();if(v)runSteer(`Regarding "${{f.title}}" on ${{fmtDay(d.date)}}: ${{v}}`);}};go.onclick=send;document.getElementById('m-st').onkeydown=e=>{{if(e.key==='Enter')send();}};}}
      return;
    }}
    const it=ITEMS.find(x=>x.id===editObj.id);if(!it){{cl();return;}}
    const isCal=it.kind==='calendar',p=PILLARS[it.pillar||it.category]||PILLARS.projects,stM=parseMin(it.start)||540,enM=parseMin(it.end)||600,toTm=m=>`${{pad2(Math.floor(m/60))}}:${{pad2(m%60)}}`;
    const sub=isCal?`${{fmtDay(it.start)}} · ${{fmtHm(stM)}}–${{fmtHm(enM)}} · ${{p[0]}}`:[it.due?fmtDay(it.due):'',it.list||'Reminders',p[0]].filter(Boolean).join(' · ');
    const lrems=isCal?linkedRems(it):[],lblk=!isCal?linkedBlock(it):null;
    const linksHtml=isCal&&lrems.length?`<div class="lp-csec">Linked Reminders (${{lrems.length}})</div><div style="display:flex;flex-direction:column;gap:5px">${{lrems.map(r=>`<div class="lp-clink" data-jrem="${{E(r.id)}}"><button type="button" class="lp-chk${{r.included!==false?' on':''}}" data-lrchk="${{E(r.id)}}">${{r.included!==false?'✓':''}}</button><span class="lp-rtitle">${{E(r.title)}}</span><span class="lp-rmeta">›</span></div>`).join('')}}</div>`
      :(!isCal&&lblk?`<div class="lp-csec">Scheduled In</div><div class="lp-clink" data-jblk="${{E(lblk.id)}}"><i class="lp-dot" style="background:${{(PILLARS[lblk.pillar]||PILLARS.projects)[1]}}"></i><span class="lp-rtitle">${{E(lblk.title)}}</span><span class="lp-rmeta">${{fmtHm(parseMin(lblk.start)||0)}} ›</span></div>`:'');
    P.innerHTML=`<div class="lp-modal-bg" id="m-bg"><div class="lp-card"><div class="lp-chd"><i class="lp-dot" style="background:${{p[1]}};margin-top:6px"></i><div style="flex:1;min-width:0"><strong style="display:block;font:600 14px/1.3 inherit">${{E(it.title)}}</strong><span class="lp-rmeta">${{E(sub)}}</span></div><button class="lp-oc" id="m-ed" type="button">${{editingForm?'Done':'Edit'}}</button><button class="lp-ibtn" id="m-x" type="button">×</button></div>`
      +(editingForm?`<div class="lp-cbd"><input id="m-t" value="${{E(it.title)}}"><select id="m-p">${{Object.entries(PILLARS).map(([k,[l]])=>`<option value="${{k}}"${{(it.pillar||it.category)===k?' selected':''}}>${{l}}</option>`).join('')}}</select>`
        +(isCal?`<div class="lp-row"><input id="m-d" type="date" value="${{parseDay(it.start)}}" style="flex:1"><input id="m-s" type="time" value="${{toTm(stM)}}" style="width:104px"><input id="m-e" type="time" value="${{toTm(enM)}}" style="width:104px"></div>`
          :`<div class="lp-row"><input id="m-due" type="date" value="${{parseDay(it.due)}}" style="flex:1"><input id="m-lst" value="${{E(it.list||'')}}" placeholder="List" style="width:130px"></div>`)
        +`<textarea id="m-n" rows="3" placeholder="Notes…">${{E(it.notes||'')}}</textarea></div><div class="lp-cft"><button class="lp-oc" id="m-del" type="button" style="color:var(--alert)">Remove</button><span style="flex:1"></span><button class="btn primary" id="m-sv" type="button" style="height:26px;padding:0 12px">Save</button></div>`
        :`<div class="lp-cbd">${{linksHtml}}${{it.notes?`<div class="lp-mut">${{E(it.notes)}}</div>`:(it.rationale?`<div class="lp-mut">${{E(it.rationale)}}</div>`:'')}}<div class="lp-csteer"><input class="lp-bare" id="m-st" data-draft="planner:item:${{E(it.id)}}" placeholder="Ask Hive to change this ${{isCal?'block':'reminder'}}…"><button class="lp-oc" id="m-go" type="button">Ask</button></div></div><div class="lp-cft"><button type="button" class="lp-tog${{it.included!==false?' on':''}}" id="m-inc">${{it.included!==false?'✓ Syncing':'Skipped'}}</button><span style="flex:1"></span><button class="lp-oc" id="m-del" type="button" style="color:var(--alert)">Remove</button></div>`)
      +`</div></div>`;
    document.getElementById('m-bg').onclick=e=>{{if(e.target.id==='m-bg')cl();}};document.getElementById('m-x').onclick=cl;
    document.getElementById('m-ed').onclick=()=>{{editingForm=!editingForm;renderPop();}};
    document.getElementById('m-del').onclick=()=>{{ITEMS=ITEMS.filter(x=>x.id!==it.id);saveQuiet();cl();render();}};
    P.querySelectorAll('[data-lrchk]').forEach(b=>b.onclick=e=>{{e.stopPropagation();const r=ITEMS.find(x=>x.id===b.dataset.lrchk);if(r){{r.included=r.included===false;saveQuiet();render();}}}});
    P.querySelectorAll('[data-jrem]').forEach(el=>el.onclick=()=>{{editObj={{kind:'item',id:el.dataset.jrem}};editingForm=false;renderPop();}});
    P.querySelectorAll('[data-jblk]').forEach(el=>el.onclick=()=>{{editObj={{kind:'item',id:el.dataset.jblk}};editingForm=false;renderPop();}});
    const inc=document.getElementById('m-inc');if(inc)inc.onclick=()=>{{it.included=it.included===false;saveQuiet();render();}};
    const sv=document.getElementById('m-sv');if(sv)sv.onclick=()=>{{it.title=document.getElementById('m-t').value.trim()||it.title;it.pillar=it.category=document.getElementById('m-p').value;it.notes=document.getElementById('m-n').value.trim();if(isCal){{const d=document.getElementById('m-d').value,svv=document.getElementById('m-s').value,evv=document.getElementById('m-e').value;if(d&&svv&&evv){{it.start=`${{d}}T${{svv}}:00${{tzOff()}}`;it.end=`${{d}}T${{evv}}:00${{tzOff()}}`;}}}}else{{const dv=document.getElementById('m-due').value;it.due=dv?`${{dv}}T09:00:00${{tzOff()}}`:'';it.list=document.getElementById('m-lst').value.trim();}}saveQuiet();cl();render();}};
    const go=document.getElementById('m-go');if(go){{const dk=`planner:item:${{it.id}}`,stEl=document.getElementById('m-st');if(stEl)stEl.value=window.hive?.draft?.(dk)||'';const send=()=>{{const v=stEl?.value.trim();if(v)runSteer(`Regarding "${{it.title}}" (${{sub}}): ${{v}}`,dk);}};go.onclick=send;stEl.onkeydown=e=>{{if(e.key==='Enter')send();}};}}
    return;
  }}
  if(openMenu==='info'){{
    const hrs={{}};for(const it of ITEMS){{if(it.kind!=='calendar'||it.status==='dismissed'||it.included===false)continue;const a=parseMin(it.start),b=parseMin(it.end);if(a!=null&&b>a){{const p=PILLARS[it.pillar]?it.pillar:'projects';hrs[p]=(hrs[p]||0)+(b-a)/60;}}}}
    const r=document.getElementById('b-info')?.getBoundingClientRect(),left=Math.max(12,Math.min((r?r.left:14),window.innerWidth-336));
    P.innerHTML=`<div class="lp-pop" style="left:${{left}}px">${{PLAN.summary?`<div class="lp-mut" style="color:var(--fg)">${{E(PLAN.summary)}}</div>`:''}}${{PLAN.daily_budget_note?`<div class="lp-mut"><strong>Food budget:</strong> ${{E(PLAN.daily_budget_note)}}</div>`:''}}<div style="display:flex;flex-wrap:wrap;gap:8px">${{Object.entries(PILLARS).filter(([k])=>hrs[k]>0).map(([k,[l,c]])=>`<span class="lp-mut" style="display:inline-flex;align-items:center;gap:5px"><i class="lp-dot" style="background:${{c}}"></i>${{l}} ${{hrs[k].toFixed(1).replace(/\.0$/,'')}}h</span>`).join('')}}</div></div>`;
  }}else if(openMenu==='more'){{
    const app=ITEMS.filter(i=>i.status==='applied'&&i.external_id),pend=ITEMS.filter(i=>i.status==='pending');
    P.innerHTML=`<div class="lp-menu"><button type="button" id="mo-tmr">Re-plan Tomorrow</button><button type="button" id="mo-hrz">Refresh Next Few Days</button><button type="button" id="mo-prf">Sync Apple Proofs</button>${{app.length?`<button type="button" id="mo-un">Undo Sync (${{app.length}})</button>`:''}}${{pend.length?`<button type="button" id="mo-dis" style="color:var(--alert)">Dismiss Plan</button>`:''}}</div>`;
    document.getElementById('mo-tmr').onclick=()=>{{openMenu=null;act({{kind:'planner_run',horizon:'tomorrow'}});}};
    document.getElementById('mo-hrz').onclick=()=>{{openMenu=null;act({{kind:'planner_run',horizon:'horizon'}});}};
    document.getElementById('mo-prf').onclick=()=>{{openMenu=null;act({{kind:'planner_sync_proofs'}});}};
    const u=document.getElementById('mo-un');if(u)u.onclick=()=>{{openMenu=null;act({{kind:'planner_undo'}});}};
    const d=document.getElementById('mo-dis');if(d)d.onclick=()=>{{openMenu=null;act({{kind:'planner_dismiss'}});}};
  }}else{{P.innerHTML='';}}
}}
document.addEventListener('click',e=>{{if(openMenu&&!e.target.closest('.lp-pop,.lp-menu,#b-info,#b-more')){{openMenu=null;renderPop();renderBar();}}}});
function render(){{renderBar();renderStage();renderSide();renderSteer();renderPop();}}
render();
</script>"#
    )
}
