// ADHD-first 3-depth Focus layout (Home -> Session Summary -> Deep Detail) + instant Classic revert.
import { isPanelTaskUnread, isNeedsError } from './chat.js';

const LAYOUT_KEY = 'hive_ui_layout';
const FOCUS_CSS = `.fx-home{max-width:720px;margin:8px auto 24px;display:flex;flex-direction:column;gap:24px}
.fx-head,.fx-upnext-bar,.fx-verdict-top,.fx-back-bar,.fx-token-top{display:flex;align-items:center;justify-content:space-between;gap:10px}
.fx-head{margin-bottom:10px} .fx-verdict-top{flex-wrap:wrap} .fx-back-bar{margin:0 0 10px;padding:8px 0;border-bottom:1px solid var(--line)}
.fx-eye{font-size:11.5px;font-weight:600;letter-spacing:.07em;text-transform:uppercase;color:var(--faint);display:inline-flex;align-items:center;gap:8px}
.fx-chip{min-width:20px;height:20px;padding:0 7px;border-radius:999px;background:var(--honey-surface);color:var(--honey);font:600 11.5px/20px var(--sans);display:inline-flex;align-items:center;justify-content:center;font-variant-numeric:tabular-nums}
.fx-meta{font-size:12.5px;color:var(--faint);font-variant-numeric:tabular-nums}
.fx-now,.fx-verdict{background:linear-gradient(180deg,#151924,#12151d);border:1px solid rgba(91,155,248,.34);border-radius:16px;padding:20px 22px 18px;box-shadow:0 14px 36px rgba(0,0,0,.32)}
.fx-now-title{margin:8px 0 14px;font-size:24px;font-weight:600;letter-spacing:-.02em;line-height:1.25;color:var(--fg);overflow-wrap:anywhere}
.fx-bar-track{height:8px;border-radius:999px;background:#1d2230;overflow:hidden}
.fx-bar-fill{height:100%;border-radius:999px;background:linear-gradient(90deg,rgba(91,155,248,.58),var(--honey));transition:width .3s ease}
.fx-bar-meta{display:flex;justify-content:space-between;margin-top:6px;font-size:12px;color:var(--faint);font-variant-numeric:tabular-nums}
.fx-acts{display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin-top:16px} .fx-acts .btn{min-height:36px;border-color:var(--line-strong)} .fx-acts .btn.primary{border-color:transparent}
.fx-upnext{margin-top:16px;padding-top:12px;border-top:1px solid var(--line)} .fx-upnext-btn{display:inline-flex;align-items:center;gap:8px;min-height:32px;font-size:13px;color:var(--muted)} .fx-upnext-btn:hover{color:var(--fg)}
.fx-list{display:flex;flex-direction:column;gap:7px;margin-top:8px}
.fx-row{display:flex;align-items:center;justify-content:space-between;gap:12px;width:100%;min-height:40px;padding:9px 13px;border-radius:11px;background:var(--surface);border:1px solid var(--line);text-align:left;transition:border-color .14s,background .14s}
.fx-row.quiet{background:rgba(255,255,255,.025);border-color:transparent;min-height:38px} .fx-row:hover,.fx-token:hover{border-color:rgba(91,155,248,.4);background:var(--surface-2)}
.fx-row-l{display:flex;align-items:center;gap:10px;min-width:0;flex:1} .fx-proj{font-size:13.5px;font-weight:600;color:var(--fg);white-space:nowrap;flex:none}
.fx-txt{font-size:13.5px;color:var(--muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0} .fx-txt.strong{color:var(--fg);font-weight:500}
.fx-cue{font-size:12px;font-weight:550;color:var(--honey);white-space:nowrap;flex:none;display:inline-flex;align-items:center;gap:6px}
.fx-clear{display:flex;align-items:center;gap:10px;padding:13px 16px;border-radius:12px;background:var(--surface);border:1px solid rgba(143,199,154,.24);font-size:13.5px;color:var(--muted)}
.fx-add-form{display:flex;align-items:center;gap:8px;margin-top:10px} .fx-add-form input{flex:1;min-width:0;min-height:38px;padding:0 12px;border-radius:10px;border:1px solid var(--line-strong);background:var(--bg);color:var(--fg);font-size:14px} .fx-add-form input:focus{border-color:var(--honey);box-shadow:var(--ring)}
.fx-dock{display:grid;grid-template-columns:repeat(auto-fill,minmax(164px,1fr));gap:10px}
.fx-token{display:flex;flex-direction:column;gap:6px;min-height:60px;padding:12px 14px;border-radius:12px;background:var(--surface);border:1px solid var(--line);text-align:left;transition:border-color .14s,background .14s}
.fx-token-name{display:inline-flex;align-items:center;gap:8px;min-width:0;font-size:13.5px;font-weight:600;color:var(--fg)} .fx-token-name>span:last-child,.fx-token-sub{overflow:hidden;text-overflow:ellipsis;white-space:nowrap} .fx-token-sub{font-size:12px;color:var(--faint);font-variant-numeric:tabular-nums}
.fx-dot{width:8px;height:8px;border-radius:50%;flex:none;position:relative;display:inline-block} .fx-dot-blue{background:var(--honey)} .fx-dot-good{background:var(--good)} .fx-dot-muted{background:#4b5263}
.fx-pulse::after{content:"";position:absolute;inset:-4px;border-radius:50%;border:1.5px solid var(--honey);animation:fxPulse 2.2s ease-out infinite} @keyframes fxPulse{0%{transform:scale(.75);opacity:.7}75%,100%{transform:scale(1.7);opacity:0}} @media(prefers-reduced-motion:reduce){.fx-pulse::after{animation:none}}
.fx-sess{display:flex;flex-direction:column;gap:18px;padding:12px 0 24px;max-width:820px;margin:0 auto} .fx-verdict{display:flex;flex-direction:column;gap:12px} .fx-verdict-h{margin:0;font-size:19px;font-weight:600;line-height:1.38;color:var(--fg);overflow-wrap:anywhere}
.fx-timing{display:inline-flex;align-items:center;gap:8px;padding:3px 10px;border-radius:999px;background:var(--surface-2);border:1px solid var(--line);font-size:12px;color:var(--muted);font-variant-numeric:tabular-nums;white-space:nowrap}
.fx-timing b{color:var(--fg);font-weight:550} .fx-timing .fx-twait{color:var(--honey)} .fx-tsep{width:1px;height:11px;background:var(--line-strong);flex:none;overflow:hidden}
.fx-strip{background:var(--surface);border:1px solid var(--line);border-radius:14px;padding:12px 14px;display:flex;flex-direction:column;gap:4px}
.fx-personal{margin-top:8px;padding-top:8px;border-top:1px solid var(--line)} .fx-personal>summary{display:flex;align-items:center;justify-content:space-between;padding:6px 4px;font-size:12px;font-weight:550;color:var(--muted);list-style:none;cursor:pointer}
.fx-personal>summary::-webkit-details-marker{display:none} .fx-personal .fx-ch{display:inline-block;transition:transform .15s} .fx-personal[open] .fx-ch{transform:rotate(90deg)}
.fx-personal-list{display:flex;flex-direction:column;gap:5px;padding-top:4px} .fx-you{font-size:11px;color:var(--faint);padding:1px 7px;border-radius:999px;background:var(--surface-2);flex:none}
#layout-toggle{border:1px solid var(--line);font-size:12.5px} #main-col:has(#sub-rail-reopen:not([hidden])) .fx-back-bar,#main-col:has(#sub-rail-reopen:not([hidden])) .fx-sess{padding-top:46px} #main-col:has(.fx-home) #ask:not(.open) #choices{display:none}
@media(max-width:620px){.top{padding-left:8px;padding-right:8px;gap:4px}.top .tab{padding:0 5px;font-size:11.5px}.hive-pill{padding:0 6px 0 5px;gap:3px}#layout-toggle{padding:0 6px;font-size:11.5px}#choices>input,.banner .btn.primary{min-height:36px}.fx-now,.fx-verdict{padding:16px}.fx-now-title{font-size:20px}.fx-verdict-h{font-size:16.5px}.fx-dock{grid-template-columns:repeat(2,minmax(0,1fr))}.fx-row{flex-wrap:wrap;gap:6px}}`;

export function ensureFocusStyles() {
  if (typeof document === 'undefined' || document.getElementById('hive-focus-css')) return;
  const st = document.createElement('style'); st.id = 'hive-focus-css'; st.textContent = FOCUS_CSS; document.head.append(st);
}
export const getUiLayout = () => { try { return localStorage.getItem(LAYOUT_KEY) === 'classic' ? 'classic' : 'focus'; } catch { return 'focus'; } };
export const setUiLayout = m => { const v = m === 'classic' ? 'classic' : 'focus'; try { localStorage.setItem(LAYOUT_KEY, v); } catch {} return v; };

const fmtMins = m => { const n = Math.max(0, Number(m) || 0); if (n > 0 && n < 1) return `${Math.max(1, Math.round(n * 60))}s`; const r = Math.round(n); return r < 60 ? `${r}m` : (r % 60 ? `${Math.floor(r / 60)}h ${r % 60}m` : `${Math.floor(r / 60)}h`); };
const fmtDurMs = ms => { const s = Math.max(0, Math.round(ms / 1000)), m = Math.floor(s / 60), r = s % 60; return m < 1 ? `${s}s` : m < 60 ? (r ? `${m}m ${r}s` : `${m}m`) : (m % 60 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${Math.floor(m / 60)}h`); };
const fmtClock = ms => { if (!(ms > 0)) return ''; try { return new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false }); } catch { return ''; } };
const cleanLine = s => String(s || '').replace(/^\s*\[(?:blocked|working|done)\]\s*/i, '').replace(/[*#`]+/g, '').replace(/\s+/g, ' ').trim();

export function formatHonestTiming(task, det, now = Date.now()) {
  const src = (det && (det.active_mins != null || det.active_ms != null)) ? det : (task || {});
  const est = Number(det?.estimated_mins || task?.estimated_mins || 0), st = String(task?.status || src.status || '');
  const rawActMs = src.active_ms > 0 ? Number(src.active_ms) : (src.active_mins != null ? Number(src.active_mins) * 60000 : null);
  const wait = src.human_wait_mins != null ? Number(src.human_wait_mins) : (src.human_wait_ms > 0 ? src.human_wait_ms / 60000 : 0);
  const paused = Boolean(src.timing_paused || st === 'needs' || st === 'waiting_on');
  const sAt = Number(det?.started_at || task?.started_at || 0), cAt = Number(det?.completed_at || task?.completed_at || 0);
  const actMs = rawActMs != null && rawActMs > 0 ? rawActMs : (st === 'done' && sAt > 0 && cAt >= sAt ? cAt - sAt : (st === 'working' && sAt > 0 && !paused ? Math.max(0, now - sAt) : 0));
  let activeText = '';
  if (!paused && wait < 1 && (est > 0 || actMs > 0)) {
    const parts = [];
    if (est > 0) parts.push(`Est ${fmtMins(est)}`);
    if (actMs > 0) parts.push(`${st === 'done' ? 'Took' : 'Elapsed'} ${fmtDurMs(actMs)}`);
    return { activeText: parts.join(' / '), waitText: '', paused: false };
  }
  if (actMs > 0) activeText = `${fmtMins(actMs / 60000)} active`;
  else if (est > 0) activeText = `Est ${fmtMins(est)}`;
  const waitText = paused && st === 'needs' ? (wait >= 1 ? `waiting on you (${fmtMins(wait)})` : 'waiting on you')
    : paused && st === 'waiting_on' ? 'waiting'
    : (st === 'working' ? 'running now' : (wait >= 1 && st === 'done' ? `${fmtMins(wait)} wait excluded` : ''));
  return { activeText, waitText, paused };
}

export function formatTimingPillHtml(task, det, now, esc) {
  const { activeText, waitText, paused } = formatHonestTiming(task, det, now);
  if (!activeText && !waitText) return '';
  return `<span class="fx-timing">${activeText ? `<b>${esc(activeText)}</b>` : ''}${activeText && waitText ? '<span class="fx-tsep" aria-hidden="true"> </span>' : ''}${waitText ? `<span class="${paused ? 'fx-twait' : ''}">${esc(waitText)}</span>` : ''}</span>`;
}

export function personalRailHtml(personalTasks, openPanelTaskId, esc) {
  if (!Array.isArray(personalTasks) || !personalTasks.length) return '';
  const open = Boolean(globalThis.window?.__hivePersonalOpen);
  const rows = personalTasks.map(x => {
    const on = Number(x.id) === openPanelTaskId, done = x.status === 'done';
    const mark = done ? '<span style="color:var(--good)">✓</span>' : (x.status === 'working' ? '<i class="fx-dot fx-dot-blue fx-pulse"></i>' : '<span style="color:var(--faint)">○</span>');
    return `<button type="button" class="rail-task${done ? ' done' : ''}${on ? ' on' : ''}" onclick="openPanelTask(${x.id})">${mark}<span class="rt-body"><div style="display:flex;align-items:center;gap:6px"><strong style="flex:1">${esc(x.title)}</strong><span class="fx-you">You</span></div></span></button>`;
  }).join('');
  return `<details class="fx-personal"${open ? ' open' : ''} ontoggle="window.__hivePersonalOpen=this.open"><summary><span>Personal follow-ups (${personalTasks.length})</span><span class="fx-ch">›</span></summary><div class="fx-personal-list">${rows}</div></details>`;
}

export function createFocusController({ api, getState, getView, getPane, setPane, byId, openPanelTask, closePanelTask, go, tick, note, rerender, esc }) {
  ensureFocusStyles();
  let layout = getUiLayout(), detailMode = '', upNextOpen = false, addOpen = false, openAprId = '', showAllAgents = false, pinnedFocusId = 0;
  const isFocus = () => layout === 'focus';
  const syncToggle = btn => { if (!btn) return; btn.textContent = isFocus() ? 'Classic' : 'Focus'; btn.title = isFocus() ? 'Switch to Classic layout' : 'Switch to Focus layout'; btn.setAttribute('aria-pressed', String(!isFocus())); };
  const toggleLayout = () => { layout = setUiLayout(isFocus() ? 'classic' : 'focus'); if (isFocus() && getView() === 'chat') detailMode = ''; rerender(true); };
  const openOwnerTasks = () => (getState().tasks || []).filter(t => t && t.assignee === 'owner' && !['done', 'dropped'].includes(t.status))
    .sort((a, b) => (Number(b.id === pinnedFocusId) - Number(a.id === pinnedFocusId)) || (Number(b.status === 'working') - Number(a.status === 'working')) || (Number(a.status === 'waiting_on') - Number(b.status === 'waiting_on')) || ((a.due_at > 0 ? a.due_at : 9e15) - (b.due_at > 0 ? b.due_at : 9e15)) || (a.id - b.id));
  const activeLifeBlock = now => (getState().life_planner?.plan?.items || []).find(it => { const s = Date.parse(it?.start), e = Date.parse(it?.end); return it?.kind === 'calendar' && Number.isFinite(s) && Number.isFinite(e) && s <= now && e > now; }) || null;

  function homeHtml({ state, sessions, auditPlan, isBgSvc, sessionTitle, recent, approvals, auditPlanHtml, ago }) {
    const now = state.now || Date.now(), owners = openOwnerTasks(), cur = owners[0] || null, rest = owners.slice(1), blk = !cur ? activeLifeBlock(now) : null;
    let nowCard = `<div class="fx-head" style="margin-bottom:4px"><span class="fx-eye">Right now</span><span class="fx-meta">Clear slate</span></div><h1 class="fx-now-title" style="font-size:20px;color:var(--muted)">No active personal task</h1>`;
    if (cur) {
      const est = Number(cur.estimated_mins || 0), sAt = Number(cur.started_at || 0), working = cur.status === 'working';
      const rem = est > 0 ? Math.max(0, est - (working && sAt > 0 ? Math.max(0, Math.floor((now - sAt) / 60000)) : 0)) : 0;
      const pct = est > 0 ? Math.max(4, Math.min(100, Math.round(((working && sAt > 0 ? rem : est) / est) * 100))) : 0;
      const badge = est > 0 ? (working && sAt > 0 ? `${rem > 0 ? `${fmtMins(rem)} left` : 'Time up'} of ${fmtMins(est)}` : `${fmtMins(est)} block`) : (working ? 'In progress' : 'Ready');
      const bar = est > 0 ? `<div class="fx-bar-track" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100"><div class="fx-bar-fill" style="width:${pct}%"></div></div>${working && sAt > 0 ? `<div class="fx-bar-meta"><span>${esc(fmtClock(sAt))}</span><span>${esc(fmtClock(sAt + est * 60000))}</span></div>` : ''}` : '';
      const acts = working ? `<button type="button" class="btn primary" onclick="fxDoneTask(${cur.id})">Done</button><button type="button" class="btn" onclick="fxPush30(${cur.id})">+30m</button>` : `<button type="button" class="btn primary" onclick="fxStartTask(${cur.id})">Start</button><button type="button" class="btn" onclick="fxDoneTask(${cur.id})">Done</button><button type="button" class="btn" onclick="fxPush30(${cur.id})">+30m</button>`;
      nowCard = `<div class="fx-head" style="margin-bottom:4px"><span class="fx-eye">Right now</span><span class="fx-cue"><i class="fx-dot fx-dot-blue${working ? ' fx-pulse' : ''}"></i>${esc(badge)}</span></div><h1 class="fx-now-title">${esc(cur.title)}</h1>${bar}<div class="fx-acts">${acts}</div>`;
    } else if (blk) {
      const sMs = Date.parse(blk.start), eMs = Date.parse(blk.end), tot = Math.max(1, Math.round((eMs - sMs) / 60000)), rem = Math.max(1, Math.round((eMs - now) / 60000)), pct = Math.max(4, Math.min(100, Math.round((rem / tot) * 100)));
      nowCard = `<div class="fx-head" style="margin-bottom:4px"><span class="fx-eye">Right now</span><span class="fx-cue"><i class="fx-dot fx-dot-blue fx-pulse"></i>${fmtMins(rem)} left of ${fmtMins(tot)}</span></div><h1 class="fx-now-title">${esc(blk.title)}</h1><div class="fx-bar-track" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100"><div class="fx-bar-fill" style="width:${pct}%"></div></div><div class="fx-bar-meta"><span>${esc(fmtClock(sMs))}</span><span>${esc(fmtClock(eMs))}</span></div><div class="fx-acts"><button type="button" class="btn" onclick="openLifePlanner()">Open Life Coach</button></div>`;
    }
    const addForm = addOpen || (!cur && !blk) ? `<form class="fx-add-form" onsubmit="fxAddOwnerTask(event)"><input id="fx-add-input" type="text" placeholder="Add a focus task…" aria-label="Add a focus task" autocomplete="off"><button type="submit" class="btn primary" style="min-height:38px;padding:0 15px">Add</button></form>` : '';
    const upList = upNextOpen && rest.length ? `<div class="fx-list">${rest.slice(0, 6).map(x => `<button type="button" class="fx-row quiet" onclick="fxStartTask(${x.id})" title="${esc(x.title)}"><span class="fx-txt strong">${esc(x.title)}</span><span class="fx-meta">${x.estimated_mins > 0 ? fmtMins(x.estimated_mins) : 'Do now'}</span></button>`).join('')}</div>` : '';
    const chunk1 = `<section class="fx-now" aria-label="Right now">${nowCard}<div class="fx-upnext"><div class="fx-upnext-bar"><button type="button" class="fx-upnext-btn" onclick="fxToggleUpNext()" aria-expanded="${upNextOpen}"><span>Up next (${rest.length})</span><span>${upNextOpen ? '⌄' : (rest[0] ? `${esc(rest[0].title.slice(0, 32))} ›` : '›')}</span></button>${cur || blk ? `<button type="button" class="fx-upnext-btn" onclick="fxToggleAdd()">${addOpen ? 'Cancel' : '+ Add'}</button>` : ''}</div>${upList}${addForm}</div></section>`;

    const aps = state.approvals || [], covT = new Set(aps.map(a => Number(a.task_id)).filter(Boolean)), covA = new Set(aps.map(a => Number(a.agent_id)).filter(Boolean));
    const needItems = [
      ...aps.map(a => ({ kind: 'apr', id: a.id, taskId: Number(a.task_id || 0), proj: a.target_app || a.task_title || 'Approval', txt: cleanLine(a.summary || a.task_title || 'Approval needed'), cue: a.tool === 'human_rescue' ? 'Ready' : 'Approval', raw: a })),
      ...sessions.map(ts => ts[0]).filter(t => t && t.status === 'needs' && t.status !== 'dropped' && !covT.has(Number(t.id)) && !(t.agent_id > 0 && covA.has(Number(t.agent_id))))
        .map(t => ({ kind: 'task', id: String(t.id), taskId: t.id, proj: t.project || sessionTitle(t) || 'Agent', txt: cleanLine(t.clarify?.question || t.need || t.why || t.title), cue: isNeedsError(t) ? 'Attention' : (t.clarify?.options?.length ? 'Choose' : 'Reply') })),
    ];
    const needsBody = needItems.length ? `<div class="fx-list" style="margin-top:0">${needItems.slice(0, 3).map(it => {
      const click = it.kind === 'apr' && !it.taskId ? `fxToggleApproval(${JSON.stringify(it.id).replace(/"/g, '&quot;')})` : `openChat(${it.taskId})`;
      const showTxt = it.txt && it.txt.toLowerCase() !== it.proj.toLowerCase() ? `<span class="fx-txt">${esc(it.txt)}</span>` : '';
      const inlineApr = it.kind === 'apr' && !it.taskId && openAprId === it.id ? `<div style="margin-top:4px">${approvals([it.raw], true)}</div>` : '';
      return `<button type="button" class="fx-row" onclick="${click}" title="${esc(it.txt || it.proj)}"><span class="fx-row-l"><i class="fx-dot fx-dot-blue"></i><span class="fx-proj">${esc(it.proj)}</span>${showTxt}</span><span class="fx-cue">${esc(it.cue)} ›</span></button>${inlineApr}`;
    }).join('')}</div>` : `<div class="fx-clear"><i class="fx-dot fx-dot-good"></i><span>All clear — nothing waiting on you.</span></div>`;
    const chunk2 = `<section aria-label="Needs you"><div class="fx-head"><span class="fx-eye">Needs you<span class="fx-chip">${needItems.length}</span></span>${needItems.length > 3 ? `<span class="fx-meta">+${needItems.length - 3} more</span>` : ''}</div>${needsBody}</section>`;

    const unreadCnt = ts => { const ck = ts.some(x => x.mode === 'checklist'); return (ck ? ts.filter(x => x.mode === 'checklist' || x.mode === 'external') : ts).filter(x => x.assignee !== 'owner' && isPanelTaskUnread(x)).length; };
    const agentList = sessions.map(ts => ({ t: ts[0], unread: unreadCnt(ts), latest: ts.reduce((m, x) => Math.max(m, recent(x) || 0), 0) }))
      .filter(({ t }) => t && t.status !== 'dropped' && !(isBgSvc(t) && t.status !== 'needs') && !(t.assignee === 'owner' && !(t.agent_id > 0)))
      .sort((a, b) => b.latest - a.latest || b.t.id - a.t.id);
    const runN = agentList.filter(a => a.t.status === 'working').length, vis = showAllAgents ? agentList : agentList.slice(0, 12);
    const dock = vis.length ? `<div class="fx-dock">${vis.map(({ t, unread, latest }) => {
      const name = sessionTitle(t) || t.project || t.title || `Session #${t.id}`;
      const dot = t.status === 'working' ? 'fx-dot fx-dot-blue fx-pulse' : t.status === 'needs' ? 'fx-dot fx-dot-blue' : t.status === 'done' ? 'fx-dot fx-dot-good' : 'fx-dot fx-dot-muted';
      const stTxt = t.status === 'working' ? 'Working' : t.status === 'needs' ? 'Needs you' : t.status === 'done' ? `Done ${ago(now, latest)}` : ago(now, latest);
      return `<button type="button" class="fx-token" onclick="openChat(${t.id})" title="${esc(name)}"><span class="fx-token-top"><span class="fx-token-name"><i class="${dot}"></i><span>${esc(name)}</span></span>${unread > 0 ? `<span class="fx-chip">${unread}</span>` : ''}</span><span class="fx-token-sub">${esc(stTxt)}</span></button>`;
    }).join('')}</div>${agentList.length > 12 ? `<div style="margin-top:8px"><button type="button" class="fx-upnext-btn" onclick="fxToggleAllAgents()">${showAllAgents ? 'Show fewer' : `Show all ${agentList.length} agents`}</button></div>` : ''}` : `<div class="fx-meta">No active agents yet.</div>`;
    return `<div class="fx-home">${auditPlan ? auditPlanHtml(auditPlan, esc) : ''}${chunk1}${chunk2}<section aria-label="Agents"><div class="fx-head"><span class="fx-eye">Agents</span><span class="fx-meta">${runN ? `${runN} running` : `${agentList.length} total`}</span></div>${dock}</section></div>`;
  }

  function sessionSummaryHtml({ t, pTasks, replies, hasCanvas, now, ago }) {
    const agentTasks = (pTasks || []).filter(x => x.assignee !== 'owner');
    const primary = agentTasks.find(x => x.status === 'needs') || agentTasks.find(x => x.status === 'working') || agentTasks[0] || t;
    const rawVerdict = (primary.status === 'needs' && (primary.clarify?.question || primary.need || primary.why)) || (primary.status === 'done' && primary.outcome) || replies?.[0]?.text || primary.progress || primary.outcome || t.title;
    const verdict = cleanLine(rawVerdict).split(/(?<=[.!?])\s+/)[0].slice(0, 160) || t.title;
    const detailTarget = agentTasks[0]?.id || pTasks[0]?.id || 0;
    const rows = (agentTasks.length ? agentTasks : [t]).slice(0, 6).map(x => {
      const done = x.status === 'done', work = x.status === 'working', need = x.status === 'needs', tm = formatHonestTiming(x, null, now);
      const ico = done ? '<span style="color:var(--good);font-weight:700">✓</span>' : work ? '<i class="fx-dot fx-dot-blue fx-pulse"></i>' : need ? '<i class="fx-dot fx-dot-blue"></i>' : '<span style="color:var(--faint)">○</span>';
      const st = need ? 'Waiting on you' : (tm.activeText || (done ? `Done ${ago(now, x.updated || now)}` : x.status));
      return `<button type="button" class="fx-row quiet" onclick="${pTasks.length ? `openPanelTask(${x.id})` : 'fxOpenDetail(0)'}" title="${esc(x.title)}"><span class="fx-row-l">${ico}<span class="fx-txt strong">${esc(x.title)}</span></span><span class="fx-meta" style="color:${need || work ? 'var(--honey)' : done ? 'var(--good)' : 'var(--faint)'}">${esc(st)} ›</span></button>`;
    }).join('');
    return `<div class="fx-sess"><section class="fx-verdict"><div class="fx-verdict-top"><span class="fx-eye">${esc(t.project || 'Session')}</span>${formatTimingPillHtml(primary, null, now, esc)}</div><h2 class="fx-verdict-h">${esc(verdict)}</h2><div class="fx-acts" style="margin-top:4px"><button type="button" class="btn primary" onclick="fxOpenDetail(${detailTarget})">Full details ›</button>${hasCanvas ? '<button type="button" class="btn" onclick="fxOpenWorkspace()">Open Workspace</button>' : ''}</div></section><section class="fx-strip"><div class="fx-head" style="margin-bottom:4px;padding:0 4px"><span class="fx-eye">Status</span><span class="fx-meta">${agentTasks.length || 1} ${(agentTasks.length || 1) === 1 ? 'track' : 'tracks'}</span></div>${rows}</section></div>`;
  }

  const handlers = {
    toggleUiLayout: toggleLayout, fxToggleUpNext: () => { upNextOpen = !upNextOpen; rerender(); }, fxToggleApproval: id => { openAprId = openAprId === id ? '' : id; rerender(); }, fxToggleAllAgents: () => { showAllAgents = !showAllAgents; rerender(); },
    fxToggleAdd: () => { addOpen = !addOpen; rerender(); if (addOpen) setTimeout(() => document.getElementById('fx-add-input')?.focus(), 0); },
    fxStartTask: async id => { const t = byId().get(Number(id)); pinnedFocusId = Number(id); upNextOpen = false; if (t) { t.status = 'working'; if (!t.started_at) t.started_at = Date.now(); } rerender(); try { await api(`/api/tasks/${id}/start`, { estimated_mins: Number(t?.estimated_mins) || 30 }); await tick(); } catch (e) { note(e.message); } },
    fxDoneTask: async id => { const t = byId().get(Number(id)); if (t) t.status = 'done'; if (pinnedFocusId === Number(id)) pinnedFocusId = 0; rerender(); try { await api(`/api/tasks/${id}/complete`, {}); note('Completed'); await tick(); } catch (e) { note(e.message); await tick(); } },
    fxPush30: async id => { const t = byId().get(Number(id)), next = (Number(t?.estimated_mins) || 30) + 30; if (t) { t.estimated_mins = next; t.status = 'working'; if (!t.started_at) t.started_at = Date.now(); } rerender(); try { await api(`/api/tasks/${id}/start`, { estimated_mins: next }); note('Added 30m'); await tick(); } catch (e) { note(e.message); } },
    fxAddOwnerTask: async ev => { ev?.preventDefault?.(); const inp = document.getElementById('fx-add-input'), title = String(inp?.value || '').trim(); if (!title) return inp?.focus(); inp.value = ''; addOpen = false; try { await api('/api/tasks', { title, assignee: 'owner', estimated_mins: 30 }); note('Added to Right now'); await tick(); } catch (e) { note(e.message); } },
    fxOpenDetail: id => { detailMode = id ? 'task' : 'replies'; if (id) openPanelTask(id); else rerender(true); },
    fxOpenWorkspace: () => { detailMode = 'workspace'; closePanelTask(); rerender(true); },
    fxCloseDetail: () => { detailMode = ''; closePanelTask(); },
  };
  return {
    isFocus, syncToggle, toggleLayout, homeHtml, sessionSummaryHtml, handlers,
    resetSession: () => { detailMode = ''; }, inDetail: () => Boolean(detailMode), inWorkspace: () => detailMode === 'workspace', openDetail: (m = 'task') => { detailMode = m; },
    detailBackBarHtml: t => `<div class="fx-back-bar"><button type="button" class="btn" onclick="fxCloseDetail()">← Back to summary</button><span class="fx-meta">${esc(t?.project || '')}</span></div>`,
    handleEscape: e => {
      if (!isFocus() || getView() !== 'chat') return false;
      const tag = (e.target?.tagName || '').toLowerCase();
      if (['input', 'textarea', 'select'].includes(tag) || e.target?.isContentEditable || document.querySelector('dialog[open],#hive-confirm-scrim')) return false;
      e.preventDefault();
      if (getPane() === 'chat') { detailMode = ''; setPane('dashboard'); } else if (detailMode) handlers.fxCloseDetail(); else go('agents');
      return true;
    },
  };
}
