// Reusable inline rich composer (contenteditable pill editor) shared across all v5 composers.
import { matchMentionQuery } from './trace-craft.js';
const CHIP_SEL = '[data-v5-chip-kind], .v5-inline-chip, .v5-comp-chips';
const BLOCK_TAGS = new Set(['DIV', 'P', 'LI', 'BLOCKQUOTE', 'PRE']);
const ZW_RE = /\u200B/g;
const FIELD_SEL = 'input[type=text],input:not([type=file]),textarea';
const UNDO_CAP = 40, UNDO_COALESCE_MS = 800;
const editorHistoryMap = new WeakMap(), scopeHistoryMap = new Map();
const editorScopeKey = ed => {
  if (!ed) return '';
  const explicit = getAttr(ed, 'v5Scope', 'data-v5-scope');
  if (explicit) return explicit;
  if (ed.id === 'v5-compose-inp') return 'home';
  const f = ed.closest?.('form');
  if (ed.id === 'v5-lead-start-inp') return `lead:${f?.dataset?.v5ProjSlug ?? f?.getAttribute?.('data-v5-proj-slug') ?? ''}`;
  const assoc = f?.dataset?.v5AssocTask ?? f?.getAttribute?.('data-v5-assoc-task') ?? '';
  return assoc ? `task:${assoc}` : '';
};
const getEditorHistory = ed => {
  if (!ed || typeof ed !== 'object') return null;
  const sk = editorScopeKey(ed), map = sk ? scopeHistoryMap : editorHistoryMap, key = sk || ed;
  let st = map.get(key);
  if (!st) { st = { undo: [], redo: [], restoredKeys: new Set(), lastOp: '', lastTypeAt: 0 }; map.set(key, st); }
  return st;
};
const snapshotOf = (ed, meta = null) => ({ html: String(ed?.innerHTML ?? ''), text: readInlineComposerText(ed), meta });
const sameSnap = (a, b) => Boolean(a && b && a.html === b.html && a.text === b.text);
const pushCapped = (arr, snap) => { if (!sameSnap(arr[arr.length - 1], snap)) { arr.push(snap); if (arr.length > UNDO_CAP) arr.shift(); } };
const pushUndoSnapshot = (ed, { force = true, op = 'edit', requireContent = false, meta = null } = {}) => {
  const st = getEditorHistory(ed); if (!st) return;
  const snap = snapshotOf(ed, meta), now = Date.now();
  if (requireContent && !snap.html && !snap.text && !getInlineChipNodes(ed).length) return;
  if (!force && op === st.lastOp && (now - st.lastTypeAt) < UNDO_COALESCE_MS && st.undo.length) { st.lastTypeAt = now; return; }
  pushCapped(st.undo, snap); st.redo.length = 0; st.lastOp = op; st.lastTypeAt = now;
};
const runEditorHistoryStep = (ed, dir, { onRestoreMeta } = {}) => {
  const st = getEditorHistory(ed); if (!st) return false;
  const from = dir === 'undo' ? st.undo : st.redo, to = dir === 'undo' ? st.redo : st.undo, cur = snapshotOf(ed);
  let target = null;
  while (from.length) { const cand = from.pop(); if (!sameSnap(cand, cur)) { target = cand; break; } }
  if (!target) return false;
  pushCapped(to, cur);
  ed.innerHTML = target.html; renumberInlineChips(ed);
  setEmpty(ed, !(hasInlineComposerContent(ed) || target.html.trim().length > 0 || target.text.trim().length > 0));
  const keys = new Set(getInlineChipNodes(ed).map(chipKey).filter(Boolean));
  if (!keys.size) for (const m of target.html.matchAll(/data-v5-chip-key="([^"]+)"/g)) if (m[1]) keys.add(m[1]);
  st.restoredKeys = target.meta && onRestoreMeta ? new Set() : keys;
  st.lastOp = 'undo'; st.lastTypeAt = 0;
  if (target.meta && onRestoreMeta) onRestoreMeta(target.meta, ed);
  const doc = ed?.ownerDocument || globalThis.document, sel = globalThis.getSelection?.();
  if (sel && doc?.createRange) try { const r = doc.createRange(); typeof r.selectNodeContents === 'function' ? r.selectNodeContents(ed) : (ed.childNodes && r.setStart(ed, ed.childNodes.length)); r.collapse(false); sel.removeAllRanges?.(); sel.addRange?.(r); } catch {}
  if (typeof ed.dispatchEvent === 'function' && typeof Event === 'function') ed.dispatchEvent(new Event('input', { bubbles: true }));
  return true;
};

const getAttr = (el, dsKey, attr) => el?.dataset?.[dsKey] ?? el?.getAttribute?.(attr) ?? '';
const chipKey = el => getAttr(el, 'v5ChipKey', 'data-v5-chip-key');
const setEmpty = (ed, empty) => {
  if (typeof ed?.setAttribute === 'function') ed.setAttribute('data-empty', empty ? '1' : '0');
  else if (ed?.dataset) ed.dataset.empty = empty ? '1' : '0';
};
const queryAll = (root, sel) => {
  if (root?.querySelectorAll) { const list = root.querySelectorAll(sel); if (list?.length) return [...list]; }
  const one = root?.querySelector?.(sel);
  return one ? [one] : [];
};
const isChipElement = n => Boolean(
  n?.nodeType === 1 && (getAttr(n, 'v5ChipKind', 'data-v5-chip-kind') || n.classList?.contains?.('v5-inline-chip') || n.getAttribute?.('contenteditable') === 'false')
);
const getInlineChipNodes = ed => (ed?.querySelectorAll ? [...ed.querySelectorAll('[data-v5-chip-kind]')] : []);
const getCaretIn = ed => {
  const sel = globalThis.getSelection?.();
  if (!sel?.rangeCount || !ed?.contains) return null;
  const r = sel.getRangeAt(0);
  return ed.contains(r.startContainer) ? r : null;
};

function chipPill({ kind, key, cls, body, rmAttr, rmVal, rmExtra = '', rmLabel, idAttr = '', tip = '', esc }) {
  const titleAttr = tip ? ` title="${esc(tip)}"` : '';
  return `<span class="${cls} v5-inline-chip" contenteditable="false" data-v5-chip-kind="${kind}" data-v5-chip-key="${key}" ${idAttr}${titleAttr}>${body}<button type="button" class="att-x" ${rmAttr}="${rmVal}"${rmExtra} aria-label="${rmLabel}">×</button></span>`;
}

export function buildComposerChips({ atts = [], fus = [], qs = [], els = [], mentions = [], target = 'session', cleanLabel = s => String(s || ''), esc }) {
  const tAttr = target !== 'session' ? ` data-v5-att-target="${esc(target)}"` : '';
  const out = [];
  for (const fu of fus || []) {
    out.push({ kind: 'fu', key: `fu:${fu.id}`, html: chipPill({
      kind: 'fu', key: `fu:${fu.id}`, cls: 'v5-fu-chip', idAttr: `data-v5-chip-id="${fu.id}"`, tip: fu.title,
      body: `<span class="v5-chip-lbl">${esc(`Follow up: ${cleanLabel(fu.title)}`)}</span>`,
      rmAttr: 'data-v5-fu-rm', rmVal: fu.id, rmLabel: 'Remove follow-up', esc,
    }) });
  }
  (qs || []).forEach((q, i) => {
    const flat = String(q || '').replace(/\s+/g, ' ').trim();
    const short = flat.length > 34 ? `${flat.slice(0, 18)}…${flat.slice(-13)}` : flat;
    out.push({ kind: 'q', key: `q:${i}`, html: chipPill({
      kind: 'q', key: `q:${i}`, cls: 'v5-fu-chip v5-q-chip', idAttr: `data-v5-chip-idx="${i}"`, tip: q,
      body: `<span class="v5-chip-lbl">“${esc(short)}”</span>`,
      rmAttr: 'data-v5-q-rm', rmVal: i, rmLabel: 'Remove quote', esc,
    }) });
  });
  (els || []).forEach((el, i) => out.push({ kind: 'el', key: `el:${i}`, html: chipPill({
    kind: 'el', key: `el:${i}`, cls: 'v5-fu-chip v5-el-chip', idAttr: `data-v5-chip-idx="${i}"`,
    tip: [el.selector, el.url, el.text].filter(Boolean).join(' — '),
    body: `<span class="v5-chip-lbl">${esc(el.chip || '<element>')}</span>`,
    rmAttr: 'data-v5-el-rm', rmVal: i, rmLabel: 'Remove element', esc,
  }) }));
  let imgIdx = 0;
  (atts || []).forEach((item, i) => {
    const isImg = Boolean(item.isImage || item.preview);
    if (isImg) imgIdx += 1;
    out.push({ kind: 'att', isImage: isImg, key: `att:${i}`, html: chipPill({
      kind: 'att', key: `att:${i}`, cls: isImg ? 'attachment attachment-img' : 'attachment', idAttr: `data-v5-chip-idx="${i}"`,
      body: isImg
        ? `<button type="button" class="att-open" data-v5-att-preview="${i}"${tAttr} title="${esc(item.name || 'Image')} (Click to view)">Image ${imgIdx}</button>`
        : `<span class="v5-chip-lbl">${esc(item.name || 'File')}</span>`,
      rmAttr: 'data-v5-att-rm', rmVal: i, rmExtra: tAttr, rmLabel: isImg ? 'Remove image' : 'Remove file', esc,
    }) });
  });
  for (const m of mentions || []) {
    const html = buildMentionFileChipHtml(m, esc);
    const p = typeof m === 'string' ? m.trim() : String(m?.path || m?.relPath || '').trim();
    if (html && p) out.push({ kind: 'file', key: `file:${p}`, html });
  }
  return out;
}

const SEND_NOW_IC = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7"/></svg>';
const QUEUE_IC = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>';

export function getQueueShortcutLabel(nav = typeof navigator !== 'undefined' ? navigator : null) {
  const plat = String(nav?.userAgentData?.platform || nav?.platform || nav?.userAgent || '');
  return /Mac|iPhone|iPad|iPod/i.test(plat) ? '⌥↵' : 'Alt+↵';
}

export function wrapSendQueueButtonHtml(sendBtnHtml, shortcutLabel = getQueueShortcutLabel()) {
  const menu = `<div class="v5-send-menu" role="menu" aria-label="Send options"><button type="button" class="v5-send-opt is-default" role="menuitem" data-v5-send-mode="now"><span class="v5-send-opt-lead"><span class="v5-send-opt-ic">${SEND_NOW_IC}</span><span class="v5-send-opt-lbl">Send now</span></span><kbd class="v5-send-kbd">↵</kbd></button><button type="button" class="v5-send-opt" role="menuitem" data-v5-send-mode="queue"><span class="v5-send-opt-lead"><span class="v5-send-opt-ic">${QUEUE_IC}</span><span class="v5-send-opt-lbl">Queue</span></span><kbd class="v5-send-kbd">${shortcutLabel}</kbd></button></div>`;
  return `<div class="v5-send-wrap" data-v5-can-queue="1">${menu}${sendBtnHtml}</div>`;
}

export function decorateSessionComposerQueueHtml(html, canQueue = false, shortcutLabel = getQueueShortcutLabel()) {
  if (!canQueue || !html || !html.includes('id="v5-session-composer"')) return html;
  return html.replace(/<form\b[^>]*\bid="v5-session-composer"[^>]*>[\s\S]*?<\/form>/, formHtml => {
    if (formHtml.includes('data-v5-can-queue="1"')) return formHtml;
    const withAttr = formHtml.replace(/^<form\b/, '<form data-v5-can-queue="1"');
    return withAttr.replace(/<button\b[^>]*\bclass="v5-send"[^>]*>[\s\S]*?<\/button>/, btnHtml => wrapSendQueueButtonHtml(btnHtml, shortcutLabel));
  });
}

function setSubmitMode(form, queue) {
  if (!form) return;
  if (queue) {
    form.setAttribute?.('data-v5-submit-mode', 'queue');
    if (form.dataset) form.dataset.v5SubmitMode = 'queue';
  } else {
    form.removeAttribute?.('data-v5-submit-mode');
    if (form.dataset) delete form.dataset.v5SubmitMode;
  }
}

export function submitComposerForm(form, queue = false) {
  if (!form) return false;
  setSubmitMode(form, Boolean(queue));
  if (typeof form.requestSubmit === 'function') form.requestSubmit();
  else form.dispatchEvent?.(new Event('submit', { bubbles: true, cancelable: true }));
  return true;
}

export function consumeComposerQueueMode(form) {
  const isQueue = getAttr(form, 'v5SubmitMode', 'data-v5-submit-mode') === 'queue';
  setSubmitMode(form, false);
  return isQueue;
}

export function handleSendModeClick(e) {
  const btn = e?.target?.closest?.('[data-v5-send-mode]');
  const mode = getAttr(btn, 'v5SendMode', 'data-v5-send-mode');
  if (!btn || (mode !== 'now' && mode !== 'queue')) return false;
  e.preventDefault?.();
  e.stopPropagation?.();
  const form = btn.closest?.('form');
  btn.blur?.();
  if (form) submitComposerForm(form, mode === 'queue');
  return true;
}

export function renderInlineComposerHtml({
  formId = '', formDataAttr = '', formClass = 'v5-sess-comp', formExtraAttrs = '',
  inputId = '', target = 'session', scopeKey = '', placeholder = '', sendLabel = 'Send message',
  sendPrimary = true, sendIconHtml = '', showVoiceHint = false, canQueue = false, queueShortcut = '',
  draft = '', atts = [], fus = [], qs = [], els = [], mentions = [],
  choicesChip = null, cleanLabel, esc,
}) {
  const chipsHtml = buildComposerChips({ atts, fus, qs, els, mentions, target, cleanLabel, esc }).map(c => c.html).join(' ');
  const draftHtml = draft ? esc(draft).replace(/\r\n|\r|\n/g, '<br>') : '';
  const inner = chipsHtml && draftHtml ? `${chipsHtml} ${draftHtml}` : (chipsHtml || draftHtml);
  const empty = !String(draft || '').length && !atts.length && !fus.length && !qs.length && !els.length && !mentions.length;
  const fAttr = formId ? `id="${esc(formId)}"` : formDataAttr;
  const iAttr = inputId ? `id="${esc(inputId)}"` : '';
  const scAttr = scopeKey ? ` data-v5-scope="${esc(scopeKey)}"` : '';
  const qAttr = canQueue ? ' data-v5-can-queue="1"' : '';
  const choiceBar = choicesChip?.label
    ? `<div class="v5-choices-bar"><span class="v5-fu-chip v5-choices-chip" data-v5-choices-chip="1"><span class="v5-chip-lbl">${esc(choicesChip.label)}</span><button type="button" class="att-x" data-v5-choices-rm="1" aria-label="Clear selected choices" title="Clear choices to ask a plain follow-up">×</button></span>${choicesChip.hint ? `<span class="v5-meta">${esc(choicesChip.hint)}</span>` : ''}</div>`
    : '';
  const attachBtn = `<label class="v5-att-btn" for="v5-file-picker" data-v5-attach="${esc(target)}" role="button" tabindex="0" aria-label="Attach pictures or files" title="Attach pictures or files">＋</label>`;
  const editor = `<div ${iAttr} class="v5-comp-editor" contenteditable="true" role="textbox" aria-multiline="true" aria-label="${esc(placeholder)}" data-placeholder="${esc(placeholder)}" data-target="${esc(target)}"${scAttr} data-empty="${empty ? '1' : '0'}" enterkeyhint="send" spellcheck="true">${inner}</div>`;
  const voiceHint = showVoiceHint ? '<span class="v5-fn-hint" title="Hold fn on Mac to dictate"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><rect x="9" y="2" width="6" height="12" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v4"/></svg><kbd class="v5-fn-kbd">fn</kbd></span>' : '';
  const rawSendBtn = `<button type="submit" class="v5-send"${sendPrimary ? ' data-primary="1"' : ''} aria-label="${esc(sendLabel)}">${sendIconHtml}</button>`;
  const sendBtn = canQueue ? wrapSendQueueButtonHtml(rawSendBtn, queueShortcut || getQueueShortcutLabel()) : rawSendBtn;
  return `<form ${fAttr} class="${esc(formClass)}"${qAttr}${formExtraAttrs}>${choiceBar}<div class="v5-comp-row">${attachBtn}${editor}${voiceHint}${sendBtn}</div></form>`;
}

export function readInlineComposerText(el) {
  if (!el) return '';
  if (!el.isContentEditable && el.getAttribute?.('contenteditable') !== 'true' && typeof el.value === 'string') return el.value;
  if (!el.childNodes?.length) return typeof el.textContent === 'string' && !el.querySelector?.(CHIP_SEL) ? el.textContent.replace(ZW_RE, '') : '';
  let out = '';
  const walk = n => {
    if (!n) return;
    if (n.nodeType === 3) { out += String(n.nodeValue ?? n.textContent ?? '').replace(ZW_RE, ''); return; }
    if (n.nodeType !== 1 || isChipElement(n)) return;
    const tag = String(n.tagName || '').toUpperCase();
    if (tag === 'BR') { out += '\n'; return; }
    const blk = BLOCK_TAGS.has(tag);
    if (blk && out && !out.endsWith('\n')) out += '\n';
    for (const k of n.childNodes || []) walk(k);
    if (blk && out && !out.endsWith('\n')) out += '\n';
  };
  for (const k of el.childNodes) walk(k);
  return out.replace(/\u00A0/g, ' ').replace(/\n$/, '');
}

export const hasInlineComposerContent = ed => Boolean(ed && (getInlineChipNodes(ed).length > 0 || readInlineComposerText(ed).trim().length > 0));
export const syncInlineEditorEmpty = ed => { if (ed) setEmpty(ed, !hasInlineComposerContent(ed)); };

export function renumberInlineChips(ed) {
  const idxMap = { att: 0, q: 0, el: 0 };
  let imgIdx = 0;
  for (const ch of getInlineChipNodes(ed)) {
    const kind = getAttr(ch, 'v5ChipKind', 'data-v5-chip-kind');
    if (!(kind in idxMap)) continue;
    const idx = idxMap[kind]++;
    if (ch.dataset) { ch.dataset.v5ChipIdx = String(idx); ch.dataset.v5ChipKey = `${kind}:${idx}`; }
    ch.setAttribute?.('data-v5-chip-idx', String(idx));
    ch.setAttribute?.('data-v5-chip-key', `${kind}:${idx}`);
    const rmAttr = `data-v5-${kind}-rm`;
    ch.querySelector?.(`[${rmAttr}]`)?.setAttribute?.(rmAttr, String(idx));
    if (kind === 'att') {
      const openBtn = ch.querySelector?.('.att-open');
      if (openBtn) { openBtn.textContent = `Image ${++imgIdx}`; openBtn.setAttribute?.('data-v5-att-preview', String(idx)); }
    }
  }
}

function setRangeCollapsed(node, offset, collapse = true) {
  const doc = node?.ownerDocument || globalThis.document, sel = globalThis.getSelection?.();
  if (!doc?.createRange || !sel) return;
  try { const r = doc.createRange(); r.setStart(node, offset); r.collapse(collapse); sel.removeAllRanges(); sel.addRange(r); } catch {}
}

function appendNodeWithSpacer(ed, node, doc, range = null) {
  if (range && typeof range.insertNode === 'function') {
    try {
      range.deleteContents?.();
      const prev = range.startContainer;
      if (prev?.nodeType === 3 && range.startOffset > 0 && !/\s$/.test(prev.nodeValue.slice(0, range.startOffset))) {
        range.insertNode(doc.createTextNode(' ')); range.collapse(false);
      }
      range.insertNode(node);
      let sp = node.nextSibling;
      if (!sp || sp.nodeType !== 3) { sp = doc.createTextNode(' '); node.parentNode?.insertBefore(sp, node.nextSibling); }
      else if (!String(sp.nodeValue || '').startsWith(' ')) sp.nodeValue = ` ${sp.nodeValue || ''}`;
      setRangeCollapsed(sp, 1);
      return;
    } catch {}
  }
  if (ed.lastChild?.nodeType === 3 && /\S$/.test(ed.lastChild.nodeValue || '') && doc?.createTextNode) ed.appendChild(doc.createTextNode(' '));
  ed.appendChild(node);
  if (doc?.createTextNode) { const sp = doc.createTextNode(' '); ed.appendChild(sp); setRangeCollapsed(sp, 1); }
}

const parseChipEl = (html, doc) => {
  if (!doc?.createElement) return null;
  const tpl = doc.createElement('template');
  tpl.innerHTML = html;
  return tpl.content?.firstElementChild || tpl.firstElementChild || null;
};

export function insertChipIntoEditor(ed, chipHtml, savedRange = null) {
  const doc = ed?.ownerDocument || globalThis.document, chip = parseChipEl(chipHtml, doc);
  if (!ed || !chip) return false;
  pushUndoSnapshot(ed, { force: true, op: 'chip' });
  appendNodeWithSpacer(ed, chip, doc, (savedRange && ed.contains?.(savedRange.startContainer)) ? savedRange : getCaretIn(ed));
  syncInlineEditorEmpty(ed);
  return true;
}

export function insertPlainTextIntoEditor(ed, text) {
  if (!ed || !text) return false;
  pushUndoSnapshot(ed, { force: true, op: 'paste' });
  const doc = ed.ownerDocument || globalThis.document;
  try { if (doc?.execCommand?.('insertText', false, text)) { syncInlineEditorEmpty(ed); return true; } } catch {}
  const r = getCaretIn(ed);
  if (!r || !doc?.createTextNode) return false;
  try { const tn = doc.createTextNode(text); r.deleteContents?.(); r.insertNode(tn); r.setStartAfter?.(tn); r.collapse(true); const s = globalThis.getSelection?.(); s?.removeAllRanges?.(); s?.addRange?.(r); syncInlineEditorEmpty(ed); return true; } catch { return false; }
}

function syncInlineEditorChips(curEd, nxtEd) {
  const doc = curEd.ownerDocument || globalThis.document;
  const restoredKeys = getEditorHistory(curEd)?.restoredKeys;
  const nxtByKey = new Map(getInlineChipNodes(nxtEd).map(el => [chipKey(el), el]));
  const kept = new Set();
  for (const ch of getInlineChipNodes(curEd)) {
    const key = chipKey(ch), match = key ? nxtByKey.get(key) : null;
    if (!match) {
      if (key && (restoredKeys?.has(key) || getAttr(ch, 'v5ChipKind', 'data-v5-chip-kind') === 'file')) { kept.add(key); continue; }
      const nxt = ch.nextSibling; ch.remove?.(); if (nxt?.nodeType === 3 && nxt.nodeValue === ' ' && !nxt.nextSibling) nxt.remove?.(); continue;
    }
    restoredKeys?.delete(key);
    kept.add(key);
    if (ch.innerHTML !== match.innerHTML) ch.innerHTML = match.innerHTML;
    if (ch.className !== match.className) ch.className = match.className;
    const t = match.getAttribute?.('title'); if (t != null && ch.getAttribute?.('title') !== t) ch.setAttribute?.('title', t);
  }
  for (const [key, match] of nxtByKey) {
    if (key && kept.has(key)) continue;
    const clone = typeof match.cloneNode === 'function' ? match.cloneNode(true) : parseChipEl(match.outerHTML, doc);
    if (clone) appendNodeWithSpacer(curEd, clone, doc, getCaretIn(curEd));
  }
  renumberInlineChips(curEd);
  syncInlineEditorEmpty(curEd);
}

export function syncComposerDockChips(curDock, nxtDock, patchCache = null, cacheKey = '', isOuter = false) {
  if (!curDock || !nxtDock) return;
  const curEd = curDock.querySelector?.('.v5-comp-editor'), nxtEd = nxtDock.querySelector?.('.v5-comp-editor');
  if (curEd && nxtEd) syncInlineEditorChips(curEd, nxtEd);
  const curForm = curDock.querySelector?.('form'), nxtForm = nxtDock.querySelector?.('form');
  if (curForm && nxtForm && curForm.getAttribute && nxtForm.getAttribute) {
    const nxtQ = nxtForm.getAttribute('data-v5-can-queue');
    if (curForm.getAttribute('data-v5-can-queue') !== nxtQ) {
      if (nxtQ != null) curForm.setAttribute?.('data-v5-can-queue', nxtQ);
      else curForm.removeAttribute?.('data-v5-can-queue');
      const curSend = curForm.querySelector?.('.v5-send-wrap, .v5-send'), nxtSend = nxtForm.querySelector?.('.v5-send-wrap, .v5-send');
      if (curSend && nxtSend && curSend.replaceWith && nxtSend.cloneNode) curSend.replaceWith(nxtSend.cloneNode(true));
    }
  }
  if (patchCache && cacheKey) patchCache.set(cacheKey, isOuter ? nxtDock.outerHTML : nxtDock.innerHTML);
}

function findAdjacentChip(ed, dir = -1) {
  const r = getCaretIn(ed);
  if (!r?.collapsed) return null;
  const sibKey = dir < 0 ? 'previousSibling' : 'nextSibling';
  const skipEmpty = n => { while (n?.nodeType === 3 && !String(n.nodeValue || '').replace(ZW_RE, '')) n = n[sibKey]; return isChipElement(n) ? n : null; };
  if (r.startContainer.nodeType === 3) {
    const raw = String(r.startContainer.nodeValue || '');
    const edge = (dir < 0 ? raw.slice(0, r.startOffset) : raw.slice(r.startOffset)).replace(ZW_RE, '');
    if (edge === ' ' && isChipElement(r.startContainer[sibKey])) return r.startContainer[sibKey];
    return edge === '' ? skipEmpty(r.startContainer[sibKey]) : null;
  }
  return skipEmpty((r.startContainer.childNodes || [])[dir < 0 ? r.startOffset - 1 : r.startOffset] || null);
}

function chipRemovalInfo(el) {
  const kind = getAttr(el, 'v5ChipKind', 'data-v5-chip-kind');
  if (kind === 'fu') return { kind, id: +getAttr(el, 'v5ChipId', 'data-v5-chip-id') || 0 };
  if (kind === 'att') return { kind, idx: +getAttr(el, 'v5ChipIdx', 'data-v5-chip-idx'), target: el.querySelector?.('[data-v5-att-rm]')?.dataset?.v5AttTarget || 'session' };
  if (kind === 'file') return { kind, path: getAttr(el, 'v5FilePath', 'data-v5-file-path') || chipKey(el).slice(5) };
  if (kind === 'q' || kind === 'el') return { kind, idx: +getAttr(el, 'v5ChipIdx', 'data-v5-chip-idx') };
  return null;
}

export function removeChipNodeFromEditor(ed, chipEl) {
  if (!chipEl) return null;
  if (ed) {
    pushUndoSnapshot(ed, { force: true, op: 'chip-rm' });
    const k = chipKey(chipEl); if (k) getEditorHistory(ed)?.restoredKeys?.delete(k);
  }
  const info = chipRemovalInfo(chipEl), nxt = chipEl.nextSibling;
  chipEl.remove?.();
  if (nxt?.nodeType === 3 && nxt.nodeValue === ' ' && !nxt.nextSibling) nxt.remove?.();
  if (ed) { renumberInlineChips(ed); syncInlineEditorEmpty(ed); }
  return info;
}

export function handleInlineComposerKeydown(e, { onRemoveChip, onRestoreMeta } = {}) {
  const ed = e?.target;
  if (!ed?.classList?.contains?.('v5-comp-editor') || e.isComposing || e.keyCode === 229) return false;
  const keyLow = String(e.key || '').toLowerCase(), mod = Boolean(e.metaKey || e.ctrlKey) && !e.altKey;
  const historyDir = (mod && keyLow === 'z') ? (e.shiftKey ? 'redo' : 'undo') : (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && keyLow === 'y' ? 'redo' : '');
  if (historyDir) { const handled = runEditorHistoryStep(ed, historyDir, { onRestoreMeta }); if (handled) e.preventDefault?.(); return handled; }
  if (e.key === 'Enter' && !e.shiftKey && !e.ctrlKey && !e.metaKey) {
    const form = ed.closest?.('form');
    if (e.altKey) {
      if (getAttr(form, 'v5CanQueue', 'data-v5-can-queue') !== '1') return false;
      e.preventDefault?.();
      submitComposerForm(form, true);
      return true;
    }
    e.preventDefault?.();
    submitComposerForm(form, false);
    return true;
  }
  if (e.key === 'Backspace' || e.key === 'Delete') {
    const chip = findAdjacentChip(ed, e.key === 'Backspace' ? -1 : 1);
    if (!chip) { pushUndoSnapshot(ed, { force: false, op: 'del' }); return false; }
    e.preventDefault?.();
    const info = removeChipNodeFromEditor(ed, chip);
    if (info) onRemoveChip?.(info, ed);
    return true;
  }
  if (e.key === 'Enter' && e.shiftKey) pushUndoSnapshot(ed, { force: true, op: 'newline' });
  else if (mod && (keyLow === 'x' || keyLow === 'v')) pushUndoSnapshot(ed, { force: true, op: keyLow });
  else if (!e.metaKey && !e.ctrlKey && !e.altKey && String(e.key || '').length === 1) pushUndoSnapshot(ed, { force: false, op: 'type' });
  return false;
}

export function clearLiveComposer(form, filePicker = null, meta = null) {
  if (form) {
    for (const ed of queryAll(form, '.v5-comp-editor')) {
      pushUndoSnapshot(ed, { force: true, op: 'clear', requireContent: true, meta });
      const st = getEditorHistory(ed);
      if (st) st.restoredKeys.clear();
      ed.innerHTML = ''; setEmpty(ed, true);
    }
    for (const c of queryAll(form, CHIP_SEL)) c.remove?.();
    for (const inp of queryAll(form, FIELD_SEL)) if ('value' in inp) inp.value = '';
  }
  if (filePicker && 'value' in filePicker) { try { filePicker.value = ''; } catch {} }
}

export const getComposerFieldValue = form => {
  const ed = form?.querySelector?.('.v5-comp-editor');
  if (ed) return readInlineComposerText(ed);
  const inp = form?.querySelector?.(FIELD_SEL);
  return typeof inp?.value === 'string' ? inp.value : '';
};

export const isComposerEditorEl = el => Boolean(el && (el.classList?.contains?.('v5-comp-editor') || ['v5-session-inp', 'v5-compose-inp', 'v5-lead-start-inp'].includes(el.id)));
export const saveEditorCaret = ed => { const r = getCaretIn(ed); try { return r?.cloneRange?.() || null; } catch { return null; } };
export const revokeComposerPreviews = batch => { for (const it of batch || []) if (it?.preview) URL.revokeObjectURL?.(it.preview); };

export function appendFilesToComposerList(arr, fileList, maxBytes, onOversize) {
  const added = [];
  for (const file of fileList || []) {
    if (file.size > maxBytes) { onOversize?.(file); continue; }
    const isImage = /^image\//i.test(file?.type || '') || /\.(png|jpe?g|webp|gif|heic|heif|svg|bmp|tiff?)$/i.test(file?.name || '');
    const preview = isImage && typeof URL?.createObjectURL === 'function' && (typeof Blob === 'undefined' || file instanceof Blob) ? URL.createObjectURL(file) : null;
    arr.push({ file, name: file.name || (isImage ? 'photo.jpg' : 'Attachment'), isImage, preview, path: '' });
    added.push({ idx: arr.length - 1 });
  }
  return added;
}

export async function uploadSessionFiles(batch, api) {
  const nodeParam = typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? '&node=mobile' : '';
  const lines = [];
  for (const item of batch) {
    if (!item.path) {
      const url = `/api/files?name=${encodeURIComponent(item.name)}${nodeParam}`;
      let res;
      if (typeof fetch === 'function' && typeof Blob !== 'undefined' && item.file instanceof Blob) {
        const r = await fetch(url, { method: 'POST', headers: { 'content-type': item.file.type || 'application/octet-stream' }, body: item.file });
        res = await r.json().catch(() => ({}));
        if (!r.ok) throw new Error(res.error || `Could not upload ${item.name} (${r.status})`);
      } else {
        const data = await new Promise((resolve, reject) => {
          const r = new FileReader();
          r.onload = () => resolve(String(r.result || '').split(',')[1] || '');
          r.onerror = () => reject(new Error(`Could not read ${item.name}`));
          r.readAsDataURL(item.file);
        });
        res = await api(url, { data });
      }
      if (!res?.path) throw new Error(`Could not upload ${item.name}`);
      item.path = res.path;
    }
    lines.push(`Attachment: ${item.path}`);
  }
  return lines.join('\n');
}

export function createWebDraftStore({ api, getById, getChat, onClearActive, onRestoreActive }) {
  const DKEY = 'hive_ui_drafts_v1', DTS_KEY = 'hive_ui_drafts_ts_v1';
  const webDrafts = (() => { try { return JSON.parse(localStorage.getItem(DKEY) || '{}') || {}; } catch { return {}; } })();
  const webDraftTs = (() => { try { return JSON.parse(localStorage.getItem(DTS_KEY) || '{}') || {}; } catch { return {}; } })();
  const draftTimers = Object.create(null), knownServerDraftKeys = new Set();
  const draftKeyFor = taskId => {
    const tid = Number(taskId || 0), t = tid ? getById().get(tid) : null;
    if (t) {
      if (t.agent_role === 'external' && t.agent_name) return `session:x:${t.agent_name}`.slice(0, 96);
      if (t.agent_id > 0) return `session:a:${t.agent_id}`;
    }
    return tid ? `chat:${tid}` : 'chat:new';
  };
  const draftKey = () => (getChat() ? draftKeyFor(getChat()) : 'chat:new');
  const draftAliasKeys = (key, taskId = 0) => {
    const k = String(key || '').trim();
    if (!k) return [];
    const out = [], seen = new Set(), byId = getById(), chat = getChat();
    const add = s => { const c = String(s || '').trim(); if (c && !seen.has(c)) { seen.add(c); out.push(c); } };
    add(k);
    const seedTids = new Set(), seedAids = new Set(), seedExts = new Set(), tid = Number(taskId || 0);
    if (tid > 0) { seedTids.add(tid); add(`chat:${tid}`); }
    if (k.startsWith('chat:')) { const n = Number(k.slice(5)); if (n > 0) seedTids.add(n); }
    else if (k.startsWith('session:a:')) { const n = Number(k.slice(10)); if (n > 0) seedAids.add(n); }
    else if (k.startsWith('session:x:')) seedExts.add(k);
    if (!tid && chat > 0 && k === draftKey()) { seedTids.add(Number(chat)); add(`chat:${chat}`); }
    for (const id of seedTids) {
      const t = byId.get(id);
      if (t) {
        if (t.agent_id > 0) { seedAids.add(t.agent_id); add(`session:a:${t.agent_id}`); }
        if (t.agent_role === 'external' && t.agent_name) { const xk = `session:x:${t.agent_name}`.slice(0, 96); seedExts.add(xk); add(xk); }
      }
    }
    if (seedAids.size || seedExts.size) {
      for (const t of byId.values()) {
        const xk = (t.agent_role === 'external' && t.agent_name) ? `session:x:${t.agent_name}`.slice(0, 96) : '';
        if ((t.agent_id > 0 && seedAids.has(t.agent_id)) || (xk && seedExts.has(xk))) {
          add(`chat:${t.id}`);
          if (t.agent_id > 0) add(`session:a:${t.agent_id}`);
          if (xk) add(xk);
        }
      }
    }
    return out;
  };
  const persistWebDrafts = () => { try { localStorage.setItem(DKEY, JSON.stringify(webDrafts)); localStorage.setItem(DTS_KEY, JSON.stringify(webDraftTs)); } catch {} };
  const clearDraftAlias = (alias, ts, syncRemote) => {
    const a = String(alias || '').trim();
    if (!a) return;
    clearTimeout(draftTimers[a]); delete draftTimers[a];
    delete webDrafts[a];
    if (ts > Number(webDraftTs[a] || 0)) webDraftTs[a] = ts;
    knownServerDraftKeys.delete(a);
    if (syncRemote) api('/api/drafts', { key: a, text: '', client_ts: Number(webDraftTs[a] || ts) }, 'POST', { idempotent: true }).catch(() => {});
  };
  const pruneStaleDraftAliases = () => {
    const keys = Object.keys(webDrafts);
    if (!keys.length) return;
    let changed = false;
    for (const k of keys) {
      if (!webDrafts[k]) continue;
      const aliases = draftAliasKeys(k);
      if (aliases.length <= 1) continue;
      const myTs = Number(webDraftTs[k] || 0);
      let newestOtherTs = 0;
      for (const ak of aliases) if (ak !== k) newestOtherTs = Math.max(newestOtherTs, Number(webDraftTs[ak] || 0));
      if (newestOtherTs > myTs) {
        clearDraftAlias(k, newestOtherTs, knownServerDraftKeys.has(k) || k.startsWith('chat:'));
        changed = true;
        if (draftKey() === k) onClearActive?.();
      }
    }
    if (changed) persistWebDrafts();
  };
  const clearDraftNow = k => {
    const canon = String(k || '').trim();
    if (!canon) return;
    const ts = Date.now(), chat = getChat();
    for (const dk of draftAliasKeys(canon)) {
      const shouldSync = dk === canon || Boolean(webDrafts[dk]) || knownServerDraftKeys.has(dk) || dk.startsWith('session:') || (chat > 0 && dk === `chat:${chat}`);
      clearDraftAlias(dk, ts, shouldSync);
    }
    persistWebDrafts();
  };
  const saveDraft = (k, text) => {
    const canon = String(k || '').trim();
    if (!canon) return;
    if (!String(text || '').trim()) return void clearDraftNow(canon);
    const ts = Date.now();
    webDrafts[canon] = String(text); webDraftTs[canon] = ts;
    for (const alias of draftAliasKeys(canon)) if (alias !== canon) clearDraftAlias(alias, ts, Boolean(webDrafts[alias]) || knownServerDraftKeys.has(alias));
    persistWebDrafts();
    clearTimeout(draftTimers[canon]);
    draftTimers[canon] = setTimeout(() => api('/api/drafts', { key: canon, text: String(text || ''), client_ts: ts }, 'POST', { idempotent: true }).then(() => { knownServerDraftKeys.add(canon); }).catch(() => {}), 350);
  };
  const loadDraft = (k, tid = 0) => {
    const canon = String(k || '').trim();
    if (!canon) return '';
    if (webDrafts[canon]) return String(webDrafts[canon]);
    const taskId = Number(tid || (canon === draftKey() ? getChat() : 0));
    if (taskId > 0) {
      const legacyKey = `chat:${taskId}`;
      if (legacyKey !== canon && webDrafts[legacyKey]) {
        const legacyText = String(webDrafts[legacyKey]), canonTs = Number(webDraftTs[canon] || 0), legacyTs = Number(webDraftTs[legacyKey] || 0);
        if (canonTs <= legacyTs) { saveDraft(canon, legacyText); return legacyText; }
        clearDraftAlias(legacyKey, Math.max(canonTs, Date.now()), true); persistWebDrafts();
      }
    }
    return '';
  };
  const syncRemote = () => api('/api/drafts?with_ts=1').then(r => {
    if (!r || typeof r !== 'object') return;
    const remote = r.drafts && typeof r.drafts === 'object' ? r.drafts : r, rTs = r.ts && typeof r.ts === 'object' ? r.ts : {}, rCleared = r.cleared && typeof r.cleared === 'object' ? r.cleared : {};
    for (const [k, v] of Object.entries(remote)) if (typeof v === 'string' && v) knownServerDraftKeys.add(k);
    for (const [k, cAt] of Object.entries(rCleared)) {
      const clearedAt = Number(cAt);
      for (const ak of draftAliasKeys(k)) {
        if (clearedAt > Number(webDraftTs[ak] || 0)) { delete webDrafts[ak]; webDraftTs[ak] = clearedAt; if (draftKey() === ak) onClearActive?.(); }
      }
    }
    for (const [k, v] of Object.entries(remote)) {
      if (typeof v !== 'string' || !v) continue;
      const aliases = draftAliasKeys(k);
      if (aliases.some(ak => Boolean(webDrafts[ak]))) continue;
      const maxLocalTs = Math.max(0, ...aliases.map(ak => Number(webDraftTs[ak] || 0))), maxRemoteCleared = Math.max(0, ...aliases.map(ak => Number(rCleared[ak] || 0))), remTs = Number(rTs[k] || 0);
      if ((maxRemoteCleared > 0 && remTs <= maxRemoteCleared) || (maxLocalTs > 0 && remTs <= maxLocalTs)) continue;
      webDrafts[k] = v; if (remTs > 0) webDraftTs[k] = remTs;
    }
    pruneStaleDraftAliases(); persistWebDrafts();
    onRestoreActive?.(loadDraft(draftKey()));
  }).catch(() => {});
  return { draftKeyFor, draftKey, pruneStaleDraftAliases, loadDraft, clearDraftNow, saveDraft, syncRemote };
}

const mentionEsc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
export function buildMentionFileChipHtml(file, esc = mentionEsc) {
  const f = typeof file === 'string' ? { path: file, relPath: file } : (file || {}), p = String(f.path || f.relPath || '').trim(); if (!p) return '';
  const rel = String(f.relPath || p), lbl = String(f.label || f.name || rel.split(/[\\/]/).pop() || rel);
  return chipPill({ kind: 'file', key: `file:${p}`, cls: 'v5-fu-chip v5-file-chip', idAttr: `data-v5-file-path="${esc(p)}"`, tip: rel, body: `<span class="v5-chip-lbl">@${esc(lbl)}</span>`, rmAttr: 'data-v5-file-rm', rmVal: esc(p), rmLabel: `Remove ${esc(lbl)}`, esc });
}
export const readInlineFileMentions = ed => getInlineChipNodes(ed).filter(ch => getAttr(ch, 'v5ChipKind', 'data-v5-chip-kind') === 'file').map(ch => getAttr(ch, 'v5FilePath', 'data-v5-file-path') || chipKey(ch).slice(5)).filter(Boolean);
export function createMentionMenuController({ getFiles = () => [], allowFiles = false, commands, limit = 8, esc = mentionEsc, menuClass = 'v5-mention-menu', renderItemIcon = null, onPickFile, onPickCommand, onChange, bindDocument = true } = {}) {
  let open = false, activeIndex = 0, match = null, editor = null, slice = null, menuEl = null;
  const getState = () => ({ open, activeIndex, match, items: match?.items || [], editor }), detach = () => { menuEl?.remove?.(); menuEl = null; };
  const renderMenuHtml = () => (!open || !match?.items?.length) ? '' : `<div class="${esc(menuClass)}" role="listbox" aria-label="${match.kind === 'file' ? 'Mention file' : 'Commands'}">${match.items.map((it, i) => `<button type="button" class="v5-mention-item${i === activeIndex ? ' on' : ''}" role="option" aria-selected="${i === activeIndex}" data-v5-mention-idx="${i}">${typeof renderItemIcon === 'function' && it.kind === 'file' ? renderItemIcon(it.relPath || it.path || it.label) : ''}<span class="v5-mention-lbl">${esc(it.label)}</span>${it.detail && it.detail !== it.label ? `<span class="v5-mention-sub">${esc(it.detail)}</span>` : ''}</button>`).join('')}</div>`;
  const renderDom = () => {
    const doc = editor?.ownerDocument || globalThis.document; if (!open || !match?.items?.length || !doc?.createElement) return detach();
    if (!menuEl) { menuEl = doc.createElement('div'); menuEl.className = `${menuClass}-host`; menuEl.addEventListener?.('mousedown', e => { const b = e.target?.closest?.('[data-v5-mention-idx]'); if (b) { e.preventDefault?.(); pick(Number(b.dataset?.v5MentionIdx ?? b.getAttribute?.('data-v5-mention-idx') ?? 0)); } }); (editor?.closest?.('form') || doc.body)?.appendChild?.(menuEl); }
    menuEl.innerHTML = renderMenuHtml();
  };
  const close = () => { const was = open; open = false; activeIndex = 0; match = null; slice = null; detach(); if (was) onChange?.(getState()); };
  const readSlice = ed => {
    if (!ed.isContentEditable && ed.getAttribute?.('contenteditable') !== 'true' && typeof ed.value === 'string') return { text: ed.value, cursorPos: Number.isInteger(ed.selectionStart) ? ed.selectionStart : ed.value.length, textNode: null };
    const r = getCaretIn(ed);
    if (r?.startContainer?.nodeType === 3) { const raw = String(r.startContainer.nodeValue || '').replace(ZW_RE, ''); return { text: raw, cursorPos: Math.min(r.startOffset, raw.length), textNode: r.startContainer }; }
    const text = readInlineComposerText(ed); return { text, cursorPos: text.length, textNode: null };
  };
  const update = (ed, override = null) => {
    editor = ed || editor; if (!editor) { close(); return null; }
    slice = override && typeof override.text === 'string' ? { text: override.text, cursorPos: override.cursorPos ?? override.text.length, textNode: null } : readSlice(editor);
    const next = matchMentionQuery(slice.text, slice.cursorPos, { files: typeof getFiles === 'function' ? getFiles(editor) : getFiles, allowFiles: typeof allowFiles === 'function' ? Boolean(allowFiles(editor)) : Boolean(allowFiles), commands, limit });
    if (!next || !next.items.length) { close(); return null; }
    open = true; match = next; activeIndex = Math.max(0, Math.min(activeIndex, next.items.length - 1)); renderDom(); onChange?.(getState()); return next;
  };
  const pick = (idx = activeIndex) => {
    if (!open || !match?.items?.length || !editor) return null;
    const item = match.items[Math.max(0, Math.min(Number(idx) || 0, match.items.length - 1))], ed = editor, doc = ed?.ownerDocument || globalThis.document; if (!item) return null;
    if (!ed.isContentEditable && ed.getAttribute?.('contenteditable') !== 'true' && typeof ed.value === 'string') {
      const rep = item.kind === 'file' ? `${item.insertText} ` : item.insertText; ed.value = ed.value.slice(0, match.start) + rep + ed.value.slice(match.end); ed.setSelectionRange?.(match.start + rep.length, match.start + rep.length);
    } else {
      let range = null; const tok = `${match.trigger}${match.query}`, node = slice?.textNode || (ed.childNodes?.length ? [...ed.childNodes].reverse().find(n => n.nodeType === 3 && String(n.nodeValue || '').slice(match.start, match.end) === tok) : null);
      if (node && doc?.createRange) try { range = doc.createRange(); range.setStart(node, match.start); range.setEnd(node, match.end); } catch { range = null; }
      if (!range && node) node.nodeValue = String(node.nodeValue || '').slice(0, match.start) + String(node.nodeValue || '').slice(match.end);
      if (item.kind === 'file') { range?.deleteContents?.(); range?.collapse?.(true); insertChipIntoEditor(ed, buildMentionFileChipHtml(item, esc), range); }
      else if (range?.deleteContents && doc?.createTextNode) { pushUndoSnapshot(ed, { force: true, op: 'mention' }); range.deleteContents(); const tn = doc.createTextNode(item.insertText); range.insertNode(tn); setRangeCollapsed(tn, tn.nodeValue.length); syncInlineEditorEmpty(ed); }
      else insertPlainTextIntoEditor(ed, item.insertText);
    }
    if (typeof ed.dispatchEvent === 'function' && typeof Event === 'function') ed.dispatchEvent(new Event('input', { bubbles: true }));
    close(); (item.kind === 'file' ? onPickFile : onPickCommand)?.(item, ed); return item;
  };
  const handleKeydown = e => {
    if (!open || !match?.items?.length || e.isComposing || e.keyCode === 229) return false;
    if (e.key === 'Escape') { e.preventDefault?.(); e.stopPropagation?.(); close(); return true; }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault?.(); activeIndex = (activeIndex + (e.key === 'ArrowDown' ? 1 : -1) + match.items.length) % match.items.length; renderDom(); onChange?.(getState()); return true; }
    if ((e.key === 'Enter' || e.key === 'Tab') && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault?.(); pick(activeIndex); return true; }
    return false;
  };
  const handleOutsideClick = e => { if (!open) return false; const t = e?.target; if (t && (menuEl?.contains?.(t) || editor?.contains?.(t) || t === editor || t === menuEl)) return false; close(); return true; };
  const doc = bindDocument ? globalThis.document : null; doc?.addEventListener?.('pointerdown', handleOutsideClick, true);
  return { update, pick, close, handleKeydown, handleOutsideClick, isOpen: () => open, getState, renderMenuHtml, destroy: () => { close(); doc?.removeEventListener?.('pointerdown', handleOutsideClick, true); } };
}
