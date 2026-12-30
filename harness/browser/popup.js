// Toolbar popup: ask Hive about the current page, manage site rules, pair via HTTPS/HTTP, and open the dashboard.
import { api, conf } from './hive.js';
import { MAX_ATTACHMENT, sendsOnEnter } from './chat-utils.js';
import { checkHealthy, dashboardAuthHash, loadSiteRules, openAuthedDashboard, openLightbox, wireClipButton } from './popup_dashboard.js';
import { initPairing } from './popup_pair.js';
const $ = (id) => document.getElementById(id);
const DRAFT_KEY = 'popupDraft', DRAFT_FILES_KEY = 'popupDraftFiles', LAST_ASK_KEY = 'popupLastAsk', MAX_DRAFT_BYTES = 2 * 1024 * 1024;

function readComposerText(el) {
  if (!el) return '';
  if (typeof el.value === 'string') return el.value;
  const parts = [];
  const walk = (node, first) => {
    if (!node) return;
    if (node.nodeType === 3) { parts.push(String(node.nodeValue || '').replace(/\u200B/g, '')); return; }
    if (node.nodeType !== 1 || node.dataset?.attId || node.getAttribute?.('data-att-id')) return;
    const tag = String(node.tagName || '').toUpperCase();
    if (tag === 'BR') { parts.push('\n'); return; }
    if ((tag === 'DIV' || tag === 'P') && !first && parts.length && !parts[parts.length - 1].endsWith('\n')) parts.push('\n');
    for (let i = 0, kids = node.childNodes || []; i < kids.length; i++) walk(kids[i], i === 0);
  };
  for (let i = 0, kids = el.childNodes || []; i < kids.length; i++) walk(kids[i], i === 0);
  const out = parts.join('');
  return out === '\n' ? '' : out;
}

function inlineComposer({ root, editor, picker, upload, error, onPreview, storage }) {
  const items = new Map(); let nextId = 1, lastSaved = null;
  const syncEmpty = () => {
    const empty = !editor.querySelector?.('[data-att-id]') && !readComposerText(editor);
    if (empty && editor.childNodes?.length) editor.replaceChildren?.();
    editor.setAttribute?.('data-empty', empty ? '1' : '0');
  };
  const renumber = () => {
    let n = 0;
    for (const el of editor.querySelectorAll?.('.attachment-img[data-att-id]') || []) {
      const open = el.querySelector?.('.att-open'), item = items.get(el.getAttribute('data-att-id')); n += 1;
      if (open) { open.textContent = `Image ${n}`; open.title = `Image ${n} — ${item?.file?.name || 'Photo'} (Click to view)`; }
    }
  };
  const fileToDataUrl = (file) => new Promise((res, rej) => { const r = new FileReader(); r.onload = () => res(String(r.result || '')); r.onerror = () => rej(new Error(`Couldn't read ${file.name}`)); r.readAsDataURL(file); });
  const snapshot = () => { const chips = Array.from(editor.querySelectorAll?.('[data-att-id]') || []); return chips.length ? chips.map(el => items.get(el.getAttribute('data-att-id'))).filter(Boolean) : [...items.values()]; };
  const saveDraft = () => {
    if (!storage) return;
    const text = readComposerText(editor), ordered = snapshot();
    if (!text && !ordered.length) { if (lastSaved !== '') { lastSaved = ''; storage.remove?.([DRAFT_KEY, DRAFT_FILES_KEY])?.catch?.(() => {}); } return; }
    const sig = `${text}\0${ordered.map(x => x.id).join(',')}`; if (sig === lastSaved) return; lastSaved = sig;
    const payload = { [DRAFT_KEY]: text }, savedFiles = []; let bytes = 0;
    for (const it of ordered) if (it.dataUrl && bytes + it.dataUrl.length <= MAX_DRAFT_BYTES) { bytes += it.dataUrl.length; savedFiles.push({ name: it.file.name || 'file', type: it.file.type || '', dataUrl: it.dataUrl }); }
    if (savedFiles.length) payload[DRAFT_FILES_KEY] = savedFiles; else storage.remove?.([DRAFT_FILES_KEY])?.catch?.(() => {});
    storage.set(payload)?.catch?.(() => { storage.set({ [DRAFT_KEY]: text })?.catch?.(() => {}); });
  };
  const makeChip = (item) => {
    const isImg = Boolean(item.preview), chip = document.createElement('span');
    chip.className = isImg ? 'attachment attachment-img' : 'attachment'; chip.contentEditable = 'false';
    chip.setAttribute?.('contenteditable', 'false'); chip.setAttribute?.('data-att-id', item.id);
    if (chip.dataset) chip.dataset.attId = item.id;
    if (isImg) {
      const open = Object.assign(document.createElement('button'), { type: 'button', className: 'att-open', textContent: 'Image' });
      open.onclick = (e) => { e?.preventDefault?.(); e?.stopPropagation?.(); onPreview?.(item.preview, item.file.name || 'Photo'); };
      chip.append(open);
    } else chip.append(document.createTextNode(item.file.name));
    const rm = Object.assign(document.createElement('button'), { type: 'button', className: 'att-x', textContent: '×', ariaLabel: `Remove ${item.file.name}` });
    rm.onclick = (e) => { e?.preventDefault?.(); e?.stopPropagation?.(); chip.remove?.(); items.delete(item.id); if (item.preview) URL.revokeObjectURL?.(item.preview); renumber(); syncEmpty(); saveDraft(); };
    chip.append(rm); return chip;
  };
  const insertChip = (item, atEnd = false) => {
    const chip = makeChip(item), space = document.createTextNode(' '), sel = typeof getSelection === 'function' ? getSelection() : null;
    if (!atEnd && sel?.rangeCount > 0 && editor.contains?.(sel.anchorNode)) {
      const r = sel.getRangeAt(0); r.deleteContents(); r.insertNode(space); r.insertNode(chip); r.setStartAfter(space); r.collapse(true); sel.removeAllRanges(); sel.addRange(r);
    } else {
      editor.append(chip, space);
      if (!atEnd && sel && typeof document.createRange === 'function') { try { const r = document.createRange(); r.setStartAfter(space); r.collapse(true); sel.removeAllRanges(); sel.addRange(r); } catch {} }
    }
    renumber(); syncEmpty();
  };
  const addFiles = (fileList, { atEnd = false, persist = true } = {}) => {
    for (const file of fileList || []) {
      if (file.size > MAX_ATTACHMENT) { error(`${file.name}: attachments must be 25 MB or smaller`); continue; }
      const id = String(nextId++), item = { id, file, preview: file.type?.startsWith('image/') ? URL.createObjectURL?.(file) : null, dataUrl: '' };
      items.set(id, item); insertChip(item, atEnd);
      if (storage && file.size <= MAX_DRAFT_BYTES && typeof FileReader !== 'undefined') fileToDataUrl(file).then(url => { item.dataUrl = url; lastSaved = null; if (items.has(id)) saveDraft(); }).catch(() => {});
      else if (storage && file.size > MAX_DRAFT_BYTES) error(`${file.name} is over 1.5 MB — it will send now, but won't persist if you close the popup before sending.`);
    }
    if (persist) saveDraft();
  };
  const syncFromDom = () => {
    const live = new Set(Array.from(editor.querySelectorAll?.('[data-att-id]') || []).map(el => el.getAttribute('data-att-id')));
    for (const [id, item] of [...items.entries()]) if (!live.has(id)) { items.delete(id); if (item.preview) URL.revokeObjectURL?.(item.preview); }
    renumber(); syncEmpty(); saveDraft();
  };
  picker.onchange = () => { addFiles(picker.files); picker.value = ''; };
  root.addEventListener?.('dragover', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
  root.addEventListener?.('drop', e => { if (e.dataTransfer?.files?.length) { e.preventDefault(); addFiles(e.dataTransfer.files); } });
  root.addEventListener?.('paste', e => {
    const cd = e.clipboardData, pasted = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean);
    if (pasted.length) { e.preventDefault(); addFiles(pasted); return; }
    if (editor.contains?.(e.target) && cd?.getData) { const plain = cd.getData('text/plain'); if (plain != null) { e.preventDefault(); if (typeof document.execCommand === 'function') document.execCommand('insertText', false, plain); else { editor.append(document.createTextNode(plain)); syncFromDom(); } } }
  });
  editor.addEventListener?.('input', syncFromDom);
  if (typeof window !== 'undefined' && window.addEventListener) window.addEventListener('pagehide', saveDraft);
  if (typeof document !== 'undefined' && document.addEventListener) document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') saveDraft(); });
  const restoreDraft = async () => {
    if (!storage) return;
    const saved = await storage.get([DRAFT_KEY, DRAFT_FILES_KEY]).catch(() => ({}));
    if (readComposerText(editor) || items.size) return;
    const savedText = typeof saved?.[DRAFT_KEY] === 'string' ? saved[DRAFT_KEY] : '', savedFiles = Array.isArray(saved?.[DRAFT_FILES_KEY]) ? saved[DRAFT_FILES_KEY] : [];
    for (const f of savedFiles) {
      if (!f?.dataUrl || typeof fetch !== 'function') continue;
      try {
        const blob = await (await fetch(f.dataUrl)).blob(), file = new File([blob], f.name || 'image.png', { type: f.type || blob.type || 'application/octet-stream' });
        const id = String(nextId++), item = { id, file, preview: file.type.startsWith('image/') ? URL.createObjectURL?.(file) : null, dataUrl: f.dataUrl };
        items.set(id, item); insertChip(item, true);
      } catch {}
    }
    if (savedText) { editor.append(document.createTextNode(savedText)); if (typeof getSelection === 'function' && typeof document.createRange === 'function') { try { const r = document.createRange(); r.selectNodeContents(editor); r.collapse(false); const s = getSelection(); s.removeAllRanges(); s.addRange(r); } catch {} } }
    syncEmpty();
  };
  return {
    readText: () => readComposerText(editor), snapshot, restoreDraft, saveDraft, addFiles,
    async uploadText(batch) {
      const paths = [];
      for (const item of batch) { if (!item.path) { const res = await upload(item.file.name, (item.dataUrl || await fileToDataUrl(item.file)).split(',')[1]); if (!res.path) throw new Error(`Couldn't upload ${item.file.name}`); item.path = res.path; } paths.push(`Attachment: ${item.path}`); }
      return paths.join('\n');
    },
    clearSent(batch, sentDraft) {
      for (const item of batch) { editor.querySelector?.(`[data-att-id="${item.id}"]`)?.remove?.(); items.delete(item.id); if (item.preview) URL.revokeObjectURL?.(item.preview); }
      if (readComposerText(editor) === sentDraft) editor.replaceChildren?.(...Array.from(editor.querySelectorAll?.('[data-att-id]') || []));
      renumber(); syncEmpty(); lastSaved = null; saveDraft();
    },
  };
}

async function healthy(root) { return checkHealthy(root); }
async function openDashboard(c, task = 0) {
  const root = new URL('/', c.server).href;
  if (await healthy(root) && await openAuthedDashboard(root, c, task, false)) return;
  throw new Error('Can’t reach your Hive Server right now to open the dashboard.');
}

async function show() {
  const c = await conf(); $('main').hidden = !c; if (!c) return;
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  let site = ''; try { site = /^https?:$/.test(new URL(tab.url).protocol) ? new URL(tab.url).hostname : ''; } catch {}
  let sending = false, pollReq = 0;
  const composer = inlineComposer({
    root: document.body, editor: $('text'), picker: $('files'), storage: chrome.storage.local,
    upload: (name, data) => api(c, `/api/files?node=browser&name=${encodeURIComponent(name)}`, { data }),
    error: msg => { $('reply').textContent = msg; }, onPreview: (src, alt) => openLightbox($, src, alt),
  });
  await composer.restoreDraft(); $('text').focus?.();
  $('ask').onclick = (e) => { if (e.target === $('ask')) $('text').focus(); };
  $('attach').onclick = () => $('files').click();
  const isSettled = (st) => st === 'done' || st === 'idle' || st === 'needs' || st === 'failed' || st === 'dropped';
  const renderLastAsk = (rec) => {
    const box = $('askBox'), body = $('askBody'), lbl = $('askLabel'); if (!box || !body) return;
    if (!rec?.id || (Date.now() - (rec.at || 0)) > 86_400_000) { box.hidden = true; body.replaceChildren(); return; }
    const pending = !isSettled(rec.status), msg = pending ? 'Waiting for Hive… (safe to close this popup)' : (rec.reply || 'Hive finished.');
    if (lbl) lbl.textContent = pending ? 'Working on your question…' : 'Latest answer';
    body.replaceChildren();
    if (rec.text) body.append(Object.assign(document.createElement('small'), { textContent: [...String(rec.text)].slice(0, 120).join('') }));
    const re = /(https?:\/\/[^\s<>()]+[^\s<>().,;:'"!?\]])/g; let lastIdx = 0, m;
    while ((m = re.exec(msg))) { if (m.index > lastIdx) body.append(document.createTextNode(msg.slice(lastIdx, m.index))); const a = document.createElement('a'); a.href = m[1]; a.textContent = m[1]; a.target = '_blank'; a.rel = 'noopener'; body.append(a); lastIdx = m.index + m[1].length; }
    if (lastIdx < msg.length) body.append(document.createTextNode(msg.slice(lastIdx)));
    box.hidden = false;
  };
  const finishAsk = async (rec, st, latest) => { const saved = { ...rec, status: st, reply: latest || 'Hive finished.' }; await chrome.storage.local.set({ [LAST_ASK_KEY]: saved }).catch(() => {}); $('reply').textContent = ''; renderLastAsk(saved); work(c); };
  if ($('askDismiss')) $('askDismiss').onclick = async () => { pollReq = 0; await chrome.storage.local.remove(LAST_ASK_KEY).catch(() => {}); renderLastAsk(null); };
  async function waitReply(taskId, baseRec = null) {
    for (let i = 0; i < 180 && pollReq === taskId; i++) {
      await new Promise(res => setTimeout(res, 2000)); if (pollReq !== taskId) return;
      const res = await api(c, `/api/tasks/${taskId}?view=popup`).catch(() => null), st = res?.task?.status;
      if (isSettled(st)) { await finishAsk({ ...(baseRec || {}), id: taskId, at: baseRec?.at || Date.now() }, st, res.latest); return; }
    }
  }
  async function syncLastAsk(rec, poll = false) {
    if (!rec?.id) return; renderLastAsk(rec);
    const res = await api(c, `/api/tasks/${rec.id}?view=popup`).catch(() => null), st = res?.task?.status;
    if (isSettled(st)) await finishAsk(rec, st, res.latest); else if (poll) { pollReq = rec.id; waitReply(rec.id, rec); }
  }
  const { [LAST_ASK_KEY]: prevAsk } = await chrome.storage.local.get(LAST_ASK_KEY).catch(() => ({}));
  if (prevAsk?.id && (Date.now() - (prevAsk.at || 0)) <= 86_400_000) syncLastAsk(prevAsk, true);
  $('ask').onsubmit = async (e) => {
    e.preventDefault(); const draft = composer.readText(), batch = composer.snapshot(); if (sending || (!draft.trim() && !batch.length)) return;
    sending = true; $('send').disabled = true; $('reply').textContent = batch.length ? 'Uploading…' : 'Sending…';
    try {
      const prompt = [draft.trim(), await composer.uploadText(batch), site ? `[Page context: ${tab.title || site} (${tab.url})]` : ''].filter(Boolean).join('\n\n');
      const r = await api(c, '/api/sessions', { prompt, node: `${c.name} (browser)`, client_msg_id: `popup-${Date.now()}-${Math.random().toString(36).slice(2, 8)}` });
      composer.clearSent(batch, draft); $('reply').textContent = '';
      if (r.id) {
        const { last = [] } = await chrome.storage.local.get('last').catch(() => ({})), rec = { id: r.id, text: draft.trim(), at: Date.now(), status: r.status || 'open', reply: '' };
        await chrome.storage.local.set({ last: [r.id, ...last.filter((id) => id !== r.id)].slice(0, 6), [LAST_ASK_KEY]: rec }).catch(() => {});
        renderLastAsk(rec); work(c); pollReq = r.id; waitReply(r.id, rec);
      }
    } catch (err) { $('reply').textContent = err.message; } finally { sending = false; $('send').disabled = false; }
  };
  wireClipButton($, tab); work(c); setInterval(() => work(c), 3000);
  $('text').onkeydown = (e) => { if (sendsOnEnter(e)) { e.preventDefault(); $('ask').requestSubmit(); } };
  await loadSiteRules(c, $, site, (r) => String(r.code || '').trim().length > 0);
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
      if (!t || !t.id || seen.has(t.id) || t.mode === 'checklist' || (t.is_system_service && t.status !== 'needs')) continue;
      if (!(t.status === 'working' || t.status === 'open' || t.status === 'needs') && !(Array.isArray(last) && last.includes(t.id))) continue;
      const skey = t.agent_id > 0 ? `a:${t.agent_id}` : `t:${t.id}`; if (seenSessions.has(skey)) continue;
      seen.add(t.id); seenSessions.add(skey); items.push(t);
    }
  } else {
    const legacy = (await Promise.all((Array.isArray(last) ? last : []).map((id) => api(c, `/api/tasks/${id}?view=popup`).catch(() => null)))).filter((card) => card?.task);
    items = legacy.map(({ task, latest, log = [] }) => ({ ...task, last_log: (latest === undefined ? log.filter((l) => l.who === 'agent' || l.who === 'needs you' || l.who === 'done').at(-1)?.text : latest) || '' }));
  }
  const activeN = items.filter((t) => t.status === 'working' || t.status === 'open' || t.status === 'needs').length;
  const lbl = $('workLabel'); if (lbl) lbl.textContent = activeN ? `Active agents (${activeN})` : 'Recent from here';
  $('work').replaceChildren(...items.slice(0, 8).map((task) => {
    const row = document.createElement('div'), body = document.createElement('span'), ttl = document.createElement('span');
    row.className = 'row'; row.role = 'button'; row.tabIndex = 0;
    ttl.className = 'ttl'; ttl.textContent = task.session_title || task.title || `Agent #${task.id}`; body.append(ttl);
    const detail = task.status === 'needs' ? (task.need || task.why || task.last_log) : (task.status === 'working' || task.status === 'open') ? (task.progress || task.last_log) : (task.outcome || task.last_log);
    if (detail) body.append(Object.assign(document.createElement('small'), { textContent: [...String(detail)].slice(0, 240).join('') }));
    row.onclick = () => openDashboard(c, task.id).catch(e => { $('reply').textContent = e.message; });
    row.onkeydown = e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); row.click(); } };
    row.append(Object.assign(document.createElement('i'), task.status === 'working' || task.status === 'open' ? { className: 'spin', title: 'Working' } : task.status === 'needs' ? { className: 'dot', title: 'Ready for you' } : { className: 'dot done', title: 'Done' }));
    row.append(body); return row;
  }));
  $('workBox').hidden = !items.length;
}

initPairing({ $, pairHint: 'Run local Hive Server to connect automatically, or paste a pairing link from Hive → Settings.', dashboardAuthHash, openDashboard });
show();
