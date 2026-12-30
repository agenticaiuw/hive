import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../types/composer.js';
import { createInlineQuoteChip, createLocalPathRefQuote, deleteSelectedRange, draftStorageKey, findAdjacentQuoteChip, formatLocalPathRef, formatQuotePlainText, HIVE_CLIPBOARD_MIME, insertClipboardSegmentsAtCaret, insertQuoteAtCaret, loadDraft, MAX_UPLOAD_BYTES, parseClipboardHtml, parseClipboardPayload, removeQuoteChip, replaceTargetRangeText, saveDraft, serializeEditor, serializeEditorComposed, serializePromptBubbleSelection, serializeSelectionForClipboard } from './inline-quotes.js';
import BottomDockComposer from '../../components/composer/BottomDockComposer.svelte';
const ALL_SIX: InlineQuotePayload[] = [
  { id: 'q-img', kind: 'image', label: 'Image 1', src: 'blob:img-1' },
  { id: 'q-task', kind: 'task', label: 'Task #42', taskId: 42 },
  { id: 'q-dec', kind: 'decision', label: 'Decision #7', taskId: 7, text: 'Ship v2?' },
  { id: 'q-txt', kind: 'text', label: 'Quoted excerpt', text: 'Full excerpt text' },
  { id: 'q-file', kind: 'file-line', label: 'app.ts:18', path: 'src/app.ts', line: 18 },
  { id: 'q-el', kind: 'element', label: '<button.save>', selector: 'button.save' },
];
const setCaret = (n: Node, off: number): void => { const r = document.createRange(); r.setStart(n, off); r.collapse(true); const s = window.getSelection()!; s.removeAllRanges(); s.addRange(r); };
describe('inline-quotes & BottomDockComposer', () => {
  beforeEach(() => { document.body.innerHTML = ''; localStorage.clear(); });
  it('inserts all 6 quote kinds inline at caret and serializes in exact DOM order', () => {
    const ed = Object.assign(document.createElement('div'), { contentEditable: 'true', textContent: 'Check  now' });
    document.body.appendChild(ed); const map = new Map(ALL_SIX.map(q => [q.id, q]));
    for (const q of ALL_SIX) {
      const c = createInlineQuoteChip(q);
      expect([c.className, c.getAttribute('contenteditable'), c.dataset.quoteId, c.dataset.quoteKind, c.querySelector('[data-quote-remove]')?.textContent]).toEqual(['iq-chip', 'false', q.id, q.kind, '×']);
    }
    setCaret(ed.firstChild!, 10); insertQuoteAtCaret(ed, ALL_SIX[4]!);
    setCaret(ed.firstChild!, 6); insertQuoteAtCaret(ed, ALL_SIX[0]!);
    for (const i of [1, 2, 3, 5]) insertQuoteAtCaret(ed, ALL_SIX[i]!);
    expect(serializeEditor(ed, map)).toEqual({ text: 'Check now', inlineQuotes: [ALL_SIX[0], ALL_SIX[1], ALL_SIX[2], ALL_SIX[3], ALL_SIX[5], ALL_SIX[4]] });
  });
  it('removes chips via Backspace/×/DOM deletion and persists drafts per ComposerTarget', () => {
    const ed = Object.assign(document.createElement('div'), { contentEditable: 'true' }); document.body.appendChild(ed);
    const map = new Map(ALL_SIX.slice(0, 3).map(q => [q.id, q]));
    const c1 = insertQuoteAtCaret(ed, ALL_SIX[0]!), c2 = insertQuoteAtCaret(ed, ALL_SIX[1]!); insertQuoteAtCaret(ed, ALL_SIX[2]!);
    const adj = findAdjacentQuoteChip(ed, -1); expect(adj?.dataset.quoteId).toBe('q-dec');
    removeQuoteChip(adj!, map); c1.remove();
    expect(serializeEditor(ed, map).inlineQuotes.map(q => q.id)).toEqual([c2.dataset.quoteId]);
    const ts: ComposerTarget[] = [{ kind: 'home' }, { kind: 'project', slug: 'demo-app' }, { kind: 'task', taskId: 42 }, { kind: 'decision', taskId: 42, question: 'Proceed?' }, { kind: 'subagent', subagentId: 'worker-1', name: 'Researcher' }];
    // Task and decision for the same taskId share one draft key so mid-typing status flips never wipe user text
    expect(draftStorageKey(ts[2]!)).toBe(draftStorageKey(ts[3]!));
    expect(new Set(ts.map(draftStorageKey)).size).toBe(4);
    saveDraft(ts[2]!, { html: ed.innerHTML, quotes: [ALL_SIX[1]!] });
    expect(loadDraft(ts[2]!)?.quotes).toEqual([ALL_SIX[1]!]);
    expect(loadDraft(ts[3]!)?.quotes).toEqual([ALL_SIX[1]!]);
    expect(loadDraft({ kind: 'task', taskId: 99 })).toBeNull();
    saveDraft(ts[2]!, { html: '', quotes: [] }); expect(loadDraft(ts[2]!)).toBeNull();
  });
  it('renders quotes strictly inline (zero external strip), handles Cmd+E, pasted image, ×/Backspace remove, devMode, and Enter submit', () => {
    const host = document.createElement('div'); document.body.appendChild(host); const sent: ComposerSubmitPayload[] = [];
    const comp = mount(BottomDockComposer, { target: host, props: { target: { kind: 'task', taskId: 42 }, onsubmit: (p: ComposerSubmitPayload) => sent.push(p), onquote: vi.fn(() => ALL_SIX[2]!) } }) as { insertInlineQuote: (q: InlineQuotePayload) => void };
    flushSync(); expect(host.querySelector('select')).toBeNull(); expect(host.querySelectorAll('.dock-tools button').length).toBe(2);
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!; comp.insertInlineQuote(ALL_SIX[1]!);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'e', metaKey: true, bubbles: true }));
    const img = new File(['png'], 'shot.png', { type: 'image/png' });
    ed.dispatchEvent(Object.assign(new Event('paste', { bubbles: true, cancelable: true }), { clipboardData: { items: [], files: [img], getData: () => '' } })); flushSync();
    const chips = [...host.querySelectorAll<HTMLElement>('.iq-chip')];
    expect(chips.map(c => c.dataset.quoteKind)).toEqual(['task', 'decision', 'image']); expect(chips.every(c => ed.contains(c))).toBe(true);
    host.querySelector<HTMLButtonElement>('[data-quote-remove="q-dec"]')!.click(); flushSync();
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true })); expect(sent.length).toBe(0);
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); flushSync();
    expect(sent[0]?.inlineQuotes.map(q => q.kind)).toEqual(['task', 'image']); expect(sent[0]?.attachments).toEqual([img]); unmount(comp);
    const dev = mount(BottomDockComposer, { target: host, props: { target: { kind: 'home' }, devMode: true } }) as { insertInlineQuote: (q: InlineQuotePayload) => void };
    flushSync(); expect(host.querySelector('select')).toBeNull(); expect(host.querySelectorAll('.dock-tools button').length).toBe(4);
    dev.insertInlineQuote(ALL_SIX[0]!); host.querySelector<HTMLDivElement>('.dock-editor')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Backspace', bubbles: true }));
    flushSync(); expect(host.querySelectorAll('.iq-chip').length).toBe(0); unmount(dev);
  });
  it('supports >25 MB local-path-reference file chips inline and in drafts without uploading bytes', () => {
    const q = createLocalPathRefQuote('q-vid', '/Users/you/Desktop/Untitled.mov', MAX_UPLOAD_BYTES + 24 * 1024 * 1024);
    const ed = Object.assign(document.createElement('div'), { contentEditable: 'true', textContent: 'Trim ' }); document.body.appendChild(ed);
    const chip = insertQuoteAtCaret(ed, q);
    expect([chip.dataset.quoteKind, chip.dataset.localPathRef, chip.querySelector('.iq-lbl')?.textContent]).toEqual(['local-file', '1', 'Untitled.mov']);
    expect(chip.title).toContain('/Users/you/Desktop/Untitled.mov');
    expect(formatLocalPathRef(q)).toBe('[File: Untitled.mov (local Mac path: /Users/you/Desktop/Untitled.mov, 49.0 MB)]');
    expect(serializeEditor(ed, new Map([[q.id, q]]))).toEqual({ text: 'Trim', inlineQuotes: [q] });
    saveDraft({ kind: 'home' }, { html: ed.innerHTML, quotes: [q] }); expect(loadDraft({ kind: 'home' })?.quotes).toEqual([q]);
  });
  it('serializes selection across text + quotes + images into text/plain, text/html, and Hive MIME, round-trips safely, and preserves inline order in composedText', () => {
    const ed = Object.assign(document.createElement('div'), { contentEditable: 'true' }); document.body.appendChild(ed);
    const qA: InlineQuotePayload = { id: 'q-a', kind: 'text', label: 'Quote A', text: 'First quoted line' };
    const qB: InlineQuotePayload = { id: 'q-b', kind: 'text', label: 'Quote B', text: 'Second quoted line' };
    const imgFile = new File(['png'], 'shot.png', { type: 'image/png' });
    const qImg: InlineQuotePayload = { id: 'q-img', kind: 'image', label: 'Image 1', src: '/api/files/1-shot.png' };
    const qLocalImg: InlineQuotePayload = { id: 'q-limg', kind: 'image', label: 'Image 2', src: 'blob:local-shot' };
    const map = new Map<string, InlineQuotePayload>([[qA.id, qA], [qB.id, qB], [qImg.id, qImg], [qLocalImg.id, qLocalImg]]);
    const files = new Map<string, File>([[qLocalImg.id, imgFile]]);

    const typeAtEnd = (s: string): void => { const tn = document.createTextNode(s); ed.appendChild(tn); setCaret(tn, s.length); };
    insertQuoteAtCaret(ed, qA); typeAtEnd('reply A ');
    insertQuoteAtCaret(ed, qB); typeAtEnd('reply B ');
    insertQuoteAtCaret(ed, qImg); typeAtEnd('caption ');
    insertQuoteAtCaret(ed, qLocalImg); typeAtEnd('end');

    // Exact inline DOM order in composedText (never hoisting quotes/images before text!)
    const composed = serializeEditorComposed(ed, map, files);
    expect(composed.composedText).toBe('> First quoted line\nreply A\n> Second quoted line\nreply B\nAttachment: /api/files/1-shot.png\ncaption\nAttachment: __hive_att_0__\nend');
    expect(composed.attachments).toEqual([imgFile]);

    // Select starting INSIDE the first chip's label to verify whole-chip expansion
    const r = document.createRange();
    r.setStart(ed.querySelector('.iq-chip .iq-lbl')!.firstChild!, 2);
    r.setEnd(ed.lastChild!, 3);
    const sel = window.getSelection()!; sel.removeAllRanges(); sel.addRange(r);
    const clip = serializeSelectionForClipboard(ed, map, files)!;
    expect(clip.text).toContain('> First quoted line');
    expect(clip.text).toContain('reply A');
    expect(clip.text).toContain('Image 1 (/api/files/1-shot.png)');
    expect(clip.text).not.toContain('×');
    expect(clip.html).toContain('data-hive-quote=');
    expect(clip.html).toContain('<img src="/api/files/1-shot.png"');
    expect(clip.html).not.toContain('iq-x');
    expect(formatQuotePlainText({ id: 'x', kind: 'image', label: 'Shot', src: 'blob:dead' })).toBe('[Shot]');
    expect(HIVE_CLIPBOARD_MIME).toBe('application/x-hive-chips');

    // Paste back via JSON payload AND via HTML fallback (simulating WKWebView stripping custom MIME)
    const dest1 = Object.assign(document.createElement('div'), { contentEditable: 'true' }); document.body.appendChild(dest1);
    const d1Map = new Map<string, InlineQuotePayload>(), d1Files = new Map<string, File>();
    let n = 0;
    insertClipboardSegmentsAtCaret(dest1, parseClipboardPayload(clip.json)!, () => `p-${++n}`, null, d1Map, d1Files);
    expect(serializeEditor(dest1, d1Map).inlineQuotes.map((q) => q.kind)).toEqual(['text', 'text', 'image', 'image']);
    expect([...d1Files.values()]).toEqual([imgFile]);

    const dest2 = Object.assign(document.createElement('div'), { contentEditable: 'true' }); document.body.appendChild(dest2);
    const d2Map = new Map<string, InlineQuotePayload>(), d2Files = new Map<string, File>();
    insertClipboardSegmentsAtCaret(dest2, parseClipboardHtml(clip.html)!, () => `h-${++n}`, null, d2Map, d2Files);
    expect(serializeEditor(dest2, d2Map).inlineQuotes.map((q) => q.kind)).toEqual(['text', 'text', 'image', 'image']);
    expect([...d2Files.values()]).toEqual([imgFile]);

    // Rejects invalid clipboard JSON and javascript: image URLs
    expect(parseClipboardPayload('{"version":1,"segments":[{"type":"chip","quote":{"id":"1"}}]}')).toBeNull();
    expect(parseClipboardHtml('<p>plain html</p>')).toBeNull();
    const xssMap = new Map<string, InlineQuotePayload>([['x', { id: 'x', kind: 'image', label: 'Bad', src: 'javascript:alert(1)' }]]);
    const xssEd = Object.assign(document.createElement('div'), { contentEditable: 'true' }); document.body.appendChild(xssEd);
    insertQuoteAtCaret(xssEd, xssMap.get('x')!);
    const xr = document.createRange(); xr.selectNodeContents(xssEd); sel.removeAllRanges(); sel.addRange(xr);
    expect(serializeSelectionForClipboard(xssEd, xssMap)?.html).not.toContain('javascript:');

    // deleteSelectedRange removes chips cleanly from both DOM and quoteMap
    sel.removeAllRanges(); sel.addRange(r);
    deleteSelectedRange(ed, map);
    expect(ed.querySelectorAll('.iq-chip')).toHaveLength(0);
    expect(map.size).toBe(0);

    // Bubble copy helper round-trips prompt chips
    const bubble = document.createElement('div');
    bubble.innerHTML = '<span class="iq-chip" data-prompt-quote="1">Keep minimal</span> reply <button class="iq-chip" data-prompt-image="/api/files/2.png" title="shot2.png">Image 1</button>';
    document.body.appendChild(bubble);
    const br = document.createRange(); br.selectNodeContents(bubble); sel.removeAllRanges(); sel.addRange(br);
    const bClip = serializePromptBubbleSelection(bubble)!;
    expect(bClip.segments.map((s) => s.type === 'chip' ? s.quote.kind : 'text')).toEqual(['text', 'text', 'image']);

    // replaceTargetRangeText places caret strictly after replacement (youre -> you’re)
    const tEd = Object.assign(document.createElement('div'), { contentEditable: 'true', textContent: 'youre' });
    document.body.appendChild(tEd);
    const tr = document.createRange(); tr.setStart(tEd.firstChild!, 0); tr.setEnd(tEd.firstChild!, 5);
    expect(replaceTargetRangeText(tEd, tr, 'you’re')).toBe(true);
    expect(tEd.textContent).toBe('you’re');
    expect(window.getSelection()?.getRangeAt(0).startOffset).toBe(6);

    // saveDraft returns boolean and fires hive:draft-change
    const onDraftEv = vi.fn();
    window.addEventListener('hive:draft-change', onDraftEv);
    expect(saveDraft({ kind: 'project', slug: 'hive' }, { html: 'hello', quotes: [] })).toBe(true);
    expect(onDraftEv).toHaveBeenCalledTimes(1);
    expect(saveDraft({ kind: 'project', slug: 'hive' }, { html: '', quotes: [] })).toBe(false);
    expect(onDraftEv).toHaveBeenCalledTimes(2);
    const failing = { getItem: () => null, setItem: () => { throw new Error('quota'); }, removeItem: () => {}, clear: () => {}, key: () => null, length: 0 } as Storage;
    expect(saveDraft({ kind: 'home' }, { html: 'x', quotes: [] }, failing)).toBe(false);
    window.removeEventListener('hive:draft-change', onDraftEv);
  });
});
