// Shared web/mobile/extension attachment composer. Keep drafts until sending succeeds.
export const MAX_ATTACHMENT = 25 * 1024 * 1024;
export function stripTrailingEndTurn(raw) {
  const s = String(raw || '').trim();
  if (!s.endsWith('}')) return s;
  for (let i = s.lastIndexOf('{'); i >= 0; i = s.lastIndexOf('{', i - 1)) {
    const tail = s.slice(i);
    if (!tail.includes('"done"')) continue;
    try { const v = JSON.parse(tail); if (v && typeof v.done === 'boolean') return s.slice(0, i).trim(); } catch {}
  }
  return s;
}
export function reviewedDoneStore() {
  const key = 'hive_reviewed_done';
  let map = {}; try { map = JSON.parse(localStorage.getItem(key) || '{}') || {}; } catch {}
  let seeded = Object.keys(map).length > 0;
  const save = () => { try { localStorage.setItem(key, JSON.stringify(map)); } catch {} };
  return {
    seed(doneList, nowMs) {
      if (seeded || !doneList.length) return;
      seeded = true;
      const cut = (nowMs || Date.now()) - 7200000;
      for (const [t] of doneList) if ((t.updated || 0) < cut) map[t.id] = Math.max(t.updated || 1, 1);
      save();
    },
    isReviewed: t => t.status !== 'done' || (map[t.id] || 0) >= (t.updated || 0),
    mark(t) { if (!t) return; map[t.id] = Math.max(map[t.id] || 0, t.updated || 1); seeded = true; save(); },
  };
}
export function sendsOnEnter(e) { return e.key === 'Enter' && !e.shiftKey && !e.isComposing; }
export function voiceWav(blocks, rate) {
  if (!blocks.length) throw new Error('No audio captured. Try recording again.');
  const size = blocks[0].length, step = rate / 16000, count = Math.floor(blocks.length * size / step);
  const wav = new Uint8Array(44 + count * 2), header = new DataView(wav.buffer);
  const tag = (offset, text) => wav.set(new TextEncoder().encode(text), offset);
  tag(0, 'RIFF'); header.setUint32(4, wav.length - 8, true); tag(8, 'WAVEfmt ');
  header.setUint32(16, 16, true); header.setUint16(20, 1, true); header.setUint16(22, 1, true);
  header.setUint32(24, 16000, true); header.setUint32(28, 32000, true);
  header.setUint16(32, 2, true); header.setUint16(34, 16, true); tag(36, 'data'); header.setUint32(40, count * 2, true);
  for (let i = 0, j = 0; i < count; i++) {
    const start = j, end = Math.round((i + 1) * step);
    let sum = 0;
    for (; j < end; j++) sum += blocks[Math.floor(j / size)][j % size];
    header.setInt16(44 + i * 2, Math.max(-32768, Math.min(32767, Math.round(sum * 32768 / (end - start)))), true);
  }
  let data = '';
  for (let i = 0; i < wav.length; i += 12288) data += btoa(String.fromCharCode(...wav.subarray(i, i + 12288)));
  return data;
}
export function attachments({ root, picker, list, upload, changed = () => {}, error }) {
  let items = [];
  const render = () => {
    list.replaceChildren(...items.map(item => {
      const row = document.createElement('span'); row.className = 'attachment';
      if (item.preview) { const img = document.createElement('img'); img.src = item.preview; img.alt = ''; row.append(img); }
      row.append(document.createTextNode(item.file.name));
      const remove = document.createElement('button'); remove.type = 'button'; remove.textContent = '×'; remove.ariaLabel = `Remove ${item.file.name}`;
      remove.onclick = () => { items = items.filter(x => x !== item); if (item.preview) URL.revokeObjectURL(item.preview); render(); };
      row.append(remove); return row;
    })); changed();
  };
  const add = files => {
    for (const file of files) {
      if (file.size > MAX_ATTACHMENT) { error(`${file.name}: attachments must be 25 MB or smaller`); continue; }
      items.push({ file, preview: file.type.startsWith('image/') ? URL.createObjectURL(file) : null });
    }
    render();
  };
  picker.onchange = () => { add(picker.files); picker.value = ''; };
  root.addEventListener('dragover', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
  root.addEventListener('drop', e => { if (e.dataTransfer?.files.length) { e.preventDefault(); add(e.dataTransfer.files); } });
  root.addEventListener('paste', e => {
    const cd = e.clipboardData;
    const files = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean);
    if (files.length) { e.preventDefault(); add(files); }
  });
  return {
    get count() { return items.length; },
    snapshot: () => [...items],
    async text(batch) {
      const paths = [];
      for (const item of batch) {
        if (!item.path) {
          const data = await new Promise((resolve, reject) => { const reader = new FileReader(); reader.onload = () => resolve(reader.result.split(',')[1]); reader.onerror = () => reject(new Error(`Couldn't read ${item.file.name}`)); reader.readAsDataURL(item.file); });
          const result = await upload(item.file.name, data); if (!result.path) throw new Error(`Couldn't upload ${item.file.name}`); item.path = result.path;
        }
        paths.push(`Attachment: ${item.path}`);
      }
      return paths.join('\n');
    },
    clear(batch) { for (const item of batch) if (item.preview) URL.revokeObjectURL(item.preview); items = items.filter(x => !batch.includes(x)); render(); },
    restore(batch) { add(batch.map(x => x.file)); },
  };
}

export const LEARN_EXCLUSIONS = [
  { id: 'photos', title: 'Photos' },
  { id: 'finances', title: 'Finances' },
  { id: 'messages', title: 'Private messages' },
  { id: 'public_web', title: 'Public web' },
];
export function factDomain(section, _key, category = '') {
  if (section === 'contacts') return 'contacts';
  if (section === 'playbooks') return 'playbooks';
  const cat = String(category || '').trim().toLowerCase();
  return cat || 'general';
}

export function personalAuditCardHtml(open, excluded, focus, esc, ai = {}) {
  if (!open) return '';
  const excl = new Set(Array.isArray(excluded) ? excluded : []);
  const exBtns = LEARN_EXCLUSIONS.map(x => `<button type="button" class="rules-pill${excl.has(x.id) ? ' on' : ''}" onclick="toggleLearnExclude('${x.id}')" style="${excl.has(x.id) ? 'text-decoration:line-through;opacity:.85' : ''}">${esc(x.title)}</button>`).join('');
  const provs = (ai.providers || []).filter(p => p.signed_in);
  const pList = provs.length ? provs : (ai.providers || []);
  const curP = ai.provider || pList.find(p => p.default)?.id || pList[0]?.id || '';
  const models = (ai.models?.[curP] || []);
  const curM = ai.model || pList.find(p => p.id === curP)?.default_model || models[0] || '';
  const effList = ai.efforts?.[curP]?.[curM] || ai.efforts?.[curP]?.['*'] || ['low', 'medium', 'high'];
  const curE = effList.includes(ai.effort) ? ai.effort : (effList.at(-1) || 'high');
  const effOpts = effList
    .map(e => `<option value="${esc(e)}"${e === curE ? ' selected' : ''}>${esc(e === 'xhigh' ? 'Extra high' : e[0].toUpperCase() + e.slice(1))}</option>`).join('');
  const aiPick = pList.length
    ? `<div style="display:flex;gap:6px;flex-wrap:wrap;margin:8px 0 0"><select aria-label="AI provider" onchange="setLearnAi('provider',this.value)" style="padding:4px 8px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${pList.map(p => `<option value="${esc(p.id)}"${p.id === curP ? ' selected' : ''}>${esc(p.label || p.id)}</option>`).join('')}</select>`
      + (models.length ? `<select aria-label="Model" onchange="setLearnAi('model',this.value)" style="padding:4px 8px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${models.map(m => `<option value="${esc(m)}"${m === curM ? ' selected' : ''}>${esc(m)}</option>`).join('')}</select>` : '')
      + `<select aria-label="Effort" onchange="setLearnAi('effort',this.value)" style="padding:4px 8px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${effOpts}</select></div>`
    : '';
  const syncOn = ai.continuous !== false;
  return `<div class="card" style="padding:16px;margin-bottom:12px"><div style="display:flex;align-items:center;gap:8px;margin-bottom:10px"><b>Index My Life</b><button type="button" class="rules-pill${syncOn ? ' on' : ''}" onclick="toggleIndexContinuous(${!syncOn})" style="margin-left:auto">${syncOn ? 'Continuous sync: On' : 'Continuous sync: Off'}</button><button type="button" class="x" onclick="toggleLearn()" aria-label="Close">✕</button></div><div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;margin:0 0 10px"><small style="color:var(--faint)">Exclude:</small>${exBtns}</div><input id="learn-focus" value="${esc(focus)}" placeholder="Focus or extra exclusions…" oninput="setLearnFocus(this.value)" style="width:100%;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${aiPick}<p style="margin:8px 0 0;font-size:11.5px;color:var(--muted)">Read-only. Account numbers, card numbers, and secrets are never stored.</p><div class="acts" style="margin-top:10px"><button type="button" class="btn primary" onclick="startLearn(this)">Start indexing</button><button type="button" class="btn" onclick="toggleLearn()">Close</button></div></div>`;
}

export function vaultSectionHtml(creds, showAdd, expanded, query, esc) {
  const form = showAdd ? `<div class="row" style="flex-direction:column;align-items:stretch;gap:8px"><div style="display:flex;gap:8px;flex-wrap:wrap"><input id="cred-site" placeholder="Website (e.g. github.com)" autocomplete="off" style="flex:1;min-width:160px;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><input id="cred-user" placeholder="Username or email" autocomplete="username" style="flex:1;min-width:160px;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"></div><div style="display:flex;gap:8px"><input id="cred-pass" type="password" placeholder="Password (encrypted; never shown to agents)" autocomplete="new-password" style="flex:1;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><button type="button" class="btn primary" onclick="saveCred(this)">Save login</button></div></div>` : '';
  let body = '';
  if (!expanded && !showAdd) {
    body = creds.length
      ? `<div class="row"><span>${creds.length} saved website logins in your encrypted vault — agents can sign in blindly without seeing passwords.</span><button type="button" class="btn end" onclick="setDataTab('vault')">Manage all ›</button></div>`
      : '<div class="row"><span style="color:var(--faint)">No saved website logins yet. Add a login so agents can sign in blindly without seeing your password.</span></div>';
  } else {
    const q = String(query || '').trim().toLowerCase();
    const matched = q ? creds.filter(c => `${c.site || ''} ${c.username || ''} ${c.label || ''}`.toLowerCase().includes(q)) : creds;
    const filter = creds.length ? `<div class="row"><input id="cred-find" value="${esc(query || '')}" placeholder="Filter ${creds.length} saved logins…" oninput="setCredQuery(this.value)" style="flex:1;padding:6px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${matched.length > 80 ? `<small style="color:var(--faint)">Showing 80 of ${matched.length}</small>` : ''}</div>` : '';
    const list = matched.slice(0, 80).map(c => c.kind === 'card'
      ? `<div class="row"><b>${esc(c.label)}</b><span>${esc(c.brand)} •••• ${esc(c.last4)}</span></div>`
      : `<div class="row"><b>${esc(c.site)}</b><span>${esc(c.username || '(no username)')}</span><button type="button" class="x end" onclick="delCred(this,${JSON.stringify(c.site).replace(/"/g, '&quot;')},${JSON.stringify(c.username || '').replace(/"/g, '&quot;')})" aria-label="Remove">✕</button></div>`).join('')
      || (!showAdd ? '<div class="row"><span style="color:var(--faint)">No matching saved logins.</span></div>' : '');
    body = filter + list;
  }
  return `<div class="label">Saved Logins<span class="count">${creds.length}</span><button type="button" class="btn end" onclick="toggleAddCred()">${showAdd ? 'Cancel' : '+ Add login'}</button></div><div class="card">${form}${body}</div>`;
}

function originFoot(o, esc) {
  const lbl = [o?.session_title, o?.source].filter((v, i, a) => v && a.indexOf(v) === i).join(' · ');
  return lbl ? `<div style="margin-top:4px;font-size:11.5px;color:var(--faint)">From: ${esc(lbl)}</div>` : '';
}

function originDrawerHtml(o, esc) {
  if (!o || (!o.task_id && !o.session_title && !o.source && !o.context)) {
    return '<div style="margin-top:8px;padding:8px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:12px;color:var(--faint)">Origin recorded locally in Hive Knowledge Base.</div>';
  }
  const bits = [];
  if (o.source) bits.push(`<div><small style="color:var(--faint)">Source: </small><span>${esc(o.source)}</span></div>`);
  if (o.session_title) bits.push(`<div><small style="color:var(--faint)">Session: </small><span>${esc(o.session_title)}</span></div>`);
  if (o.context) bits.push(`<div><small style="color:var(--faint)">Context: </small><span style="color:var(--muted)">${esc(o.context)}</span></div>`);
  const jump = o.task_id > 0 ? `<div style="margin-top:6px"><button type="button" class="btn" onclick="event.stopPropagation();openChat(${o.task_id})">Open source session ›</button></div>` : '';
  return `<div style="margin-top:8px;padding:9px 11px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:12px;display:flex;flex-direction:column;gap:4px">${bits.join('')}${jump}</div>`;
}

export function isNeedsError(task) {
  return task?.needs_is_error === true || (task?.status === 'queued' && !!task?.why);
}

export function clarifyNeedsHtml(task, summary, esc, altProviders = [], inActivity = false) {
  const isErr = isNeedsError(task);
  if (isErr) {
    const body = `<div>${esc(summary)}</div>`;
    if (task?.agent_role !== 'external' && Array.isArray(altProviders) && altProviders.length) {
      const btns = altProviders.map(p => `<button type="button" class="btn${p.default ? ' primary' : ''}" onclick="switchTaskProvider(${task.id},${JSON.stringify(p.id).replace(/"/g, '&quot;')})">Switch to ${esc(p.label || p.id)} &amp; retry</button>`).join('');
      return `${body}<div class="acts" style="margin-top:8px;flex-wrap:wrap">${btns}</div>`;
    }
    return body;
  }
  const opts = task?.clarify?.options;
  const brief = String(task?.need || summary || '').trim();
  const body = `<div style="display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden">${esc(brief)}</div>`;
  const acts = [];
  if (inActivity && task?.has_view) acts.push(`<button type="button" class="btn primary" onclick="setPane('dashboard')">Choose in Workspace ›</button>`);
  if (Array.isArray(opts) && opts.length) {
    for (const [i, o] of opts.slice(0, 3).entries()) {
      acts.push(`<button type="button" class="btn${o.recommended && !inActivity ? ' primary' : ''}" onclick="answerClarify(${task.id},${i})" title="${esc(o.detail || o.label)}">${o.recommended ? '★ ' : ''}${esc(o.label)}</button>`);
    }
  }
  return acts.length ? `${body}<div class="acts" style="margin-top:8px;flex-wrap:wrap">${acts.join('')}</div>` : body;
}

export const RULE_SORTS = [['default', 'Default'], ['shown', 'Most shown'], ['acked', 'Most acked'], ['noise', '0-ack noise'], ['unused', 'Unused'], ['failed', 'Failed'], ['newest', 'Newest']];
export function sortRules(list, mode = 'default') {
  return [...(list || [])].sort((a, b) => {
    const ea = Math.max(Number(a.exposures || 0), Number(a.hits || 0)), eb = Math.max(Number(b.exposures || 0), Number(b.hits || 0));
    const aa = Number(a.acks || 0), ab = Number(b.acks || 0), fa = Number(a.fails || 0), fb = Number(b.fails || 0);
    if (mode === 'shown') return (eb - ea) || (ab - aa);
    if (mode === 'acked') return (ab - aa) || (eb - ea);
    if (mode === 'noise') { const na = aa === 0 && a.enforcement_mode !== 'negative_guardrail' ? ea : -1, nb = ab === 0 && b.enforcement_mode !== 'negative_guardrail' ? eb : -1; return (nb - na) || (Number(b.overrides || 0) - Number(a.overrides || 0)); }
    if (mode === 'unused') return ((eb === 0 && ab === 0 ? 1 : 0) - (ea === 0 && aa === 0 ? 1 : 0)) || (b.id - a.id);
    if (mode === 'failed') return (fb - fa) || (Number(b.overrides || 0) - Number(a.overrides || 0));
    if (mode === 'newest') return b.id - a.id;
    return a.id - b.id;
  });
}

export function usageHistoryHtml(events, loading, now, ago, esc) {
  if (loading && (!events || !events.length)) return '<div style="margin-top:6px;padding:8px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:11.5px;color:var(--faint)">Loading usage history…</div>';
  if (!events || !events.length) return '<div style="margin-top:6px;padding:8px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:11.5px;color:var(--faint)">No detailed usage context recorded yet.</div>';
  const rows = events.slice(0, 20).map(ev => {
    const cls = ev.kind === 'ack' || ev.kind === 'check' || ev.kind === 'influence' ? ' good' : ev.kind === 'fail' ? ' fail' : '';
    const title = ev.session_title || (ev.task_id > 0 ? `Session #${ev.task_id}` : ev.trigger || 'Context');
    const meta = [ev.trigger, ev.at > 0 ? ago(now, ev.at) : ''].filter(Boolean).join(' · ');
    const diff = ev.default_action || ev.changed_to ? `<div style="font-size:11.5px;color:var(--accent);margin-top:2px">Would have: ${esc(ev.default_action)} → Changed to: ${esc(ev.changed_to)}</div>` : (ev.note ? `<div style="font-size:11.5px;color:var(--muted);margin-top:2px">${esc(ev.note)}</div>` : '');
    const jump = ev.task_id > 0 ? `<button type="button" class="btn end" onclick="event.stopPropagation();openChat(${ev.task_id})">Open session ›</button>` : '';
    return `<div style="display:flex;gap:8px;align-items:flex-start"><i class="badge${cls}">${esc(ev.kind || 'shown')}</i><div style="flex:1;min-width:0"><div style="font-size:12px"><b>${esc(title)}</b>${meta ? ` <small style="color:var(--faint)">· ${esc(meta)}</small>` : ''}</div>${diff}</div>${jump}</div>`;
  }).join('');
  return `<div style="margin-top:6px;padding:9px 11px;border-radius:8px;background:var(--bg);border:1px solid var(--line);display:flex;flex-direction:column;gap:6px">${rows}</div>`;
}

export function usageDrawerHtml(rule, events, loading, now, ago, scopeName, esc) {
  if (!rule) return '';
  const exp = Math.max(Number(rule.exposures || 0), Number(rule.hits || 0)), acks = Number(rule.acks || 0);
  const body = usageHistoryHtml(events, loading, now, ago, esc);
  return `<div style="position:fixed;inset:0;z-index:40;background:rgba(0,0,0,.45)" onclick="toggleUsage('rule',${rule.id})"></div><aside style="position:fixed;top:0;right:0;bottom:0;z-index:41;width:min(460px,92vw);background:var(--surface);border-left:1px solid var(--line);padding:18px;display:flex;flex-direction:column;gap:10px;overflow:auto"><div style="display:flex;align-items:center;gap:8px"><small style="color:var(--faint)">R${rule.id}</small><i class="badge">${esc(scopeName(rule.scope || ''))}</i><i class="badge${acks > 0 ? ' good' : ''}">${acks} ack${acks === 1 ? '' : 's'} · ${exp} shown</i><button type="button" class="btn end" onclick="overrideRule(this,${rule.id})">Not useful</button><button type="button" class="x" onclick="toggleUsage('rule',${rule.id})" aria-label="Close">✕</button></div><p style="margin:0;font-size:13.5px;line-height:1.5">${esc(rule.text || '')}</p>${body}</aside>`;
}

export function influenceMsgHtml(r, esc) {
  let d = null; try { d = JSON.parse(r.text || ''); } catch {}
  const items = Array.isArray(d?.items) ? d.items : [];
  if (!items.length) return '';
  const ids = items.map(i => (i.kind === 'memory' ? `M${i.id}` : `R${i.id}`)).join(', ');
  const rows = items.map(i => `<div style="padding:6px 8px;border-radius:7px;background:var(--bg);border:1px solid var(--line);font-size:12px"><b>${i.kind === 'memory' ? `M${i.id}` : `R${i.id}`}</b> <span style="color:var(--muted)">Would have:</span> ${esc(i.default_action || '')} <span style="color:var(--accent)">→</span> ${esc(i.changed_to || '')}</div>`).join('');
  return `<details class="steps" style="margin:4px 0 8px"><summary style="color:var(--accent)">Adjusted by ${esc(ids)} (${items.length})</summary><div style="display:flex;flex-direction:column;gap:5px;padding-top:6px">${rows}</div></details>`;
}

export function auditPlanHtml(p, esc) {
  if (!p) return '';
  const loc = p.total_loc >= 1000 ? `${(p.total_loc / 1000).toFixed(1)}k` : String(p.total_loc || 0);
  const steps = (p.steps || []).map((st, i) => `<label class="row session" style="cursor:pointer;padding:8px 10px"><input type="checkbox"${st.enabled ? ' checked' : ''} onchange="toggleAuditStep(${i})"><span><strong>${esc(st.title)}</strong><small>${esc(st.detail)}</small></span></label>`).join('');
  return `<div class="card" style="padding:16px"><div style="display:flex;align-items:center;gap:8px;margin-bottom:10px"><b>Codebase Audit Plan · ${esc(p.name)}</b><button type="button" class="x end" onclick="dismissAudit()" aria-label="Close">✕</button></div><div style="font-size:12px;color:var(--muted);margin-bottom:10px">${p.code_files} files · ${loc} LOC · ${p.git_commits} commits · ${p.test_files} tests (${p.has_property_tests ? 'property tests present' : '0 property tests'}) · ${(p.hotspots || []).length} hotspots · ${p.findings_total || 0} flags</div>${steps}<div class="acts" style="margin-top:12px"><button type="button" class="btn primary" onclick="startAudit(this)">Start audit</button><button type="button" class="btn" onclick="dismissAudit()">Close</button></div></div>`;
}

export function scheduleModalHtml(open, draft, esc) {
  if (!open) return '';
  return `<div style="position:fixed;inset:0;z-index:42;background:rgba(0,0,0,.5);display:flex;align-items:center;justify-content:center;padding:16px" onclick="if(event.target===this)toggleSchedule()"><div class="card" style="width:min(480px,100%);padding:18px;display:flex;flex-direction:column;gap:10px"><div style="display:flex;align-items:center;gap:8px"><b>Schedule / Post via Cloud VM</b><button type="button" class="x end" onclick="toggleSchedule()">✕</button></div><small style="color:var(--faint)">Runs write-only on your Cloud VM so local site blockers stay locked.</small><div style="display:flex;gap:8px"><select id="sch-target" style="padding:7px 9px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><option>X</option><option>LinkedIn</option><option>Instagram</option><option>Email</option><option>Custom</option></select><input id="sch-when" placeholder="When (blank = now, or +2h, tomorrow 9am)" style="flex:1;padding:7px 9px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"></div><textarea id="sch-draft" rows="5" placeholder="Draft post or action…" style="width:100%;padding:8px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg);font:13px/1.45 inherit">${esc(draft || '')}</textarea><div class="acts"><button type="button" class="btn primary" onclick="submitSchedule(this)">Queue on Cloud VM</button><button type="button" class="btn" onclick="toggleSchedule()">Cancel</button></div></div></div>`;
}

export function managerBtnHtml(health) {
  const n = health?.open_decisions?.length || 0;
  return `<button type="button" class="btn${n ? ' primary' : ''}" onclick="toggleManager()">${n ? `Manager · ${n}` : 'Manager'}</button>`;
}

export function knowledgeManagerHtml(health, open, sec, busy, scopeName, esc) {
  if (!open) return '';
  const rr = health?.rules || {}, mm = health?.memories || {}, decs = health?.open_decisions || [], arch = health?.archived || {}, res = health?.research_backing || [];
  const archList = [
    ...(arch.rules || []).slice(0, 12).map(r => ({ kind: 'rule', id: r.id, title: `R${r.id}: ${r.text || ''}` })),
    ...(arch.memories || []).slice(0, 15).map(m => ({ kind: 'memory', id: m.id, title: `${String(m.key || '').replace(/_/g, ' ')}: ${m.value || ''}` })),
    ...(arch.objects || []).slice(0, 10).map(o => ({ kind: 'object', id: o.id, title: `${o.kind || 'item'}: ${o.title || '#' + o.id}` })),
  ];
  const stats = `${rr.active || 0} rules · ${mm.active || 0} memories · ${(rr.archived || 0) + (mm.archived || 0)} archived`;
  const decHtml = decs.map(d => {
    const dt = d.data || {};
    return `<div style="padding:10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);display:flex;flex-direction:column;gap:5px"><div style="display:flex;gap:6px;align-items:center"><b>${esc(d.title || '')}</b>${d.scope ? `<i class="badge">${esc(scopeName(d.scope))}</i>` : ''}${dt.urgent ? '<i class="badge warn">urgent</i>' : ''}</div>${dt.summary ? `<div style="font-size:12.5px;color:var(--muted)">${esc(dt.summary)}</div>` : ''}${dt.recommendation ? `<div style="font-size:11.5px;color:var(--accent)">Suggested: ${esc(dt.recommendation)}</div>` : ''}<div class="acts"><button type="button" class="btn primary" onclick="resolveDecision(${d.id},'keep_newer')">Keep newer</button><button type="button" class="btn" onclick="resolveDecision(${d.id},'keep_older')">Keep older</button><button type="button" class="btn" onclick="resolveDecision(${d.id},'keep_both')">Keep both</button></div></div>`;
  }).join('');
  const archHtml = sec === 'archived' && archList.length ? `<div style="padding:9px;border-radius:8px;background:var(--bg);border:1px solid var(--line);display:flex;flex-direction:column;gap:5px">${archList.slice(0, 15).map(a => `<div style="display:flex;gap:8px;align-items:center"><i class="badge">${esc(a.kind)}</i><span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:12px;color:var(--muted)">${esc(a.title)}</span><button type="button" class="btn" onclick="restoreArchived('${a.kind}',${a.id})">Restore</button></div>`).join('')}</div>` : '';
  const resHtml = sec === 'research' && res.length ? `<div style="padding:10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);display:flex;flex-direction:column;gap:8px">${res.map(r => `<div><b style="font-size:12.5px">${esc(r.area || '')}</b><div style="font-size:12px;color:var(--muted);margin-top:2px">${esc(r.summary || '')}</div>${r.sources?.length ? `<div style="font-size:11px;color:var(--faint);margin-top:2px;font-family:var(--mono)">${esc(r.sources.join(' · '))}</div>` : ''}</div>`).join('')}</div>` : '';
  const toggles = `<div class="acts">${archList.length ? `<button type="button" class="btn" onclick="toggleManagerSec('archived')">${sec === 'archived' ? 'Hide' : 'Archived & Undo'} (${archList.length})</button>` : ''}${res.length ? `<button type="button" class="btn" onclick="toggleManagerSec('research')">${sec === 'research' ? 'Hide' : 'Research backing'} (${res.length})</button>` : ''}</div>`;
  return `<div class="card" style="padding:14px;margin-bottom:12px;display:flex;flex-direction:column;gap:10px"><div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap"><b>Ambient Manager</b><small style="color:var(--faint)">${esc(stats)}</small><button type="button" class="btn primary end" ${busy ? 'disabled' : ''} onclick="runConsolidation()">${busy ? 'Running…' : 'Run consolidation'}</button></div>${decHtml}${toggles}${archHtml}${resHtml}</div>`;
}

export function normalizeMemoryFacts(mem) {
  const out = [];
  const tel = x => ({ memId: Number(x.id || 0), exposures: Number(x.exposures || 0), acks: Number(x.acks || 0), utility: Number(x.utility || 0) });
  for (const x of (mem?.profile || [])) {
    if (!x?.key || x.key === 'chat.selection' || String(x.key).startsWith('ledger:')) continue;
    const domain = factDomain('facts', x.key, x.category);
    out.push({ id: `f:${x.key}`, section: 'facts', category: x.category || domain, domain, key: x.key.replace(/_/g, ' '), value: x.value || '', origin: x.origin || null, ...tel(x) });
  }
  for (const x of (mem?.contacts || [])) {
    const val = [x.relation, x.email, x.phone, x.org, x.notes].filter(Boolean).join(' · ');
    out.push({ id: `c:${x.id || x.name}`, section: 'contacts', category: 'contacts', domain: 'contacts', key: x.name || '', value: val, origin: x.origin || null, ...tel(x) });
  }
  for (const x of (mem?.playbooks || [])) {
    out.push({ id: `p:${x.id || x.host}`, section: 'playbooks', category: 'playbooks', domain: 'playbooks', key: x.title || x.host || '', value: x.steps || '', origin: x.origin || null, ...tel(x) });
  }
  return out;
}

export function knowledgePageHtml({ mem, objects, kinds, creds, tab, kbSubTab, query, openId, learnOpen, learnSteps, learnFocus, learnAi, addCredOpen, credQuery, health, managerOpen, managerSec, managerBusy, usageKey, usageCache, usageLoading, now, ago, scopeName, esc }) {
  const facts = normalizeMemoryFacts(mem);
  const q = String(query || '').trim().toLowerCase();
  const topBar = `<div class="rules-bar">${tab !== 'kb_view' && tab !== 'all' ? `<button type="button" class="btn" onclick="setDataTab('kb_view')">← Knowledge Base</button>` : ''}<button type="button" class="btn${tab === 'kb_view' ? ' primary' : ''}" onclick="setDataTab('kb_view')">Knowledge</button><button type="button" class="btn${tab === 'life_os' ? ' primary' : ''}" onclick="openLifeOS()">Life OS</button><button type="button" class="btn${tab === 'vault' ? ' primary' : ''}" onclick="setDataTab('vault')">Saved Logins (${creds.length})</button><span class="end" style="display:flex;gap:8px">${managerBtnHtml(health)}<button type="button" class="btn primary" onclick="toggleLearn()">Index My Life</button></span></div>${knowledgeManagerHtml(health, managerOpen, managerSec, managerBusy, scopeName, esc)}${personalAuditCardHtml(learnOpen, learnSteps, learnFocus, esc, { ...(learnAi || {}), continuous: health?.index_life?.enabled ?? true })}`;
  const factRow = f => {
    const open = openId === f.id, uKey = f.memId > 0 ? `memory:${f.memId}` : '', uOpen = uKey && usageKey === uKey;
    const lbl = f.acks > 0 ? `${f.acks} ack${f.acks === 1 ? '' : 's'} · ${f.exposures} shown` : `${f.exposures} shown`;
    const util = (f.acks > 0 || f.exposures > 0)
      ? `<button type="button" class="ref-pill${uOpen ? ' on' : ''}" onclick="event.stopPropagation();toggleUsage('memory',${f.memId})" title="Inspect sessions where this knowledge entry was shown or acknowledged">${esc(lbl)} ${uOpen ? '▴' : '▾'}</button>`
      : '';
    const uHtml = uOpen ? usageHistoryHtml(usageCache?.[uKey], usageLoading, now, ago, esc) : '';
    return `<div id="${esc(f.id)}" class="row" style="cursor:pointer;flex-direction:column;align-items:stretch;gap:2px" onclick="toggleKbOrigin(${JSON.stringify(f.id).replace(/"/g, '&quot;')})"><div style="display:flex;gap:14px;align-items:flex-start"><b style="min-width:150px;max-width:200px">${esc(f.key)}</b><span style="flex:1">${esc(f.value)}</span>${util}<small style="color:var(--faint)">${open ? '▾' : '›'}</small></div>${originFoot(f.origin, esc)}${uHtml}${open ? originDrawerHtml(f.origin, esc) : ''}</div>`;
  };
  const objCard = o => {
    const oid = `obj:${o.id}`, open = openId === oid, orig = o.origin || o.data?._origin || null;
    if (o.kind === 'transcript') {
      const txt = String(o.data?.text || o.title || '').trim();
      return `<div class="rule-card" id="obj-${o.id}" style="cursor:pointer" onclick="toggleKbOrigin('${oid}')"><p>${esc(txt)}</p>${originFoot(orig, esc)}${open ? originDrawerHtml(orig, esc) : ''}<div class="rule-card-top"><small>${ago(now, o.updated)}</small><span class="rule-acts end"><button class="btn" data-copy="${esc(txt)}" onclick="event.stopPropagation();copyText(this,this.dataset.copy)">Copy</button><button class="x" onclick="event.stopPropagation();delObj(this,${o.id})" aria-label="Delete">✕</button></span></div></div>`;
    }
    const sum = o.summary || '';
    return `<div class="rule-card" id="obj-${o.id}" style="cursor:pointer" onclick="toggleKbOrigin('${oid}')"><div class="rule-card-top">${o.scope ? `<i class="badge">${esc(scopeName(o.scope))}</i>` : ''}${o.status && o.status !== 'open' ? `<i class="pill">${esc(o.status)}</i>` : ''}<button class="x end" onclick="event.stopPropagation();delObj(this,${o.id})" aria-label="Delete">✕</button></div><h3>${esc(o.title || `#${o.id}`)}</h3>${sum ? `<p class="obj-sum">${esc(sum)}</p>` : ''}${originFoot(orig, esc)}${open ? originDrawerHtml(orig, esc) : ''}${o.has_view ? `<div class="acts"><a class="btn" href="/api/objects/${o.id}/view" target="_blank" rel="noopener" onclick="event.stopPropagation()">Open view</a></div>` : ''}</div>`;
  };
  if (q) {
    const mf = facts.filter(f => `${f.key} ${f.value} ${f.origin?.source || ''} ${f.origin?.session_title || ''}`.toLowerCase().includes(q));
    const mo = objects.filter(o => `${o.title || ''} ${o.summary || ''} ${o.kind || ''} ${o.data?.text || ''} ${o.origin?.source || ''}`.toLowerCase().includes(q));
    return topBar
      + (mf.length ? `<div class="label">Memory matches<span class="count">${mf.length}</span></div><div class="card">${mf.map(factRow).join('')}</div>` : '')
      + (mo.length ? `<div class="label">Captured data matches<span class="count">${mo.length}</span></div><div class="rules-grid">${mo.map(objCard).join('')}</div>` : '')
      + (!mf.length && !mo.length ? '<div class="empty">No matching entries in your Knowledge Base.</div>' : '');
  }
  const labelFor = id => id === 'vault' ? 'Saved Logins' : id.replace(/[_-]/g, ' ').replace(/^\w/, c => c.toUpperCase());
  if (tab === 'all') {
    const cats = [...new Set([...facts.map(f => f.domain), 'contacts', 'playbooks', 'vault'])];
    const domCards = cats.map(id => {
      const cnt = id === 'vault' ? creds.length : facts.filter(f => f.domain === id).length;
      return `<button type="button" class="rule-card" style="text-align:left;cursor:pointer" onclick="setDataTab(${JSON.stringify(id).replace(/"/g, '&quot;')})"><div class="rule-card-top"><b>${esc(labelFor(id))}</b><span class="count end">${cnt}</span></div></button>`;
    }).join('');
    const kindCards = (kinds || []).map(k => {
      const first = objects.find(o => o.kind === k.kind);
      const prev = first ? String(first.kind === 'transcript' ? (first.data?.text || '') : (first.title || first.summary || '')).trim().slice(0, 90) : '';
      return `<button type="button" class="rule-card" style="text-align:left;cursor:pointer" onclick="setDataTab(${JSON.stringify('obj:' + k.kind).replace(/"/g, '&quot;')})"><div class="rule-card-top"><b>${esc(k.kind === 'action_default' ? 'Action Defaults' : k.kind.replace(/[_-]/g, ' '))}</b><span class="count end">${k.count}</span></div>${prev ? `<p style="margin:6px 0 0;color:var(--muted);font-size:12.5px">${esc(prev)}</p>` : ''}</button>`;
    }).join('');
    return topBar
      + `<div class="label">Personal Knowledge</div><div class="rules-grid">${domCards}</div>`
      + (kindCards ? `<div class="label">Captured Data</div><div class="rules-grid">${kindCards}</div>` : '');
  }
  if (tab === 'kb_view') return topBar + `<iframe id="kb-frame" class="dash ready" src="/api/knowledge/view?tab=${encodeURIComponent(kbSubTab || 'overview')}" style="width:100%;min-height:76vh;border:0;border-radius:14px;background:var(--bg)"></iframe>`;
  if (tab === 'life_os') return topBar + `<iframe id="life-frame" class="dash ready" src="/api/life/view" style="width:100%;min-height:74vh;border:0;border-radius:14px;background:var(--bg)"></iframe>`;
  if (tab === 'vault') return topBar + vaultSectionHtml(creds, addCredOpen, true, credQuery, esc);
  if (tab.startsWith('obj:')) {
    const kind = tab.slice(4), list = objects.filter(o => o.kind === kind);
    return topBar + `<div class="label">${esc(kind.replace(/[_-]/g, ' '))}<span class="count">${list.length}</span></div>` + (list.length ? `<div class="rules-grid">${list.map(objCard).join('')}</div>` : '<div class="empty">No entries yet.</div>');
  }
  const rows = facts.filter(f => f.domain === tab || f.section === tab);
  return topBar + `<div class="label">${esc(labelFor(tab))}<span class="count">${rows.length}</span></div>` + (rows.length ? `<div class="card">${rows.map(factRow).join('')}</div>` : '<div class="empty">No entries in this category yet. Click Index My Life to populate it.</div>');
}
function autoAllowsHtml(list, esc) {
  if (!Array.isArray(list) || !list.length) return '';
  const lbl = t => ({ mac_authenticate: 'Mac admin password', delete_apple: 'Delete Apple Calendar / Reminder' })[String(t || '').trim().toLowerCase()] || String(t || '').replace(/_/g, ' ');
  return `<div style="margin:6px 0 12px"><div class="label" style="margin-bottom:6px">Auto-approved permissions<span class="count">${list.length}</span></div><div style="display:flex;flex-wrap:wrap;gap:8px">${list.map(o => `<span style="display:inline-flex;align-items:center;gap:6px;padding:5px 10px;border-radius:999px;background:var(--surface);border:1px solid var(--line);font-size:12px"><b>${esc(lbl(o.title))}</b>${o.scope ? `<small style="color:var(--faint)">${esc(o.scope)}</small>` : ''}<button type="button" class="btn" style="padding:2px 7px;font-size:11px;cursor:pointer" onclick="delObj(this,${o.id})">Ask again ×</button></span>`).join('')}</div></div>`;
}
