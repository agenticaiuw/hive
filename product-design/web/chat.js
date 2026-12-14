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
  { id: 'browser_platforms', title: 'Explore browser & saved platforms', detail: 'Sign into saved websites via the encrypted vault and read open tabs & active services (strictly read-only)', enabled: true },
  { id: 'local_workspace', title: 'Scan local projects, repos & notes', detail: 'Inspect active folders, git history, writing voice, and Hive notes', enabled: true },
  { id: 'people_calendar', title: 'Map people, calendar & commitments', detail: 'Read Calendar, Reminders, Contacts, and recent threads for schedules & key people', enabled: true },
  { id: 'knowledge_synthesis', title: 'Synthesize personal knowledge base', detail: 'Save durable facts, contacts, and playbooks into Memory + live Profile Workspace', enabled: true },
];

export function personalAuditCardHtml(open, steps, focus, esc) {
  if (!open) return '';
  const rows = steps.map((s, i) => `<label style="display:flex;gap:8px;align-items:flex-start;margin:6px 0;font-size:13px;cursor:pointer"><input type="checkbox"${s.enabled ? ' checked' : ''} onchange="toggleLearnStep(${i})"><span><b>${esc(s.title)}</b><small style="display:block;color:var(--muted)">${esc(s.detail)}</small></span></label>`).join('');
  return `<div class="card" style="padding:16px;margin-bottom:12px"><div style="display:flex;align-items:center;gap:8px;margin-bottom:6px"><b>Learn About Me</b><button type="button" class="x end" onclick="toggleLearn()" aria-label="Close">✕</button></div><p style="font-size:12.5px;color:var(--muted);margin:0 0 10px">Agents inspect your connected browser, saved logins (strictly read-only), local repos, and calendar to build your knowledge base.</p>${rows}<input id="learn-focus" value="${esc(focus)}" placeholder="Optional focus (e.g. classes, startups, key contacts…)" oninput="setLearnFocus(this.value)" style="width:100%;margin-top:8px;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><div class="acts" style="margin-top:12px"><button type="button" class="btn primary" onclick="startLearn(this)">Start learning</button><button type="button" class="btn" onclick="toggleLearn()">Close</button></div></div>`;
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
