// Shared web/mobile/extension attachment composer. Keep drafts until sending succeeds.
export const MAX_ATTACHMENT = 25 * 1024 * 1024;
export function sendsOnEnter(e) { return e.key === 'Enter' && !e.shiftKey && !e.isComposing; }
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
  root.addEventListener('paste', e => { if (e.clipboardData?.files.length) { e.preventDefault(); add(e.clipboardData.files); } });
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

export const DEFAULT_LEARN_STEPS = [
  { id: 'browser_platforms', title: 'Browser, search history & saved accounts', detail: 'Discover whichever web accounts, bookmarks, search history & logins you use across work, craft, reading, media, social, health & hobbies (read-only)', sensitive: false, enabled: true },
  { id: 'people_calendar', title: 'Multi-year mail, messaging, contacts & calendar', detail: 'Discover every installed or logged-in email, chat, contacts, calendar & reminders app to map relationships, commitments & life rhythms (read-only)', sensitive: false, enabled: true },
  { id: 'local_workspace', title: 'Local files, creative work, projects & notes', detail: 'Discover and inspect local folders, cloud drives, documents, creative/professional projects, installed apps & Hive notes without altering raw notes', sensitive: false, enabled: true },
  { id: 'family_biography', title: 'Biography, family, roots & life history', detail: 'Cross-reference multi-year archives, contacts & documents for family & close circle, career/craft, learning milestones, hometowns & languages', sensitive: true, enabled: false },
  { id: 'maps_orders', title: 'Places, travel, commerce, media & interests', detail: 'Discover whichever maps, travel, dining, commerce, reading, podcasts, music, health & hobby services you use to understand places, routines & tastes (read-only)', sensitive: true, enabled: false },
  { id: 'photos_visual', title: 'Photos, media libraries & visual trail', detail: 'Discover whichever local or cloud photo libraries & image folders exist to inspect GPS places, people, trips, screenshots & visual milestones (read-only)', sensitive: true, enabled: false },
  { id: 'finance_spending', title: 'Financial records, receipts & spending habits', detail: 'Read-only scan of whichever bank/card portals, payment apps, statements & receipts exist for subscriptions & spending patterns (redacts account/card/SSN numbers)', sensitive: true, enabled: false },
];
export function learnStepsForDepth(depth, prev = DEFAULT_LEARN_STEPS) {
  const is3 = depth === 'exhaustive' || depth === 'total', is4 = depth === 'total';
  return prev.map(s => ({ ...s, enabled: s.id === 'finance_spending' ? is4 : ['family_biography', 'maps_orders', 'photos_visual'].includes(s.id) ? is3 : true }));
}

export const KB_DOMAINS = [
  { id: 'operating_style', title: 'Working Style & Guardrails', detail: 'How agents act, approve, attribute & communicate — CoALA/Letta profile' },
  { id: 'commitments', title: 'Commitments & Schedules', detail: 'Active roles, schedules & time-bound deadlines — TTL-aware' },
  { id: 'environment', title: 'Projects, Tools & Environment', detail: 'Devices, accounts, repos & workflows — loaded JIT on matching context' },
  { id: 'people_orgs', title: 'People & Organizations', detail: 'Teams, clubs, roles & affiliations — loaded JIT on entity mention' },
  { id: 'biography', title: 'Background & Life History', detail: 'Education, family, hometowns & milestones — cold retrieval only' },
  { id: 'habits_prefs', title: 'Habits, Places & Preferences', detail: 'Communication channels, routines, tastes & interests' },
  { id: 'contacts', title: 'People & Contacts', detail: 'Collaborators, teammates, advisors & organizations' },
  { id: 'playbooks', title: 'Site Playbooks', detail: 'Verified navigation & workflow recipes across sites' },
  { id: 'vault', title: 'Saved Logins', detail: 'Encrypted blind-fill website logins (passwords never exposed)' },
];
const KB_CATS = new Set(['operating_style', 'commitments', 'environment', 'people_orgs', 'biography', 'habits_prefs']);

export function factDomain(section, key, category = '') {
  if (section === 'contacts') return 'contacts';
  if (section === 'playbooks') return 'playbooks';
  const cat = String(category || '').trim().toLowerCase();
  if (KB_CATS.has(cat)) return cat;
  const k = String(key || '').toLowerCase();
  if (/(approval|authorship|decision_style|learning_feedback|guardrail|boundary|operating_style|style|feedback|visibility|attribution|policy|workflow_rule)/.test(k)) return 'operating_style';
  if (/(schedule|calendar|commitment|deadline|meeting|decisions_|correspondence|academic_context|semester|term|upcoming|office_hour)/.test(k)) return 'commitments';
  if (/(developer|device|badger|vm|server|repo|project|codec|hive|hub_workflow|hardware|stack|tool|github|keychain|safari|browser|cli|editor|operating_priorities)/.test(k)) return 'environment';
  if (/(family|parent|mother|father|sibling|brother|sister|elementary|middle_school|high_school|hometown|early_leadership|course_history|biography|born|childhood|alumni|origin_story|milestone)/.test(k)) return 'biography';
  if (/(club|org|leadership|role|grant|team|member|officer|mission|disambiguation|name_history|affiliation|university|advisor)/.test(k)) return 'people_orgs';
  return 'habits_prefs';
}

export function personalAuditCardHtml(open, steps, focus, depth, esc) {
  if (!open) return '';
  const d = ['thorough', 'exhaustive', 'total'].includes(depth) ? depth : 'thorough';
  const depths = [['thorough', 'Broad (100×)'], ['exhaustive', 'Exhaustive (1,000×)'], ['total', 'Deep Search (10,000×)']];
  const dBtns = depths.map(([id, lbl]) => `<button type="button" class="rules-pill${d === id ? ' on' : ''}" onclick="setLearnDepth('${id}')">${esc(lbl)}</button>`).join('');
  const hasSens = steps.some(s => s.sensitive && s.enabled);
  const disc = d === 'total'
    ? ['Deep Search (10,000× · 4 OOM) — Complete Personal Discovery', 'Multi-hour /goal run with ≥8 recursive subagent waves. First discovers whichever apps, accounts, cloud drives, photo libraries, maps, commerce, media, and financial services you actually use, then builds a deep cited biography (all account/card/SSN numbers strictly redacted). Uncheck any track below to exclude it.', true]
    : d === 'exhaustive'
      ? ['Exhaustive (1,000× · 3 OOM) — Full History, Places & Interests', 'Multi-wave /goal run (≥4 waves) discovering your multi-year mail/messaging archives, biography & career/craft history, places/travel/commerce/media/hobby services, and photo Places/People/Trips metadata (read-only). Financial records stay off unless checked below.', true]
      : ['Broad (100× · 2 OOM) — Deep Life & Work Sweep', 'Multi-wave /goal run (≥2 waves) discovering your active saved browser logins, search history, multi-year mail/messaging/contacts/calendar apps, and local files, projects & cloud drives. Sensitive biography, places/commerce, photo, and financial tracks stay off unless enabled below.', hasSens];
  const rows = steps.map((s, i) => `<label style="display:flex;gap:8px;align-items:flex-start;margin:6px 0;font-size:13px;cursor:pointer"><input type="checkbox"${s.enabled ? ' checked' : ''} onchange="toggleLearnStep(${i})"><span><b>${esc(s.title)}</b>${s.sensitive ? ' <span class="badge" style="color:var(--honey);background:rgba(240,180,58,.15)">Sensitive</span>' : ''}<small style="display:block;color:var(--muted)">${esc(s.detail)}</small></span></label>`).join('');
  const goLbl = d === 'total' ? 'Start Deep Search (10,000×)' : d === 'exhaustive' ? 'Start Exhaustive (1,000×)' : 'Start Broad (100×)';
  return `<div class="card" style="padding:16px;margin-bottom:12px"><div style="display:flex;align-items:center;gap:8px;margin-bottom:8px"><b>Learn About Me</b><button type="button" class="x end" onclick="toggleLearn()" aria-label="Close">✕</button></div><div style="margin:0 0 10px"><small style="display:block;color:var(--faint);margin-bottom:4px">Search depth</small><div class="rules-pills">${dBtns}</div></div><div style="padding:10px 12px;border-radius:10px;margin:0 0 10px;font-size:12px;line-height:1.45;background:${disc[2] ? 'rgba(240,180,58,.1)' : 'var(--bg)'};border:1px solid ${disc[2] ? 'rgba(240,180,58,.45)' : 'var(--line)'}"><b style="display:block;margin-bottom:2px;color:${disc[2] ? 'var(--honey)' : 'var(--fg)'}">${esc(disc[0])}</b><span style="color:var(--muted)">${esc(disc[1])}</span></div>${rows}<input id="learn-focus" value="${esc(focus)}" placeholder="Optional focus (e.g. career, creative work, family, interests, habits, places…)" oninput="setLearnFocus(this.value)" style="width:100%;margin-top:8px;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><div class="acts" style="margin-top:12px"><button type="button" class="btn primary" onclick="startLearn(this)">${esc(goLbl)}</button><button type="button" class="btn" onclick="toggleLearn()">Close</button></div></div>`;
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

export function normalizeMemoryFacts(mem) {
  const out = [];
  const tel = x => ({ exposures: Number(x.exposures || 0), acks: Number(x.acks || 0), utility: Number(x.utility || 0) });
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

export function knowledgePageHtml({ mem, objects, kinds, creds, tab, query, openId, learnOpen, learnSteps, learnFocus, learnDepth, addCredOpen, credQuery, now, ago, scopeName, esc }) {
  const facts = normalizeMemoryFacts(mem);
  const q = String(query || '').trim().toLowerCase();
  const topBar = `<div class="rules-bar">${tab !== 'all' ? `<button type="button" class="btn" onclick="setDataTab('all')">← Knowledge Base</button>` : ''}<label class="rules-find" style="flex:1;max-width:340px"><input id="kb-find" type="search" value="${esc(query || '')}" placeholder="Search Knowledge Base…" aria-label="Search Knowledge Base" oninput="setKbQuery(this.value)"></label><button type="button" class="btn primary end" onclick="toggleLearn()">Learn About Me</button></div>${personalAuditCardHtml(learnOpen, learnSteps, learnFocus, learnDepth, esc)}`;
  const factRow = f => {
    const open = openId === f.id;
    const util = f.acks > 0
      ? `<i class="badge" title="Active agent acknowledgments vs passive prompt injections">${f.acks} ack${f.acks === 1 ? '' : 's'} · ${f.exposures} shown</i>`
      : f.exposures > 0
        ? `<i class="badge unused" title="Passive prompt exposures without explicit acknowledgment">${f.exposures} shown</i>`
        : '';
    return `<div id="${esc(f.id)}" class="row" style="cursor:pointer;flex-direction:column;align-items:stretch;gap:2px" onclick="toggleKbOrigin(${JSON.stringify(f.id).replace(/"/g, '&quot;')})"><div style="display:flex;gap:14px;align-items:flex-start"><b style="min-width:150px;max-width:200px">${esc(f.key)}</b><span style="flex:1">${esc(f.value)}</span>${util}<small style="color:var(--faint)">${open ? '▾' : '›'}</small></div>${originFoot(f.origin, esc)}${open ? originDrawerHtml(f.origin, esc) : ''}</div>`;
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
  if (tab === 'all') {
    const domCards = KB_DOMAINS.map(d => {
      const cnt = d.id === 'vault' ? creds.length : facts.filter(f => f.domain === d.id).length;
      return `<button type="button" class="rule-card" style="text-align:left;cursor:pointer" onclick="setDataTab('${d.id}')"><div class="rule-card-top"><b>${esc(d.title)}</b><span class="count end">${cnt}</span></div><p style="margin:4px 0 0;color:var(--muted);font-size:12.5px">${esc(d.detail)}</p></button>`;
    }).join('');
    const kindCards = (kinds || []).map(k => `<button type="button" class="rule-card" style="text-align:left;cursor:pointer" onclick="setDataTab(${JSON.stringify('obj:' + k.kind).replace(/"/g, '&quot;')})"><div class="rule-card-top"><b>${esc(k.kind.replace(/[_-]/g, ' '))}</b><span class="count end">${k.count}</span></div><p style="margin:4px 0 0;color:var(--muted);font-size:12.5px">Click to explore &amp; inspect source origins</p></button>`).join('');
    return topBar
      + `<div class="label">Personal Knowledge</div><div class="rules-grid">${domCards}</div>`
      + (kindCards ? `<div class="label">Captured Data</div><div class="rules-grid">${kindCards}</div>` : '');
  }
  if (tab === 'vault') return topBar + vaultSectionHtml(creds, addCredOpen, true, credQuery, esc);
  if (tab.startsWith('obj:')) {
    const kind = tab.slice(4), list = objects.filter(o => o.kind === kind);
    return topBar + `<div class="label">${esc(kind.replace(/[_-]/g, ' '))}<span class="count">${list.length}</span></div>` + (list.length ? `<div class="rules-grid">${list.map(objCard).join('')}</div>` : '<div class="empty">No entries yet.</div>');
  }
  const dom = KB_DOMAINS.find(d => d.id === tab);
  const rows = facts.filter(f => f.domain === tab || f.section === tab);
  return topBar + `<div class="label">${esc(dom?.title || tab)}<span class="count">${rows.length}</span></div>` + (rows.length ? `<div class="card">${rows.map(factRow).join('')}</div>` : '<div class="empty">No entries in this category yet. Click Learn About Me to populate it.</div>');
}
