import type { ComposerDraft, ComposerTarget, InlineQuotePayload } from '../types/composer.js';

const BLOCK_TAGS = new Set(['DIV', 'P', 'LI', 'BLOCKQUOTE', 'PRE']);
const isChip = (n: Node | null): n is HTMLElement => n?.nodeType === 1 && (n as HTMLElement).classList.contains('iq-chip');

export const MAX_UPLOAD_BYTES = 25 * 1024 * 1024;
export const formatByteSize = (b: number): string => b >= 1024 ** 3 ? `${(b / 1024 ** 3).toFixed(2)} GB` : b >= 1024 ** 2 ? `${(b / 1024 ** 2).toFixed(1)} MB` : b >= 1024 ? `${(b / 1024).toFixed(1)} KB` : `${b} B`;
export const createLocalPathRefQuote = (id: string, path: string, fileSize: number, name?: string): InlineQuotePayload => ({ id, kind: 'local-file', label: name || path.split(/[\\/]/).filter(Boolean).pop() || 'file', path, fileSize, localPathRef: true });
export const formatLocalPathRef = (q: Pick<InlineQuotePayload, 'label' | 'path' | 'fileSize'>): string => `[File: ${q.label} (local Mac path: ${q.path ?? q.label}${typeof q.fileSize === 'number' ? `, ${formatByteSize(q.fileSize)}` : ''})]`;
export function extractLocalFilePath(file: File): string { const f = file as File & { path?: string; webkitRelativePath?: string }; return (f.path && String(f.path).trim()) || (f.webkitRelativePath && String(f.webkitRelativePath).trim()) || file.name; }
export type ClassifiedFileEntry = { kind: 'local-ref'; quote: InlineQuotePayload } | { kind: 'upload'; file: File; quote: InlineQuotePayload };
export function classifyDroppedFiles(files: Iterable<File>, nextId: () => string, nextImgIndex: () => number): ClassifiedFileEntry[] {
  return [...files].map((f) => {
    const id = nextId();
    if (f.size > MAX_UPLOAD_BYTES) return { kind: 'local-ref', quote: createLocalPathRefQuote(id, extractLocalFilePath(f), f.size, f.name) };
    const isImg = f.type.startsWith('image/'), src = isImg && typeof URL.createObjectURL === 'function' ? URL.createObjectURL(f) : undefined;
    return { kind: 'upload', file: f, quote: isImg ? { id, kind: 'image', label: `Image ${nextImgIndex()}`, src, fileSize: f.size } : { id, kind: 'file-line', label: f.name, path: f.name, fileSize: f.size } };
  });
}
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
export function insertPlainTextAtCaret(editorEl: HTMLElement, text: string, savedRange?: Range | null): void {
  if (!text) return;
  const doc = editorEl.ownerDocument, sel = doc.defaultView?.getSelection?.() ?? null;
  let r = savedRange && editorEl.contains(savedRange.startContainer) ? savedRange : sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (r && !editorEl.contains(r.startContainer)) r = null;
  let node: Text;
  if (r) {
    const host = (r.startContainer.nodeType === 1 ? (r.startContainer as Element) : r.startContainer.parentElement)?.closest('.iq-chip');
    if (host && editorEl.contains(host)) { r.setStartAfter(host); r.collapse(true); }
    r.deleteContents(); node = doc.createTextNode(text); r.insertNode(node);
  } else {
    const prev = editorEl.lastChild?.nodeType === 3 ? (editorEl.lastChild.nodeValue ?? '') : '';
    node = doc.createTextNode(`${prev && /\S$/.test(prev) && !/^\s/.test(text) ? ' ' : ''}${text}`);
    editorEl.appendChild(node);
  }
  if (sel) { const nr = doc.createRange(); nr.setStart(node, node.nodeValue?.length ?? 0); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr); }
}
export interface AtMentionMatch { query: string; node: Text; startOffset: number; endOffset: number; }
export function findAtMentionQuery(editorEl: HTMLElement): AtMentionMatch | null {
  const sel = editorEl.ownerDocument.defaultView?.getSelection?.(), r = sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (!r?.collapsed || !editorEl.contains(r.startContainer)) return null;
  let node: Text | null = null, offset = 0;
  if (r.startContainer.nodeType === 3) { node = r.startContainer as Text; offset = r.startOffset; }
  else if (r.startContainer.nodeType === 1 && r.startOffset > 0) { const p = r.startContainer.childNodes[r.startOffset - 1]; if (p?.nodeType === 3) { node = p as Text; offset = (p.nodeValue ?? '').length; } }
  if (!node) return null;
  const m = (node.nodeValue ?? '').slice(0, offset).match(/(?:^|\s)@([A-Za-z0-9_./-]*)$/);
  return m ? { query: m[1] ?? '', node, startOffset: offset - (m[1] ?? '').length - 1, endOffset: offset } : null;
}
export function replaceAtMention(editorEl: HTMLElement, match: AtMentionMatch, filePath: string): void {
  const cur = match.node.nodeValue ?? '', ins = `@${filePath} `;
  match.node.nodeValue = `${cur.slice(0, match.startOffset)}${ins}${cur.slice(match.endOffset)}`;
  const sel = editorEl.ownerDocument.defaultView?.getSelection?.();
  if (sel) { const nr = editorEl.ownerDocument.createRange(); nr.setStart(match.node, Math.min(match.startOffset + ins.length, match.node.nodeValue.length)); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr); }
}
export interface EditorHistory { push(snap: ComposerDraft): void; undo(): ComposerDraft | null; redo(): ComposerDraft | null; reset(initial?: ComposerDraft): void; readonly canUndo: boolean; readonly canRedo: boolean; }
export function createEditorHistory(maxEntries = 80): EditorHistory {
  let stack: ComposerDraft[] = [{ html: '', quotes: [] }], idx = 0;
  const clone = (s: ComposerDraft): ComposerDraft => ({ html: s.html, quotes: s.quotes.map((q) => ({ ...q })) });
  const same = (a: ComposerDraft, b: ComposerDraft): boolean => a.html === b.html && a.quotes.length === b.quotes.length && a.quotes.every((q, i) => q.id === b.quotes[i]?.id);
  return {
    push(snap) { const next = clone(snap); if (stack[idx] && same(stack[idx]!, next)) return; stack = stack.slice(0, idx + 1); stack.push(next); if (stack.length > maxEntries) stack.shift(); idx = stack.length - 1; },
    undo() { if (idx <= 0) return null; idx -= 1; return clone(stack[idx]!); },
    redo() { if (idx >= stack.length - 1) return null; idx += 1; return clone(stack[idx]!); },
    reset(initial = { html: '', quotes: [] }) { stack = [clone(initial)]; idx = 0; },
    get canUndo() { return idx > 0; }, get canRedo() { return idx < stack.length - 1; },
  };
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
    if (n.nodeType === 3) { let s = (n.nodeValue ?? '').replace(/\u200B/g, '').replace(/\u00A0/g, ' '); if (afterChip && text.endsWith(' ') && s.startsWith(' ')) s = s.slice(1); text += s; if (s) afterChip = false; }
    else if (n.nodeType === 1) {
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
  : t.kind === 'subagent' ? `hive:composer:draft:subagent:${t.subagentId}` : `hive:composer:draft:task:${t.taskId}`;
export function saveDraft(target: ComposerTarget, draft: ComposerDraft, storage: Storage | null = globalThis.localStorage ?? null): void {
  if (!storage) return;
  try {
    const key = draftStorageKey(target);
    if (!draft.html.trim() && !draft.quotes.length) {
      storage.removeItem(key);
      if (target.kind === 'task' || target.kind === 'decision') storage.removeItem(`hive:composer:draft:decision:${target.taskId}`);
    } else {
      storage.setItem(key, JSON.stringify(draft));
    }
  } catch {}
}
export function loadDraft(target: ComposerTarget, storage: Storage | null = globalThis.localStorage ?? null): ComposerDraft | null {
  if (!storage) return null;
  const read = (k: string): ComposerDraft | null => {
    try { const p = JSON.parse(storage.getItem(k) ?? 'null') as Partial<ComposerDraft> | null; return p && typeof p.html === 'string' && Array.isArray(p.quotes) ? { html: p.html, quotes: p.quotes } : null; } catch { return null; }
  };
  return read(draftStorageKey(target)) ?? (target.kind === 'task' || target.kind === 'decision' ? read(`hive:composer:draft:decision:${target.taskId}`) : null);
}
