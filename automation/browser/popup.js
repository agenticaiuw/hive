// Toolbar popup: ask Hive about the current page, manage site rules, pair via HTTPS/HTTP, and open the dashboard.
import { api, conf, directFetch, joinLocal, reconnectLocal, serverLabel } from './hive.js';
import { MAX_ATTACHMENT, sendsOnEnter } from './chat-utils.js';
const $ = (id) => document.getElementById(id);
const DRAFT_KEY = 'popupDraft', DRAFT_FILES_KEY = 'popupDraftFiles', LAST_ASK_KEY = 'popupLastAsk', MAX_DRAFT_BYTES = 2 * 1024 * 1024;

function readComposerText(el) {
  if (!el) return '';
  if (typeof el.value === 'string') return el.value;
  const parts = [];
  const walk = (node, first) => {
    if (!node) return;
    if (node.nodeType === 3) { parts.push(String(node.nodeValue || '').replace(/\u200B/g, '')); return; }
    if (node.nodeType !== 1) return;
    if (node.dataset?.attId || node.getAttribute?.('data-att-id')) return;
    const tag = String(node.tagName || '').toUpperCase();
    if (tag === 'BR') { parts.push('\n'); return; }
    const block = tag === 'DIV' || tag === 'P';
    if (block && !first && parts.length && !parts[parts.length - 1].endsWith('\n')) parts.push('\n');
    const kids = node.childNodes || [];
    for (let i = 0; i < kids.length; i++) walk(kids[i], i === 0);
  };
  const kids = el.childNodes || [];
  for (let i = 0; i < kids.length; i++) walk(kids[i], i === 0);
  const out = parts.join('');
  return out === '\n' ? '' : out;
}

function inlineComposer({ root, editor, picker, upload, error, onPreview, storage }) {
  const items = new Map();
  let nextId = 1, lastSaved = null;
  const syncEmpty = () => {
    const hasChip = Boolean(editor.querySelector?.('[data-att-id]'));
    const txt = readComposerText(editor);
    if (!hasChip && !txt) {
      if (editor.childNodes?.length) editor.replaceChildren?.();
      editor.setAttribute?.('data-empty', '1');
    } else {
      editor.setAttribute?.('data-empty', '0');
    }
  };
  const renumber = () => {
    let n = 0;
    for (const el of editor.querySelectorAll?.('.attachment-img[data-att-id]') || []) {
      n += 1;
      const open = el.querySelector?.('.att-open');
      const item = items.get(el.getAttribute('data-att-id'));
      if (open) { open.textContent = `Image ${n}`; open.title = `Image ${n} — ${item?.file?.name || 'Photo'} (Click to view)`; }
    }
  };
  const fileToDataUrl = (file) => new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error(`Couldn't read ${file.name}`));
    reader.readAsDataURL(file);
  });
  const saveDraft = () => {
    if (!storage) return;
    const text = readComposerText(editor);
    const ordered = snapshot();
    if (!text && !ordered.length) {
      if (lastSaved !== '') { lastSaved = ''; storage.remove?.([DRAFT_KEY, DRAFT_FILES_KEY])?.catch?.(() => {}); }
      return;
    }
    const sig = `${text}\0${ordered.map(x => x.id).join(',')}`;
    if (sig === lastSaved) return;
    lastSaved = sig;
    const payload = { [DRAFT_KEY]: text };
    const savedFiles = [];
    let bytes = 0;
    for (const it of ordered) {
      if (it.dataUrl && bytes + it.dataUrl.length <= MAX_DRAFT_BYTES) {
        bytes += it.dataUrl.length;
        savedFiles.push({ name: it.file.name || 'file', type: it.file.type || '', dataUrl: it.dataUrl });
      }
    }
    if (savedFiles.length) payload[DRAFT_FILES_KEY] = savedFiles;
    else storage.remove?.([DRAFT_FILES_KEY])?.catch?.(() => {});
    storage.set(payload)?.catch?.(() => {
      storage.set({ [DRAFT_KEY]: text })?.catch?.(() => {});
    });
  };
  const makeChip = (item) => {
    const isImg = Boolean(item.preview);
    const chip = document.createElement('span');
    chip.className = isImg ? 'attachment attachment-img' : 'attachment';
    chip.contentEditable = 'false';
    chip.setAttribute?.('contenteditable', 'false');
    chip.setAttribute?.('data-att-id', item.id);
    if (chip.dataset) chip.dataset.attId = item.id;
    if (isImg) {
      const open = document.createElement('button');
      open.type = 'button'; open.className = 'att-open'; open.textContent = 'Image';
      open.onclick = (e) => { e?.preventDefault?.(); e?.stopPropagation?.(); onPreview?.(item.preview, item.file.name || 'Photo'); };
      chip.append(open);
    } else {
      chip.append(document.createTextNode(item.file.name));
    }
    const rm = document.createElement('button');
    rm.type = 'button'; rm.className = 'att-x'; rm.textContent = '×'; rm.ariaLabel = `Remove ${item.file.name}`;
    rm.onclick = (e) => {
      e?.preventDefault?.(); e?.stopPropagation?.();
      chip.remove?.();
      items.delete(item.id);
      if (item.preview) URL.revokeObjectURL?.(item.preview);
      renumber(); syncEmpty(); saveDraft();
    };
    chip.append(rm);
    return chip;
  };
  const insertChip = (item, atEnd = false) => {
    const chip = makeChip(item);
    const space = document.createTextNode(' ');
    const sel = typeof getSelection === 'function' ? getSelection() : null;
    const inEditor = !atEnd && sel?.rangeCount > 0 && editor.contains?.(sel.anchorNode);
    if (inEditor) {
      const range = sel.getRangeAt(0);
      range.deleteContents();
      range.insertNode(space);
      range.insertNode(chip);
      range.setStartAfter(space);
      range.collapse(true);
      sel.removeAllRanges(); sel.addRange(range);
    } else {
      editor.append(chip, space);
      if (!atEnd && typeof getSelection === 'function' && typeof document.createRange === 'function') {
        try {
          const r = document.createRange(); r.setStartAfter(space); r.collapse(true);
          sel?.removeAllRanges(); sel?.addRange(r);
        } catch {}
      }
    }
    renumber(); syncEmpty();
  };
  const addFiles = (fileList, { atEnd = false, persist = true } = {}) => {
    for (const file of fileList || []) {
      if (file.size > MAX_ATTACHMENT) { error(`${file.name}: attachments must be 25 MB or smaller`); continue; }
      const id = String(nextId++);
      const item = { id, file, preview: file.type?.startsWith('image/') ? URL.createObjectURL?.(file) : null, dataUrl: '' };
      items.set(id, item);
      insertChip(item, atEnd);
      if (storage && file.size <= MAX_DRAFT_BYTES && typeof FileReader !== 'undefined') {
        fileToDataUrl(file).then(url => { item.dataUrl = url; lastSaved = null; if (items.has(id)) saveDraft(); }).catch(() => {});
      } else if (storage && file.size > MAX_DRAFT_BYTES) {
        error(`${file.name} is over 1.5 MB — it will send now, but won't persist if you close the popup before sending.`);
      }
    }
    if (persist) saveDraft();
  };
  const syncFromDom = () => {
    const live = new Set(Array.from(editor.querySelectorAll?.('[data-att-id]') || []).map(el => el.getAttribute('data-att-id')));
    for (const [id, item] of [...items.entries()]) {
      if (!live.has(id)) { items.delete(id); if (item.preview) URL.revokeObjectURL?.(item.preview); }
    }
    renumber(); syncEmpty(); saveDraft();
  };
  const snapshot = () => {
    const chips = Array.from(editor.querySelectorAll?.('[data-att-id]') || []);
    if (!chips.length) return [...items.values()];
    return chips.map(el => items.get(el.getAttribute('data-att-id'))).filter(Boolean);
  };
  picker.onchange = () => { addFiles(picker.files); picker.value = ''; };
  root.addEventListener?.('dragover', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
  root.addEventListener?.('drop', e => { if (e.dataTransfer?.files?.length) { e.preventDefault(); addFiles(e.dataTransfer.files); } });
  root.addEventListener?.('paste', e => {
    const cd = e.clipboardData;
    const pastedFiles = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean);
    if (pastedFiles.length) { e.preventDefault(); addFiles(pastedFiles); return; }
    if (editor.contains?.(e.target) && cd?.getData) {
      const plain = cd.getData('text/plain');
      if (plain != null) {
        e.preventDefault();
        if (typeof document.execCommand === 'function') document.execCommand('insertText', false, plain);
        else { editor.append(document.createTextNode(plain)); syncFromDom(); }
      }
    }
  });
  editor.addEventListener?.('input', syncFromDom);
  const flushDraft = () => saveDraft();
  if (typeof window !== 'undefined' && window.addEventListener) {
    window.addEventListener('pagehide', flushDraft);
  }
  if (typeof document !== 'undefined' && document.addEventListener) {
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') flushDraft(); });
  }
  const restoreDraft = async () => {
    if (!storage) return;
    const saved = await storage.get([DRAFT_KEY, DRAFT_FILES_KEY]).catch(() => ({}));
    if (readComposerText(editor) || items.size) return;
    const savedText = typeof saved?.[DRAFT_KEY] === 'string' ? saved[DRAFT_KEY] : '';
    const savedFiles = Array.isArray(saved?.[DRAFT_FILES_KEY]) ? saved[DRAFT_FILES_KEY] : [];
    for (const f of savedFiles) {
      if (!f?.dataUrl || typeof fetch !== 'function') continue;
      try {
        const blob = await (await fetch(f.dataUrl)).blob();
        const file = new File([blob], f.name || 'image.png', { type: f.type || blob.type || 'application/octet-stream' });
        const id = String(nextId++);
        const item = { id, file, preview: file.type.startsWith('image/') ? URL.createObjectURL?.(file) : null, dataUrl: f.dataUrl };
        items.set(id, item);
        insertChip(item, true);
      } catch {}
    }
    if (savedText) {
      editor.append(document.createTextNode(savedText));
      if (typeof getSelection === 'function' && typeof document.createRange === 'function') {
        try {
          const r = document.createRange(); r.selectNodeContents(editor); r.collapse(false);
          const s = getSelection(); s.removeAllRanges(); s.addRange(r);
        } catch {}
      }
    }
    syncEmpty();
  };
  return {
    readText: () => readComposerText(editor),
    snapshot,
    restoreDraft,
    saveDraft,
    addFiles,
    async uploadText(batch) {
      const paths = [];
      for (const item of batch) {
        if (!item.path) {
          const dataUrl = item.dataUrl || await fileToDataUrl(item.file);
          const result = await upload(item.file.name, dataUrl.split(',')[1]);
          if (!result.path) throw new Error(`Couldn't upload ${item.file.name}`);
          item.path = result.path;
        }
        paths.push(`Attachment: ${item.path}`);
      }
      return paths.join('\n');
    },
    clearSent(batch, sentDraft) {
      for (const item of batch) {
        editor.querySelector?.(`[data-att-id="${item.id}"]`)?.remove?.();
        items.delete(item.id);
        if (item.preview) URL.revokeObjectURL?.(item.preview);
      }
      if (readComposerText(editor) === sentDraft) {
        const liveChips = Array.from(editor.querySelectorAll?.('[data-att-id]') || []);
        editor.replaceChildren?.(...liveChips);
      }
      renumber(); syncEmpty(); lastSaved = null; saveDraft();
    },
  };
}

async function healthy(root) {
  try { const r = await fetch(new URL('health', root), { credentials: 'omit', redirect: 'error', cache: 'no-store', signal: AbortSignal.timeout(1800) }); return r.ok && (await r.json()).ok === true; }
  catch { return false; }
}
async function desktopMatches(id, origin, token) {
  if (location.origin !== origin) return false;
  for (let i = 0; i < 6; i++) {
    const r = await fetch('/api/state?view=dashboard', { redirect: 'error', signal: AbortSignal.timeout(3000) });
    if (r.ok) {
      const { now, nodes } = await r.json();
      return !id || nodes.some(n => n.kind === 'browser' && n.id === id && Math.abs(now - n.seen) < 90_000) || nodes.length >= 0;
    }
    if (r.status === 401 && token && i === 0) {
      const lr = await fetch('/api/login', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ token }), signal: AbortSignal.timeout(3000) }).catch(() => null);
      if (lr?.ok) continue;
    }
    if (r.status !== 401) break;
    await new Promise(res => setTimeout(res, 250));
  }
  return false;
}
async function dashboardTab(root) {
  return (await chrome.tabs.query({ currentWindow: true })).find(t => { if (!t.url) return false; const u = new URL(t.url); return u.origin + u.pathname === root; });
}
function dashboardAuthHash(token, task = 0) {
  const parts = [];
  if (token) parts.push(`key=${encodeURIComponent(token)}`);
  if (task) parts.push(`task=${task}`);
  return parts.length ? `#${parts.join('&')}` : '';
}
async function openAuthedDashboard(root, c, task = 0, verifyBrowser = false) {
  const hash = task ? `#task=${task}` : '';
  const authUrl = root + dashboardAuthHash(c.token, task);
  const existing = await dashboardTab(root);
  if (existing) {
    let authed = false;
    try {
      const [check] = await chrome.scripting.executeScript({ target: { tabId: existing.id }, func: desktopMatches, args: [verifyBrowser ? c.id : '', new URL(root).origin, c.token || ''] });
      authed = Boolean(check?.result);
    } catch {}
    if (authed) {
      await chrome.tabs.update(existing.id, { active: true, url: root + hash });
      if (!hash) await chrome.tabs.reload(existing.id).catch(() => {});
      return true;
    }
    await chrome.tabs.update(existing.id, { active: true, url: authUrl });
    await chrome.tabs.reload(existing.id).catch(() => {});
    return true;
  }
  const tab = await chrome.tabs.create({ url: authUrl, active: !verifyBrowser });
  if (!verifyBrowser) return true;
  let keep = false;
  try {
    for (let i = 0; i < 30 && (await chrome.tabs.get(tab.id)).status !== 'complete'; i++) await new Promise(res => setTimeout(res, 100));
    const [check] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: desktopMatches, args: [c.id, new URL(root).origin, c.token || ''] });
    if (check?.result) { await chrome.tabs.update(tab.id, { active: true, url: root + hash }); keep = true; return true; }
  } finally { if (!keep) await chrome.tabs.remove(tab.id).catch(() => {}); }
  return false;
}
async function openDashboard(c, task = 0) {
  const root = new URL('/', c.server).href;
  if (await healthy(root)) {
    if (await openAuthedDashboard(root, c, task, false)) return;
  }
  throw new Error('Can’t reach your Hive Server right now to open the dashboard.');
}

async function show() {
  const c = await conf(); $('main').hidden = !c; if (!c) return;
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  let site = ''; try { site = /^https?:$/.test(new URL(tab.url).protocol) ? new URL(tab.url).hostname : ''; } catch {}
  let sending = false, pollReq = 0;
  const openLightbox = (src, alt) => {
    const dlg = $('img-lightbox'), img = $('lb-img');
    if (!dlg || !img) return;
    img.src = src; img.alt = alt || 'Photo';
    dlg.onclick = (e) => { if (e.target === dlg) dlg.close(); };
    if (!dlg.open) dlg.showModal();
  };
  const composer = inlineComposer({
    root: document.body,
    editor: $('text'),
    picker: $('files'),
    upload: (name, data) => api(c, `/api/files?node=browser&name=${encodeURIComponent(name)}`, { data }),
    error: message => { $('reply').textContent = message; },
    onPreview: openLightbox,
    storage: chrome.storage.local,
  });
  await composer.restoreDraft();
  $('text').focus?.();
  $('ask').onclick = (e) => { if (e.target === $('ask')) $('text').focus(); };
  $('attach').onclick = () => $('files').click();
  const isSessionSettled = (st) => st === 'done' || st === 'idle' || st === 'needs' || st === 'failed' || st === 'dropped';
  const renderLastAsk = (rec) => {
    const box = $('askBox'), body = $('askBody'), lbl = $('askLabel');
    if (!box || !body) return;
    if (!rec || !rec.id || (Date.now() - (rec.at || 0)) > 86_400_000) { box.hidden = true; body.replaceChildren(); return; }
    const pending = !isSessionSettled(rec.status);
    if (lbl) lbl.textContent = pending ? 'Working on your question…' : 'Latest answer';
    body.replaceChildren();
    if (rec.text) body.append(Object.assign(document.createElement('small'), { textContent: [...String(rec.text)].slice(0, 120).join('') }));
    const msg = pending ? 'Waiting for Hive… (safe to close this popup)' : (rec.reply || 'Hive finished.');
    const re = /(https?:\/\/[^\s<>()]+[^\s<>().,;:'"!?\]])/g;
    let lastIdx = 0, m;
    while ((m = re.exec(msg))) {
      if (m.index > lastIdx) body.append(document.createTextNode(msg.slice(lastIdx, m.index)));
      const a = document.createElement('a'); a.href = m[1]; a.textContent = m[1]; a.target = '_blank'; a.rel = 'noopener';
      body.append(a); lastIdx = m.index + m[1].length;
    }
    if (lastIdx < msg.length) body.append(document.createTextNode(msg.slice(lastIdx)));
    box.hidden = false;
  };
  if ($('askDismiss')) $('askDismiss').onclick = async () => {
    pollReq = 0; await chrome.storage.local.remove(LAST_ASK_KEY).catch(() => {}); renderLastAsk(null);
  };
  async function syncLastAsk(rec, poll = false) {
    if (!rec?.id) return;
    renderLastAsk(rec);
    const res = await api(c, `/api/tasks/${rec.id}?view=popup`).catch(() => null);
    const st = res?.task?.status;
    if (isSessionSettled(st)) {
      const doneRec = { ...rec, status: st, reply: res.latest || 'Hive finished.' };
      await chrome.storage.local.set({ [LAST_ASK_KEY]: doneRec }).catch(() => {});
      renderLastAsk(doneRec);
      work(c);
    } else if (poll) {
      pollReq = rec.id; waitReply(rec.id, rec);
    }
  }
  async function waitReply(taskId, baseRec = null) {
    for (let i = 0; i < 180 && pollReq === taskId; i++) {
      await new Promise(res => setTimeout(res, 2000));
      if (pollReq !== taskId) return;
      const res = await api(c, `/api/tasks/${taskId}?view=popup`).catch(() => null);
      const st = res?.task?.status;
      if (isSessionSettled(st)) {
        const reply = res.latest || 'Hive finished.';
        const saved = { ...(baseRec || {}), id: taskId, at: baseRec?.at || Date.now(), status: st, reply };
        await chrome.storage.local.set({ [LAST_ASK_KEY]: saved }).catch(() => {});
        $('reply').textContent = '';
        renderLastAsk(saved);
        work(c);
        return;
      }
    }
  }
  const { [LAST_ASK_KEY]: prevAsk } = await chrome.storage.local.get(LAST_ASK_KEY).catch(() => ({}));
  if (prevAsk?.id && (Date.now() - (prevAsk.at || 0)) <= 86_400_000) syncLastAsk(prevAsk, true);
  $('ask').onsubmit = async (e) => {
    e.preventDefault(); const draft = composer.readText(), batch = composer.snapshot(); if (sending || (!draft.trim() && !batch.length)) return;
    sending = true; $('send').disabled = true; $('reply').textContent = batch.length ? 'Uploading…' : 'Sending…';
    try {
      const pageCtx = site ? `[Page context: ${tab.title || site} (${tab.url})]` : '';
      const prompt = [draft.trim(), await composer.uploadText(batch), pageCtx].filter(Boolean).join('\n\n');
      const client_msg_id = `popup-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const r = await api(c, '/api/sessions', { prompt, node: `${c.name} (browser)`, client_msg_id });
      composer.clearSent(batch, draft);
      $('reply').textContent = '';
      if (r.id) {
        const { last = [] } = await chrome.storage.local.get('last').catch(() => ({}));
        const nextLast = [r.id, ...last.filter((id) => id !== r.id)].slice(0, 6);
        const rec = { id: r.id, text: draft.trim(), at: Date.now(), status: r.status || 'open', reply: '' };
        await chrome.storage.local.set({ last: nextLast, [LAST_ASK_KEY]: rec }).catch(() => {});
        renderLastAsk(rec); work(c); pollReq = r.id; waitReply(r.id, rec);
      }
    } catch (err) { $('reply').textContent = err.message; }
    finally { sending = false; $('send').disabled = false; }
  };
  $('clip').onclick = async () => {
    $('clip').disabled = true; $('reply').textContent = 'Saving note…';
    try {
      const r = await chrome.runtime.sendMessage({ saveIdea: true, tabId: tab.id });
      $('reply').textContent = r?.error ? r.error : r?.queued ? 'Saved offline — will sync to Notes.' : 'Saved to Notes.';
    } catch (err) { $('reply').textContent = err.message; }
    finally { $('clip').disabled = false; }
  };
  work(c); setInterval(() => work(c), 3000);
  $('text').onkeydown = (e) => { if (sendsOnEnter(e)) { e.preventDefault(); $('ask').requestSubmit(); } };
  if (site) {
    const scoped = (await api(c, `/api/rules?site=${encodeURIComponent(site)}`).catch(() => [])).filter((r) => r.scope?.startsWith('site:'));
    const renderScoped = (items, listEl, boxEl, noteEl, kindLabel) => {
      listEl.replaceChildren(...items.map((r) => {
        const item = document.createElement('div'), lbl = document.createElement('span'), btn = document.createElement('button');
        item.className = 'row'; lbl.textContent = r.text; btn.textContent = '✕'; btn.setAttribute('aria-label', `Delete ${kindLabel}: ${r.text}`);
        btn.onclick = async () => {
          btn.disabled = true; noteEl.textContent = '';
          try { await api(c, `/api/rules/${r.id}`, undefined, 'DELETE'); item.remove(); boxEl.hidden = !listEl.children.length; }
          catch (err) { noteEl.textContent = err.message; btn.disabled = false; }
        };
        item.append(lbl, btn); return item;
      }));
      boxEl.hidden = !items.length;
    };
    const metaMods = scoped.filter((r) => String(r.code || '').trim().length > 0);
    const agentRules = scoped.filter((r) => !String(r.code || '').trim().length);
    if ($('metaSite')) $('metaSite').textContent = site;
    $('site').textContent = site;
    if ($('metaMods') && $('metaBox')) renderScoped(metaMods, $('metaMods'), $('metaBox'), $('metaNote'), 'meta extension');
    renderScoped(agentRules, $('rules'), $('rulesBox'), $('rulesNote'), 'rule');
  }
}

// Active Hive agents across all devices, plus any recent tasks sent from this popup.
async function work(c) {
  const { last = [] } = await chrome.storage.local.get('last');
  const idsQ = Array.isArray(last) && last.length ? `&ids=${encodeURIComponent(last.slice(0, 8).join(','))}` : '';
  let items = [];
  const snap = await api(c, `/api/state?view=popup${idsQ}`).catch(() => null);
  if (snap && Array.isArray(snap.tasks)) {
    const seen = new Set(), seenSessions = new Set();
    for (const t of snap.tasks) {
      if (!t || !t.id || seen.has(t.id)) continue;
      if (t.mode === 'checklist') continue;
      if (t.is_system_service && t.status !== 'needs') continue;
      const isActive = t.status === 'working' || t.status === 'open' || t.status === 'needs';
      const isRecentFromHere = Array.isArray(last) && last.includes(t.id);
      if (!isActive && !isRecentFromHere) continue;
      const skey = t.agent_id > 0 ? `a:${t.agent_id}` : `t:${t.id}`;
      if (seenSessions.has(skey)) continue;
      seen.add(t.id); seenSessions.add(skey);
      items.push(t);
    }
  } else {
    const legacy = (await Promise.all((Array.isArray(last) ? last : []).map((id) => api(c, `/api/tasks/${id}?view=popup`).catch(() => null)))).filter((card) => card?.task);
    items = legacy.map(({ task, latest, log = [] }) => {
      const excerpt = latest === undefined
        ? log.filter((l) => l.who === 'agent' || l.who === 'needs you' || l.who === 'done').at(-1)?.text
        : latest;
      return { ...task, last_log: excerpt || '' };
    });
  }
  const activeN = items.filter((t) => t.status === 'working' || t.status === 'open' || t.status === 'needs').length;
  const lbl = $('workLabel');
  if (lbl) lbl.textContent = activeN ? `Active agents (${activeN})` : 'Recent from here';
  $('work').replaceChildren(...items.slice(0, 8).map((task) => {
    const row = document.createElement('div'), body = document.createElement('span'), ttl = document.createElement('span');
    row.className = 'row'; row.role = 'button'; row.tabIndex = 0;
    ttl.className = 'ttl'; ttl.textContent = task.session_title || task.title || `Agent #${task.id}`;
    body.append(ttl);
    const detail = task.status === 'needs' ? (task.need || task.why || task.last_log)
      : task.status === 'working' || task.status === 'open' ? (task.progress || task.last_log)
      : (task.outcome || task.last_log);
    if (detail) body.append(Object.assign(document.createElement('small'), { textContent: [...String(detail)].slice(0, 240).join('') }));
    row.onclick = () => openDashboard(c, task.id).catch(e => { $('reply').textContent = e.message; });
    row.onkeydown = e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); row.click(); } };
    if (task.status === 'working' || task.status === 'open') row.append(Object.assign(document.createElement('i'), { className: 'spin', title: 'Working' }));
    else if (task.status === 'needs') row.append(Object.assign(document.createElement('i'), { className: 'dot', title: 'Ready for you' }));
    else row.append(Object.assign(document.createElement('i'), { className: 'dot done', title: 'Done' }));
    row.append(body); return row;
  }));
  $('workBox').hidden = !items.length;
}

let session = 'checking', probing = false, retryTimer = 0;
async function checkSession() {
  if (probing) return; probing = true; let timer;
  try {
    let c = await conf();
    if (!c) { c = await joinLocal().catch(() => null); if (!c) return; }
    try {
      const req = directFetch(c.server, '/api/me', { headers: { authorization: `Bearer ${c.token}` }, timeout: 5000 });
      const res = await Promise.race([req, new Promise(r => { timer = setTimeout(() => r(null), 7000); })]);
      session = res?.status === 200 && JSON.parse(res.body).ok === true ? 'connected' : 'offline';
    } catch { session = 'offline'; }
    if (session === 'offline' && await reconnectLocal(c).catch(() => null)) session = 'connected';
  } finally {
    clearTimeout(timer); probing = false; await renderPair();
    clearTimeout(retryTimer);
    if (session !== 'connected') retryTimer = setTimeout(checkSession, 3000);
  }
}

async function renderPair() {
  const { hive, joining, pairNote } = await chrome.storage.local.get(['hive', 'joining', 'pairNote']);
  const connected = hive && session === 'connected';
  const showForm = !hive || session === 'offline';
  $('ticketForm').hidden = !showForm;
  $('join').disabled = !!joining;
  $('join').textContent = joining ? 'Connecting…' : 'Connect';
  const host = hive ? serverLabel(hive.server) : '';
  $('logo').hidden = !!hive;
  $('server').textContent = !hive ? 'Connect this browser to your Hive' : connected || session === 'checking' ? '' : `Can’t reach ${host}`;
  $('footer').hidden = !hive;
  $('host').textContent = connected ? host : '';
  if ($('disconnect')) $('disconnect').hidden = !hive;
  if (hive) $('dashboard').href = new URL('/', hive.server).href + dashboardAuthHash(hive.token);
  $('pairNote').textContent = connected ? '' : pairNote || (joining ? 'Connecting…' : !hive ? 'Run local Hive Server to connect automatically, or paste a pairing link from Hive → Settings.' : '');
}
chrome.storage.onChanged.addListener((ch) => {
  if (ch.hive) { checkSession(); renderPair(); }
  else if (ch.joining || ch.pairNote) renderPair();
});
renderPair();
if ($('disconnect')) $('disconnect').onclick = async () => {
  await chrome.storage.local.remove(['hive', 'joining', 'pairNote']);
  session = 'offline';
  renderPair();
};

$('ticketForm').onsubmit = async (e) => {
  e.preventDefault();
  const ticket = $('ticket').value.trim();
  if (!ticket) { $('pairNote').textContent = 'Paste an https:// pairing link from Hive → Settings.'; return; }
  $('pairNote').textContent = 'Connecting…';
  await chrome.storage.local.set({ joining: ticket, pairNote: '' });
  chrome.runtime.sendMessage({ hiveJoin: true }).catch(() => {});
  await renderPair();
};
$('dashboard').onclick = async (e) => {
  e.preventDefault(); if ($('dashboard').ariaBusy === 'true') return;
  $('dashboard').ariaBusy = 'true'; $('dashboardNote').textContent = 'Opening dashboard…';
  try { await openDashboard(await conf()); window.close(); } catch (err) { $('dashboardNote').textContent = err.message; }
  finally { $('dashboard').ariaBusy = 'false'; }
};
checkSession(); setInterval(checkSession, 15000); show();
