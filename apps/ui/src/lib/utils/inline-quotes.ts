import type { ComposerDraft, ComposerTarget, InlineQuotePayload } from '../types/composer.js';
import { notifyDraftChange } from './drafts.js';

const BLOCK_TAGS = new Set(['DIV', 'P', 'LI', 'BLOCKQUOTE', 'PRE']);
const QUOTE_KINDS = new Set(['image', 'task', 'decision', 'text', 'file-line', 'element', 'local-file']);
const isChip = (n: Node | null): n is HTMLElement => n?.nodeType === 1 && (n as HTMLElement).classList.contains('iq-chip');
const closestChip = (n: Node | null, root: HTMLElement): HTMLElement | null => {
  const host = (n?.nodeType === 1 ? (n as Element) : n?.parentElement)?.closest<HTMLElement>('.iq-chip') ?? null;
  return host && root.contains(host) ? host : null;
};
const escHtml = (s: string): string => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');
const safeMediaUrl = (u?: string): string => (/^(https?:\/\/|blob:|data:image\/|\/(?!\/))/i.test(u?.trim() ?? '') ? u!.trim() : '');
const isValidQuote = (v: unknown): v is InlineQuotePayload => {
  if (!v || typeof v !== 'object') return false;
  const o = v as Record<string, unknown>;
  if (typeof o.id !== 'string' || typeof o.kind !== 'string' || !QUOTE_KINDS.has(o.kind) || typeof o.label !== 'string') return false;
  return o.src === undefined || (typeof o.src === 'string' && (!o.src.trim() || Boolean(safeMediaUrl(o.src))));
};
const clipboardFiles = new Map<string, File>();
let clipFileSeq = 0;
const stashFile = (f: File, key?: string): string => {
  const k = key || `clip-file-${++clipFileSeq}`;
  clipboardFiles.delete(k); clipboardFiles.set(k, f);
  while (clipboardFiles.size > 50) { const old = clipboardFiles.keys().next().value; if (old) clipboardFiles.delete(old); else break; }
  return k;
};
const expandRangeToChips = (r: Range, root: HTMLElement): Range => {
  const nr = r.cloneRange(), s = closestChip(nr.startContainer, root), e = closestChip(nr.endContainer, root);
  if (s) nr.setStartBefore(s); if (e) nr.setEndAfter(e); return nr;
};

export const HIVE_CLIPBOARD_MIME = 'application/x-hive-chips';
export type HiveClipboardSegment = { type: 'text'; text: string } | { type: 'chip'; quote: InlineQuotePayload; fileKey?: string };
export interface HiveClipboardPayload { version: 1; segments: HiveClipboardSegment[]; }
export interface SerializedClipboard { text: string; html: string; json: string; segments: HiveClipboardSegment[]; }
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
function walkSegments(root: Node, resolveChip: (el: HTMLElement) => HiveClipboardSegment | null): HiveClipboardSegment[] {
  const segs: HiveClipboardSegment[] = [];
  const pushText = (t: string): void => {
    const clean = t.replace(/\u200B/g, '').replace(/\u00A0/g, ' ');
    if (!clean) return;
    const prev = segs[segs.length - 1];
    if (prev?.type === 'text') prev.text += clean; else segs.push({ type: 'text', text: clean });
  };
  const endsNl = () => segs.length > 0 && segs[segs.length - 1]?.type === 'text' && (segs[segs.length - 1] as { text: string }).text.endsWith('\n');
  const walk = (n: Node): void => {
    if (n.nodeType === 3) { pushText(n.nodeValue ?? ''); return; }
    if (n.nodeType !== 1) return;
    const el = n as HTMLElement, hit = resolveChip(el);
    if (hit) { segs.push(hit); return; }
    if (el.tagName === 'BR') { pushText('\n'); return; }
    const blk = BLOCK_TAGS.has(el.tagName);
    if (blk && segs.length && !endsNl()) pushText('\n');
    for (const child of el.childNodes) walk(child);
    if (blk && segs.length && !endsNl()) pushText('\n');
  };
  for (const child of root.childNodes) walk(child);
  return segs;
}
const collectEditorSegs = (root: Node, qm: ReadonlyMap<string, InlineQuotePayload>, fbq?: ReadonlyMap<string, File>): HiveClipboardSegment[] =>
  walkSegments(root, (el) => {
    if (!el.classList.contains('iq-chip')) return null;
    const q = qm.get(el.dataset.quoteId ?? ''); if (!q) return null;
    const f = fbq?.get(q.id), fileKey = f ? stashFile(f, q.src?.startsWith('blob:') ? q.src : undefined) : undefined;
    return { type: 'chip', quote: { ...q }, ...(fileKey ? { fileKey } : {}) };
  });
export function formatQuotePlainText(q: InlineQuotePayload): string {
  if (q.localPathRef || q.kind === 'local-file') return formatLocalPathRef(q);
  if (q.kind === 'text') return (q.text ?? q.label).split(/\r?\n/).map((l) => `> ${l}`).join('\n');
  if (q.kind === 'decision') return q.text ? `> ${q.label}: ${q.text}` : `[${q.label}]`;
  if (q.kind === 'task') return q.taskId && !q.label.includes(`#${q.taskId}`) ? `${q.label} (#${q.taskId})` : `[${q.label}]`;
  if (q.kind === 'file-line') return !q.path ? q.label : q.path.startsWith('/api/files/') ? `[${q.label}: ${q.path}]` : `${q.path}${q.line ? `:${q.line}` : ''}${q.text ? ` — ${q.text}` : ''}`;
  if (q.kind === 'element') return q.selector ? `\`${q.selector}\`` : q.label;
  const pub = q.src && !/^(?:blob:|data:)/i.test(q.src) && safeMediaUrl(q.src) ? q.src : '';
  const safePath = q.path && !/^(?:javascript:|vbscript:)/i.test(q.path.trim()) ? q.path : '';
  return pub ? `${q.label} (${pub})` : safePath ? `${q.label} (${safePath})` : `[${q.label}]`;
}
function formatStream(segs: HiveClipboardSegment[], fmtChip: (q: InlineQuotePayload, i: number) => string, forceBlock: boolean): string {
  let out = '', afterBlk = false;
  for (let i = 0; i < segs.length; i++) {
    const seg = segs[i]!;
    if (seg.type === 'text') {
      let s = seg.text;
      if (afterBlk && s) { s = s.replace(/^[ \t]+/, ''); if (s && !s.startsWith('\n')) out += '\n'; if (s) afterBlk = false; }
      else if (out.endsWith(' ') && s.startsWith(' ')) s = s.slice(1);
      out += s; continue;
    }
    const piece = fmtChip(seg.quote, i); if (!piece) continue;
    const blk = forceBlock || piece.startsWith('>') || piece.includes('\n');
    if (blk) { if (out && !out.endsWith('\n')) out = `${out.replace(/[ \t]+$/, '')}\n`; out += piece; afterBlk = true; }
    else { if (afterBlk) { out += '\n'; afterBlk = false; } else if (out && !/\s$/.test(out)) out += ' '; out += piece; }
  }
  return out;
}
function serializeSegs(segs: HiveClipboardSegment[]): SerializedClipboard {
  const html = segs.map((seg) => {
    if (seg.type === 'text') return escHtml(seg.text).replace(/\r?\n/g, '<br>');
    const q = seg.quote.src && !safeMediaUrl(seg.quote.src) ? { ...seg.quote, src: undefined } : seg.quote;
    const attr = `data-hive-quote="${escHtml(JSON.stringify(q))}" data-quote-kind="${escHtml(q.kind)}"${seg.fileKey ? ` data-hive-file-key="${escHtml(seg.fileKey)}"` : ''}`;
    if (q.kind === 'image') { const u = safeMediaUrl(q.src || q.path); return u ? `<span ${attr}><img src="${escHtml(u)}" alt="${escHtml(q.label)}" style="max-width:240px;height:auto;vertical-align:middle;" /></span>` : `<span ${attr}>${escHtml(formatQuotePlainText(q))}</span>`; }
    if (q.kind === 'text' || q.kind === 'decision') return `<blockquote ${attr} style="margin:4px 0;padding-left:10px;border-left:2px solid #888;">${escHtml(q.kind === 'decision' && q.text ? `${q.label}: ${q.text}` : (q.text ?? q.label)).replace(/\r?\n/g, '<br>')}</blockquote>`;
    return `<span ${attr}>${escHtml(formatQuotePlainText(q))}</span>`;
  }).join('');
  return { text: formatStream(segs, formatQuotePlainText, false), html, json: JSON.stringify({ version: 1, segments: segs } satisfies HiveClipboardPayload), segments: segs };
}
export function insertQuoteAtCaret(editorEl: HTMLElement, q: InlineQuotePayload, savedRange?: Range | null, atEnd = false): HTMLSpanElement {
  const doc = editorEl.ownerDocument, sel = doc.defaultView?.getSelection?.() ?? null, chip = createInlineQuoteChip(q, doc);
  let r = atEnd ? null : (savedRange && editorEl.contains(savedRange.startContainer) ? savedRange : sel?.rangeCount ? sel.getRangeAt(0) : null);
  if (r && !editorEl.contains(r.startContainer)) r = null;
  let after: ChildNode | null;
  if (r) {
    const host = closestChip(r.startContainer, editorEl); if (host) { r.setStartAfter(host); r.collapse(true); }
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
    const host = closestChip(r.startContainer, editorEl); if (host) { r.setStartAfter(host); r.collapse(true); }
    r.deleteContents(); node = doc.createTextNode(text); r.insertNode(node);
  } else {
    const prev = editorEl.lastChild?.nodeType === 3 ? (editorEl.lastChild.nodeValue ?? '') : '';
    node = doc.createTextNode(`${prev && /\S$/.test(prev) && !/^\s/.test(text) ? ' ' : ''}${text}`); editorEl.appendChild(node);
  }
  if (sel) { const nr = doc.createRange(); nr.setStart(node, node.nodeValue?.length ?? 0); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr); }
}
export function replaceTargetRangeText(editorEl: HTMLElement, target: StaticRange | Range, replacement: string): boolean {
  if (!editorEl.contains(target.startContainer) || !editorEl.contains(target.endContainer)) return false;
  if (closestChip(target.startContainer, editorEl) || closestChip(target.endContainer, editorEl)) return false;
  const doc = editorEl.ownerDocument, sel = doc.defaultView?.getSelection?.() ?? null, nr = doc.createRange();
  if (target.startContainer === target.endContainer && target.startContainer.nodeType === 3) {
    const tn = target.startContainer as Text, cur = tn.nodeValue ?? '';
    tn.nodeValue = `${cur.slice(0, target.startOffset)}${replacement}${cur.slice(target.endOffset)}`;
    nr.setStart(tn, Math.min(target.startOffset + replacement.length, tn.nodeValue.length));
  } else {
    const r = doc.createRange(); r.setStart(target.startContainer, target.startOffset); r.setEnd(target.endContainer, target.endOffset); r.deleteContents();
    const tn = doc.createTextNode(replacement); r.insertNode(tn); nr.setStart(tn, replacement.length);
  }
  nr.collapse(true); if (sel) { sel.removeAllRanges(); sel.addRange(nr); }
  return true;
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
  for (const seg of collectEditorSegs(editorEl, quoteMap)) {
    if (seg.type === 'chip') { inlineQuotes.push(seg.quote); afterChip = true; }
    else { let s = seg.text; if (afterChip && text.endsWith(' ') && s.startsWith(' ')) s = s.slice(1); text += s; if (s) afterChip = false; }
  }
  return { text: text.replace(/\n$/, '').trim(), inlineQuotes };
}
export function serializeEditorComposed(editorEl: HTMLElement, quoteMap: ReadonlyMap<string, InlineQuotePayload>, filesByQuote?: ReadonlyMap<string, File>): { text: string; inlineQuotes: InlineQuotePayload[]; attachments: File[]; composedText: string } {
  const segs = collectEditorSegs(editorEl, quoteMap, filesByQuote), attachments: File[] = [], attIdx = new Map<number, number>();
  segs.forEach((s, i) => { if (s.type === 'chip') { const f = filesByQuote?.get(s.quote.id); if (f) { attIdx.set(i, attachments.length); attachments.push(f); } } });
  const { text, inlineQuotes } = serializeEditor(editorEl, quoteMap);
  const composedText = formatStream(segs, (q, i) => {
    if (attIdx.has(i)) return `Attachment: __hive_att_${attIdx.get(i)}__`;
    if (q.kind === 'local-file' || q.localPathRef) return formatLocalPathRef(q);
    if (q.kind === 'image') { const u = q.src && !q.src.startsWith('blob:') ? q.src : (q.path && /^(?:\/api\/files\/|https?:\/\/)/i.test(q.path) ? q.path : ''); return u ? `Attachment: ${u}` : ''; }
    if (q.kind === 'file-line' && q.path) return q.path.startsWith('/api/files/') ? `Attachment: ${q.path}` : `> ${q.path}${q.line ? `:${q.line}` : ''}${q.text ? ` — ${q.text}` : ''}`;
    if (q.kind === 'text' && (q.text || q.label)) return (q.text ?? q.label).split(/\r?\n/).map((l) => `> ${l}`).join('\n');
    if (q.kind === 'element' && q.selector) return `> Element: \`${q.selector}\``;
    return '';
  }, true).replace(/\n{3,}/g, '\n\n').trim();
  return { text, inlineQuotes, attachments, composedText };
}
export function serializeSelectionForClipboard(editorEl: HTMLElement, quoteMap: ReadonlyMap<string, InlineQuotePayload>, filesByQuote?: ReadonlyMap<string, File>): SerializedClipboard | null {
  const sel = editorEl.ownerDocument.defaultView?.getSelection?.(), raw = sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (!raw || raw.collapsed || !editorEl.contains(raw.startContainer) || !editorEl.contains(raw.endContainer)) return null;
  const segs = collectEditorSegs(expandRangeToChips(raw, editorEl).cloneContents(), quoteMap, filesByQuote);
  return segs.some((s) => s.type === 'chip') ? serializeSegs(segs) : null;
}
export function serializePromptBubbleSelection(bubbleEl: HTMLElement): SerializedClipboard | null {
  const sel = bubbleEl.ownerDocument.defaultView?.getSelection?.(), raw = sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (!raw || raw.collapsed || !bubbleEl.contains(raw.startContainer) || !bubbleEl.contains(raw.endContainer)) return null;
  let seq = 0;
  const segs = walkSegments(expandRangeToChips(raw, bubbleEl).cloneContents(), (el) => {
    if (!el.classList.contains('iq-chip')) return null;
    const id = `pq-${++seq}`, label = (el.textContent ?? '').trim(), img = el.getAttribute('data-prompt-image'), file = el.getAttribute('data-prompt-file'), fu = el.getAttribute('data-followup-chip');
    if (img) return { type: 'chip', quote: { id, kind: 'image', label: label || 'Image', src: img, path: el.getAttribute('title') || img } };
    if (file) return { type: 'chip', quote: { id, kind: 'file-line', label: label || file.split('/').pop() || 'file', path: file } };
    if (fu !== null) { const tid = Number(fu); return { type: 'chip', quote: { id, kind: 'task', label: label || `Task #${tid}`, ...(tid > 0 ? { taskId: tid } : {}) } }; }
    return { type: 'chip', quote: { id, kind: 'text', label: label.length > 36 ? `${label.slice(0, 35)}…` : label, text: label } };
  });
  return segs.some((s) => s.type === 'chip') ? serializeSegs(segs) : null;
}
export function parseClipboardPayload(raw: string): HiveClipboardSegment[] | null {
  if (!raw.trim()) return null;
  try {
    const p = JSON.parse(raw) as Partial<HiveClipboardPayload> | null;
    if (!p || p.version !== 1 || !Array.isArray(p.segments)) return null;
    const out: HiveClipboardSegment[] = [];
    for (const s of p.segments) {
      if (s?.type === 'text' && typeof s.text === 'string') out.push({ type: 'text', text: s.text });
      else if (s?.type === 'chip' && isValidQuote(s.quote)) out.push({ type: 'chip', quote: { ...s.quote }, ...(typeof s.fileKey === 'string' ? { fileKey: s.fileKey } : {}) });
      else return null;
    }
    return out.length ? out : null;
  } catch { return null; }
}
export function parseClipboardHtml(html: string): HiveClipboardSegment[] | null {
  if (!html.includes('data-hive-quote') || typeof DOMParser === 'undefined') return null;
  const doc = new DOMParser().parseFromString(html, 'text/html');
  if (!doc.body.querySelector('[data-hive-quote]')) return null;
  const segs = walkSegments(doc.body, (el) => {
    const raw = el.getAttribute('data-hive-quote'); if (!raw) return null;
    try { const parsed: unknown = JSON.parse(raw); if (!isValidQuote(parsed)) return null; const fk = el.getAttribute('data-hive-file-key') || undefined; return { type: 'chip', quote: { ...parsed }, ...(fk ? { fileKey: fk } : {}) }; } catch { return null; }
  });
  return segs.some((s) => s.type === 'chip') ? segs : null;
}
export function insertClipboardSegmentsAtCaret(editorEl: HTMLElement, segments: HiveClipboardSegment[], nextId: () => string, savedRange?: Range | null, quoteMap?: Map<string, InlineQuotePayload>, filesByQuote?: Map<string, File>): void {
  if (!segments.length) return;
  const doc = editorEl.ownerDocument, sel = doc.defaultView?.getSelection?.() ?? null;
  let r = savedRange && editorEl.contains(savedRange.startContainer) ? savedRange.cloneRange() : sel?.rangeCount ? sel.getRangeAt(0).cloneRange() : null;
  if (r && !editorEl.contains(r.startContainer)) r = null;
  if (r) {
    const s = closestChip(r.startContainer, editorEl), e = closestChip(r.endContainer, editorEl);
    if (r.collapsed && s) { r.setStartAfter(s); r.collapse(true); } else { if (s) r.setStartBefore(s); if (e) r.setEndAfter(e); }
    r.deleteContents();
  }
  const frag = doc.createDocumentFragment(); let last: Node | null = null, lastChip = false;
  for (const seg of segments) {
    if (seg.type === 'text') { if (!seg.text) continue; last = frag.appendChild(doc.createTextNode(seg.text)); lastChip = false; continue; }
    const q: InlineQuotePayload = { ...seg.quote, id: nextId() }; quoteMap?.set(q.id, q);
    const cached = (seg.fileKey && clipboardFiles.get(seg.fileKey)) || (q.src?.startsWith('blob:') ? clipboardFiles.get(q.src) : undefined);
    if (cached && filesByQuote) filesByQuote.set(q.id, cached);
    last = frag.appendChild(createInlineQuoteChip(q, doc)); lastChip = true;
  }
  if (!last) return;
  const nextTxt = r && r.endContainer.nodeType === 3 ? (r.endContainer.nodeValue ?? '').slice(r.endOffset) : '';
  if (lastChip && !nextTxt.startsWith(' ')) last = frag.appendChild(doc.createTextNode(' '));
  if (r) r.insertNode(frag); else editorEl.appendChild(frag);
  if (sel) { const nr = doc.createRange(); if (last.nodeType === 3) nr.setStart(last, last.nodeValue?.length ?? 0); else nr.setStartAfter(last); nr.collapse(true); sel.removeAllRanges(); sel.addRange(nr); }
}
export function deleteSelectedRange(editorEl: HTMLElement, quoteMap?: Map<string, InlineQuotePayload>): void {
  const sel = editorEl.ownerDocument.defaultView?.getSelection?.(), raw = sel?.rangeCount ? sel.getRangeAt(0) : null;
  if (!raw || raw.collapsed || !editorEl.contains(raw.startContainer) || !editorEl.contains(raw.endContainer)) return;
  const r = expandRangeToChips(raw, editorEl);
  if (quoteMap) for (const el of r.cloneContents().querySelectorAll<HTMLElement>('.iq-chip')) if (el.dataset.quoteId) quoteMap.delete(el.dataset.quoteId);
  r.deleteContents(); r.collapse(true); sel!.removeAllRanges(); sel!.addRange(r);
}
export const draftStorageKey = (t: ComposerTarget): string =>
  t.kind === 'home' ? 'hive:composer:draft:home' : t.kind === 'project' ? `hive:composer:draft:project:${t.slug}`
  : t.kind === 'subagent' ? `hive:composer:draft:subagent:${t.subagentId}` : `hive:composer:draft:task:${t.taskId}`;
export function saveDraft(target: ComposerTarget, draft: ComposerDraft, storage: Storage | null = globalThis.localStorage ?? null): boolean {
  if (!storage) return false;
  try {
    const key = draftStorageKey(target);
    if (!draft.html.trim() && !draft.quotes.length) {
      const had = storage.getItem(key) !== null || ((target.kind === 'task' || target.kind === 'decision') && storage.getItem(`hive:composer:draft:decision:${target.taskId}`) !== null);
      storage.removeItem(key);
      if (target.kind === 'task' || target.kind === 'decision') storage.removeItem(`hive:composer:draft:decision:${target.taskId}`);
      if (had) notifyDraftChange();
      return false;
    }
    storage.setItem(key, JSON.stringify(draft)); notifyDraftChange(); return true;
  } catch { return false; }
}
export function loadDraft(target: ComposerTarget, storage: Storage | null = globalThis.localStorage ?? null): ComposerDraft | null {
  if (!storage) return null;
  const read = (k: string): ComposerDraft | null => {
    try { const p = JSON.parse(storage.getItem(k) ?? 'null') as Partial<ComposerDraft> | null; return p && typeof p.html === 'string' && Array.isArray(p.quotes) ? { html: p.html, quotes: p.quotes } : null; } catch { return null; }
  };
  return read(draftStorageKey(target)) ?? (target.kind === 'task' || target.kind === 'decision' ? read(`hive:composer:draft:decision:${target.taskId}`) : null);
}
