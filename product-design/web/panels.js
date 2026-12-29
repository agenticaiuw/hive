// Shared HTML builders for Hive Web Settings/Devices, Add-ons/Marketplace, Approvals, and message timestamps.
import { parseOutboundPreview, approvalPrimaryAction, isPanelTaskUnread, isNeedsError, renderRichOutcomeHtml, renderDiffOutcomeHtml, inlineDecisionCardHtml } from './chat.js';
import { hasStructuredReviewFields, structuredReviewHtml, activeBackingSubagent, isSubWorking, fileTypeIconSvg } from './calm-rail-v5.js';
import { parseTaskDependsOnIds } from './calm-rail-v5-model.js';
import { renderAnsiAndFileLinksHtml } from './trace-craft.js';

const fmtMins = m => { const n = Math.max(0, Number(m) || 0); if (n > 0 && n < 1) return `${Math.max(1, Math.round(n * 60))}s`; const r = Math.round(n); return r < 60 ? `${r}m` : (r % 60 ? `${Math.floor(r / 60)}h ${r % 60}m` : `${Math.floor(r / 60)}h`); };
const fmtDurMs = ms => { const s = Math.max(0, Math.round(ms / 1000)), m = Math.floor(s / 60), r = s % 60; return m < 1 ? `${s}s` : m < 60 ? (r ? `${m}m ${r}s` : `${m}m`) : (m % 60 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${Math.floor(m / 60)}h`); };
export function formatHonestTiming(task, det, now = Date.now(), { delegatedWorking = false } = {}) {
  const src = (det && (det.active_mins != null || det.active_ms != null)) ? det : (task || {});
  const est = Number(det?.estimated_mins || task?.estimated_mins || 0), st = delegatedWorking ? 'working' : String(task?.status || src.status || '');
  const rawActMs = src.active_ms > 0 ? Number(src.active_ms) : (src.active_mins != null ? Number(src.active_mins) * 60000 : null);
  const wait = src.human_wait_mins != null ? Number(src.human_wait_mins) : (src.human_wait_ms > 0 ? src.human_wait_ms / 60000 : 0);
  const paused = !delegatedWorking && Boolean(src.timing_paused || st === 'needs' || st === 'waiting_on');
  const sAt = Number(det?.started_at || task?.started_at || 0), cAt = Number(det?.completed_at || task?.completed_at || 0);
  const actMs = rawActMs != null && rawActMs > 0 ? rawActMs : (st === 'done' && sAt > 0 && cAt >= sAt ? cAt - sAt : (st === 'working' && sAt > 0 && !paused ? Math.max(0, now - sAt) : 0));
  const meaningfulActMs = actMs >= 5000 ? actMs : 0;
  let activeText = '';
  if (st === 'done') {
    if (meaningfulActMs > 0 && !paused && wait < 1) return { activeText: `Took ${fmtDurMs(meaningfulActMs)}`, waitText: '', paused: false };
    return { activeText: meaningfulActMs > 0 ? `${fmtMins(meaningfulActMs / 60000)} active` : '', waitText: wait >= 1 ? `${fmtMins(wait)} wait excluded` : '', paused };
  }
  if (!paused && wait < 1 && (est > 0 || meaningfulActMs > 0)) {
    const parts = [];
    if (est > 0) parts.push(`Est ${fmtMins(est)}`);
    if (meaningfulActMs > 0) parts.push(`Elapsed ${fmtDurMs(meaningfulActMs)}`);
    return { activeText: parts.join(' / '), waitText: '', paused: false };
  }
  if (meaningfulActMs > 0) activeText = `${fmtMins(meaningfulActMs / 60000)} active`;
  else if (est > 0) activeText = `Est ${fmtMins(est)}`;
  const waitText = paused && st === 'needs' ? (wait >= 1 ? `waiting on you (${fmtMins(wait)})` : 'waiting on you')
    : paused && st === 'waiting_on' ? 'waiting'
    : (st === 'working' ? 'running now' : '');
  return { activeText, waitText, paused };
}

export function stepRowHtml(s, single, esc, mdOpts = {}) {
  const ico = { edit: '✎', read: '▤', cmd: '›_', agent: '↪', subagent: '◎', task: '✓', browser: '◈', tool: '⚙' }[s.kind || 'tool'] || '⚙';
  const stat = (s.added > 0 ? `<span class="step-add">+${s.added}</span>` : '') + (s.removed > 0 ? `<span class="step-del">-${s.removed}</span>` : '');
  const bdg = s.badge ? `<span class="step-badge${s.badge === 'failed' || s.badge === 'error' ? ' err' : ''}">${esc(s.badge)}</span>` : '';
  const head = single ? '' : `<div class="step-head${s.kind === 'cmd' ? ' cmd' : ''}"><span class="step-ico">${ico}</span><span>${esc(s.label)}</span>${stat}${bdg}</div>`;
  const hasRich = Boolean(s.input || s.output);
  const inLbl = s.kind === 'agent' ? 'Sent input' : (s.kind === 'subagent' ? 'Brief' : (s.kind === 'task' ? 'Tasks' : 'Input'));
  const prose = ['agent', 'subagent', 'task'].includes(s.kind);
  const body = hasRich
    ? `<div class="step-box">${s.input ? `<div><div class="step-sec-lbl">${inLbl}</div>${prose ? `<div class="step-prose">${esc(s.input)}</div>` : `<pre>${esc(s.input)}</pre>`}</div>` : ''}${s.output ? `<div><div class="step-sec-lbl">Output</div><pre>${renderAnsiAndFileLinksHtml(s.output, esc, mdOpts)}</pre></div>` : ''}</div>`
    : (s.detail ? `<pre class="step-detail">${renderAnsiAndFileLinksHtml(s.detail, esc, mdOpts)}</pre>` : '');
  return `<div class="step-row">${head}${body}</div>`;
}

export function formatMsgTime(ms) {
  const n = Number(ms || 0);
  if (!(n > 0)) return '';
  const d = new Date(n), now = new Date();
  const sameDay = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  return sameDay
    ? d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
    : d.toLocaleDateString([], { month: 'short', day: 'numeric' }) + ', ' + d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}

function decodeComposeUrl(raw) {
  const s = String(raw || '').trim().replace(/^Page:\s*/i, '').split(/\s+/)[0] || '';
  if (!s) return null;
  const dec = (v, plus) => { try { return decodeURIComponent(plus ? v.replace(/\+/g, ' ') : v).replace(/\r\n?/g, '\n').trim(); } catch { return (plus ? v.replace(/\+/g, ' ') : v).trim(); } };
  if (/^mailto:/i.test(s)) {
    const [addr, qs = ''] = s.slice(7).split('?');
    const p = new URLSearchParams(qs.replace(/\+/g, '%2B'));
    const rec = dec(addr, false) || (p.get('to') || '').trim(), subj = (p.get('subject') || p.get('su') || '').trim(), body = (p.get('body') || '').trim();
    return (rec || subj || body) ? { rec, cc: (p.get('cc') || '').trim(), bcc: (p.get('bcc') || '').trim(), subj, body, html: '', plainBody: body, rawDetail: s } : null;
  }
  if (!/^https?:\/\//i.test(s)) return null;
  try {
    const u = new URL(s), host = u.hostname.replace(/^www\./i, '').toLowerCase(), hq = u.hash.includes('?') ? u.hash.slice(u.hash.indexOf('?') + 1) : '';
    const sp = new URLSearchParams(u.search.slice(1) + (hq ? '&' + hq : ''));
    const isMail = /^(?:mail|inbox|outlook|webmail)\.|fastmail\.|proton(?:mail)?\.me/.test(host) || u.pathname.toLowerCase().includes('/compose') || sp.get('view') === 'cm' || sp.get('fs') === '1';
    if (isMail) {
      const rec = (sp.get('to') || sp.get('recipients') || '').trim(), cc = (sp.get('cc') || '').trim(), bcc = (sp.get('bcc') || '').trim(), subj = (sp.get('su') || sp.get('subject') || '').trim(), body = (sp.get('body') || '').trim();
      if (rec || cc || bcc || subj || body) return { rec, cc, bcc, subj, body, html: '', plainBody: body, rawDetail: s };
    }
  } catch {}
  return null;
}

function enhanceOutboundPreview(a, rawDetail) {
  let rawObj = null;
  if (String(rawDetail || '').trim().startsWith('{')) { try { const o = JSON.parse(rawDetail); if (o?.format === 'outbound_preview') rawObj = o; } catch {} }
  let p = parseOutboundPreview(a, rawDetail);
  if (rawObj && p) return { ...p, cc: String(rawObj.cc || '').trim(), bcc: String(rawObj.bcc || '').trim(), rawDetail: String(rawObj.raw_detail || '').trim() };
  const dec = !p?.html ? (decodeComposeUrl(rawDetail) || (!rawDetail ? decodeComposeUrl(a?.target_url) : null)) : null;
  if (dec) return dec;
  return p ? { ...p, cc: '', bcc: '', rawDetail: '' } : null;
}

export function renderOutboundPreviewHtml(a, rawDetail, { esc }) {
  const p = enhanceOutboundPreview(a, rawDetail);
  if (!p) return '';
  const meta = [
    p.rec ? `<div><strong style="color:var(--faint);font-size:var(--t-meta);margin-right:6px">To</strong><span>${esc(p.rec)}</span></div>` : '',
    p.cc ? `<div><strong style="color:var(--faint);font-size:var(--t-meta);margin-right:6px">Cc</strong><span style="color:var(--muted)">${esc(p.cc)}</span></div>` : '',
    p.bcc ? `<div><strong style="color:var(--faint);font-size:var(--t-meta);margin-right:6px">Bcc</strong><span style="color:var(--muted)">${esc(p.bcc)}</span></div>` : '',
    p.subj ? `<div><strong style="color:var(--faint);font-size:var(--t-meta);margin-right:6px">Subject</strong><strong>${esc(p.subj)}</strong></div>` : '',
  ].filter(Boolean).join('');
  const safeHtml = p.html ? p.html.replace(/<a\b([^>]*)>/gi, (_, attrs) => `<a${attrs.replace(/\s+(?:target|rel)\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)/gi, '')} target="_blank" rel="noopener">`) : '';
  const srcdoc = safeHtml ? `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data: https: http:; media-src data: blob: https: http:; font-src data:;"><base target="_blank"><style>html,body{margin:0;padding:10px 12px;background:#0e0f12;color:#f3f4f6;font:13.5px/1.5 Inter,-apple-system,sans-serif;overflow-wrap:anywhere;scrollbar-width:thin;scrollbar-color:#353a47 transparent}body>div,body>section,body>article,body>main,body>header,body>table{border:0!important;box-shadow:none!important;outline:0!important}body>div:only-child,body>section:only-child,body>article:only-child,body>main:only-child{background:transparent!important;padding:0!important;margin:0!important}img{max-width:100%;height:auto;border-radius:6px}video,audio{max-width:100%;max-height:calc(100vh - 24px);border-radius:8px;display:block}video{background:#000}a{color:#5b9bf8}</style>${safeHtml}` : '';
  const content = p.html
    ? `<iframe class="ap-preview-frame" sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox" allowfullscreen referrerpolicy="no-referrer" style="display:block;width:100%;height:64px;min-height:44px;max-height:320px;border:0;background:#0e0f12" onload="try{const d=this.contentDocument,h=Math.ceil(d?.body?.getBoundingClientRect?.().height||d?.body?.scrollHeight||0),ex=this.closest('.banner.approval')?.classList.contains('is-expanded');if(h>20){const cap=ex?Math.max(420,Math.floor((window.innerHeight||800)*0.72)):320;this.style.height=Math.min(cap,Math.max(44,h))+'px';if(d?.documentElement)d.documentElement.style.overflow=h<=cap?'hidden':'auto'}}catch{}" srcdoc="${esc(srcdoc)}"></iframe>`
    : `<div class="ap-plain-body" style="white-space:pre-wrap;overflow-wrap:anywhere;font-size:var(--t-body);line-height:1.5;max-height:240px;overflow:auto;padding:10px 12px">${esc(p.plainBody)}</div>`;
  return `<div class="ap-preview-wrap" style="margin:2px 0;border-radius:10px;background:var(--bg);overflow:hidden">${meta ? `<div style="display:grid;gap:4px;font-size:var(--t-meta);padding:9px 12px;border-bottom:1px solid var(--line)">${meta}</div>` : ''}${content}</div>`;
}

if (typeof globalThis !== 'undefined' && !globalThis.__hiveToggleApprovalExpand) {
  globalThis.__hiveExpandedApprovals = globalThis.__hiveExpandedApprovals || new Set();
  globalThis.__hiveToggleApprovalExpand = (btn, id) => {
    const card = btn?.closest?.('.banner.approval');
    const set = globalThis.__hiveExpandedApprovals;
    const next = !set.has(id);
    if (next) set.add(id); else set.delete(id);
    if (card) card.classList.toggle('is-expanded', next);
    if (btn) { btn.textContent = next ? 'Compact' : 'Expand'; btn.setAttribute('aria-expanded', String(next)); }
    const frame = card?.querySelector?.('.ap-preview-frame');
    if (frame) {
      try {
        const d = frame.contentDocument, h = Math.ceil(d?.body?.getBoundingClientRect?.().height || d?.body?.scrollHeight || 0);
        const cap = next ? Math.max(420, Math.floor((globalThis.innerHeight || 800) * 0.72)) : 320;
        if (h > 20) frame.style.height = Math.min(cap, Math.max(44, h)) + 'px';
        if (d?.documentElement) d.documentElement.style.overflow = h <= cap ? 'hidden' : 'auto';
      } catch {}
    }
  };
}

export function approvalsHtml(list, { openApprovalComments, cleanApprovalSummary, esc }) {
  const expandedSet = globalThis.__hiveExpandedApprovals instanceof Set ? globalThis.__hiveExpandedApprovals : new Set();
  const normEq = (x, y) => Boolean(x && y && x.trim().toLowerCase() === y.trim().toLowerCase());
  return list.map(a => {
    const rescue = a.tool === 'human_rescue', url = /^https?:\/\//i.test(a.target_url || '') ? a.target_url : '';
    const taskTitle = String(a.task_title || '').trim();
    const headline = cleanApprovalSummary(a.summary) || taskTitle || a.target_app || 'Approval needed';
    const folderBase = String(a.folder || '').trim().replace(/[\\/]+$/, '').split(/[\\/]/).pop() || '';
    const projLabel = String(a.project || '').trim() || folderBase || String(a.target_app || '').trim();
    const reqLabel = taskTitle || String(a.agent_name || '').trim();
    const ctxParts = [projLabel, reqLabel && !normEq(reqLabel, projLabel) ? reqLabel : ''].filter(Boolean);
    const ctxHtml = ctxParts.length ? `<div class="ap-ctx">${ctxParts.map((p, i) => `${i > 0 ? '<span class="ap-ctx-sep" aria-hidden="true">/</span>' : ''}<span class="${i === 0 && projLabel ? 'ap-ctx-proj' : 'ap-ctx-task'}">${esc(p)}</span>`).join('')}</div>` : '';
    const purposeRaw = String(a.purpose || '').trim();
    const purposeHtml = purposeRaw && !normEq(purposeRaw, headline) && !normEq(purposeRaw, taskTitle) ? `<div class="ap-purpose">${esc(purposeRaw)}</div>` : '';
    const rawDetail = String(a.detail || a.target_url || a.target_app || '').trim();
    const previewHtml = renderOutboundPreviewHtml(a, rawDetail, { esc });
    const detail = !previewHtml && rawDetail && rawDetail !== headline ? rawDetail : '';
    const inlineDetailHtml = detail ? `<div class="ap-preview-wrap" style="margin:2px 0;border-radius:10px;background:var(--bg);overflow:hidden"><pre class="ap-detail-pre">${esc(detail)}</pre></div>` : '';
    const commentOpen = openApprovalComments.has(a.id), taskId = Number(a.task_id) > 0 ? Number(a.task_id) : 0;
    const parsedPrev = enhanceOutboundPreview(a, rawDetail);
    const primary = approvalPrimaryAction(a);
    const hasMedia = /<(?:video|audio|img|source)\b|\.(?:mp4|mov|m4v|webm|mp3|m4a|wav|png|jpe?g|webp|gif)\b/i.test([parsedPrev?.html || '', parsedPrev?.plainBody || '', a.detail || '', a.target_url || ''].join(' '));
    const canExpand = Boolean(parsedPrev?.html || (parsedPrev?.plainBody?.length || 0) > 200 || detail.length > 240 || hasMedia);
    const isExp = canExpand && expandedSet.has(a.id);
    const expandBtn = canExpand ? `<button type="button" class="ap-expand-btn" aria-expanded="${isExp}" onclick="window.__hiveToggleApprovalExpand?.(this,'${esc(a.id)}')">${isExp ? 'Compact' : 'Expand'}</button>` : '';
    return `<div class="banner approval${isExp ? ' is-expanded' : ''}" data-id="${esc(a.id)}">
      ${ctxHtml}
      <div style="display:flex;align-items:baseline;justify-content:space-between;gap:8px"><b>${esc(headline)}</b><div style="display:inline-flex;align-items:center;gap:8px;flex-shrink:0">${expandBtn}${taskId ? `<button type="button" class="link" style="font-size:var(--t-meta);color:var(--honey);background:none;border:0;padding:0;cursor:pointer;flex-shrink:0" onclick="openApprovalTask(${taskId},'${esc(a.id)}')">Open task ↗</button>` : ''}</div></div>
      ${purposeHtml}
      ${previewHtml || inlineDetailHtml}
      <div class="acts">
        ${rescue && url ? `<a class="btn" href="${esc(url)}" target="_blank" rel="noopener">Open tab</a>` : ''}
        <button class="btn primary ap-approve-btn" onclick="decide(this,'approve')">${esc(primary.label)}</button>
        <button class="btn" title="Send feedback to the agent and dismiss this popup" onclick="toggleApprovalComment(this)">Comment</button>
        <button class="btn" title="Decline this action and dismiss this popup" onclick="decide(this,'ignore')">Decline</button>
      </div>
      <div class="acts approval-comment"${commentOpen ? '' : ' hidden'}>
        <input id="note-${esc(a.id)}" aria-label="Comment" placeholder="Add a comment or steer…" onkeydown="if(event.key==='Enter' && !event.isComposing) decide(this,'comment')">
        <button class="btn" onclick="decide(this,'comment')">Send</button>
      </div>
    </div>`;
  }).join('');
}

const PHONE_ICON = '<rect x="5" y="1.8" width="8" height="14.4" rx="1.8"/><path d="M8 13.6h2"/>';
const KIND = { phone: PHONE_ICON, android: PHONE_ICON, browser: '<circle cx="9" cy="9" r="7"/><path d="M2 9h14M9 2c2.2 2 2.2 12 0 14M9 2c-2.2 2-2.2 12 0 14"/>' };
const COMPUTER = '<rect x="2.6" y="3.4" width="12.8" height="8.6" rx="1.6"/><path d="M1.2 14.6h15.6"/>';

export function devicesPageHtml({ state, settingsTab = 'general', settingsCatalog = null, voiceStatus, voiceSaving, ttsStatus, ttsInstalling, ttsSpeaking, pairTicket, pairRevealed, pairNote, build, accountList, quotaInfo, sources, vaultHtml = '', ago, esc }) {
  const now = state.now || Date.now();
  const tab = ['general', 'devices', 'ai', 'voice', 'rules', 'advanced'].includes(settingsTab) ? settingsTab : 'general';
  const mode = state.autonomy_mode || 'standard';
  const pols = state.approval_policies || [];
  const modeDesc = mode === 'autopilot' ? 'Auto-allows Mac auth, Calendar/Reminders delete, rename, non-force git push & Hive.app relaunch. Outbound sends, payments & destructive deletes always ask.' : mode === 'high' ? 'Auto-allows Mac auth, Calendar/Reminders delete, session rename & non-force git push. Outbound sends, payments, destructive deletes & Hive.app restart ask first.' : 'Safe default — asks before Mac auth, deletes, renames, git push, Hive.app restarts, and all outbound/destructive actions.';
  const autonomyCard = `<div class="label">Agent Autonomy</div><div class="card">`
    + `<div class="row"><span>Autonomy level<small>${esc(modeDesc)}</small></span><div class="voice-ctl"><button type="button" class="tab${mode === 'standard' ? ' on' : ''}" onclick="setAutonomyMode('standard')">Standard</button><button type="button" class="tab${mode === 'high' ? ' on' : ''}" onclick="setAutonomyMode('high')">High</button><button type="button" class="tab${mode === 'autopilot' ? ' on' : ''}" onclick="setAutonomyMode('autopilot')">Autopilot</button></div></div>`
    + pols.map(p => `<div class="row"><span>${esc(p.label)}<small>${esc(p.detail)}</small></span>${p.configurable ? `<button type="button" class="btn${p.allowed ? ' primary' : ''}" style="min-height:28px;padding:0 11px;font-size:var(--t-meta)" onclick="toggleApprovalPolicy('${esc(p.tool)}','${esc(p.action)}',${p.allowed ? 'false' : 'true'})">${p.allowed ? 'Auto-allow' : 'Ask first'}</button>` : '<i class="pill">Always asks</i>'}</div>`).join('')
    + `</div>`;
  const vst = voiceStatus?.settings || {}, vRun = vst.run_on || 'auto', vPaste = vst.auto_paste !== false, vReady = Boolean(voiceStatus?.vm_installed);
  const vBadge = !voiceStatus ? 'Checking…' : vReady ? 'Ready' : 'Not installed';
  const tReady = Boolean(ttsStatus?.vm_installed), tSize = Number(ttsStatus?.size_mb || 310);
  const tBadge = !ttsStatus ? 'Checking…' : tReady ? 'Ready' : 'Not installed';
  const tAction = tReady
    ? `<button type="button" class="btn" onclick="${ttsSpeaking ? 'stopReadAloud()' : 'testReadAloud()'}">${ttsSpeaking ? '■ Stop' : 'Test voice'}</button>`
    : `<button type="button" class="btn primary" ${ttsInstalling ? 'disabled' : ''} onclick="installTtsModel(this)">${ttsInstalling ? 'Downloading…' : `Download (~${tSize} MB)`}</button>`;
  const voice = `<div class="label">Voice &amp; Dictation</div><div class="card"><div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="6.5" y="1.8" width="5" height="9.4" rx="2.5"/><path d="M4 8.5a5 5 0 0 0 10 0M9 13.5v3"/></svg><span>Parakeet dictation <i class="pill${vReady ? ' done' : ''}">${vBadge}</i><small>${esc(vRun === 'vm' ? 'Server' : vRun === 'local' ? 'Local' : 'Auto')}</small></span><div class="voice-ctl"><button type="button" class="tab${vRun === 'local' ? ' on' : ''}" ${voiceSaving ? 'disabled' : ''} onclick="setVoiceSetting({run_on:'local'})">Local</button><button type="button" class="tab${vRun === 'vm' ? ' on' : ''}" ${voiceSaving ? 'disabled' : ''} onclick="setVoiceSetting({run_on:'vm'})">Server</button><label class="voice-chk"><input type="checkbox" ${vPaste ? 'checked' : ''} ${voiceSaving ? 'disabled' : ''} onchange="setVoiceSetting({auto_paste:this.checked})">Auto-paste</label></div></div>`
    + `<div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7v4h3.2L10 14V4L6.2 7H3z"/><path d="M12.8 6.4a3.6 3.6 0 0 1 0 5.2M14.8 4.4a6.4 6.4 0 0 1 0 9.2"/></svg><span>Read aloud voice (Kokoro TTS) <i class="pill${tReady ? ' done' : ''}">${tBadge}</i><small>${tReady ? 'Natural neural voice ready for Listen' : `Download Kokoro-82M (~${tSize} MB, one-time) for natural Read Aloud`}</small></span><div class="voice-ctl">${tAction}</div></div></div>`
    + `<div class="label">Voice Transcriptions</div><div class="card" style="overflow:hidden"><iframe src="/api/knowledge/view?tab=transcripts&chrome=single" title="Voice Transcriptions" style="width:100%;height:460px;border:0;display:block;background:var(--bg)"></iframe></div>`;
  const loc = globalThis.location || { port: '', hostname: '127.0.0.1' };
  const nodeOnline = n => (typeof n?.online === 'boolean' ? n.online : (now - n.seen < 90000));
  const hasVm = state.nodes.some(n => n.kind === 'vm' && nodeOnline(n)) || !/^(localhost|127\.0\.0\.1)$/i.test(loc.hostname);
  const vmRow = hasVm
    ? `<div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 13.5h9.5a3 3 0 0 0 .4-6A4.5 4.5 0 0 0 5.7 6a3.5 3.5 0 0 0-1.2 7.5z"/></svg><span>24/7 Cloud VM</span><i class="pill done">Connected</i></div>`
    : `<div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 13.5h9.5a3 3 0 0 0 .4-6A4.5 4.5 0 0 0 5.7 6a3.5 3.5 0 0 0-1.2 7.5z"/></svg><span>24/7 Cloud VM (Free on Oracle)</span><button class="btn" ${pairTicket ? '' : 'disabled'} onclick="deployOracleVm()">Deploy to Oracle</button><details class="ov-menu"><summary aria-label="Cloud VM actions">•••</summary><div class="ov-pop"><button type="button" ${pairTicket ? '' : 'disabled'} onclick="copyOracleRetry();this.closest('details').open=false">Copy retry script</button></div></details></div>`;
  const pairTxt = pairTicket ? (pairRevealed ? pairTicket : 'https://••••#••••') : (pairNote || 'Generating pairing link…');
  latestPairTicket = String(pairTicket || ''); syncOpenPairQrDialog();
  const pair = `<div class="label">Pair Devices &amp; Cloud Server</div><div class="card"><div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M7.5 10.5a3.5 3.5 0 0 0 5 0l2-2a3.5 3.5 0 0 0-5-5l-1 1"/><path d="M10.5 7.5a3.5 3.5 0 0 0-5 0l-2 2a3.5 3.5 0 0 0 5 5l1-1"/></svg><span>Pairing link<br><small style="font-family:var(--mono);word-break:break-all">${esc(pairTxt)}</small></span><button type="button" class="btn primary" ${pairTicket ? '' : 'disabled'} onclick="window.__hiveShowPairQr?.()">QR Code</button><button type="button" class="btn" ${pairTicket ? '' : 'disabled'} onclick="copyPairTicket()">Copy link</button><details class="ov-menu"><summary aria-label="Pairing options">•••</summary><div class="ov-pop"><button type="button" ${pairTicket ? '' : 'disabled'} onclick="toggleRevealPair();this.closest('details').open=false">${pairRevealed ? 'Hide link' : 'Reveal link'}</button><button type="button" onclick="loadPairTicket(true);this.closest('details').open=false">Generate new code</button></div></details></div>${vmRow}</div>`;
  const ruleCount = (state.rules || []).filter(r => !String(r.code || '').trim()).length;
  const agentBehavior = `<div class="label">Agent Rules, Context &amp; Playbooks</div><div class="card">`
    + `<div class="app-row"><button type="button" class="app-row-main" onclick="openSingleKbDialog('rules','Agent Rules')"><span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M3 5h12M3 9h9M3 13h11"/></svg></span><span class="app-row-body"><strong>Agent Rules${ruleCount ? ` (${ruleCount})` : ''}</strong><small>Standing instructions and boundaries followed across sessions</small></span><small style="color:var(--faint)">›</small></button></div>`
    + `<div class="app-row"><button type="button" class="app-row-main" onclick="openSingleKbDialog('brief','Context Summary')"><span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5"><rect x="3" y="2.5" width="12" height="13" rx="2"/><path d="M6 6.5h6M6 9.5h6M6 12.5h4"/></svg></span><span class="app-row-body"><strong>Context Summary</strong><small>Personal &amp; workspace context shared once at session start</small></span><small style="color:var(--faint)">›</small></button></div>`
    + `<div class="app-row"><button type="button" class="app-row-main" onclick="openSingleKbDialog('playbooks','Site Playbooks')"><span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M4 3.5h8.5a2 2 0 0 1 2 2v9H5.5a1.5 1.5 0 0 0-1.5 1.5v-11a1.5 1.5 0 0 1 1.5-1.5z"/></svg></span><span class="app-row-body"><strong>Site Playbooks</strong><small>Verified browser automation recipes and selectors</small></span><small style="color:var(--faint)">›</small></button></div>`
    + `</div>`;
  const devAdv = `<div class="label">Advanced</div><div class="card">`
    + `<div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">${COMPUTER}</svg><span>Developer Mode<small>Shows raw AI model/effort selectors on Home and rule IDs</small></span><button type="button" class="btn" onclick="toggleDevMode()">${state.developer_mode ? 'On (Disable)' : 'Enable'}</button></div>`
    + `<div class="app-row"><button type="button" class="app-row-main" onclick="openAutopilotDialog()"><span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M9 2l6 2.5v4.8c0 3.7-2.6 6.2-6 7.2-3.4-1-6-3.5-6-7.2V4.5z"/></svg></span><span class="app-row-body"><strong>Autopilot &amp; Device Management <i class="badge" style="margin-left:4px">Optional</i></strong><small>Zero-prompt Mac permissions, silent browser extensions, Santa guardrails &amp; Supervised iOS</small></span><small style="color:var(--faint)">›</small></button></div>`
    + `<div class="app-row"><button type="button" class="app-row-main" onclick="openAlwaysOnRoute?.()"><span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="9" cy="9" r="6.5"/><polyline points="9 5.5 9 9 11.5 10.5"/></svg></span><span class="app-row-body"><strong>Always-On Monitors</strong><small>Inspect background consolidation, continuous indexing, and monitor activity</small></span><small style="color:var(--faint)">›</small></button></div>`
    + `<div class="app-row"><button type="button" class="app-row-main" onclick="openSingleKbDialog('diagnostics','Archived &amp; Tool Telemetry')"><span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M3 13V9M7.5 13V5M12 13V7M15.5 13v-2"/></svg></span><span class="app-row-body"><strong>Archived &amp; Tool Telemetry</strong><small>Restore archived memories and inspect feature &amp; tool usage counts</small></span><small style="color:var(--faint)">›</small></button></div>`
    + `</div>`;
  const srv = `<div class="label">Hive Server &amp; Setup</div><div class="card"><div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">${COMPUTER}</svg><span>Automatic server updates</span><i class="pill done">Auto</i></div><div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 3v8M5.5 6.5 9 3l3.5 3.5M3 13.5v1a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1v-1"/></svg><span>Share &amp; Migrate Hive Setup<small>Export PII-scrubbed Apps &amp; rules for friends, or import with automatic version migration</small></span><a class="btn" href="/api/setup/export" download="my-hive.hive-setup.json">Export Setup</a><button type="button" class="btn" onclick="importHiveSetup()">Import Setup</button></div></div>`;
  const ext = `<div class="label">Browser Extensions</div><div class="card"><div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">${KIND.browser}</svg><span>Chrome, Edge &amp; Brave<small>Safari extension is bundled in the Mac &amp; iPhone apps.</small></span><a class="btn" href="https://hive-releases.pages.dev/latest/Hive-Browser.zip">Hive-Browser.zip</a></div></div>`;
  const devs = `<div class="label">Connected Devices</div><div class="card">` + (state.nodes.length ? state.nodes.map(n => `<div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">${KIND[n.kind] || COMPUTER}</svg><span>${esc(n.name || n.kind)}</span>${nodeOnline(n) ? '<i class="pill done">Connected</i>' : `<small>${n.seen > 0 && now - n.seen >= 60000 ? ago(now, n.seen) : 'Offline'}</small>`}</div>`).join('') : '<div class="row"><span style="color:var(--faint)">No connected devices yet.</span></div>') + `</div>`;
  const log = build?.changes.length ? `<div class="label">Version &amp; Changelog</div><div class="card"><details style="padding:10px 16px"><summary style="cursor:pointer;font-size:var(--t-body);color:var(--muted)">${esc(build.head)} (${build.changes.length})</summary><ul class="changes" style="padding:8px 0 4px 20px">${build.changes.map(c => `<li>${esc(c)}</li>`).join('')}</ul></details></div>` : '';
  const harnesses = `<div class="label">Coding Harnesses (MCP &amp; Hooks)</div><div class="card"><div class="row"><span>${sources.map(([, name]) => name).join(', ')}<small><code>/Applications/Hive.app/Contents/MacOS/hive connect</code></small></span></div></div>`;
  const quotaHtml = pid => {
    const bs = quotaInfo?.providers?.[pid]?.buckets || [];
    if (!bs.length) return '';
    return `<div style="margin-top:8px;display:flex;flex-direction:column;gap:5px">${bs.map(b => {
      const pct = Math.max(0, Math.min(100, Number(b.remaining_pct || 0)));
      const col = pct <= 10 ? 'var(--alert)' : pct <= 30 ? 'var(--honey)' : 'var(--good)';
      return `<div><div style="display:flex;justify-content:space-between;font-size:var(--t-meta);color:var(--muted);margin-bottom:2px"><span>${esc(b.label)}</span><strong style="color:${col}">${pct}% left</strong></div><div style="height:5px;border-radius:999px;background:var(--surface-2);overflow:hidden"><div style="height:100%;width:${Math.max(2, pct)}%;background:${col};border-radius:999px"></div></div></div>`;
    }).join('')}</div>`;
  };
  const accts = accountList.length ? `<div class="label" style="display:flex;justify-content:space-between;align-items:center"><span>AI Accounts &amp; Live CLI Quota</span><button type="button" class="btn" onclick="loadQuota(true)">Refresh quota</button></div><div class="rules-grid">` + accountList.map(a => { const l = a.login, pending = l?.state === 'pending', btn = (act, lbl) => `<button class="btn" onclick="accounts('${act}','${a.id}')">${lbl}</button>`; const signIn = pending ? (l.url?.startsWith('https://') ? `<a class="btn" target="_blank" rel="noopener" href="${esc(l.url)}">Open sign-in</a>` : 'Signing in…') + esc(l.code) + (l.needs_code ? btn('code', 'Enter code') : '') : btn('login', 'Sign in'); return `<div class="rule-card"><b>${esc(a.label)}</b><p>${esc(l?.error || a.detail)}</p>${a.signed_in ? quotaHtml(a.id) : ''}<div class="acts">${a.default ? '<i class="pill working">Default</i>' : ''}${!a.installed ? 'Not installed' : !a.signed_in ? signIn : !a.default ? btn('default', 'Set default') : ''}</div></div>`; }).join('') + '</div>' : '';
  const iosMeta = globalThis.window?.__hiveIOSApp;
  const iosApp = iosMeta
    ? `<div class="label">Hive for iPhone</div><div class="card"><div class="row"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">${KIND.phone}</svg><span>Hive iPhone App<small>v${esc(iosMeta.version || '1.0')} (build ${esc(String(iosMeta.build || 'dev'))})${iosMeta.updateAvailable ? ' — New version available' : ' — Up to date'}</small></span>${iosMeta.updateAvailable ? '<button type="button" class="btn primary" onclick="reinstallIOSApp()">Install Update</button>' : '<i class="pill done">Up to date</i>'}</div></div>`
    : '';
  const tabs = [
    ['general', 'General & Autonomy'],
    ['devices', 'Devices & Pairing'],
    ['ai', 'AI & Harnesses'],
    ['voice', 'Voice & Transcriptions'],
    ['rules', 'Rules & Vault'],
    ['advanced', 'Advanced'],
  ];
  const handledCatalogKeys = new Set(['autonomy_mode', 'developer_mode', 'autopilot_enabled', 'autopilot_browser_forcelist', 'autopilot_santa_enabled', 'autopilot_ios_supervision']);
  const catalogList = Array.isArray(settingsCatalog?.settings) ? settingsCatalog.settings : (Array.isArray(settingsCatalog) ? settingsCatalog : (Array.isArray(state?.settings_catalog) ? state.settings_catalog : []));
  const catalogSec = s => { const sec = String(s?.section || 'general').toLowerCase(); return ['general', 'devices', 'ai', 'voice', 'rules', 'advanced'].includes(sec) ? sec : 'general'; };
  const catalogTogglesFor = sec => {
    const items = catalogList.filter(s => s && s.kind === 'toggle' && s.key && !handledCatalogKeys.has(s.key) && !String(s.key).startsWith('approval_policy:') && catalogSec(s) === sec);
    if (!items.length) return '';
    return `<div class="label">${sec === 'general' ? 'Preferences &amp; Verification' : 'Options'}</div><div class="card">${items.map(s => { const on = s.current === true || s.current === 1 || String(s.current).toLowerCase() === 'true', k = esc(String(s.key)); return `<div class="row" data-setting-key="${k}"><span>${esc(s.title || s.key)}${s.summary ? `<small>${esc(s.summary)}</small>` : ''}</span><button type="button" class="btn${on ? ' primary' : ''}" role="switch" aria-checked="${on ? 'true' : 'false'}" style="min-height:28px;padding:0 11px;font-size:var(--t-meta)" onclick="toggleCatalogSetting('${k}',${on ? 'false' : 'true'},this)">${on ? 'On' : 'Off'}</button></div>`; }).join('')}</div>`;
  };
  const panes = {
    general: iosApp + autonomyCard + catalogTogglesFor('general') + srv + log,
    devices: pair + devs + ext + catalogTogglesFor('devices'),
    ai: accts + harnesses + catalogTogglesFor('ai'),
    voice: voice + catalogTogglesFor('voice'),
    rules: agentBehavior + catalogTogglesFor('rules') + vaultHtml,
    advanced: devAdv + catalogTogglesFor('advanced'),
  };
  return `<div class="settings-shell"><nav class="settings-nav" aria-label="Settings sections">${tabs.map(([id, lbl]) => `<button type="button" class="snav-item${tab === id ? ' on' : ''}" onclick="setSettingsTab('${id}')">${esc(lbl)}</button>`).join('')}</nav><div class="settings-pane">${panes[tab] || panes.general}</div></div>`;
}

const APP_ICONS = {
  'mac-screen-recorder-audio': '<circle cx="9" cy="9" r="6.5"/><circle cx="9" cy="9" r="2.6" fill="currentColor" stroke="none"/>',
  'media-trim-studio': '<circle cx="5.2" cy="5.5" r="2"/><circle cx="5.2" cy="12.5" r="2"/><path d="M7 6.8L15 12.5M7 11.2L15 5.5"/>',
  'web-highlighter': '<path d="M11.5 3.5l3 3-7 7H4.5v-3z"/><path d="M3 15.5h12"/>',
  default: '<rect x="2.5" y="3" width="13" height="12" rx="2"/><path d="M2.5 6.5h13"/>',
  ext: '<path d="M7.5 3a2 2 0 1 1 3 1.7V6h3a1.5 1.5 0 0 1 1.5 1.5v3h-1.3a2 2 0 1 0 0 3H15v1.5A1.5 1.5 0 0 1 13.5 16H4.5A1.5 1.5 0 0 1 3 14.5v-11A1.5 1.5 0 0 1 4.5 2H6"/>',
};
const appIconSvg = slug => `<span class="app-ico"><svg viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${APP_ICONS[String(slug || '').toLowerCase()] || APP_ICONS.default}</svg></span>`;

const enginesHtml = (a, esc) => {
  const tags = [...(a.oss_engines || [])].filter(Boolean);
  return tags.length ? `<div>${tags.map(e => `<i class="badge">${esc(e)}</i>`).join(' ')}</div>` : '';
};

export function marketCardsHtml(market, installedApps, esc) {
  if (!market) return '<p class="sub-note">Looking…</p>';
  const have = new Set((installedApps || []).map(a => a.slug));
  return `<div class="card">` + (market.map(a => `<div class="app-row"><button type="button" class="app-row-main" onclick="openAddonDetail('${esc(a.slug)}')">${appIconSvg(a.slug)}<span class="app-row-body"><strong>${esc(a.title || a.slug)}</strong>${a.description ? `<small>${esc(a.description)}</small>` : ''}</span></button>${a.votes ? `<small style="color:var(--faint)">▲ ${a.votes}</small>` : ''}${have.has(a.slug) ? '<i class="pill done">Installed</i>' : `<button class="btn" data-slug="${esc(a.slug)}" onclick="installAddon(this)">Install</button>`}</div>`).join('') || '<div class="row"><span style="color:var(--faint)">Nothing matches yet.</span></div>') + `</div>`;
}

export function appsPageHtml({ state, appsTab, market, marketQuery, ruleTab, scopeName, esc }) {
  const apps = state.apps || [], mods = (state.rules || []).filter(r => ruleTab(r) === 'tweaks');
  const activeTab = appsTab === 'discover' ? 'discover' : 'yours';
  const yourCount = apps.length + mods.length;
  const appRow = a => `<div class="app-row"><a class="app-row-main" href="/app/${esc(a.slug)}" target="_blank" rel="noopener">${appIconSvg(a.slug)}<span class="app-row-body"><strong>${esc(a.title || a.slug)}</strong>${a.description ? `<small>${esc(a.description)}</small>` : ''}</span></a><details class="ov-menu"><summary aria-label="More actions for ${esc(a.title || a.slug)}">•••</summary><div class="ov-pop"><a href="/app/${esc(a.slug)}" target="_blank" rel="noopener">Open</a>${a.tweakable ? `<button type="button" onclick="tweakApp(this,'${esc(a.slug)}');this.closest('details').open=false">Customize with Agent</button>` : ''}<button type="button" onclick="copyLink(this,'${esc(a.slug)}')">Copy share link</button><a href="/api/apps/${esc(a.slug)}/export" download="${esc(a.slug)}.hive-addon.json">Share / Export</a><button type="button" class="danger" onclick="delApp(this,'${esc(a.slug)}')">Remove</button></div></details></div>`;
  const modRow = r => `<div class="app-row"><button type="button" class="app-row-main" onclick="showQuoteDialog(${JSON.stringify(r.text || '').replace(/"/g, '&quot;')})">${appIconSvg('ext')}<span class="app-row-body"><strong>${esc(r.scope ? scopeName(r.scope) : 'Site Extension')} <i class="badge" style="margin-left:4px">Site Extension</i></strong><small>${esc(r.text)}</small></span></button><details class="ov-menu"><summary aria-label="Site extension actions">•••</summary><div class="ov-pop"><button type="button" class="danger" onclick="delRule(this,${r.id})">Remove extension</button></div></details></div>`;
  const bar = `<div class="rules-bar" style="display:flex;align-items:center;justify-content:space-between;gap:10px;margin-bottom:12px"><div class="tabs" style="background:var(--surface);padding:2px;border-radius:9px;border:1px solid var(--line);gap:2px"><button type="button" class="tab${activeTab === 'yours' ? ' on' : ''}" onclick="setAppsTab('yours')">Your Apps${yourCount ? `<b>${yourCount}</b>` : ''}</button><button type="button" class="tab${activeTab === 'discover' ? ' on' : ''}" onclick="setAppsTab('discover')">Discover${(market || []).length ? `<b>${market.length}</b>` : ''}</button></div><div class="rules-tools">`
    + (activeTab === 'discover' ? `<label class="rules-find" style="width:260px"><input id="market-find" type="search" value="${esc(marketQuery)}" placeholder="Search apps &amp; extensions…" aria-label="Search Discover" oninput="findMarket(this.value)"></label>` : `<button type="button" class="btn" onclick="openGenerateMacAppDialog()">+ New Mac App</button>`)
    + '</div></div>';
  let body = '';
  if (activeTab === 'discover') body = `<div id="market">${marketCardsHtml(market, apps, esc)}</div>`;
  else {
    const rows = [...apps.map(appRow), ...mods.map(modRow)];
    body = rows.length ? `<div class="card">${rows.join('')}</div>` : '<div class="empty">No apps yet. Explore Discover to install one.</div>';
  }
  return bar + body;
}

export const parseDependsOn = parseTaskDependsOnIds;

const normOutcomeDup = s => String(s || '').toLowerCase().replace(/\[(?:r|m)\d+\]/gi, ' ').replace(/\/api\/files\/\d+[^\s)\]"']*/g, ' /api/files/file ').replace(/\b[0-9a-f]{7,40}\b/g, ' sha ').replace(/[^\p{L}\p{N}\s]/gu, ' ').replace(/\s+/g, ' ').trim();
const tokOutcomeDup = n => new Set(n.split(' ').filter(w => w.length >= 3));
const isRedundantOutcomeRev = (oldR, newR) => {
  const oh = String(oldR?.outcome_html || '').trim(), nh = String(newR?.outcome_html || '').trim();
  if (oh && oh !== nh) return false;
  const od = String(oldR?.outcome_diff || '').trim(), nd = String(newR?.outcome_diff || '').trim();
  if (od && od !== nd) return false;
  if (String(oldR?.status || '').toLowerCase() === 'needs') {
    const on = normOutcomeDup(oldR?.need), nn = normOutcomeDup(newR?.need), nOut = normOutcomeDup(newR?.outcome);
    if (on && !nn.includes(on) && !nOut.includes(on)) return false;
  }
  const oNorm = normOutcomeDup(oldR?.outcome), nNorm = normOutcomeDup(newR?.outcome);
  if (!oNorm || oNorm === nNorm) return true;
  const oTok = tokOutcomeDup(oNorm), nTok = tokOutcomeDup(nNorm);
  if (!oTok.size || !nTok.size) return false;
  let inter = 0; for (const w of oTok) if (nTok.has(w)) inter++;
  const union = oTok.size + nTok.size - inter, jac = union ? inter / union : 0, ov = inter / oTok.size;
  return (jac >= 0.48 && ov >= 0.60) || ov >= 0.85;
};
export function deduplicateOutcomeHistory(history) {
  const src = Array.isArray(history) ? history : [];
  if (src.length <= 1) return src.map((r, i) => ({ ...r, rev: i + 1 }));
  const kept = [];
  for (let i = src.length - 1; i >= 0; i--) { if (i < src.length - 1 && kept.some(k => isRedundantOutcomeRev(src[i], k))) continue; kept.push(src[i]); }
  return kept.reverse().map((r, i) => ({ ...r, rev: i + 1 }));
}

export function resolveOutcomeRevisionView(detail, viewState = null) {
  const history = deduplicateOutcomeHistory((Array.isArray(detail?.outcome_history) ? detail.outcome_history : []).map((r, i) => {
    const id = Number(r?.id || 0);
    return { id, rev: Number(r?.rev || 0) || (i + 1), at: Number(r?.at || 0), status: String(r?.status || ''), why: String(r?.why || ''), need: String(r?.need || ''), outcome: String(r?.outcome || ''), outcome_html: String(r?.outcome_html || ''), outcome_diff: String(r?.outcome_diff || ''), is_current: r?.is_current != null ? Boolean(r.is_current) : id === 0 };
  }));
  if (!history.length) return { history: [], displayed: null, latest: null, selectedRev: null, showAll: false, hasNewer: false };
  const latest = history[history.length - 1];
  if (viewState?.showAll) return { history, displayed: latest, latest, selectedRev: null, showAll: true, hasNewer: false };
  const pin = Number(viewState?.rev || 0), match = pin > 0 ? history.find(r => r.rev === pin) : null;
  return match ? { history, displayed: match, latest, selectedRev: match.rev, showAll: false, hasNewer: latest.rev > match.rev } : { history, displayed: latest, latest, selectedRev: latest.rev, showAll: false, hasNewer: false };
}

export function syncViewedOutcomeRev(viewedMap, taskId, detail, itemUpdated = 0) {
  const num = Number(taskId) || 0;
  if (!num || !viewedMap) return null;
  if (viewedMap.has(num)) return viewedMap.get(num);
  const hist = deduplicateOutcomeHistory(Array.isArray(detail?.outcome_history) ? detail.outcome_history : []), du = Number(detail?.updated || 0), iu = Number(itemUpdated || 0);
  if (!hist.length || (iu > 0 && du > 0 && du < iu)) return null;
  const latest = hist[hist.length - 1];
  if (hist.length <= 1 && ![latest?.outcome, latest?.outcome_html, latest?.outcome_diff, latest?.why, latest?.need].some(v => String(v || '').trim())) return null;
  const st = { rev: Number(latest?.rev || hist.length), showAll: false };
  viewedMap.set(num, st);
  return st;
}

const _canonStepVal = v => {
  if (v && typeof v === 'object') {
    if (Array.isArray(v)) return `[${v.map(_canonStepVal).join(',')}]`;
    return `{${Object.keys(v).filter(k => !k.startsWith('_')).sort().map(k => `${k}=${_canonStepVal(v[k])}`).join(',')}}`;
  }
  return typeof v === 'string' ? v.replace(/\s+/g, ' ').trim() : String(v ?? '');
};
const _RUN_STEP_RE = /^(?:inprogress|in_progress|running|pending|started|working)$/i;
export function coalesceOutcomeSteps(rawSteps, stepInfo) {
  const src = Array.isArray(rawSteps) ? rawSteps : [], out = [], metas = [], byId = new Map();
  const inspect = st => {
    const who = String(st?.who || '').trim().toLowerCase(), raw = String(st?.text || '').trim();
    const subScope = Number(st?.subagent_task_id || 0) > 0 ? `t:${Number(st.subagent_task_id)}` : String(st?.subagent_name || '').trim().toLowerCase();
    const info = stepInfo ? stepInfo(st) : null;
    let rich = raw.length + String(st?.diff || '').length + String(st?.file_path || '').length * 4 + ((Number(st?.added) || 0) + (Number(st?.removed) || 0)) * 8 + String(info?.output || '').length * 2;
    if (raw.startsWith('{')) {
      try {
        const o = JSON.parse(raw);
        const callId = [o.id, o.call_id, o.tool_call_id].map(x => String(x || '').trim()).find(Boolean) || '';
        const running = _RUN_STEP_RE.test(String(o.status || '').trim());
        rich += [o.output, o.result, o.summary, o.text].reduce((n, x) => n + String(x || '').trim().length, 0) * 2 + (running ? 0 : 10000);
        const tool = [o.tool, o.name, o.type].map(x => String(x || '').trim().toLowerCase()).find(Boolean) || who;
        const argObj = o.arguments ?? o.args ?? o.parameters;
        const target = argObj != null ? _canonStepVal(argObj) : ([o.command, o.path, o.file_path, o.label].map(x => String(x || '').trim()).find(Boolean) || String(info?.label || '').trim().toLowerCase());
        return { subScope, callId, sig: `${who}|${tool}|${target}`, running, rich };
      } catch {}
    }
    const lbl = String(info?.label || raw).replace(/\s+/g, ' ').trim().toLowerCase();
    return { subScope, callId: '', sig: `${who}|${lbl}`, running: false, rich };
  };
  const merge = (oldSt, newSt, om, nm) => {
    const pickNew = (om.running && !nm.running) || (om.running === nm.running && nm.rich >= om.rich);
    const w = { ...(pickNew ? newSt : oldSt) }, l = pickNew ? oldSt : newSt;
    for (const k of ['subagent_name', 'source', 'file_path', 'diff']) if (!String(w[k] || '').trim() && String(l[k] || '').trim()) w[k] = l[k];
    for (const k of ['subagent_task_id', 'added', 'removed']) if (!(Number(w[k]) > 0) && Number(l[k]) > 0) w[k] = l[k];
    const at = Math.max(Number(w.at || 0), Number(l.at || 0)); if (at > 0) w.at = at;
    return [w, pickNew];
  };
  for (const st of src) {
    if (!st) continue;
    const m = inspect(st);
    if (st.who === 'subagent') { out.push(st); metas.push(m); continue; }
    const idKey = m.callId ? `${m.subScope}|${m.callId}` : '';
    if (idKey && byId.has(idKey)) {
      const idx = byId.get(idKey), [w, picked] = merge(out[idx], st, metas[idx], m);
      out[idx] = w; if (picked) metas[idx] = m; continue;
    }
    let dupIdx = -1;
    for (let i = out.length - 1; i >= Math.max(0, out.length - 4); i--) {
      if (out[i].who !== 'subagent' && metas[i].subScope === m.subScope && metas[i].sig === m.sig && (metas[i].running || i + 1 === out.length)) { dupIdx = i; break; }
    }
    if (dupIdx >= 0) {
      const [w, picked] = merge(out[dupIdx], st, metas[dupIdx], m);
      out[dupIdx] = w; if (idKey) byId.set(idKey, dupIdx); if (picked) metas[dupIdx] = m; continue;
    }
    if (idKey) byId.set(idKey, out.length);
    out.push(st); metas.push(m);
  }
  return out;
}

if (typeof globalThis !== 'undefined' && !globalThis.__hiveSubmitOwnerTask) {
  globalThis.__hiveSubmitOwnerTask = async (btn, tid, mode) => {
    const form = btn?.closest?.('.owner-reply-box'), ta = form?.querySelector?.('textarea'), note = String(ta?.value || '').trim();
    if (mode === 'reply' && !note) { ta?.focus?.(); return; }
    const statusEl = form?.querySelector?.('.owner-reply-status'), btns = form ? [...form.querySelectorAll('button')] : [];
    btns.forEach(b => { b.disabled = true; });
    if (statusEl) statusEl.textContent = mode === 'complete' ? 'Completing…' : 'Sending…';
    try {
      const ep = mode === 'complete' ? `/api/tasks/${tid}/complete` : `/api/tasks/${tid}/message`;
      const payload = mode === 'complete' ? (note ? { outcome: note } : {}) : { text: note };
      const r = await fetch(ep, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload) });
      const j = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(j.error || `Request failed (${r.status})`);
      if (ta) ta.value = '';
      const unb = Array.isArray(j.unblocked) ? j.unblocked.length : 0;
      if (statusEl) statusEl.textContent = mode === 'complete' ? (unb ? `Done — unblocked ${unb} ${unb === 1 ? 'task' : 'tasks'}.` : 'Marked done.') : 'Reply sent.';
      globalThis.window?.fetchPanelTaskOutcome?.(tid, true);
      globalThis.window?.tick?.();
    } catch (e) {
      if (statusEl) statusEl.textContent = e?.message || 'Could not save.';
    } finally { btns.forEach(b => { b.disabled = false; }); }
  };
}

export function taskOutcomeWorkspaceHtml({ inspected, det, pTasks = [], subagents = [], replyTargets = [], ttsSpeaking = false, loading = false, failed = false, hasCanvas, kept, now, ago, stepInfo, esc, inlineDecision = null, selectedOptionIndex = null, revView = null, baseDir = '', project = '' }) {
  const mdOpts = { baseDir: baseDir || '', project: project || String(inspected?.project || '') };
  const isDone = inspected.status === 'done', isNeeds = inspected.status === 'needs', unread = isPanelTaskUnread(inspected);
  const isOwnerTask = String(inspected?.assignee || '').toLowerCase() === 'owner', isOwnerPending = isOwnerTask && !isDone && inspected.status !== 'dropped';
  const detSub = (!isDone && det?.active_subagent && (!det.active_subagent.status || isSubWorking(det.active_subagent))) ? det.active_subagent : null;
  const modelSub = !isDone ? activeBackingSubagent(inspected, { allTasks: pTasks, subagents }) : null;
  const backingSub = detSub
    ? { id: Number(detSub.task_id || detSub.id || modelSub?.id || 0), subId: String(detSub.id || (Number(detSub.task_id) > 0 ? `task-${detSub.task_id}` : '') || modelSub?.subId || ''), name: String(detSub.name || modelSub?.name || 'Subagent').trim() || 'Subagent', status: String(detSub.status || 'working'), activity: String(detSub.activity || detSub.progress || detSub.summary || modelSub?.activity || '').trim(), model: String(detSub.model || modelSub?.model || '').trim(), effort: String(detSub.effort || modelSub?.effort || '').trim(), updated: Number(detSub.updated || modelSub?.updated || 0) }
    : modelSub;
  const isDelegatedWorking = Boolean(backingSub && !isDone);
  const stLbl = isOwnerPending ? (inspected.status === 'waiting_on' ? 'Up next' : 'Your turn') : (isDelegatedWorking ? 'In progress' : (isNeeds ? 'Waiting' : (isDone ? 'Done' : (inspected.status === 'working' ? 'Working' : (inspected.status === 'waiting_on' ? 'Up next' : (inspected.status === 'idle' ? 'Paused' : 'Queued'))))));
  const keepLbl = unread ? (kept ? 'Keeping unread' : 'Keep unread') : 'Mark unread';
  const mac = typeof navigator === 'undefined' || /Mac|iPhone|iPad/.test(navigator.platform || ''), listenKey = mac ? '⌘L' : 'Ctrl+L';
  const revState = resolveOutcomeRevisionView(det, revView), archivedRev = (!revState.showAll && revState.displayed && !revState.displayed.is_current) ? revState.displayed : null;
  const detailOut = String(det?.outcome || '').trim(), itemOut = String(inspected.outcome || '').trim();
  const detailMissing = !det || (Number(inspected.updated) > 0 && Number(det.updated || 0) < Number(inspected.updated));
  const fullOutcome = archivedRev ? archivedRev.outcome.trim() : (detailOut || (isNeeds && loading && !inspected.outcome_complete ? '' : itemOut));
  const fullHtml = archivedRev ? archivedRev.outcome_html.trim() : String(det?.outcome_html || '').trim(), fullDiff = archivedRev ? archivedRev.outcome_diff.trim() : String(det?.outcome_diff || '').trim(), fullQuote = det?.quote || inspected.quote || '';
  const stale = !(revView?.rev && revState.displayed && (fullOutcome || fullHtml || fullDiff)) && !archivedRev && (!inspected.outcome_complete || (isNeeds && !detailOut && !itemOut)) && detailMissing;
  const fullWhy = archivedRev ? archivedRev.why : (det?.why || inspected.why || ''), fullNeed = archivedRev ? archivedRev.need : (det?.need || inspected.need || ''), stripB = s => String(s || '').replace(/^\s*\[blocked\]\s*/i, '').trim();
  const normW = s => stripB(s).replace(/\s+/g, ' ').trim().toLowerCase().replace(/[….]+$/g, '').trim();
  const isDupW = (v, refs) => { const c = normW(v); return !c || refs.some(x => { const r = normW(x); return !!r && (c === r || r.startsWith(c) || (c.length >= 20 && r.includes(c)) || (r.length >= 40 && c.startsWith(r)) || (c.length <= r.length + 24 && (c.startsWith(r) || (r.length >= 20 && c.includes(r))))); }); };
  const hasPendingApr = Boolean(inspected.has_pending_approval);
  const ownClarify = !(Number(inspected.clarify?.task_id) > 0) || Number(inspected.clarify.task_id) === Number(inspected.id);
  const srClarify = (!archivedRev && isNeeds && !hasPendingApr && !isNeedsError(inspected)) ? [ownClarify ? inspected.clarify : null, det?.clarify].find(c => hasStructuredReviewFields(c) && (!(Number(c?.task_id) > 0) || Number(c.task_id) === Number(inspected.id))) : null;
  const cPrompt = String(srClarify?.question || (ownClarify ? inspected.clarify?.question : '') || det?.clarify?.question || fullNeed || fullWhy || '').trim();
  const hasClarify = Boolean(srClarify) || (!archivedRev && isNeeds && !hasPendingApr && ownClarify && Boolean(inspected.workspace_decision) && !isNeedsError(inspected) && Boolean(inspected.clarify?.options?.length || inspected.clarify?.question || det?.clarify?.options?.length || det?.clarify?.question || cPrompt));
  const cWhy = (isNeeds || archivedRev) ? stripB(fullWhy) : fullWhy, cNeed = (isNeeds || archivedRev) ? stripB(fullNeed) : fullNeed;
  const showWhy = archivedRev ? (cWhy && !isDupW(cWhy, [fullOutcome]) ? cWhy : '') : (isNeeds && !hasPendingApr && cWhy && !(hasClarify && isDupW(cWhy, [inspected.why || '', cPrompt])) ? cWhy : '');
  const showNeed = archivedRev ? (cNeed && !isDupW(cNeed, [showWhy, fullOutcome]) ? cNeed : '') : (isNeeds && !hasPendingApr && cNeed && !isDupW(cNeed, [showWhy]) && !(hasClarify && isDupW(cNeed, [cPrompt])) ? cNeed : '');
  const cleanOut = stripB(fullOutcome), cleanProg = stripB(inspected.progress), progTrunc = cleanProg.length >= 225 || cleanProg.endsWith('…');
  const bodyText = archivedRev ? fullOutcome : (isDone ? fullOutcome : (isNeeds ? (cleanOut ? (!isDupW(cleanOut, [cNeed, cWhy, cPrompt]) ? cleanOut : '') : (!loading && !detailMissing && cleanProg && !progTrunc && !isDupW(cleanProg, [cNeed, cWhy, cPrompt]) ? cleanProg : '')) : fullOutcome));
  const depIds = parseDependsOn(det || inspected), depTitles = Array.isArray(det?.depends_on_titles) && det.depends_on_titles.length ? det.depends_on_titles : (Array.isArray(inspected?.depends_on_titles) ? inspected.depends_on_titles : []);
  const blockingDeps = !isDone ? depIds.map((did, idx) => {
    if (isDelegatedWorking && backingSub.id > 0 && did === backingSub.id) return null;
    const dt = pTasks.find(x => Number(x.id) === did);
    if (dt && dt.status === 'done') return null;
    const dTitle = String(dt?.title || depTitles[idx] || '').trim() || 'Prerequisite task';
    return { did, dTitle, dropped: dt?.status === 'dropped' };
  }).filter(Boolean) : [];
  const liveProgress = (!isDone && !isNeeds && !bodyText && cleanProg && !isDupW(cleanProg, [fullOutcome, inspected.title || '']) && !(blockingDeps.length && /^(?:waiting on|up next)/i.test(cleanProg))) ? cleanProg : '';
  const depHtml = blockingDeps.length
    ? `<div class="task-ws-deps"><span>Waiting on </span>${blockingDeps.map(({ did, dTitle, dropped }) => `<button type="button" class="task-ws-dep-link${dropped ? ' is-dropped' : ''}" onclick="openPanelTask(${did})">${esc(dTitle)}</button>`).join('<span>, </span>')}</div>`
    : '';
  // Tasks stay flat on the first layer (no nested cross-task dropdowns or follow-up sub-chains inside Task detail).
  const controls = Array.isArray(det?.controls) ? det.controls : [];
  const controlsHtml = controls.length
    ? `<div class="ctrl-group"><div class="ctrl-group-head">Quick Settings</div>${controls.map(c => {
        const curLbl = c.active ? '<i class="pill done">Active</i>' : (c.current !== undefined && c.current !== null && c.current !== '' ? `<i class="badge">Now: ${esc(String(c.current))}</i>` : '');
        const actVal = JSON.stringify(c.active ? c.undo_value : c.target_value).replace(/"/g, '&quot;');
        const extVal = JSON.stringify(c.extra || null).replace(/"/g, '&quot;');
        const btn = c.active
          ? `<button type="button" class="btn" style="min-height:26px;padding:0 10px;font-size:var(--t-meta)" onclick="applyTaskSetting('${esc(c.key)}',${actVal},${extVal},${inspected.id})">Undo</button>`
          : `<button type="button" class="btn primary" style="min-height:26px;padding:0 11px;font-size:var(--t-meta)" onclick="applyTaskSetting('${esc(c.key)}',${actVal},${extVal},${inspected.id})">${esc(c.button_label || 'Apply')}</button>`;
        return `<div class="ctrl-card${c.active ? ' active' : ''}"><div style="flex:1;min-width:0"><div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap"><strong style="font-size:var(--t-body)">${esc(c.title || c.key)}</strong>${curLbl}</div>${c.detail ? `<small style="display:block;color:var(--muted);margin-top:2px">${esc(c.detail)}</small>` : ''}</div><div style="display:flex;align-items:center;gap:6px;flex:none">${btn}<button type="button" class="btn" style="min-height:26px;padding:0 9px;font-size:var(--t-meta)" onclick="openHiveTarget('hive://settings?tab=${esc(c.section || 'general')}')">Settings</button></div></div>`;
      }).join('')}</div>`
    : '';
  // Quiet collapsed footer for genuine behavioral deltas only — zero inline row buttons, zero unexpandable ellipses.
  const recalled = (Array.isArray(det?.recalled) ? det.recalled : []).filter(r => r.source === 'influence');
  const recalledHtml = recalled.length
    ? `<details class="task-drawer"><summary><span>Adapted to ${recalled.length} preference${recalled.length === 1 ? '' : 's'}</span></summary><div class="task-drawer-body">${recalled.map(r => `<div class="rec-row"><details class="rec-row-main"><summary>${esc(r.changed_to || r.title || '')}</summary><div style="margin-top:5px;display:flex;flex-direction:column;gap:4px;font-size:var(--t-meta);color:var(--muted)">${r.title && r.changed_to ? `<div>${esc(r.title)}</div>` : ''}${r.default_action ? `<div>Default would have been: ${esc(r.default_action)}</div>` : ''}${r.quote ? `<div style="color:var(--faint)">Saved from: “${esc(r.quote)}”</div>` : ''}</div></details><details class="ov-menu"><summary aria-label="Preference actions">•••</summary><div class="ov-pop"><button type="button" onclick="openHiveTarget('${r.kind === 'memory' ? 'hive://knowledge?tab=facts' : 'hive://settings?tab=rules'}');this.closest('details').open=false">Edit in Settings</button><button type="button" class="danger" onclick="removeTaskRecalled('${esc(r.kind || 'rule')}',${Number(r.id || 0)},${inspected.id})">${r.kind === 'memory' ? 'Forget context' : 'Turn off preference'}</button></div></details></div>`).join('')}</div></details>`
    : '';
  const rawSteps = coalesceOutcomeSteps(Array.isArray(det?.steps) ? det.steps : [], stepInfo), isSubWork = s => /^(working|running|active|in_progress|inprogress)$/i.test(String(s || '')), isGenSub = s => /^(|completed|inprogress|in_progress|running|working|done|pending|closed|stopped)$/i.test(String(s || '').trim()), normSP = s => String(s || '').replace(/\s+/g, ' ').trim().slice(0, 64), isTmpId = id => /^(toolu_|call_|sub-)/.test(String(id || ''));
  const steps = [], subIdx = new Map(), foldedSubs = [];
  for (const st of rawSteps) {
    if (st.who !== 'subagent') { steps.push({ st, sub: null }); continue; }
    let o = {}; try { o = JSON.parse(st.text || '{}'); } catch {}
    const k = String(o.id || `s-${st.id}`), cid = String(o.call_id || ''), np = normSP(o.prompt), nm = String(o.name || '').trim(), rawSt = String(o.status || 'working'), sum = isGenSub(o.summary) ? '' : String(o.summary || '').trim();
    const hit = subIdx.get(k) ?? (cid ? subIdx.get(cid) : undefined) ?? (np.length >= 16 ? foldedSubs.findIndex(x => (isTmpId(x.id) || isTmpId(k)) && x.np === np) : -1);
    if (hit !== undefined && hit >= 0) { const e = foldedSubs[hit]; if (!isTmpId(k) && isTmpId(e.id)) e.id = k; subIdx.set(k, hit); if (cid) subIdx.set(cid, hit); if (nm && nm !== 'Subagent' && (!e.name || e.name === 'Subagent')) e.name = nm; if (rawSt && (rawSt !== 'working' || !/^(done|error)$/i.test(e.status) || Number(st.at || 0) > e.at + 2000)) e.status = rawSt; if (sum) e.summary = sum; if (String(o.prompt || '').length > e.prompt.length) e.prompt = String(o.prompt || ''); if (Number(st.at || 0) >= e.at) { e.at = Number(st.at || 0); steps[e.rowIdx].st = st; } }
    else { const idx = foldedSubs.length; subIdx.set(k, idx); if (cid) subIdx.set(cid, idx); const e = { rowIdx: steps.length, id: k, cid, np, name: nm || 'Subagent', status: rawSt, prompt: String(o.prompt || ''), summary: sum, at: Number(st.at || 0) }; foldedSubs.push(e); steps.push({ st, sub: e }); }
  }
  for (const e of foldedSubs) { const lv = (subagents || []).find(x => x.id === e.id || (e.cid && x.id === e.cid) || (e.np.length >= 16 && normSP(x.prompt) === e.np)); if (lv) { if (lv.status && (lv.status !== 'working' || !/^(done|error)$/i.test(e.status) || Number(lv.updated || 0) >= e.at)) e.status = lv.status; if (!isGenSub(lv.activity || lv.summary)) e.summary = String(lv.activity || lv.summary).trim(); if (lv.name && lv.name !== 'Subagent') e.name = lv.name; e.at = Math.max(e.at, Number(lv.updated || 0)); } }
  const activeSubs = !isDone ? foldedSubs.filter(e => isSubWork(e.status)) : [];
  if (isDelegatedWorking) {
    const bSubId = backingSub.subId || (backingSub.id > 0 ? `task-${backingSub.id}` : '');
    const hit = activeSubs.find(e => (bSubId && e.id === bSubId) || (backingSub.id > 0 && e.id === `task-${backingSub.id}`) || (backingSub.name && e.name.toLowerCase() === backingSub.name.toLowerCase()));
    if (hit) {
      if (bSubId) hit.subId = bSubId;
      if (backingSub.activity && !hit.summary) hit.summary = backingSub.activity;
      if (backingSub.model) hit.model = backingSub.model;
      if (backingSub.effort) hit.effort = backingSub.effort;
      hit.at = Math.max(hit.at, backingSub.updated || 0);
    } else {
      activeSubs.unshift({ id: bSubId || 'sub-backing', subId: bSubId, name: backingSub.name || 'Subagent', status: backingSub.status || 'working', summary: backingSub.activity || '', model: backingSub.model || '', effort: backingSub.effort || '', at: backingSub.updated || 0 });
    }
  }
  const liveProgHtml = (liveProgress && !(activeSubs.length && (isDelegatedWorking || liveProgress.startsWith('Subagent'))))
    ? ((inspected.status === 'working' || isDelegatedWorking)
      ? `<div class="live-prog" style="display:flex;align-items:center;gap:8px;padding:8px 12px;border:1px solid var(--line);border-radius:10px;background:var(--surface);font-size:var(--t-meta);color:var(--muted)"><i class="spin"></i><span>${esc(liveProgress)}</span></div>`
      : `<div class="task-ws-note">${esc(liveProgress)}</div>`)
    : '';
  const activeSubsHtml = activeSubs.map(e => {
    const subRef = e.subId || e.id || e.name;
    const subMeta = [e.model, e.effort].filter(Boolean).join(', ');
    const whenTxt = e.at ? String(ago(now, e.at) || '').trim() : '';
    return `<div class="sub-live-card" data-v5-sub-card="${esc(subRef)}"${subRef ? ` data-v5-open-sub="${esc(subRef)}"` : ''} style="display:flex;align-items:center;gap:10px;padding:10px 12px;border:1px solid color-mix(in srgb,var(--honey) 40%,var(--line));border-radius:10px;background:var(--surface)"><i class="spin" aria-hidden="true"></i><div style="flex:1;min-width:0"><div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap"><strong style="font-size:var(--t-body);font-weight:500">${esc(e.name)}</strong>${subMeta ? `<span class="v5-meta">${esc(subMeta)}</span>` : ''}${whenTxt ? `<span class="v5-meta">${esc(whenTxt)}</span>` : ''}</div><small style="display:block;color:var(--muted);margin-top:2px">${esc(e.summary || 'Working in background…')}</small></div></div>`;
  }).join('');
  const stepFilePath = (st, info) => {
    if (!st) return '';
    if (st.who === 'files' || st.who === 'tool-item') {
      try {
        const o = JSON.parse(st.text || '{}'), a = o.arguments || o.args || o;
        for (const k of ['path', 'Path', 'file', 'file_path', 'TargetFile', 'AbsolutePath']) {
          const v = String(a?.[k] || o?.[k] || '').trim();
          if (v && !/\s/.test(v) && (/\.[a-z0-9]{1,8}$/i.test(v) || v.startsWith('/api/files/'))) return v;
        }
      } catch {}
    }
    const m = String(info?.label || '').trim().match(/^(?:read|edit|write|patch|create|update|open|view|modified|edited|wrote)\s+([^\s'"]+)/i);
    return m && /\.[a-z0-9]{1,8}$/i.test(m[1]) ? m[1].replace(/[.,;:)]+$/, '') : '';
  };
  const stepsOpenAttr = (isDelegatedWorking || inspected.status === 'working') && !bodyText && !fullHtml && !fullDiff ? ' open' : '';
  const primarySubNames = new Set([...activeSubs.map(e => String(e?.name || '').trim().toLowerCase()), String(det?.active_subagent?.name || '').trim().toLowerCase()].filter(Boolean));
  const distinctSubNames = new Set(steps.filter(x => !x.sub && x.st?.source === 'subagent' && x.st?.subagent_name).map(x => String(x.st.subagent_name).trim().toLowerCase()).filter(Boolean));
  const stepsHtml = steps.length
    ? `<details class="task-drawer"${stepsOpenAttr}><summary><span>Activity &amp; logs</span><i class="badge">${steps.length}</i></summary><div class="task-drawer-body">${steps.map(({ st, sub }, idx) => {
        const info = sub ? { kind: 'subagent', label: `Subagent: ${sub.name}${sub.summary ? ` — ${sub.summary}` : ''}`, badge: isSubWork(sub.status) ? 'working' : (sub.status === 'error' ? 'error' : ''), added: 0, removed: 0, input: sub.prompt, output: sub.summary, detail: '' } : (stepInfo ? stepInfo(st) : { kind: 'tool', label: st.text || st.who || '', added: 0, removed: 0, input: '', output: '', detail: '' });
        const hasBody = Boolean(info.input || info.output || info.detail), bdg = sub && (isSubWork(sub.status) || sub.status === 'error') ? `<i class="pill ${isSubWork(sub.status) ? 'working' : 'needs'}" style="margin-left:6px">${esc(isSubWork(sub.status) ? 'Working' : 'Error')}</i>` : '';
        const rawSubNm = (!sub && st.source === 'subagent') ? String(st.subagent_name || '').trim() : '', lowSubNm = rawSubNm.toLowerCase();
        const prevSubNm = (idx > 0 && !steps[idx - 1].sub && steps[idx - 1].st?.source === 'subagent') ? String(steps[idx - 1].st.subagent_name || '').trim().toLowerCase() : '';
        const showSubLbl = Boolean(rawSubNm && distinctSubNames.size > 1 && !primarySubNames.has(lowSubNm) && lowSubNm !== prevSubNm);
        const srcLbl = showSubLbl ? `<span class="v5-meta" style="margin-left:6px;flex:none">${esc(rawSubNm)}</span>` : '';
        const stat = (info.added > 0 ? `<span class="step-add">+${info.added}</span>` : '') + (info.removed > 0 ? `<span class="step-del">-${info.removed}</span>` : '');
        const when = (sub?.at || st.at) ? `<small style="color:var(--faint);margin-left:auto;flex:none">${esc(ago(now, sub?.at || st.at))}</small>` : '';
        const fp = sub ? '' : stepFilePath(st, info);
        const lblHtml = fp
          ? `<button type="button" class="v5-step-file-btn" data-v5-open-file="${esc(fp)}" data-v5-keep-overlay="1" title="${esc(`Open ${fp}`)}">${fileTypeIconSvg(fp)}<span>${esc(info.label)}</span></button>`
          : `<span>${esc(info.label)}</span>`;
        if (!hasBody) return `<div class="step-row"><div class="step-head${info.kind === 'cmd' ? ' cmd' : ''}">${lblHtml}${srcLbl}${bdg}${stat}${when}</div></div>`;
        return `<details class="step-row"><summary class="step-head${info.kind === 'cmd' ? ' cmd' : ''}" style="cursor:pointer;list-style:none">${lblHtml}${srcLbl}${bdg}${stat}${when}</summary>${stepRowHtml(info, true, esc)}</details>`;
      }).join('')}</div></details>`
    : '';
  const revViewSrc = r => `/api/tasks/${inspected.id}/outcome/view${r && Number(r.id) > 0 ? `?rev=${Number(r.id)}` : ''}`;
  const lblSec = (t, md) => md ? `<div><div style="font-size:var(--t-meta);font-weight:600;color:var(--honey);margin-bottom:4px">${t}</div>${renderRichOutcomeHtml(md, esc, mdOpts)}</div>` : '';
  const frameSec = (h, r, ttl) => h ? `<div class="outcome-frame-wrap" data-outcome-el="widget" data-outcome-label="${esc(ttl || 'HTML widget')}"><iframe class="outcome-frame" sandbox="allow-scripts allow-forms allow-downloads allow-modals allow-popups" allow="autoplay; fullscreen" allowfullscreen src="${revViewSrc(r)}" title="${esc(ttl)}"></iframe><button type="button" class="el-comment-btn" data-comment-el="1" onclick="event.preventDefault();event.stopPropagation();commentOutcomeElement(this)" title="Quote widget" aria-label="Quote widget">Quote</button></div>` : '';
  const diffSec = d => d ? `<div class="diff-sec">${renderDiffOutcomeHtml(d, esc, { iconFn: fileTypeIconSvg })}</div>` : '';
  const revHdr = (r, isL) => { const tag = (isL || r.is_current) ? 'Latest' : `v${r.rev}`, rel = r.at > 0 && ago ? String(ago(now, r.at) || '').trim() : ''; return rel ? `${tag} — ${(rel === 'now' || /ago$/i.test(rel) || rel.includes(' ')) ? rel : `${rel} ago`}` : tag; };
  const earlierRevs = revState.history.filter(r => r.rev < (revState.displayed?.rev || 0));
  const earlierRevsHtml = earlierRevs.length
    ? `<details class="task-drawer"><summary><span>Earlier updates</span><i class="badge">${earlierRevs.length}</i></summary><div class="task-drawer-body"><div class="rev-stack">${earlierRevs.slice().reverse().map(r => { const isL = r.is_current || r.rev === revState.latest?.rev, rOut = r.outcome.trim(), rW = stripB(r.why), rN = stripB(r.need); return `<section class="rev-entry"><div class="rev-entry-head${isL ? ' latest' : ''}">${esc(revHdr(r, isL))}</div>${lblSec('Context', rW && !isDupW(rW, [rOut]) ? rW : '')}${lblSec('Waiting on', rN && !isDupW(rN, [rW, rOut]) ? rN : '')}${frameSec(r.outcome_html.trim(), r, `${inspected.title} (${isL ? 'Latest' : `v${r.rev}`})`)}${rOut ? renderRichOutcomeHtml(rOut, esc, mdOpts) : ''}${diffSec(r.outcome_diff.trim())}</section>`; }).join('')}</div></div></details>`
    : '';
  const newUpdateBarHtml = revState.hasNewer && revState.latest ? `<div class="rev-update-bar"><span class="rev-update-lead"><i class="rev-update-dot" aria-hidden="true"></i><span>New update available</span></span><button type="button" class="rev-latest-btn" onclick="selectOutcomeRev(${inspected.id},${revState.latest.rev})">View latest</button></div>` : '';
  const ownInlineDec = !srClarify && inlineDecision && Number(inlineDecision.id) === Number(inspected.id) && (!(Number(inlineDecision.clarify?.task_id) > 0) || Number(inlineDecision.clarify.task_id) === Number(inspected.id)) ? inlineDecision : null;
  const fuClarify = (!archivedRev && isDone && !hasPendingApr) ? (inspected.follow_up || det?.follow_up || null) : null;
  const inlineDecHtml = srClarify ? structuredReviewHtml({ task: inspected, clarify: srClarify, esc })
    : (ownInlineDec ? inlineDecisionCardHtml(ownInlineDec, selectedOptionIndex, esc)
      : (fuClarify && (fuClarify.options?.length || hasStructuredReviewFields(fuClarify))
        ? (hasStructuredReviewFields(fuClarify) ? structuredReviewHtml({ task: inspected, clarify: fuClarify, esc }) : inlineDecisionCardHtml({ ...inspected, clarify: fuClarify, need: fuClarify.question }, selectedOptionIndex, esc))
        : ''));
  const hasChoiceSel = Boolean(ownInlineDec && Number.isInteger(selectedOptionIndex) && ownInlineDec.clarify?.options?.[selectedOptionIndex]);
  const jumpDecisionHtml = srClarify ? `<button type="button" class="btn decision-jump" onclick="document.getElementById('structured-review')?.scrollIntoView({behavior:'smooth',block:'center'})">↓ Review fields</button>` : (ownInlineDec ? `<button type="button" class="btn decision-jump" onclick="document.getElementById('inline-decision')?.scrollIntoView({behavior:'smooth',block:'center'})">${hasChoiceSel ? '✓ Choice selected' : (ownInlineDec.clarify?.options?.length ? '↓ Decision' : '↓ Reply needed')}</button>` : '');
  const cleanOwnerTxt = v => { const s = stripB(v).trim(); return (!s || /^(?:\[(?:ready|unblocked|done)\]|prerequisite #|new task #|starting…|completed by owner)/i.test(s)) ? '' : s; };
  const ownerBlocked = isOwnerPending ? (() => {
    const map = new Map(), selfId = Number(inspected.id);
    const taskDepIds = t => { const ids = parseDependsOn(t); if (typeof t?.depends_on_json === 'string' && t.depends_on_json.trim().startsWith('[')) { try { for (const x of JSON.parse(t.depends_on_json)) { const n = Number(x); if (n > 0 && !ids.includes(n)) ids.push(n); } } catch {} } return ids; };
    for (const t of pTasks) { const id = Number(t?.id || 0); if (id > 0 && id !== selfId && t.status !== 'done' && t.status !== 'dropped' && taskDepIds(t).includes(selfId)) map.set(id, { id, title: String(t.title || `Task #${id}`).trim(), status: String(t.status || 'waiting_on') }); }
    for (const b of Array.isArray(det?.blocked_tasks) ? det.blocked_tasks : []) { const id = Number(b?.id || 0); if (id > 0 && id !== selfId && b.status !== 'done' && b.status !== 'dropped' && !map.has(id)) map.set(id, { id, title: String(b.title || `Task #${id}`).trim(), status: String(b.status || 'waiting_on') }); }
    return [...map.values()].sort((a, b) => a.id - b.id);
  })() : [];
  const ownerActionHtml = (isOwnerPending && !archivedRev) ? (() => {
    const rawQ = cleanOwnerTxt(fullQuote), qUse = rawQ && rawQ.toLowerCase() !== String(inspected.title || '').trim().toLowerCase() ? rawQ : '';
    const cands = [['What’s needed', cleanOwnerTxt(fullNeed)], ['Context', cleanOwnerTxt(fullWhy)], ['Request', qUse], ['Latest update', cleanOwnerTxt(fullOutcome) || cleanOwnerTxt(inspected.progress)], ['Context', cleanOwnerTxt(det?.latest_context)]];
    const secs = [], seen = [];
    for (const [lbl, txt] of cands) { if (txt && !isDupW(txt, seen)) { secs.push([secs.length ? lbl : 'What’s needed', txt]); seen.push(txt); if (secs.length >= 2) break; } }
    const ctxHtml = secs.length ? secs.map(([l, m]) => lblSec(l, m)).join('') : `<div><div style="font-size:var(--t-meta);font-weight:600;color:var(--honey);margin-bottom:4px">What’s needed</div><p style="margin:0;color:var(--muted);font-size:var(--t-body);line-height:1.5">${ownerBlocked.length ? `Waiting on your review or go-ahead to unblock the ${ownerBlocked.length === 1 ? 'task' : 'tasks'} below. Reply below or click Mark done when ready.` : 'Waiting on your action. Reply below or click Mark done when finished.'}</p></div>`;
    const blkHtml = ownerBlocked.length ? `<div class="owner-blocked-list"><div style="font-size:var(--t-meta);font-weight:600;color:var(--muted);margin-bottom:6px">Blocking ${ownerBlocked.length} ${ownerBlocked.length === 1 ? 'task' : 'tasks'}</div><div style="border:1px solid var(--line);border-radius:10px;background:var(--surface);overflow:hidden">${ownerBlocked.map((b, i) => `<button type="button" class="owner-blocked-row" onclick="openPanelTask(${b.id})" style="width:100%;display:flex;align-items:center;gap:8px;padding:9px 12px;background:none;border:0${i ? ';border-top:1px solid var(--line)' : ''};color:var(--fg);cursor:pointer;text-align:left"><span style="color:var(--honey);flex:none">◷</span><span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:var(--t-body);font-weight:500">${esc(b.title)}</span><span class="v5-meta" style="flex:none">${esc(b.status === 'waiting_on' ? 'Up next' : b.status === 'working' ? 'In progress' : 'Queued')}</span></button>`).join('')}</div></div>` : '';
    const replyHtml = `<div class="owner-reply-box" style="display:grid;gap:8px;padding:12px;border:1px solid var(--line);border-radius:10px;background:var(--surface)"><textarea rows="2" placeholder="Reply, leave a decision note, or mark done…" aria-label="Reply to owner task" style="width:100%;box-sizing:border-box;padding:8px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg);font:var(--t-body) var(--sans);resize:vertical"></textarea><div style="display:flex;align-items:center;gap:8px"><span class="owner-reply-status" style="font-size:var(--t-meta);color:var(--muted);margin-right:auto"></span><button type="button" class="btn" onclick="window.__hiveSubmitOwnerTask?.(this,${inspected.id},'reply')">Send reply</button><button type="button" class="btn primary" onclick="window.__hiveSubmitOwnerTask?.(this,${inspected.id},'complete')">${ownerBlocked.length ? 'Mark done &amp; unblock' : 'Mark done'}</button></div></div>`;
    return `${ctxHtml}${blkHtml}${replyHtml}`;
  })() : '';
  const skelHtml = '<div class="task-ws-skel" aria-busy="true" aria-label="Loading outcome"><div class="task-ws-skel-line w85"></div><div class="task-ws-skel-line w100"></div><div class="task-ws-skel-line w70"></div><div class="task-ws-skel-line w92"></div></div>';
  const showSkel = Boolean(loading && stale && !isOwnerPending);
  const loadNote = isOwnerPending ? '' : (showSkel ? skelHtml
    : (failed && !det && stale) ? `<div style="display:flex;align-items:center;gap:10px"><small style="color:var(--muted)">${bodyText ? 'Couldn’t load remaining details.' : 'Couldn’t load the full outcome.'}</small><button type="button" class="btn" style="min-height:28px;padding:0 10px;font-size:var(--t-meta)" onclick="fetchPanelTaskOutcome(${inspected.id},true)">Retry</button></div>`
      : (!bodyText && !liveProgress && !activeSubs.length && !fullHtml && !fullDiff && !ownInlineDec && !srClarify ? (archivedRev ? (!showWhy && !showNeed ? `<small style="color:var(--faint)">No details recorded for this update.</small>` : '') : (isNeeds ? (!showWhy && !showNeed ? `<small style="color:var(--faint)">${hasPendingApr ? 'Waiting for your response in the approval banner above.' : (hasClarify && inspected.clarify?.options?.length ? 'Choose an option below to continue.' : 'Waiting for your reply below.')}</small>` : '') : (inspected.status === 'waiting_on' && blockingDeps.length ? '' : `<small style="color:var(--faint)">${isDone ? 'Completed with no extra details recorded.' : (inspected.status === 'working' ? 'In progress — updates will appear here.' : (inspected.status === 'waiting_on' ? 'Up next — starts automatically once its prerequisite finishes.' : (inspected.status === 'idle' ? 'Paused — resume to continue.' : 'Queued — updates will appear once work starts.')))}</small>`))) : ''));
  const timing = formatHonestTiming(inspected, det, now || Date.now(), { delegatedWorking: isDelegatedWorking });
  const timingTxt = [timing.activeText, (!isNeeds && !isDelegatedWorking && inspected.status !== 'waiting_on' && inspected.status !== 'working') ? timing.waitText : ''].filter(Boolean).join(' — ');
  const latestStepAt = steps.length ? Number(steps[steps.length - 1]?.st?.at || 0) : 0;
  const latestActivityAt = Math.max(Number(inspected.updated || 0), Number(backingSub?.updated || 0), latestStepAt);
  const agoTxt = latestActivityAt ? String(ago(now, latestActivityAt) || '').trim() : '';
  const metaLeft = [
    `<span class="task-ws-st${isDone ? ' is-done' : (isDelegatedWorking || inspected.status === 'working' ? ' is-work' : ((isNeeds || (isOwnerPending && inspected.status !== 'waiting_on')) ? ' is-wait' : ''))}">${esc(stLbl)}</span>`,
    timingTxt ? `<span>${esc(timingTxt)}</span>` : '',
    agoTxt ? `<span>${esc(agoTxt)}</span>` : '',
  ].filter(Boolean).join('');
  const listenIco = '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/></svg>';
  const listenLbl = ttsSpeaking ? 'Stop' : 'Listen', statusActLbl = (isDone || isNeeds) ? keepLbl : 'Mark done';
  const statusActAttr = (isDone || isNeeds) ? `onclick="toggleKeepUnreadTask(${inspected.id})"` : `onclick="markDone(this,${inspected.id})"`;
  const inlineActs = `<button type="button" class="task-ws-ghost${ttsSpeaking ? ' is-stop' : ''}" onclick="speakTaskOutcome(${inspected.id})" title="${ttsSpeaking ? `Stop reading aloud (${listenKey} or Esc)` : `Read this outcome out loud (${listenKey})`}">${listenIco}<span>${listenLbl}</span><span class="v5-kbd-hint">${listenKey}</span></button>`
    + `<button type="button" class="task-ws-ghost${(isDone || isNeeds) && kept && unread ? ' is-on' : ''}" ${statusActAttr}>${statusActLbl}</button>`;
  const menuActs = `<button type="button" onclick="speakTaskOutcome(${inspected.id});this.closest('details').open=false">${listenLbl}</button>`
    + `<button type="button" onclick="${(isDone || isNeeds) ? `toggleKeepUnreadTask(${inspected.id})` : `markDone(this,${inspected.id})`};this.closest('details').open=false">${statusActLbl}</button>`;
  const headActs = `<div class="task-ws-acts"><span class="task-ws-acts-inline">${inlineActs}</span><details class="ov-menu task-ws-acts-menu"><summary aria-label="Task actions">•••</summary><div class="ov-pop">${menuActs}</div></details></div>`;
  const metaRight = jumpDecisionHtml ? `<span class="task-ws-meta-r">${jumpDecisionHtml}</span>` : '';
  const bodyHtml = ownerActionHtml ? `${ownerActionHtml}${frameSec(fullHtml, archivedRev, inspected.title)}${diffSec(fullDiff)}` : `${lblSec('Context', showWhy)}${lblSec('Waiting on', showNeed)}${frameSec(fullHtml, archivedRev, inspected.title)}${liveProgHtml}${activeSubsHtml}${(!showSkel && bodyText) ? renderRichOutcomeHtml(bodyText, esc, mdOpts) : ''}${loadNote}${diffSec(fullDiff)}`;
  return `<div class="task-ws">
    <div class="task-ws-header">
      <div class="task-ws-head"><h1 class="task-ws-title">${esc(inspected.title)}</h1>${headActs}</div>
      <div class="task-ws-meta"><span class="task-ws-meta-l">${metaLeft}</span>${metaRight}</div>
      ${depHtml}
    </div>
    ${controlsHtml}
    ${newUpdateBarHtml}
    ${bodyHtml}
    ${earlierRevsHtml}
    ${inlineDecHtml}
    ${recalledHtml}
    ${stepsHtml}
    ${!isOwnerPending && fullQuote && fullQuote.trim() !== (inspected.title || '').trim() ? `<details style="margin-top:4px;border-top:1px solid var(--line);padding-top:10px"><summary style="cursor:pointer;font-size:var(--t-meta);color:var(--muted)">Original instruction</summary><div class="msg" style="margin-top:8px;font-size:var(--t-body);color:var(--muted)">${esc(fullQuote)}</div></details>` : ''}
  </div>`;
}

export function optimisticSessionTitle(raw, batch = [], folder = '') {
  const isImg = s => /\.(?:png|jpe?g|webp|gif|heic|tiff)$/i.test(String(s || '').trim());
  let fallback = '';
  for (const ln of String(raw || '').split(/\r?\n/)) {
    let t = ln.trim();
    if (!t) continue;
    if (/^attachment:/i.test(t)) {
      const k = isImg(t) ? 'Image attachment' : 'File attachment';
      if (!fallback || k === 'Image attachment') fallback = k;
      continue;
    }
    while (t.startsWith('[')) {
      const m = t.match(/^\[([^\]]+)\]\s*[-—·:\s]*/);
      if (!m) break;
      const inner = m[1].trim();
      const isAtt = /^attachment(?=$|[: #\d])/i.test(inner);
      const isTag = /^(?:image|file)(?:\s*\d+)?(?::|$)/i.test(inner);
      if (!isAtt && !isTag) break;
      const k = (/^image/i.test(inner) || isImg(inner)) ? 'Image attachment' : 'File attachment';
      if (!fallback || k === 'Image attachment') fallback = k;
      t = t.slice(m[0].length).trim();
    }
    if (t) {
      const flat = t.replace(/\s+/g, ' ');
      return flat.length <= 60 ? flat : `${flat.slice(0, 59)}…`;
    }
  }
  if (fallback) return fallback;
  if (batch?.length) return batch.some(x => x?.preview || isImg(x?.file?.name)) ? 'Image attachment' : 'File attachment';
  const seg = String(folder || '').trim().replace(/[\\/]+$/, '').split(/[\\/]/).pop() || '';
  return seg || 'New session';
}

export function createOptimisticHomeStore() {
  let seq = 0;
  const items = new Map();
  return {
    add({ draft, batch, folder, projects }) {
      const id = -(100000 + ++seq), now = Date.now();
      const f = String(folder || '').trim().replace(/[\\/]+$/, '');
      const project = f ? (projects?.find(p => p.path === f)?.slug || f.split(/[\\/]/).pop()?.toLowerCase().replace(/\s+/g, '-') || '') : '';
      const title = optimisticSessionTitle(draft, batch, f);
      const task = {
        id, title, session_title: title, status: 'working', project, mode: 'direct',
        progress: batch?.length ? 'Uploading attachments…' : 'Starting…',
        updated: now, at: now, _optimistic: true, _addedAt: now,
      };
      items.set(id, task);
      return task;
    },
    link(tempId, real) {
      items.delete(tempId);
      if (!real?.id) return null;
      const now = Date.now();
      const task = {
        ...real,
        session_title: real.session_title || real.title || '',
        status: real.status === 'open' && !real.run_at ? 'working' : (real.status || 'working'),
        progress: real.progress || 'Starting…',
        updated: real.updated || now,
        at: real.at || now,
        _addedAt: now,
      };
      items.set(task.id, task);
      return task;
    },
    remove(id) { items.delete(id); },
    merge(tasks) {
      const list = Array.isArray(tasks) ? tasks : [];
      if (!items.size) return list;
      const ids = new Set(list.map(t => t.id)), extras = [];
      const now = Date.now();
      for (const [id, t] of items) {
        if (ids.has(id) || now - (t._addedAt || 0) > (t._optimistic ? 60000 : 15000)) { items.delete(id); continue; }
        extras.push(t);
      }
      return extras.length ? [...extras, ...list] : list;
    },
  };
}

export function homePageHtml({ state, sessions, auditPlan, digestOpen, planHidAt, isBgSvc, waiting, isScheduled, fmtSchedule, sessionTitle, originPill, recent, metaLine, approvals, auditPlanHtml, ago, plural, esc, api, openChat, tick, note }) {
  const aps = state.approvals || [], agents = [], scheduled = [], now = state.now || Date.now();
  const unreadCount = ts => { const hasCk = ts.some(x => x.mode === 'checklist'); const vis = hasCk ? ts.filter(x => x.mode === 'checklist' || x.mode === 'external') : ts; return vis.reduce((n, x) => n + (isPanelTaskUnread(x) ? 1 : 0), 0); };
  const maxRecent = ts => ts.reduce((m, x) => Math.max(m, recent(x) || 0), 0);
  for (const ts of sessions) {
    const t = ts[0];
    if ((isBgSvc(t) && t.status !== 'needs') || t.status === 'dropped') continue;
    const unread = unreadCount(ts), pinned = ts.some(x => x.pinned);
    if (waiting(t) && isScheduled(t, now) && !pinned && unread === 0) scheduled.push(ts);
    else agents.push({ ts, t, unread, pinned, latest: maxRecent(ts) });
  }
  agents.sort((a, b) => b.latest - a.latest || (Number(b.t.id) || 0) - (Number(a.t.id) || 0));
  const clean = s => String(s || '').replace(/^\s*\[blocked\]\s*/i, '').replace(/\s+/g, ' ').trim();
  const when = at => at ? `<time>${ago(now, at)}</time>` : '';
  const folderSvg = '<svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 4.5A1.5 1.5 0 0 1 3.5 3h3l1.5 1.8h4.5A1.5 1.5 0 0 1 14 6.3v5.2a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5z"/></svg>';
  const projLead = t => {
    const p = String(t?.project || '').trim();
    if (!p) return '';
    return `<span style="display:inline-flex;align-items:center;gap:4px;font-weight:650;color:var(--link);flex:none;white-space:nowrap">${folderSvg}${esc(p)}<span style="color:var(--faint);font-weight:400">/</span></span>`;
  };
  const pinSvg = '<svg width="11" height="11" viewBox="0 0 16 16" fill="currentColor" style="color:var(--honey);flex:none" aria-label="Pinned"><path d="M9.828.722a.5.5 0 0 1 .354.146l4.95 4.95a.5.5 0 0 1 0 .707c-.48.48-1.072.588-1.503.588-.177 0-.335-.018-.46-.039l-3.134 3.134a6 6 0 0 1 .16 1.013c.046.702-.032 1.687-.72 2.375a.5.5 0 0 1-.707 0l-2.829-2.828-3.182 3.182c-.195.195-1.219.902-1.414.707s.512-1.22.707-1.414l3.182-3.182-2.828-2.829a.5.5 0 0 1 0-.707c.688-.688 1.673-.767 2.375-.72a6 6 0 0 1 1.013.16l3.134-3.133a3 3 0 0 1-.04-.461c0-.43.108-1.022.589-1.503a.5.5 0 0 1 .353-.146"/></svg>';
  const agent = ({ t, unread, pinned, latest }) => {
    const title = sessionTitle(t) || t.title || '', isN = t.status === 'needs', isW = t.status === 'working', isUp = t.status === 'waiting_on';
    const nSub = clean(t.clarify?.question || t.need || t.why || ''), subSt = isN ? ' style="white-space:normal;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden"' : '';
    const context = isN
      ? (nSub.toLowerCase() === title.trim().toLowerCase() ? '' : nSub)
      : (isW ? [t.progress, t.title] : [t.outcome, t.progress, t.last_log, t.title]).map(clean).find(x => x && x !== title && !x.startsWith(title)) || '';
    const lead = (pinned ? pinSvg : '') + (isW ? '<i class="spin"></i>' : isN ? '<i class="priority"></i>' : isUp ? '<span style="color:var(--muted);font-size:var(--t-meta);flex:none" aria-hidden="true">◷</span>' : '');
    const upNext = isUp ? '<i class="badge">Up next</i>' : '';
    const unreadBadge = unread > 0 ? `<i class="badge warn">${unread} unread</i>` : '';
    const clickAttr = t._optimistic ? ' aria-busy="true"' : ` onclick="openChat(${t.id})"`;
    return `<button class="agent ${esc(t.status)}"${clickAttr}><span>${lead}${projLead(t)}<b>${esc(title)}</b>${upNext}${unreadBadge}${originPill(t)}${when(latest)}</span>${context && context !== title ? `<small${subSt}>${esc(context)}</small>` : ''}</button>`;
  };
  const digestRow = ([t]) => `<div class="row session"><button onclick="openChat(${t.id})"><span class="session-head">${projLead(t)}<strong>${esc(sessionTitle(t))}</strong>${originPill(t)}<i class="pill working">${esc(fmtSchedule(t, now))}</i>${when(recent(t))}</span><small style="color:var(--faint)">${esc(metaLine(t))}</small></button>`
    + `<details class="ov-menu"><summary aria-label="Session actions">•••</summary><div class="ov-pop"><button type="button" onclick="resumeTask(${t.id});this.closest('details').open=false">Run now</button><button type="button" onclick="closeSession(this,${t.id})">Mark done</button></div></details></div>`;
  const digest = !scheduled.length ? '' : `<details class="digest"${digestOpen ? ' open' : ''}><summary onclick="digestOpen=!this.parentNode.open"><span>${scheduled.length} scheduled</span><span class="end" style="display:inline-flex;align-items:center;gap:5px">Digest <i style="display:inline-flex"><svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 4.5 6 8l3.5-3.5"/></svg></i></span></summary>`
    + `<div class="label">Scheduled</div><div class="card">${scheduled.map(ts => digestRow(ts)).join('')}</div></details>`;
  const ao = (state.always_on_agents || []).map(a => {
    const meta = [a.last_run_at > 0 ? `Last ${ago(now, a.last_run_at)}` : 'Active', a.pending_events > 0 ? `${a.pending_events} queued` : '', a.open_gaps > 0 ? plural(a.open_gaps, 'open gap') : '', a.summary || ''].filter(Boolean).join(' — ');
    const sug = a.open_decisions > 0 ? `<i class="badge warn">${plural(a.open_decisions, 'suggestion')}</i>` : '';
    const click = a.id === 'orchestrator' ? 'openOrchestrator()' : (a.active_task_id > 0 ? `openChat(${a.active_task_id})` : `openAlwaysOn('a:${esc(a.id)}','${esc(a.name)}')`);
    const stEl = a.status === 'paused' ? `<i class="pill">${esc(a.status_label || a.status)}</i>` : `<small style="color:var(--good);flex:none">${esc(a.status_label || a.status)}</small>`;
    return `<div class="row session" style="padding:10px 16px"><button type="button" onclick="${click}"><span class="session-head"><strong>${esc(a.name)}</strong>${stEl}${sug}</span><small>${esc(meta)}</small></button><small style="color:var(--faint)">›</small></div>`;
  }).join('');
  const specs = Array.isArray(state.specialists) ? state.specialists.filter(x => x && x.title) : [];
  if (typeof globalThis !== 'undefined' && api && openChat && tick) {
    globalThis.__hiveSpecs = specs;
    globalThis.summonSpecialist = async idx => {
      const sp = (globalThis.__hiveSpecs || [])[idx]; if (!sp) return;
      try {
        if (sp.task_id > 0) { openChat(sp.task_id); if (sp.id > 0) { await api(`/api/specialists/${sp.id}/state`, { status: 'active', task_id: sp.task_id }); await tick(); } return; }
        const r = await api('/api/tasks', { title: sp.title, quote: sp.prompt || sp.description || sp.title, mode: 'specialist' });
        if (r?.id > 0) { if (sp.id > 0) await api(`/api/specialists/${sp.id}/state`, { status: 'active', task_id: r.id }); await tick(); openChat(r.id); }
      } catch (e) { if (note) note(e.message || 'Could not summon specialist'); }
    };
    globalThis.setSpecialistState = async (id, status) => { if (!id) return; try { await api(`/api/specialists/${id}/state`, { status }); await tick(); } catch (e) { if (note) note(e.message || 'Could not update specialist'); } };
  }
  const specAct = specs.filter(x => x.status === 'active').length, specDorm = specs.length - specAct;
  const specSum = [specAct ? `${specAct} active` : '', specDorm ? `${specDorm} dormant` : ''].filter(Boolean).join(', ') || `${specs.length} available`;
  const specRows = specs.map((sp, i) => {
    const act = sp.status === 'active', sub = sp.description || (sp.projects || []).join(', ');
    const menu = `<details class="ov-menu"><summary aria-label="Specialist actions">•••</summary><div class="ov-pop"><button type="button" onclick="summonSpecialist(${i});this.closest('details').open=false">${sp.task_id > 0 ? 'Open session' : 'Summon'}</button>${sp.id > 0 && act ? `<button type="button" onclick="setSpecialistState(${sp.id},'dormant');this.closest('details').open=false">Mark dormant</button>` : ''}${sp.id > 0 ? `<button type="button" class="danger" onclick="setSpecialistState(${sp.id},'archived');this.closest('details').open=false">Archive</button>` : ''}</div></details>`;
    return `<div class="row session" style="padding:10px 16px"><button type="button" onclick="summonSpecialist(${i})"><span class="session-head"><strong>${esc(sp.title)}</strong><i class="pill ${act ? 'working' : ''}">${act ? 'Active' : 'Dormant'}</i>${sp.last_used_at > 0 ? when(sp.last_used_at) : ''}</span>${sub ? `<small>${esc(sub)}</small>` : ''}</button>${menu}</div>`;
  }).join('');
  const specialistsBox = !specs.length ? '' : `<details class="digest"${globalThis.__hiveSpecOpen ? ' open' : ''}><summary onclick="window.__hiveSpecOpen=!this.parentNode.open"><span>${esc(specSum)}</span><span class="end" style="display:inline-flex;align-items:center;gap:5px">Specialists <i style="display:inline-flex"><svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 4.5 6 8l3.5-3.5"/></svg></i></span></summary><div class="card">${specRows}</div></details>`;
  return (auditPlan ? auditPlanHtml(auditPlan, esc) : '')
    + (aps.length ? approvals(aps, true) : '')
    + (agents.length ? `<div class="label">Agents</div>${agents.map(agent).join('')}` : '')
    + (ao ? `<div class="label">Always-On Agents</div><div class="card">${ao}</div>` : '')
    + (aps.length || agents.length || ao || specs.length || auditPlan ? '' : '<p class="empty-note">No active tasks</p>') + specialistsBox + digest;
}

export function subRailInnerHtml({ openSub, pTasks, subagents, activeTab, both, title, taskBadge, badgeCnt, unreadTasks, activeTasks, openPanelTaskId, taskFilter = 'all', focusMode = false, pt, stepInfo, now = Date.now(), ago, esc }) {
  const hideBtn = `<button type="button" class="btn end" style="min-height:26px;padding:0 8px;font-size:var(--t-meta)" onclick="toggleSubRail(false)" title="Collapse panel">‹ Hide</button>`;
  if (openSub) {
    const body = openSub.loading ? '<small style="color:var(--faint)">Loading subagent history…</small>' : openSub.rows.length
      ? openSub.rows.map(r => r.who === 'owner' ? `<div class="msg me"><div>${esc(r.text)}</div></div>` : r.who === 'tool' ? `<div class="step">${esc(stepInfo(r).label)}</div>` : `<div class="msg"><div class="who">${esc(openSub.name || 'Subagent')}</div>${renderRichOutcomeHtml(r.text, esc)}</div>`).join('')
      : '<small style="color:var(--faint)">No recorded messages for this subagent yet.</small>';
    return `<div id="sub-rail-head"><button type="button" class="btn" style="min-height:26px;padding:0 8px;font-size:var(--t-meta)" onclick="closeSubHistory()">‹ Subagents</button><span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(openSub.name || 'Subagent')}</span>${hideBtn}</div><div id="sub-rail-body">${body}</div>`;
  }
  const pM = pt?.agent_model || '', pE = pt?.agent_effort || '', pD = pt?.device || '';
  const isGen = x => /^(|completed|inprogress|in_progress|running|working|done|pending|closed)$/i.test(String(x || '').trim());
  const headLeft = both
    ? `<div class="rail-tabs"><button type="button" class="${activeTab === 'tasks' ? 'on' : ''}" onclick="setSubRailTab('tasks')">Tasks<b${unreadTasks.length ? ' style="background:var(--honey);color:var(--ink)"' : ''}>${taskBadge}</b></button><button type="button" class="${activeTab === 'subagents' ? 'on' : ''}" onclick="setSubRailTab('subagents')">Subagents<b>${subagents.length}</b></button></div>`
    : `<span>${title}</span><span class="count">${badgeCnt}</span>`;
  const agentTasks = focusMode ? pTasks.filter(x => x.assignee !== 'owner') : pTasks;
  const shown = taskFilter === 'unread' ? agentTasks.filter(isPanelTaskUnread) : agentTasks;
  const filterRow = activeTab === 'tasks' ? `<div class="sub-filter-bar"><button type="button" class="tab${taskFilter === 'all' ? ' on' : ''}" style="min-height:22px;padding:0 8px;font-size:var(--t-meta)" onclick="setTaskRailFilter('all')">All</button><button type="button" class="tab${taskFilter === 'unread' ? ' on' : ''}" style="min-height:22px;padding:0 8px;font-size:var(--t-meta)" onclick="setTaskRailFilter('unread')">Unread${unreadTasks.length ? ` <b style="color:var(--honey);margin-left:3px">${unreadTasks.length}</b>` : ''}</button>${activeTasks.length ? `<span style="margin-left:auto;color:var(--faint)">${activeTasks.length} active</span>` : ''}</div>` : '';
  // Email-style thread grouping with concise live hints for active/blocked/prerequisite rows only.
  const fmtMins = m => m < 60 ? `${m}m` : (m % 60 > 0 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${Math.floor(m / 60)}h`);
  const workingHint = x => {
    if (x.status !== 'working') return '';
    const clean = String(x.progress || '').replace(/^\s*\[(?:working|running|in[\s_-]*progress)\]\s*/i, '').replace(/\s+/g, ' ').trim();
    const generic = /^(?:working|running|in[\s_-]*progress|started|starting|active|processing|busy|open|pending|queued)(?:\.{1,3}|…)?$/i.test(clean);
    if (clean && !generic && clean.toLowerCase() !== String(x.title || '').trim().toLowerCase()) return clean;
    const refNow = Number(now) > 0 ? Number(now) : Date.now();
    const started = Number(x.started_at || 0), rawAct = x.active_mins != null ? Math.round(Number(x.active_mins)) : (x.active_ms > 0 ? Math.floor(x.active_ms / 60000) : (started > 0 ? Math.floor(Math.max(0, refNow - started) / 60000) : 0));
    const estMins = Math.max(0, Math.floor(Number(x.estimated_mins || 0)));
    if (rawAct > 0 && estMins > 0) return `Active ${fmtMins(rawAct)} / ~${fmtMins(estMins)}`;
    if (rawAct > 0) return `Active ${fmtMins(rawAct)}`;
    if (estMins > 0) return `Working (~${fmtMins(estMins)})`;
    return 'Working…';
  };
  const needsHint = x => {
    if (x.status !== 'needs') return '';
    const raw = [x.clarify?.question, x.need, x.why].map(v => String(v || '').replace(/^\s*\[blocked\]\s*/i, '').trim()).find(Boolean) || '';
    if (!x.has_pending_approval && !raw) return '';
    const label = isNeedsError(x) ? 'Needs attention' : (x.has_pending_approval ? 'Approval needed' : 'Waiting for you');
    const lowTitle = String(x.title || '').trim().toLowerCase();
    if (lowTitle.includes(label.toLowerCase()) || lowTitle.startsWith('waiting for ')) return '';
    return label;
  };
  const hintCss = 'display:block;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-variant-numeric:tabular-nums;';
  const renderTaskRow = (x, threadCount = 1, threadKey = 0, expanded = false) => {
    const isDone = x.status === 'done', isNeeds = x.status === 'needs', isWorking = x.status === 'working', isWaitingOn = x.status === 'waiting_on', needsErr = isNeeds && isNeedsError(x), unread = isPanelTaskUnread(x), on = Number(x.id) === openPanelTaskId;
    const unmet = parseDependsOn(x).map(did => pTasks.find(t => Number(t.id) === did && t.status !== 'done')).filter(Boolean);
    const lead = isWorking
      ? '<i class="spin" style="width:11px;height:11px;flex:none;margin-top:3px"></i>'
      : isNeeds
        ? `<span style="color:${needsErr ? 'var(--alert)' : 'var(--honey)'};font-size:var(--t-meta);font-weight:700;flex:none">!</span>`
        : unread
          ? '<i style="width:7px;height:7px;border-radius:50%;background:var(--honey);flex:none;margin-top:5px"></i>'
          : (isWaitingOn || (unmet.length && !isDone))
            ? '<span style="color:var(--muted);font-size:var(--t-meta);flex:none">◷</span>'
            : (isDone ? '<span style="color:var(--good);font-size:var(--t-meta);flex:none">✓</span>' : '<span style="color:var(--faint);font-size:var(--t-meta);flex:none">○</span>');
    const workTxt = isWorking ? workingHint(x) : '', needTxt = (!isWorking && !unmet.length && isNeeds) ? needsHint(x) : '';
    const subNote = workTxt
      ? `<small style="${hintCss}color:color-mix(in srgb,var(--honey) 85%,var(--muted))">${esc(workTxt)}</small>`
      : (!isWorking && !isDone && unmet.length)
        ? `<small style="${hintCss}color:var(--honey)">After ${esc(unmet[0].title)}${unmet.length > 1 ? ` +${unmet.length - 1}` : ''}</small>`
        : needTxt
          ? `<small style="${hintCss}color:${needsErr ? 'var(--alert)' : 'color-mix(in srgb,var(--honey) 85%,var(--muted))'}">${esc(needTxt)}</small>`
          : '';
    const whenHtml = (x.updated && ago) ? `<small style="color:${on ? 'var(--honey)' : 'var(--faint)'};flex:none;white-space:nowrap;font-size:var(--t-meta)">${esc(ago(now, x.updated))}</small>` : '';
    const cntBtn = threadCount > 1 ? `<span role="button" tabindex="0" class="badge" style="cursor:pointer" onclick="event.stopPropagation();toggleTaskThread(${threadKey})" title="Expand thread">${threadCount} ${expanded ? '⌄' : '›'}</span>` : '';
    const rowStyle = isWorking && !on && !unread ? ' style="border-color:color-mix(in srgb,var(--honey) 35%,var(--line))"' : '';
    return `<button type="button" class="rail-task${isDone && !unread ? ' done' : ''}${unread ? ' unread' : ''}${on ? ' on' : ''}"${rowStyle} onclick="openPanelTask(${x.id})">${lead}<span class="rt-body"><div style="display:flex;align-items:baseline;gap:6px"><strong style="flex:1">${esc(x.title)}</strong>${cntBtn}${whenHtml}</div>${subNote}</span></button>`;
  };
  const bodyHtml = activeTab === 'tasks'
    ? (shown.length ? (taskFilter === 'unread' ? shown.map(x => renderTaskRow(x, 1, x.id, false)).join('') : (() => {
        const openThreads = globalThis.window?.__hiveOpenThreads || new Set();
        const groups = new Map(), order = [];
        for (const x of shown) {
          const rk = Number(x.thread_root_id || 0) || Number(x.follows_up_id || 0) || Number(x.id);
          if (!groups.has(rk)) { groups.set(rk, []); order.push(rk); }
          groups.get(rk).push(x);
        }
        return order.map(rk => {
          const items = groups.get(rk);
          if (items.length <= 1) return renderTaskRow(items[0], 1, rk, false);
          const newest = items[0], older = items.slice(1);
          const exp = openThreads.has(rk) || older.some(o => Number(o.id) === openPanelTaskId || isPanelTaskUnread(o));
          return renderTaskRow(newest, items.length, rk, exp) + (exp ? `<div class="rail-thread-kids">${older.map(o => renderTaskRow(o, 1, rk, false)).join('')}</div>` : '');
        }).join('');
      })()) : `<small style="color:var(--faint);padding:12px 4px;display:block">${taskFilter === 'unread' ? 'All caught up — no unread tasks.' : 'No tasks yet.'}</small>`)
    : subagents.map((s, i) => {
        const dm = s.model && s.model !== pM ? s.model : '', de = s.effort && s.effort !== pE ? (s.effort === 'xhigh' ? 'Extra high' : s.effort) : '', dd = s.device && s.device !== pD ? s.device : '';
        const live = [s.activity, s.summary, s.prompt].find(x => !isGen(x)) || (s.status === 'done' ? 'Finished' : 'Working…');
        return `<div class="sub-card" style="cursor:pointer" onclick="openSubagentHistory(${i})"><div class="sub-card-top"><strong>${esc(s.name || 'Subagent')}</strong>${s.status && s.status !== 'done' ? `<i class="pill ${esc(s.status)}">${esc(s.status)}</i>` : ''}<small class="end" style="color:var(--faint)">›</small></div><small>${esc(live.slice(0, 180))}</small>${dm || de || dd ? `<div class="sub-card-top">${dm ? `<i class="badge">${esc(dm)}</i>` : ''}${de ? `<i class="badge">${esc(de)}</i>` : ''}${dd ? `<i class="badge">${esc(dd)}</i>` : ''}</div>` : ''}</div>`;
      }).join('');
  return `<div id="sub-rail-head">${headLeft}${hideBtn}</div>${filterRow}<div id="sub-rail-body">${bodyHtml}</div>`;
}

export const taskRunAt = t => {
  const direct = Number(t?.run_at || t?.resume_at || 0);
  if (direct > 0) return direct;
  const m = `${t?.progress || ''} ${t?.need || ''}`.match(/\b(?:in|after)\s+(\d+)\s*m\b/i);
  return m && t?.updated ? Number(t.updated) + Number(m[1]) * 60000 : 0;
};
export const isScheduled = (t, pending, now) => {
  if (!t || !pending.includes(t.status)) return false;
  if (t.status === 'queued' && Number(t.run_at || t.resume_at || 0) > now) return true;
  const p = `${t.progress || ''} ${t.need || ''}`;
  return /\[scheduled\]/i.test(p) || (t.status === 'queued' && /\b(?:auto-retrying|auto-resuming|queued on always-on)/i.test(p));
};
export const fmtSchedule = (t, now) => {
  const at = taskRunAt(t), p = String(t?.progress || '').replace(/^\[(?:scheduled|queued)\]\s*/i, '').trim();
  const rep = p.match(/repeats every [^)·]+/i)?.[0] || '';
  if (at > now) {
    const d = new Date(at), tm = d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
    const w = d.toDateString() === new Date(now).toDateString() ? `Runs ${tm}` : `Runs ${d.toLocaleDateString([], { month: 'short', day: 'numeric' })}, ${tm}`;
    return rep ? `${w} (${rep})` : w;
  }
  return p || 'Scheduled';
};

export function showQuoteDialog(text, esc) {
  const clean = String(text || '').trim(); if (!clean) return;
  const d = document.createElement('dialog');
  d.style.cssText = 'max-width:560px;width:92vw;max-height:70vh;border:1px solid var(--line-strong);border-radius:14px;background:var(--surface);color:var(--fg);padding:18px';
  d.innerHTML = `<div style="font-size:var(--t-meta);font-weight:600;color:var(--honey);margin-bottom:8px">Quoted text</div><div style="white-space:pre-wrap;overflow-wrap:anywhere;font-size:var(--t-body);line-height:1.5;max-height:56vh;overflow:auto">${esc(clean)}</div>`;
  d.onclick = e => { if (e.target === d) { e.preventDefault(); e.stopPropagation(); d.close(); } }; d.onclose = () => d.remove(); document.body.append(d); d.showModal();
}

export function showSingleKbDialog(tab, title, esc, focus = '') {
  const d = document.createElement('dialog');
  d.style.cssText = 'max-width:920px;width:94vw;height:82vh;border:1px solid var(--line-strong);border-radius:16px;background:var(--bg);color:var(--fg);padding:0;overflow:hidden';
  const f = focus ? `&focus=${encodeURIComponent(focus)}` : '';
  d.innerHTML = `<div style="display:flex;align-items:center;gap:10px;padding:11px 16px;background:var(--surface);border-bottom:1px solid var(--line)"><strong style="font-size:var(--t-sub);flex:1">${esc(title || 'Details')}</strong><button type="button" class="btn" style="min-height:28px" onclick="this.closest('dialog').close()">Done</button></div><iframe src="/api/knowledge/view?tab=${encodeURIComponent(tab)}&chrome=single${f}" style="width:100%;height:calc(100% - 51px);border:0;background:var(--bg)"></iframe>`;
  d.onclick = e => { if (e.target === d) { e.preventDefault(); e.stopPropagation(); d.close(); } }; d.onclose = () => d.remove(); document.body.append(d); d.showModal();
}

export function showAddonDetailDialog(slug, market, apps, esc) {
  const a = (market || []).find(x => x.slug === slug) || (apps || []).find(x => x.slug === slug); if (!a) return;
  const have = (apps || []).some(x => x.slug === slug);
  const d = document.createElement('dialog'); d.style.cssText = 'max-width:600px;width:92vw;border:1px solid var(--line-strong);border-radius:16px;background:var(--surface);color:var(--fg);padding:20px';
  d.innerHTML = `<div style="display:flex;align-items:center;gap:10px;margin-bottom:12px">${appIconSvg(a.slug)}<strong style="font-size:var(--t-title);flex:1">${esc(a.title || a.slug)}</strong>${have ? `<a class="btn primary" style="min-height:32px" href="/app/${esc(a.slug)}" target="_blank">Open</a>` : `<button class="btn primary" style="min-height:32px" data-slug="${esc(a.slug)}" onclick="installAddon(this);this.closest('dialog').close()">Install</button>`}<button class="btn" style="border-color:var(--line-strong)" onclick="this.closest('dialog').close()">Done</button></div>${a.description ? `<p style="color:var(--muted);line-height:1.5;margin:0 0 12px">${esc(a.description)}</p>` : ''}${enginesHtml(a, esc)}${Array.isArray(a.how_to_use) && a.how_to_use.length ? `<div style="margin-top:12px"><strong style="font-size:var(--t-body)">How to use</strong><ol style="margin:6px 0 0;padding-left:18px;color:var(--muted);line-height:1.55">${a.how_to_use.map(s => `<li>${esc(s)}</li>`).join('')}</ol></div>` : ''}`;
  d.onclick = e => { if (e.target === d) { e.preventDefault(); e.stopPropagation(); d.close(); } }; d.onclose = () => d.remove(); document.body.append(d); d.showModal();
}

export async function showAutopilotDialog({ api, esc, note }) {
  const d = document.createElement('dialog');
  d.style.cssText = 'max-width:780px;width:94vw;max-height:92vh;border:1px solid var(--line-strong);border-radius:16px;background:var(--bg);color:var(--fg);padding:0;overflow:hidden';
  d.innerHTML = `<div style="display:flex;align-items:center;gap:10px;padding:11px 18px;background:var(--surface);border-bottom:1px solid var(--line)"><strong style="font-size:var(--t-sub);flex:1">Autopilot &amp; Device Management</strong><button type="button" class="btn" style="min-height:28px" onclick="this.closest('dialog').close()">Done</button></div><div id="ap-body" style="padding:14px 18px;overflow:auto;max-height:calc(92vh - 50px);display:grid;gap:10px"><small style="color:var(--muted)">Loading Autopilot status…</small></div>`;
  d.onclick = e => { if (e.target === d) { e.preventDefault(); e.stopPropagation(); d.close(); } }; d.onclose = () => d.remove(); document.body.append(d); d.showModal();
  const [st, lan] = await Promise.all([
    api('/api/autopilot/status').catch(() => null),
    api('/api/lan/status').catch(() => null),
  ]);
  const body = d.querySelector('#ap-body');
  if (!st) { body.innerHTML = '<small style="color:var(--alert)">Couldn’t load Autopilot status.</small>'; return; }
  const cfg = st.config || {}, crx = st.crx, devs = st.devices || [], guide = st.supervision_guide || {};
  const lanUrl = lan?.direct_urls?.[0] || '';
  const tierRow = (title, tag, tagCls, bullets, limit, last) => `<div style="padding:9px 14px${last ? '' : ';border-bottom:1px solid var(--line)'}"><div style="display:flex;align-items:center;gap:8px;margin-bottom:4px"><strong style="font-size:var(--t-body)">${esc(title)}</strong><i class="pill ${tagCls}">${esc(tag)}</i></div><ul style="margin:0;padding-left:18px;color:var(--muted);font-size:var(--t-meta);line-height:1.45">${bullets.map(b => `<li>${esc(b)}</li>`).join('')}</ul>${limit ? `<div style="margin-top:4px;font-size:var(--t-meta);color:var(--faint)">${esc(limit)}</div>` : ''}</div>`;
  body.innerHTML = `
    <div style="font-size:var(--t-meta);font-weight:600;color:var(--faint)">Supervision &amp; Autopilot Benefits</div>
    <div style="background:var(--surface);border:1px solid var(--line);border-radius:12px;overflow:hidden">
      ${tierRow(guide.tier1_default?.title || 'Standard Hive (Default)', 'Zero Wipe', 'done', [guide.tier1_default?.summary || 'Drag Hive.app to Applications and open. No MDM required.'], '', false)}
      ${tierRow(guide.mac_autopilot?.title || 'Mac Autopilot (1 Double-Click)', 'Zero Wipe', 'done', guide.mac_autopilot?.benefits || [], guide.mac_autopilot?.limits?.[0] || '', false)}
      ${tierRow(guide.ios_supervised?.title || 'Supervised iPhone / iPad (Optional)', '1-Time Backup & Restore', 'working', guide.ios_supervised?.benefits || [], guide.ios_supervised?.limits?.[0] || '', true)}
    </div>
    <div style="font-size:var(--t-meta);font-weight:600;color:var(--faint)">Self-Hosted Configuration (Zero Cloudflare)</div>
    <div style="background:var(--surface);border:1px solid var(--line);border-radius:12px;padding:12px 14px;display:grid;gap:9px">
      <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
        <label style="display:grid;gap:4px;font-size:var(--t-meta);color:var(--muted)">Server Hostname<input id="ap-host" autofocus value="${esc(cfg.server_host || '')}" placeholder="hive.yourdomain.com" style="height:32px;padding:0 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg);font:var(--t-meta) var(--mono)"></label>
        <label style="display:grid;gap:4px;font-size:var(--t-meta);color:var(--muted)">Apple Developer Team ID<input id="ap-team" value="${esc(cfg.team_id || '')}" placeholder="Optional 10-char Team ID" style="height:32px;padding:0 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg);font:var(--t-meta) var(--mono)"></label>
      </div>
      <div style="display:flex;gap:14px;flex-wrap:wrap;font-size:var(--t-meta);color:var(--muted)">
        <label style="display:flex;align-items:center;gap:6px;cursor:pointer"><input type="checkbox" id="ap-santa" ${cfg.santa_enabled ? 'checked' : ''}>Santa Guardrails (FAA + CEL)</label>
        <label style="display:flex;align-items:center;gap:6px;cursor:pointer"><input type="checkbox" id="ap-gen" ${cfg.santa_auto_allow_generated !== false ? 'checked' : ''}>Auto-allow generated Mac apps</label>
        <label style="display:flex;align-items:center;gap:6px;cursor:pointer"><input type="checkbox" id="ap-ext" ${cfg.browser_forcelist !== false ? 'checked' : ''}>Force CRX3 in Chrome/Brave/Edge</label>
      </div>
      <div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;padding-top:2px">
        <button type="button" class="btn primary" id="ap-save">Save Config</button>
        <a class="btn" href="/api/autopilot/profile/macos.mobileconfig" download="Hive-Autopilot-macOS.mobileconfig">Download Mac Profile</a>
        <a class="btn" href="/api/autopilot/profile/ios.mobileconfig" download="Hive-Autopilot-iOS.mobileconfig">iOS Profile</a>
        <a class="btn" href="/api/autopilot/profile/windows.ps1" download="Hive-Browser-Extension-Policy.ps1">Windows Policy</a>
      </div>
    </div>
    <div style="background:var(--surface);border:1px solid var(--line);border-radius:12px;padding:10px 14px;display:flex;flex-wrap:wrap;gap:12px;align-items:center;font-size:var(--t-meta);color:var(--muted)">
      <span><strong style="color:var(--fg)">Devices:</strong> ${devs.length}</span>
      <span><strong style="color:var(--fg)">CRX3 ID:</strong> <code style="font-family:var(--mono);font-size:var(--t-meta)">${esc(crx?.ext_id || 'ready')}</code></span>
      <span><strong style="color:var(--fg)">Root Helper:</strong> ${st.rootd_installed ? 'Active' : 'Optional'}</span>
      ${lanUrl ? `<span style="margin-left:auto"><strong style="color:var(--fg)">LAN Direct:</strong> <code style="font-family:var(--mono);font-size:var(--t-meta);color:var(--good)">${esc(lanUrl)}</code></span>` : ''}
    </div>`;
  body.querySelector('#ap-host')?.focus();
  body.querySelector('#ap-save').onclick = async e => {
    const btn = e.currentTarget; btn.disabled = true;
    try {
      await api('/api/autopilot/config', {
        enabled: true,
        server_host: body.querySelector('#ap-host').value.trim(),
        team_id: body.querySelector('#ap-team').value.trim(),
        santa_enabled: body.querySelector('#ap-santa').checked,
        santa_auto_allow_generated: body.querySelector('#ap-gen').checked,
        browser_forcelist: body.querySelector('#ap-ext').checked,
      });
      note('Saved Autopilot configuration.');
    } catch (err) { alert(err.message); }
    btn.disabled = false;
  };
}

export function showGenerateMacAppDialog({ api, esc, note }) {
  let tpl = 'utility';
  const d = document.createElement('dialog');
  d.style.cssText = 'max-width:520px;width:92vw;border:1px solid var(--line-strong);border-radius:16px;background:var(--surface);color:var(--fg);padding:20px';
  const renderTpls = () => [['utility', 'Utility'], ['timer', 'Timer'], ['scratchpad', 'Scratchpad']]
    .map(([k, l]) => `<button type="button" class="tab${tpl === k ? ' on' : ''}" data-tpl="${k}" style="min-height:28px;padding:0 12px">${l}</button>`).join('');
  d.innerHTML = `<div style="display:flex;align-items:center;gap:10px;margin-bottom:14px"><strong style="font-size:var(--t-sub);flex:1">Generate Native Mac App</strong><button type="button" class="btn" style="min-height:28px" onclick="this.closest('dialog').close()">Done</button></div>
    <div style="display:grid;gap:12px">
      <label style="display:grid;gap:4px;font-size:var(--t-meta);color:var(--muted)">App Name<input id="gm-name" autofocus placeholder="Focus Timer, Reading Tracker, Classroom Quiz…" style="height:36px;padding:0 11px;border-radius:9px;border:1px solid var(--line);background:var(--bg);color:var(--fg);font:var(--t-body) var(--sans)"></label>
      <div><div style="font-size:var(--t-meta);color:var(--muted);margin-bottom:6px">Template</div><div id="gm-tpls" class="tabs" style="display:inline-flex;background:var(--bg);padding:2px;border-radius:9px;border:1px solid var(--line);gap:2px">${renderTpls()}</div></div>
      <label style="display:grid;gap:4px;font-size:var(--t-meta);color:var(--muted)">What should it do?<textarea id="gm-sum" rows="3" placeholder="Optional description — compiled into a native dark-mode SwiftUI .app in ~/Applications/" style="padding:9px 11px;border-radius:9px;border:1px solid var(--line);background:var(--bg);color:var(--fg);font:var(--t-body) var(--sans);resize:vertical"></textarea></label>
      <div id="gm-out" style="font-size:var(--t-meta);color:var(--muted)"></div>
      <div style="display:flex;justify-content:flex-end;gap:8px"><button type="button" class="btn primary" id="gm-go">Generate &amp; Launch .app</button></div>
    </div>`;
  d.onclick = e => { if (e.target === d) { e.preventDefault(); e.stopPropagation(); d.close(); } }; d.onclose = () => d.remove(); document.body.append(d); d.showModal();
  const wireTpls = () => d.querySelectorAll('#gm-tpls button').forEach(b => b.onclick = () => { tpl = b.dataset.tpl; d.querySelector('#gm-tpls').innerHTML = renderTpls(); wireTpls(); });
  wireTpls();
  d.querySelector('#gm-go').onclick = async e => {
    const name = d.querySelector('#gm-name').value.trim(), summary = d.querySelector('#gm-sum').value.trim(), out = d.querySelector('#gm-out');
    if (!name) { out.innerHTML = '<span style="color:var(--alert)">Enter an app name first.</span>'; return; }
    const btn = e.currentTarget; btn.disabled = true; out.textContent = 'Compiling SwiftUI .app on your Mac…';
    try {
      const r = await api('/api/apps/generate-mac', { name, summary, template: tpl, launch: true });
      const app = r.app || {};
      out.innerHTML = `<span style="color:var(--good)">Built &amp; launched ${esc(app.app_path || name)}${r.santa_allowlisted ? ' (Santa allowlisted)' : ''}</span>`;
      note(`Generated ${name}.app`);
    } catch (err) {
      out.innerHTML = `<span style="color:var(--alert)">${esc(err.message)}</span>`;
    }
    btn.disabled = false;
  };
}

export async function captureMicWav({ voiceWav, isCurrent, setStop, setState }) {
  const ctx = new AudioContext(), blocks = [];
  let stream, processor;
  try {
    await ctx.resume();
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    if (!isCurrent()) return;
    processor = ctx.createScriptProcessor(2048, 1, 1);
    processor.onaudioprocess = e => blocks.push(e.inputBuffer.getChannelData(0).slice());
    ctx.createMediaStreamSource(stream).connect(processor).connect(ctx.destination);
    const stopped = new Promise(resolve => { setStop(resolve); });
    stream.getAudioTracks()[0].onended = () => setStop(null, true);
    setState('Stop dictation');
    if (!await stopped) return;
  } finally {
    setStop(null);
    stream?.getTracks().forEach(track => track.stop());
    processor?.disconnect();
    ctx.close().catch(() => {});
  }
  setState('Transcribing…', true);
  return voiceWav(blocks, ctx.sampleRate);
}

const PENDING_WS_KEY = 'hive.pending_view_state';
const pendingWsSeq = {};
const flushingWs = new Set();
function deepMergeObj(base, patch) {
  const out = { ...(base || {}) };
  for (const [k, v] of Object.entries(patch || {})) {
    out[k] = (v && typeof v === 'object' && !Array.isArray(v) && out[k] && typeof out[k] === 'object' && !Array.isArray(out[k]))
      ? deepMergeObj(out[k], v) : v;
  }
  return out;
}
function readPendingWs() { try { return JSON.parse(localStorage.getItem(PENDING_WS_KEY) || '{}') || {}; } catch { return {}; } }
function writePendingWs(map) { try { localStorage.setItem(PENDING_WS_KEY, JSON.stringify(map)); } catch {} }
export function queuePendingViewState(tid, patch) {
  if (!tid || !patch || typeof patch !== 'object') return;
  const k = String(tid), map = readPendingWs();
  map[k] = deepMergeObj(map[k], patch);
  pendingWsSeq[k] = (pendingWsSeq[k] || 0) + 1;
  writePendingWs(map);
}
export async function flushPendingViewState(api, onlyTid) {
  const map = readPendingWs(), keys = onlyTid ? [String(onlyTid)] : Object.keys(map);
  for (const k of keys) {
    const payload = map[k];
    if (!payload || !Object.keys(payload).length || flushingWs.has(k)) continue;
    const seq = pendingWsSeq[k] || 0;
    flushingWs.add(k);
    try {
      await api(`/api/tasks/${k}/state`, payload, 'POST', { idempotent: true });
      const latest = readPendingWs();
      if ((pendingWsSeq[k] || 0) === seq) { delete latest[k]; writePendingWs(latest); }
      else { flushingWs.delete(k); await flushPendingViewState(api, k); continue; }
    } catch {}
    flushingWs.delete(k);
  }
}

export function replyBannerHtml(replyTargets, esc) {
  if (!Array.isArray(replyTargets) || !replyTargets.length) return '';
  return `<span style="color:var(--muted)">↩ Following up</span>`
    + replyTargets.map(x => `<span class="reply-chip" title="${esc(x.title)}"><span>${esc(x.title)}</span><button type="button" onclick="removeReplyTarget(${x.id})" aria-label="Remove">×</button></span>`).join('')
    + (replyTargets.length > 1 ? `<button type="button" class="reply-clear" onclick="clearReplyTarget()">Clear all</button>` : '');
}

function parseFileTargetMeta(raw) {
  const t = String(raw || '').trim();
  if (!t) return { path: '', project: '' };
  if (/^hive:\/\/file\?/i.test(t)) {
    const hi = t.indexOf('#'), outerHash = hi >= 0 ? t.slice(hi) : '', params = (hi >= 0 ? t.slice(0, hi) : t).slice(t.indexOf('?') + 1).split('&');
    const pm = params.find(kv => kv.startsWith('path='));
    if (!pm) return { path: '', project: '' };
    let p = pm.slice(5); try { p = decodeURIComponent(p); } catch {}
    if (!p) return { path: '', project: '' };
    const projKv = params.find(kv => kv.startsWith('project='));
    let project = projKv ? projKv.slice(8) : ''; try { project = decodeURIComponent(project); } catch {}
    return { path: p.includes('#') || !outerHash ? p : `${p}${outerHash}`, project };
  }
  if (/^(?:hive:\/\/\/|file:\/\/)/i.test(t)) {
    const rawPath = t.slice(7).replace(/^localhost(?=\/)/i, ''), hi = rawPath.indexOf('#'), hash = hi >= 0 ? rawPath.slice(hi) : '', body = hi >= 0 ? rawPath.slice(0, hi) : rawPath;
    let decoded = body; try { decoded = decodeURIComponent(body); } catch {}
    return { path: `${decoded}${hash}`, project: '' };
  }
  return (/^\/(?:var|Users|opt|home|tmp)\//.test(t) || /^\/api\/files\/[^\s]+$/i.test(t)) ? { path: t, project: '' } : { path: '', project: '' };
}

export function resolveHiveTarget(target, { go, openOrchestrator, toggleLearn, openSingleKbDialog, setSettingsTab, setVaultExpanded, setKbTab, openFileViewer, openBrowserUrl } = {}) {
  const t = String(target || '').trim(); if (!t) return;
  if (t === 'hive://catchup-close') return void go('agents');
  if (t === 'hive://orchestrator') return void openOrchestrator();
  if (t === 'hive://apps') return void go('apps');
  if (t === 'hive://devices' || t === 'hive://settings' || t.startsWith('hive://settings?')) {
    const m = t.match(/[?&]tab=([^&]+)/); if (m) setSettingsTab(decodeURIComponent(m[1]));
    return void go('devices');
  }
  if (t === 'hive://memory/vault') { setVaultExpanded(true); setSettingsTab('rules'); return void go('devices'); }
  if (t === 'hive://memory/index') return void toggleLearn();
  if (t.startsWith('hive://knowledge')) {
    const m = t.match(/[?&]tab=([^&]+)/), tab = m ? decodeURIComponent(m[1]) : 'people';
    const dlg = { rules: 'Agent Rules', brief: 'Context Summary', playbooks: 'Site Playbooks', diagnostics: 'Archived & Tool Telemetry', agents: 'Always-On Agents' }[tab];
    if (dlg) return void openSingleKbDialog(tab, dlg);
    setKbTab(tab); return void go('knowledge');
  }
  const tm = t.match(/^hive:\/\/task\/(\d+)(?:\?log=(\d+))?$/);
  if (tm) return void go('chat', +tm[1], tm[2] ? 'chat' : 'dashboard');
  const appM = t.match(/^(?:hive:\/\/app\/|\/app\/)([a-z0-9][a-z0-9._-]{0,95})$/i);
  if (appM) { const u = `/app/${appM[1]}`; return void (typeof openBrowserUrl === 'function' ? openBrowserUrl(u) : open(u, '_blank', 'noopener')); }
  const tvM = t.match(/^(?:hive:\/\/task-view\/|\/api\/tasks\/)(\d+)(?:\/view)?$/i);
  if (tvM && (t.startsWith('hive://task-view/') || t.endsWith('/view'))) { const u = `/api/tasks/${tvM[1]}/view`; return void (typeof openBrowserUrl === 'function' ? openBrowserUrl(u) : open(u, '_blank', 'noopener')); }
  const { path: filePath, project } = parseFileTargetMeta(t);
  if (filePath) {
    if (typeof openFileViewer === 'function') return void (project ? openFileViewer(filePath, { project }) : openFileViewer(filePath));
    if (t.startsWith('hive://file?') || t.startsWith('hive:///') || t.startsWith('file://')) {
      if (globalThis.window?.hive?.openNative) return void globalThis.window.hive.openNative(t);
      const fUrl = filePath.startsWith('file://') ? filePath : `file://${encodeURI(filePath).replace(/#/g, '%23')}`;
      return void open(fUrl, '_blank', 'noopener');
    }
    return void open(filePath, '_blank', 'noopener');
  }
  if (/^https?:\/\//i.test(t)) open(t, '_blank', 'noopener');
}

const fmtFileBytes = n => { const b = Number(n) || 0; return b < 1024 ? `${b} B` : b < 1048576 ? `${(b / 1024).toFixed(1).replace(/\.0$/, '')} KB` : `${(b / 1048576).toFixed(1).replace(/\.0$/, '')} MB`; };

export function createFileViewerController({ dlg, titleEl, metaEl, bodyEl, modeEl, copyBtn, dlLink, closeBtn, api, renderMd, openLightbox, esc } = {}) {
  let reqSeq = 0, currentPath = '', currentProject = '', currentData = null, viewMode = 'rendered', copyTimer = 0;

  const setCopyFeedback = btn => {
    if (!btn) return;
    const prev = btn.dataset.origLabel || btn.textContent || 'Copy path';
    btn.dataset.origLabel = prev; btn.textContent = 'Copied';
    clearTimeout(copyTimer); copyTimer = setTimeout(() => { if (btn.isConnected) btn.textContent = prev; }, 1400);
  };
  const copyCurrentPath = btn => {
    const val = currentData?.path || currentPath; if (!val) return;
    const p = globalThis.navigator?.clipboard?.writeText?.(val);
    if (p && typeof p.then === 'function') p.then(() => setCopyFeedback(btn)).catch(() => {}); else setCopyFeedback(btn);
  };
  const renderModeToggle = () => {
    if (!modeEl) return;
    const hasToggle = currentData && (currentData.kind === 'markdown' || (currentData.kind === 'html' && typeof currentData.content === 'string'));
    modeEl.hidden = !hasToggle;
    modeEl.innerHTML = hasToggle ? `<button type="button" data-fv-mode="rendered" class="${viewMode === 'rendered' ? 'on' : ''}" aria-pressed="${viewMode === 'rendered'}">Rendered</button><button type="button" data-fv-mode="raw" class="${viewMode === 'raw' ? 'on' : ''}" aria-pressed="${viewMode === 'raw'}">Raw</button>` : '';
  };
  const renderBody = () => {
    if (!bodyEl || !currentData) return;
    const d = currentData, baseDir = d.path && d.path.startsWith('/') && !d.path.startsWith('/api/files/') && d.path.includes('/') ? (d.path.slice(0, d.path.lastIndexOf('/')) || '/') : '';
    if (d.kind === 'markdown') bodyEl.innerHTML = viewMode === 'raw' ? `<pre class="fv-code"><code>${esc(d.content || '')}</code></pre>` : `<div class="fv-md">${renderMd(d.content || '', esc, { baseDir, project: currentProject })}</div>`;
    else if (d.kind === 'code' || d.kind === 'text') bodyEl.innerHTML = `<pre class="fv-code"><code${d.language ? ` class="language-${esc(d.language)}"` : ''}>${esc(d.content || '')}</code></pre>`;
    else if (d.kind === 'pdf') bodyEl.innerHTML = `<iframe class="fv-frame fv-pdf" src="${esc(d.raw_url)}" title="${esc(d.name || 'PDF preview')}"></iframe>`;
    else if (d.kind === 'html') bodyEl.innerHTML = viewMode === 'raw' && typeof d.content === 'string' ? `<pre class="fv-code"><code class="language-html">${esc(d.content)}</code></pre>` : `<iframe class="fv-frame fv-html" sandbox="allow-scripts allow-popups" src="${esc(d.raw_url)}" title="${esc(d.name || 'HTML preview')}"></iframe>`;
    else bodyEl.innerHTML = `<div class="fv-state"><p>Binary file preview isn’t supported inline.</p><a class="btn primary" href="${esc(`${d.raw_url}${String(d.raw_url || '').includes('?') ? '&' : '?'}download=1`)}" download="${esc(d.name || '')}">Download file</a></div>`;
    bodyEl.scrollTop = 0;
  };
  const renderError = (msg, targetPath) => {
    if (modeEl) { modeEl.hidden = true; modeEl.innerHTML = ''; }
    if (dlLink) dlLink.hidden = true;
    if (metaEl) metaEl.innerHTML = `<span class="fv-meta-path" title="${esc(targetPath)}">${esc(targetPath)}</span>`;
    if (bodyEl) bodyEl.innerHTML = `<div class="fv-err"><div class="fv-err-msg">${esc(msg || 'Could not load file.')}</div><code class="fv-err-path">${esc(targetPath)}</code><div><button type="button" class="btn fv-btn" data-fv-err-copy="1">Copy path</button></div></div>`;
  };
  const close = () => { reqSeq++; if (dlg?.open) dlg.close(); };
  if (dlg) {
    dlg.addEventListener('click', e => { if (e.target === dlg) { e.preventDefault(); e.stopPropagation(); dlg.close(); } });
    dlg.addEventListener('close', () => { reqSeq++; currentData = null; if (bodyEl) bodyEl.innerHTML = ''; });
    globalThis.document?.addEventListener('keydown', e => { if (!dlg.open || e.key !== 'Escape' || globalThis.document?.getElementById('img-lightbox')?.open) return; e.preventDefault(); e.stopImmediatePropagation(); dlg.close(); }, true);
  }
  closeBtn?.addEventListener('click', () => close());
  copyBtn?.addEventListener('click', () => copyCurrentPath(copyBtn));
  modeEl?.addEventListener('click', e => { const b = e.target?.closest?.('[data-fv-mode]'); if (!b || !currentData) return; const n = b.dataset.fvMode === 'raw' ? 'raw' : 'rendered'; if (n === viewMode) return; viewMode = n; renderModeToggle(); renderBody(); });
  metaEl?.addEventListener('click', e => { const p = e.target?.closest?.('.fv-meta-path'); if (p) p.classList.toggle('expanded'); });
  bodyEl?.addEventListener('click', e => { const b = e.target?.closest?.('[data-fv-err-copy]'); if (b) copyCurrentPath(b); });
  const open = async (rawTarget, opts = {}) => {
    const cleanTarget = String(rawTarget || '').trim(); if (!cleanTarget || !dlg) return;
    const seq = ++reqSeq, parsed = parseFileTargetMeta(cleanTarget), pathNoHash = (parsed.path || cleanTarget).split('#')[0], fallbackName = pathNoHash.split(/[\\/]/).filter(Boolean).pop() || 'File';
    currentPath = pathNoHash; currentProject = String(opts?.project || parsed.project || '').trim(); currentData = null; viewMode = 'rendered';
    if (titleEl) titleEl.textContent = fallbackName;
    if (metaEl) metaEl.innerHTML = `<span class="fv-meta-path" title="Click to expand full path: ${esc(pathNoHash)}">${esc(pathNoHash)}</span>`;
    if (modeEl) { modeEl.hidden = true; modeEl.innerHTML = ''; } if (dlLink) dlLink.hidden = true; if (copyBtn) copyBtn.hidden = false;
    if (bodyEl) bodyEl.innerHTML = '<div class="fv-state">Loading preview…</div>';
    if (!dlg.open) { dlg.showModal(); dlg.focus?.({ preventScroll: true }); }
    try {
      const qs = new URLSearchParams({ path: cleanTarget }); if (currentProject) qs.set('project', currentProject); if (opts?.baseDir) qs.set('base_dir', String(opts.baseDir));
      const data = await api(`/api/file-preview?${qs.toString()}`); if (seq !== reqSeq || !dlg.open) return;
      if (data?.kind === 'image' && data.raw_url) {
        dlg.close();
        openLightbox?.(data.raw_url, data.name || fallbackName);
        return;
      }
      currentData = data;
      currentPath = data.path || pathNoHash;
      if (titleEl) titleEl.textContent = data.name || fallbackName;
      if (metaEl) {
        const srcLbl = data.source === 'mac' ? 'Mac' : data.source === 'windows' ? 'Windows' : '';
        metaEl.innerHTML = `<span class="fv-meta-path" title="Click to expand full path: ${esc(currentPath)}">${esc(currentPath)}</span>`
          + (Number.isFinite(Number(data.size)) ? `<span class="fv-meta-info">${esc(fmtFileBytes(data.size))}</span>` : '')
          + (srcLbl ? `<span class="fv-meta-info">${esc(srcLbl)}</span>` : '')
          + (data.truncated ? '<span class="fv-meta-warn">Truncated at 1.5 MB</span>' : '');
      }
      if (dlLink && data.raw_url) {
        dlLink.href = `${data.raw_url}${String(data.raw_url).includes('?') ? '&' : '?'}download=1`;
        dlLink.download = data.name || '';
        dlLink.hidden = false;
      }
      renderModeToggle();
      renderBody();
    } catch (err) {
      if (seq !== reqSeq || !dlg.open) return;
      renderError(err?.message || 'File not found on Hive server or connected devices.', pathNoHash);
    }
  };

  return { open, close, getState: () => ({ open: Boolean(dlg?.open), path: currentPath, mode: viewMode, kind: currentData?.kind || '' }) };
}

export function queuedStripHtml(list, esc) {
  if (!Array.isArray(list) || !list.length) return '';
  return `<div class="queued-head"><span>Queued for next turn (${list.length})</span></div>`
    + list.map(m => `<div class="queued-row"><span class="queued-txt" title="${esc(m.text)}">${esc(String(m.text || '').replace(/\s+/g, ' ').slice(0, 140))}</span><button type="button" class="queued-act" onclick="sendQueuedMsgNow(${m.id})">Send now</button><button type="button" class="queued-x" onclick="cancelQueuedMsg(${m.id})" aria-label="Remove queued message">×</button></div>`).join('');
}

export function showTtsDownloadPrompt({ sizeMb = 310, onDownload, onBrowserVoice, esc }) {
  document.getElementById('hive-confirm-scrim')?.remove();
  const scrim = document.createElement('div');
  scrim.id = 'hive-confirm-scrim'; scrim.className = 'confirm-scrim';
  scrim.innerHTML = `<div class="confirm-card" role="dialog" aria-modal="true"><h3>Download natural Read Aloud voice?</h3><p>Kokoro TTS (~${esc(String(sizeMb))} MB, one-time) sounds much clearer than browser speech and runs privately on your Hive server.</p><div class="confirm-acts"><button type="button" class="btn" data-act="fallback">Use Browser Voice</button><button type="button" class="btn primary" data-act="dl">Download &amp; Listen</button></div></div>`;
  const close = () => { scrim.remove(); document.removeEventListener('keydown', onKey); };
  const onKey = e => { if (e.key === 'Escape') { e.preventDefault(); close(); } };
  scrim.addEventListener('click', e => { if (e.target === scrim) { e.stopPropagation(); e.preventDefault(); close(); } });
  scrim.querySelector('[data-act="fallback"]').onclick = () => { close(); onBrowserVoice?.(); };
  scrim.querySelector('[data-act="dl"]').onclick = () => { close(); onDownload?.(); };
  document.addEventListener('keydown', onKey);
  document.body.append(scrim);
}

export function createReadAloudController({ api, getChat, getTask, getOutcome, getTtsStatus, onNeedDownload, onStateChange, note }) {
  let audio = null, playing = false, abortCtrl = null, resolveWait = null, seq = 0, useFallback = false;
  const setState = (on, lbl = '') => { playing = on; onStateChange?.(on, lbl); };
  const stop = () => {
    seq++;
    try { abortCtrl?.abort(); } catch {}
    abortCtrl = null;
    if (audio) { try { audio.pause(); audio.src = ''; } catch {} audio = null; }
    try { window.speechSynthesis?.cancel(); } catch {}
    if (resolveWait) { const r = resolveWait; resolveWait = null; r(); }
    if (playing) setState(false, '');
  };
  const speak = async (txt, mySeq) => {
    if (mySeq !== seq) return;
    try {
      const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
      abortCtrl = ctrl;
      const res = await fetch('/api/tts/speak', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ text: txt }), signal: ctrl?.signal });
      if (mySeq !== seq) return;
      if (res.ok && res.headers.get('content-type')?.includes('audio/')) {
        const url = URL.createObjectURL(await res.blob());
        if (mySeq !== seq) { URL.revokeObjectURL(url); return; }
        await new Promise(resolve => {
          resolveWait = resolve;
          audio = new Audio(url);
          const done = () => { URL.revokeObjectURL(url); if (resolveWait === resolve) resolveWait = null; resolve(); };
          audio.onended = done; audio.onerror = done;
          audio.play().catch(done);
        });
        return;
      }
    } catch {
      if (mySeq !== seq) return;
    }
    if (mySeq !== seq) return;
    if (window.speechSynthesis) {
      await new Promise(resolve => {
        resolveWait = resolve;
        const u = new SpeechSynthesisUtterance(txt);
        u.rate = 1.05;
        const done = () => { if (resolveWait === resolve) resolveWait = null; resolve(); };
        u.onend = done; u.onerror = done;
        window.speechSynthesis.speak(u);
      });
    }
  };
  const runWithCheck = async (runner) => {
    const st = await getTtsStatus?.();
    if (st && !st.vm_installed && !useFallback && onNeedDownload) {
      onNeedDownload({
        sizeMb: st.size_mb || 310,
        onBrowserVoice: () => { useFallback = true; runner(); },
        onDownload: async () => {
          note(`Downloading Kokoro TTS (~${st.size_mb || 310} MB, once)…`);
          try { await api('/api/tts/install', {}); await getTtsStatus?.(true); note('Read Aloud voice ready.'); runner(); }
          catch (e) { note(e.message); }
        },
      });
      return;
    }
    return runner();
  };
  return {
    stop,
    isSpeaking: () => playing,
    async speakText(txt, label = 'Read Aloud') {
      if (playing) { stop(); note(''); return; }
      const mySeq = ++seq;
      setState(true, label); note(`Reading: ${label}`);
      await speak(txt, mySeq);
      if (mySeq === seq) { setState(false, ''); note(''); }
    },
    async readUnread() {
      if (playing) { stop(); note('Stopped reading.'); return; }
      return runWithCheck(async () => {
        const mySeq = ++seq;
        try {
          const c = getChat(), q = await api(`/api/tts/unread${c ? `?task=${c}` : ''}`);
          if (mySeq !== seq) return;
          const items = q?.items || [];
          if (!items.length) return note('No unread task outcomes to read.');
          setState(true, items[0].subject || 'Unread updates');
          for (const it of items) {
            if (mySeq !== seq) break;
            setState(true, it.subject || 'Unread updates');
            note(`Reading: ${it.subject}`);
            await speak(it.speech_text, mySeq);
          }
          if (mySeq === seq) { setState(false, ''); note(''); }
        } catch (e) { if (mySeq === seq) { setState(false, ''); note(e.message); } }
      });
    },
    async speakTask(id) {
      if (playing) { stop(); note(''); return; }
      const item = getTask(Number(id)), det = getOutcome(Number(id));
      const title = item?.title || det?.title || '';
      const body = (det?.outcome || item?.outcome || det?.need || item?.need || '').replace(/```[\s\S]*?```/g, '').replace(/[#*_`>|]/g, ' ').replace(/\s+/g, ' ').trim();
      if (!title && !body) return note('Nothing to read yet.');
      return runWithCheck(async () => {
        const mySeq = ++seq;
        setState(true, title); note(`Reading: ${title}`);
        await speak(`Subject: ${title}. ${body.slice(0, 1400)}`, mySeq);
        if (mySeq === seq) { setState(false, ''); note(''); }
      });
    },
  };
}

export function showConfirmOverlay({ title, body, confirmLabel, onConfirm, esc }) {
  document.getElementById('hive-confirm-scrim')?.remove();
  const scrim = document.createElement('div');
  scrim.id = 'hive-confirm-scrim'; scrim.className = 'confirm-scrim';
  scrim.innerHTML = `<div class="confirm-card" role="dialog" aria-modal="true"><h3>${esc(title)}</h3><p>${esc(body)}</p><div class="confirm-acts"><button type="button" class="btn" data-act="cancel">Cancel</button><button type="button" class="btn danger" data-act="go">${esc(confirmLabel)}</button></div></div>`;
  const close = () => { scrim.remove(); document.removeEventListener('keydown', onKey); };
  const onKey = e => { if (e.key === 'Escape') { e.preventDefault(); close(); } };
  scrim.addEventListener('click', e => { if (e.target === scrim) { e.stopPropagation(); e.preventDefault(); close(); } });
  scrim.querySelector('[data-act="cancel"]').onclick = close;
  scrim.querySelector('[data-act="go"]').onclick = () => { close(); onConfirm(); };
  document.addEventListener('keydown', onKey);
  document.body.append(scrim);
}

// Offline ISO/IEC 18004 QR Code (Byte mode, EC M, v1-14) + SVG modal for Devices & Pairing.
const QR_EXP = new Uint8Array(512), QR_LOG = new Uint8Array(256);
for (let i = 0, x = 1; i < 255; i++) { QR_EXP[i] = QR_EXP[i + 255] = x; QR_LOG[x] = i; x = (x << 1) ^ (x & 128 ? 0x11d : 0); }
const QR_M = [null, [26, 10, 1], [44, 16, 1], [70, 26, 1], [100, 18, 2], [134, 24, 2], [172, 16, 4], [196, 18, 4], [242, 22, 4], [292, 22, 5], [346, 26, 5], [404, 30, 5], [466, 22, 8], [532, 22, 9], [581, 24, 9]];
const QR_MASKS = [(r, c) => (r + c) % 2 === 0, r => r % 2 === 0, (r, c) => c % 3 === 0, (r, c) => (r + c) % 3 === 0, (r, c) => (((r / 2) | 0) + ((c / 3) | 0)) % 2 === 0, (r, c) => ((r * c) % 2) + ((r * c) % 3) === 0, (r, c) => (((r * c) % 2) + ((r * c) % 3)) % 2 === 0, (r, c) => (((r + c) % 2) + ((r * c) % 3)) % 2 === 0];
const qrMul = (a, b) => (a && b) ? QR_EXP[QR_LOG[a] + QR_LOG[b]] : 0;
export function encodeQrMatrix(text) {
  const bytes = new TextEncoder().encode(String(text || '').trim());
  const ver = bytes.length ? QR_M.findIndex((m, v) => v > 0 && bytes.length * 8 <= (m[0] - m[1] * m[2]) * 8 - (v < 10 ? 12 : 20)) : -1;
  if (ver < 1) return null;
  const [totCw, ecLen, nBlk] = QR_M[ver], dataCw = totCw - ecLen * nBlk, size = ver * 4 + 17, bits = [];
  const push = (val, len) => { for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1); };
  push(4, 4); push(bytes.length, ver < 10 ? 8 : 16); bytes.forEach(b => push(b, 8));
  push(0, Math.min(4, dataCw * 8 - bits.length)); while (bits.length % 8) bits.push(0);
  const raw = []; for (let i = 0; i < bits.length; i += 8) { let v = 0; for (let j = 0; j < 8; j++) v = (v << 1) | bits[i + j]; raw.push(v); }
  for (let pad = 0; raw.length < dataCw; pad ^= 1) raw.push(pad ? 0x11 : 0xec);
  let gen = [1]; for (let i = 0; i < ecLen; i++) { const n = new Array(gen.length + 1).fill(0); gen.forEach((g, j) => { n[j] ^= g; n[j + 1] ^= qrMul(g, QR_EXP[i]); }); gen = n; }
  gen = gen.slice(1);
  const shortN = nBlk - (totCw % nBlk), shortD = ((totCw / nBlk) | 0) - ecLen, dBlks = [], eBlks = [], cw = [];
  for (let b = 0, off = 0; b < nBlk; b++) {
    const len = shortD + (b >= shortN ? 1 : 0), blk = raw.slice(off, off + len), rem = new Uint8Array(ecLen); off += len;
    for (const x of blk) { const f = x ^ rem[0]; rem.copyWithin(0, 1); rem[ecLen - 1] = 0; for (let i = 0; i < ecLen; i++) rem[i] ^= qrMul(gen[i], f); }
    dBlks.push(blk); eBlks.push(rem);
  }
  for (let i = 0; i <= shortD; i++) for (const blk of dBlks) if (i < blk.length) cw.push(blk[i]);
  for (let i = 0; i < ecLen; i++) for (const blk of eBlks) cw.push(blk[i]);
  const mod = Array.from({ length: size }, () => new Uint8Array(size)), fn = Array.from({ length: size }, () => new Uint8Array(size));
  const setFn = (x, y, v) => { if (x >= 0 && y >= 0 && x < size && y < size) { mod[y][x] = v ? 1 : 0; fn[y][x] = 1; } };
  const finder = (ox, oy) => { for (let dy = -1; dy <= 7; dy++) for (let dx = -1; dx <= 7; dx++) { const d = Math.max(Math.abs(dx - 3), Math.abs(dy - 3)); setFn(ox + dx, oy + dy, d !== 2 && d !== 4); } };
  finder(0, 0); finder(size - 7, 0); finder(0, size - 7);
  for (let i = 8; i < size - 8; i++) { setFn(i, 6, !(i & 1)); setFn(6, i, !(i & 1)); }
  if (ver > 1) { const n = ((ver / 7) | 0) + 2, step = Math.ceil((ver * 4 + 4) / (2 * n - 2)) * 2, pos = [6]; for (let p = size - 7; pos.length < n; p -= step) pos.splice(1, 0, p); for (const cy of pos) for (const cx of pos) if (!((cx === 6 && cy === 6) || (cx === 6 && cy === size - 7) || (cx === size - 7 && cy === 6))) for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++) setFn(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1); }
  const drawFmt = m => { let rem = m; for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >>> 9) * 0x537); const fb = ((m << 10) | rem) ^ 0x5412; for (let i = 0; i <= 5; i++) setFn(8, i, (fb >>> i) & 1); setFn(8, 7, (fb >>> 6) & 1); setFn(8, 8, (fb >>> 7) & 1); setFn(7, 8, (fb >>> 8) & 1); for (let i = 9; i < 15; i++) setFn(14 - i, 8, (fb >>> i) & 1); for (let i = 0; i < 8; i++) setFn(size - 1 - i, 8, (fb >>> i) & 1); for (let i = 8; i < 15; i++) setFn(8, size - 15 + i, (fb >>> i) & 1); setFn(8, size - 8, 1); };
  drawFmt(0);
  if (ver >= 7) { let rem = ver; for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25); const vb = (ver << 12) | rem; for (let i = 0; i < 18; i++) { const b = (vb >>> i) & 1, a = size - 11 + (i % 3), c = (i / 3) | 0; setFn(a, c, b); setFn(c, a, b); } }
  for (let right = size - 1, bi = 0; right >= 1; right -= 2) { if (right === 6) right = 5; const up = (((right + 1) & 2) === 0); for (let v = 0; v < size; v++) for (let j = 0; j < 2; j++) { const x = right - j, y = up ? size - 1 - v : v; if (!fn[y][x]) { mod[y][x] = bi < cw.length * 8 ? (cw[bi >>> 3] >>> (7 - (bi & 7))) & 1 : 0; bi++; } } }
  let best = 0, bestScore = 1e9;
  const apply = m => { const f = QR_MASKS[m]; for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) if (!fn[y][x] && f(y, x)) mod[y][x] ^= 1; drawFmt(m); };
  for (let m = 0; m < 8; m++) { apply(m); let score = 0, dark = 0; for (let y = 0; y < size; y++) { let rh = 1, rv = 1; for (let x = 0; x < size; x++) { dark += mod[y][x]; if (x > 0) { if (mod[y][x] === mod[y][x - 1]) rh++; else { if (rh >= 5) score += rh - 2; rh = 1; } if (mod[x][y] === mod[x - 1][y]) rv++; else { if (rv >= 5) score += rv - 2; rv = 1; } } if (x + 1 < size && y + 1 < size && mod[y][x] === mod[y][x + 1] && mod[y][x] === mod[y + 1][x] && mod[y][x] === mod[y + 1][x + 1]) score += 3; } if (rh >= 5) score += rh - 2; if (rv >= 5) score += rv - 2; } score += Math.abs(Math.round((dark * 20) / (size * size)) - 10) * 10; if (score < bestScore) { bestScore = score; best = m; } apply(m); }
  apply(best); return mod;
}
export function renderQrSvg(text, px = 228) {
  const mod = encodeQrMatrix(text); if (!mod) return '';
  const n = mod.length, q = 4, total = n + q * 2; let d = '';
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (mod[y][x]) d += `M${x + q},${y + q}h1v1h-1z`;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 ${total} ${total}" shape-rendering="crispEdges" role="img" aria-label="Pairing QR code"><rect width="${total}" height="${total}" fill="#ffffff"/><path fill="#0d0f13" d="${d}"/></svg>`;
}
let latestPairTicket = '';
function syncOpenPairQrDialog() { const box = globalThis.document?.getElementById('hive-pair-qr-box'); if (box && latestPairTicket) box.innerHTML = renderQrSvg(latestPairTicket, 228); }
export function showPairQrDialog(ticket = latestPairTicket) {
  const val = String(ticket || latestPairTicket || '').trim(); if (!val || typeof document === 'undefined') return;
  document.getElementById('hive-pair-qr-dlg')?.remove();
  const d = document.createElement('dialog'); d.id = 'hive-pair-qr-dlg';
  d.style.cssText = 'max-width:340px;width:90vw;border:1px solid var(--line-strong);border-radius:16px;background:var(--surface);color:var(--fg);padding:0;overflow:hidden';
  d.innerHTML = `<div style="display:flex;align-items:center;gap:10px;padding:12px 16px;border-bottom:1px solid var(--line)"><strong style="font-size:var(--t-sub);flex:1">Pair iPhone</strong><button type="button" class="btn" style="min-height:28px" onclick="this.closest('dialog').close()">Done</button></div><div style="padding:22px 20px;display:flex;flex-direction:column;align-items:center;gap:14px"><div id="hive-pair-qr-box" style="background:#ffffff;padding:10px;border-radius:12px;line-height:0">${renderQrSvg(val, 228)}</div><div style="font-size:var(--t-body);color:var(--muted)">Scan with Hive on iPhone</div><div style="display:flex;gap:8px;justify-content:center;width:100%"><button type="button" class="btn primary" id="hive-qr-copy">Copy link</button><button type="button" class="btn" id="hive-qr-new">New code</button></div></div>`;
  d.onclick = e => { if (e.target === d) { e.preventDefault(); e.stopPropagation(); d.close(); } }; d.onclose = () => d.remove(); document.body.append(d);
  d.querySelector('#hive-qr-copy').onclick = e => { const b = e.currentTarget; if (typeof window.copyPairTicket === 'function') window.copyPairTicket(); else navigator.clipboard?.writeText(latestPairTicket || val); b.textContent = 'Copied'; setTimeout(() => { if (b.isConnected) b.textContent = 'Copy link'; }, 1800); };
  d.querySelector('#hive-qr-new').onclick = () => window.loadPairTicket?.(true);
  d.showModal();
}
if (typeof globalThis !== 'undefined') globalThis.__hiveShowPairQr = () => showPairQrDialog(latestPairTicket);
