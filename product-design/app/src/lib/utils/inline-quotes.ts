import type { ComposerDraft, ComposerTarget, InlineQuotePayload } from '../types/composer.js';

const BLOCK_TAGS = new Set(['DIV', 'P', 'LI', 'BLOCKQUOTE', 'PRE']);
const isChip = (n: Node | null): n is HTMLElement => n?.nodeType === 1 && (n as HTMLElement).classList.contains('iq-chip');

export const MAX_UPLOAD_BYTES = 25 * 1024 * 1024;
export const formatByteSize = (b: number): string => b >= 1024 ** 3 ? `${(b / 1024 ** 3).toFixed(2)} GB` : b >= 1024 ** 2 ? `${(b / 1024 ** 2).toFixed(1)} MB` : b >= 1024 ? `${(b / 1024).toFixed(1)} KB` : `${b} B`;
export const createLocalPathRefQuote = (id: string, path: string, fileSize: number, name?: string): InlineQuotePayload => ({ id, kind: 'local-file', label: name || path.split(/[\\/]/).filter(Boolean).pop() || 'file', path, fileSize, localPathRef: true });
export const formatLocalPathRef = (q: Pick<InlineQuotePayload, 'label' | 'path' | 'fileSize'>): string => `[File: ${q.label} (local Mac path: ${q.path ?? q.label}${typeof q.fileSize === 'number' ? `, ${formatByteSize(q.fileSize)}` : ''})]`;
export function createInlineQuoteChip(q: InlineQuotePayload, doc: Document = document): HTMLSpanElement {
  const tip = q.localPathRef ? `${q.path ?? q.label}${q.fileSize ? ` (${formatByteSize(q.fileSize)} — linked by local path)` : ''}` : (q.text ?? q.path ?? q.selector ?? q.label);
  const chip = Object.assign(doc.createElement('span'), { className: 'iq-chip', title: tip });
  chip.setAttribute('contenteditable', 'false'); chip.dataset.quoteId = q.id; chip.dataset.quoteKind = q.kind;
  if (q.localPathRef) chip.dataset.localPathRef = '1';
  const btn = Object.assign(doc.createElement('button'), { type: 'button', className: 'iq-x', textContent: '×' });
  btn.dataset.quoteRemove = q.id; btn.setAttribute('aria-label', `Remove ${q.label}`);
  chip.append(Object.assign(doc.createElement('span'), { className: 'iq-lbl', textContent: q.label }), btn);
  return chip;
}
export function insertQuoteAtCaret(editorEl: HTMLElement, q: InlineQuotePayload, savedRange?: Range | null): HTMLSpanElement {
  const doc = editorEl.ownerDocument, sel = doc.defaultView?.getSelection?.() ?? null, chip = createInlineQuoteChip(q, doc);
  let r = savedRange && editorEl.contains(savedRange.startContainer) ? savedRange : sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (r && !editorEl.contains(r.startContainer)) r = null;
  let after: ChildNode | null;
  if (r) {
    const host = (r.startContainer.nodeType === 1 ? (r.startContainer as Element) : r.startContainer.parentElement)?.closest('.iq-chip');
    if (host && editorEl.contains(host)) { r.setStartAfter(host); r.collapse(true); }
    r.deleteContents(); r.insertNode(chip); after = chip.nextSibling;
    if (!after || after.nodeType !== 3) { after = doc.createTextNode(' '); chip.parentNode?.insertBefore(after, chip.nextSibling); }
    else if (!after.nodeValue?.startsWith(' ')) after.nodeValue = ` ${after.nodeValue ?? ''}`;
  } else {
    if (editorEl.lastChild?.nodeType === 3 && /\S$/.test(editorEl.lastChild.nodeValue ?? '')) editorEl.appendChild(doc.createTextNode(' '));
    after = doc.createTextNode(' '); editorEl.append(chip, after);
  }
  if (sel && after) { const nr = doc.createRange(); nr.setStart(after, 1); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr); }
  return chip;
}
export function findAdjacentQuoteChip(editorEl: HTMLElement, dir: -1 | 1 = -1): HTMLElement | null {
  const sel = editorEl.ownerDocument.defaultView?.getSelection?.(), r = sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (!r?.collapsed || !editorEl.contains(r.startContainer)) return null;
  const sib = dir < 0 ? 'previousSibling' : 'nextSibling';
  const skip = (n: Node | null): HTMLElement | null => { while (n?.nodeType === 3 && !(n.nodeValue ?? '').replace(/\u200B/g, '')) n = n[sib]; return isChip(n) ? n : null; };
  if (r.startContainer.nodeType === 3) {
    const raw = r.startContainer.nodeValue ?? '', edge = (dir < 0 ? raw.slice(0, r.startOffset) : raw.slice(r.startOffset)).replace(/\u200B/g, '');
    return edge === '' || edge === ' ' ? skip(r.startContainer[sib]) : null;
  }
  const cur: Node | null = r.startContainer.childNodes[dir < 0 ? r.startOffset - 1 : r.startOffset] ?? null;
  return skip(cur?.nodeType === 3 && cur.nodeValue === ' ' ? cur[sib] : cur);
}
export function removeQuoteChip(chip: HTMLElement, quoteMap?: Map<string, InlineQuotePayload>): string | null {
  const id = chip.dataset.quoteId ?? null, nxt = chip.nextSibling; chip.remove();
  if (nxt?.nodeType === 3 && nxt.nodeValue === ' ' && !nxt.nextSibling) nxt.remove();
  if (id) quoteMap?.delete(id); return id;
}
export function serializeEditor(editorEl: HTMLElement, quoteMap: ReadonlyMap<string, InlineQuotePayload>): { text: string; inlineQuotes: InlineQuotePayload[] } {
  const inlineQuotes: InlineQuotePayload[] = []; let text = '', afterChip = false;
  const walk = (n: Node): void => {
    if (n.nodeType === 3) {
      let s = (n.nodeValue ?? '').replace(/\u200B/g, '').replace(/\u00A0/g, ' ');
      if (afterChip && text.endsWith(' ') && s.startsWith(' ')) s = s.slice(1);
      text += s; if (s) afterChip = false;
    } else if (n.nodeType === 1) {
      const el = n as HTMLElement;
      if (el.classList.contains('iq-chip')) { const q = quoteMap.get(el.dataset.quoteId ?? ''); if (q) inlineQuotes.push(q); afterChip = true; return; }
      if (el.tagName === 'BR') { text += '\n'; afterChip = false; return; }
      const blk = BLOCK_TAGS.has(el.tagName); if (blk && text && !text.endsWith('\n')) text += '\n';
      for (const child of el.childNodes) walk(child); if (blk && text && !text.endsWith('\n')) text += '\n';
    }
  };
  for (const child of editorEl.childNodes) walk(child);
  return { text: text.replace(/\n$/, '').trim(), inlineQuotes };
}
export const draftStorageKey = (t: ComposerTarget): string =>
  t.kind === 'home' ? 'hive:composer:draft:home' : t.kind === 'project' ? `hive:composer:draft:project:${t.slug}`
  : t.kind === 'subagent' ? `hive:composer:draft:subagent:${t.subagentId}` : `hive:composer:draft:${t.kind}:${t.taskId}`;
export function saveDraft(target: ComposerTarget, draft: ComposerDraft, storage: Storage | null = globalThis.localStorage ?? null): void {
  if (storage) try { !draft.html.trim() && !draft.quotes.length ? storage.removeItem(draftStorageKey(target)) : storage.setItem(draftStorageKey(target), JSON.stringify(draft)); } catch {}
}
export function loadDraft(target: ComposerTarget, storage: Storage | null = globalThis.localStorage ?? null): ComposerDraft | null {
  if (!storage) return null;
  try { const p = JSON.parse(storage.getItem(draftStorageKey(target)) ?? 'null') as Partial<ComposerDraft> | null; return p && typeof p.html === 'string' && Array.isArray(p.quotes) ? { html: p.html, quotes: p.quotes } : null; } catch { return null; }
}
