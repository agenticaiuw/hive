import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import App from '../../App.svelte';
import { resetStateEtag } from '../../lib/api/client.js';
import { createHiveNativeBridge, type BridgeHostWindow } from '../../lib/bridge.js';
import { createHiveStore } from '../../lib/stores/hive.svelte.js';
import { createRightPanelStore } from '../../lib/stores/rightPanel.svelte.js';
import type { ComposerSubmitPayload } from '../../lib/types/composer.js';
import BottomDockComposer from './BottomDockComposer.svelte';

describe('BottomDockComposer Antigravity hover Send/Queue selector', () => {
  let origPlatform: PropertyDescriptor | undefined;

  beforeEach(() => {
    document.body.innerHTML = '';
    localStorage.clear();
    origPlatform = Object.getOwnPropertyDescriptor(window.navigator, 'platform');
  });

  afterEach(() => {
    if (origPlatform) Object.defineProperty(window.navigator, 'platform', origPlatform);
    vi.restoreAllMocks();
    resetStateEtag();
  });

  it('omits hover selector and ignores Alt+Enter when canQueue is false', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const sent: ComposerSubmitPayload[] = [];
    const queued: ComposerSubmitPayload[] = [];
    const comp = mount(BottomDockComposer, {
      target: host,
      props: {
        target: { kind: 'task', taskId: 12 },
        canQueue: false,
        onsubmit: (p: ComposerSubmitPayload) => sent.push(p),
        onqueue: (p: ComposerSubmitPayload) => queued.push(p),
      },
    });
    flushSync();

    expect(host.querySelector('.dock-send-menu')).toBeNull();
    expect(host.querySelector('.dock-send-wrap')?.getAttribute('data-can-queue')).toBe('0');

    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.textContent = 'Check build';
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', altKey: true, bubbles: true }));
    flushSync();
    expect(sent.length).toBe(0);
    expect(queued.length).toBe(0);

    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    flushSync();
    expect(sent.map((p) => p.text)).toEqual(['Check build']);
    expect(queued.length).toBe(0);
    unmount(comp);
  });

  it('shows Send now (↵) and Queue (⌥↵ / Alt+↵) hover menu when canQueue is true and routes clicks & Alt+Enter', () => {
    Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true });
    const host = document.createElement('div');
    document.body.appendChild(host);
    const sent: ComposerSubmitPayload[] = [];
    const queued: ComposerSubmitPayload[] = [];
    const comp = mount(BottomDockComposer, {
      target: host,
      props: {
        target: { kind: 'task', taskId: 42 },
        canQueue: true,
        onsubmit: (p: ComposerSubmitPayload) => sent.push(p),
        onqueue: (p: ComposerSubmitPayload) => queued.push(p),
      },
    });
    flushSync();

    const menu = host.querySelector('.dock-send-menu')!;
    expect(menu).not.toBeNull();
    expect(host.querySelector('.dock-send-wrap')?.getAttribute('data-can-queue')).toBe('1');
    const nowBtn = host.querySelector<HTMLButtonElement>('[data-send-mode="now"]')!;
    const queueBtn = host.querySelector<HTMLButtonElement>('[data-send-mode="queue"]')!;
    expect(nowBtn.textContent).toContain('Send now');
    expect(nowBtn.querySelector('.dock-send-kbd')?.textContent).toBe('↵');
    expect(queueBtn.textContent).toContain('Queue');
    expect(queueBtn.querySelector('.dock-send-kbd')?.textContent).toBe('⌥↵');
    // Hovering while empty still exposes shortcut hints, with buttons safely disabled
    expect(nowBtn.disabled).toBe(true);
    expect(queueBtn.disabled).toBe(true);

    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    const typeText = (value: string): void => {
      ed.textContent = value;
      ed.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
    };

    // Click Queue row
    typeText('Run after turn');
    expect(queueBtn.disabled).toBe(false);
    queueBtn.click();
    flushSync();
    expect(queued.map((p) => p.text)).toEqual(['Run after turn']);
    expect(sent.length).toBe(0);
    expect(ed.innerHTML).toBe('');

    // Click Send now row
    typeText('Steer immediately');
    nowBtn.click();
    flushSync();
    expect(sent.map((p) => p.text)).toEqual(['Steer immediately']);
    expect(queued.length).toBe(1);

    // Alt+Enter queues when canQueue is true; Shift+Enter does not submit
    typeText('Via keyboard queue');
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true }));
    expect(queued.length).toBe(1);
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', altKey: true, bubbles: true }));
    flushSync();
    expect(queued.map((p) => p.text)).toEqual(['Run after turn', 'Via keyboard queue']);
    expect(sent.length).toBe(1);
    unmount(comp);
  });

  it('displays Alt+↵ shortcut hint on non-macOS platforms and falls back to onsubmit if onqueue is omitted', () => {
    Object.defineProperty(window.navigator, 'platform', { value: 'Linux x86_64', configurable: true });
    const host = document.createElement('div');
    document.body.appendChild(host);
    const onSubmit = vi.fn();
    const comp = mount(BottomDockComposer, {
      target: host,
      props: { target: { kind: 'project', slug: 'hive' }, canQueue: true, onsubmit: onSubmit },
    });
    flushSync();

    expect(host.querySelector('[data-send-mode="queue"] .dock-send-kbd')?.textContent).toBe('Alt+↵');
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.textContent = 'Fallback queue';
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', altKey: true, bubbles: true }));
    flushSync();
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0]?.[0]?.text).toBe('Fallback queue');
    unmount(comp);
  });

  it('hides raw #taskId in placeholder when devMode is off and provides real Provider + Model + Effort popovers in devMode without hardcoded Opus', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const cTask = mount(BottomDockComposer, { target: host, props: { target: { kind: 'task', taskId: 42 }, devMode: false } });
    flushSync();
    expect(host.querySelector('.dock-editor')?.getAttribute('data-placeholder')).toBe('Follow up on this task...');
    expect(host.querySelector('[data-composer-model="1"]')).toBeNull();
    expect(host.querySelector('.dock-meta-row')).toBeNull();
    expect(host.querySelector('[data-composer-target-chip]')).toBeNull();
    unmount(cTask);

    const cDec = mount(BottomDockComposer, { target: host, props: { target: { kind: 'decision', taskId: 42, question: 'Ship?' }, devMode: false } });
    flushSync();
    expect(host.querySelector('.dock-editor')?.getAttribute('data-placeholder')).toBe('Reply to this decision...');
    expect(host.querySelector('[data-composer-target-chip]')).toBeNull();
    unmount(cDec);

    const sent: ComposerSubmitPayload[] = [];
    const runtimeCatalog = {
      accounts: [
        { id: 'antigravity', label: 'Antigravity', signed_in: true, default: true, default_model: 'gemini-4-neon', default_effort: 'xhigh' },
        { id: 'codex', label: 'Codex', signed_in: true, default: false, default_model: 'gpt-5.4', default_effort: 'high' },
      ],
      models: { antigravity: ['gemini-4-neon', 'gemini-4-helium'], codex: ['gpt-5.4', 'gpt-5.4-mini'] },
      efforts: { antigravity: { 'gemini-4-neon': ['low', 'medium', 'high', 'xhigh'], '*': ['low', 'medium', 'high'] }, codex: { '*': ['low', 'medium', 'high', 'xhigh'] } },
    };
    const cDev = mount(BottomDockComposer, { target: host, props: { target: { kind: 'home' }, devMode: true, runtimeCatalog, onsubmit: (p: ComposerSubmitPayload) => sent.push(p) } });
    flushSync();
    expect(host.querySelector('select')).toBeNull();
    expect(host.textContent).not.toContain('Opus');
    expect(host.querySelector('[data-composer-model="1"]')?.textContent?.trim()).toBe('Antigravity gemini-4-neon');
    expect(host.querySelector('[data-composer-effort="1"]')?.textContent?.trim()).toBe('Extra high');

    // Open Provider + Model popover, switch provider to Codex, then pick gpt-5.4-mini, then pick Medium effort
    host.querySelector<HTMLButtonElement>('[data-composer-model="1"]')!.click(); flushSync();
    expect(host.querySelector('[data-composer-model-popover="1"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-composer-provider-opt="codex"]')!.click(); flushSync();
    expect(host.querySelector('[data-composer-model="1"]')?.textContent?.trim()).toBe('Codex gpt-5.4');
    host.querySelector<HTMLButtonElement>('[data-composer-model="1"]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-composer-model-opt="gpt-5.4-mini"]')!.click(); flushSync();
    expect(host.querySelector('[data-composer-model="1"]')?.textContent?.trim()).toBe('Codex gpt-5.4-mini');

    host.querySelector<HTMLButtonElement>('[data-composer-effort="1"]')!.click(); flushSync();
    expect(host.querySelector('[data-composer-effort-popover="1"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-composer-effort-opt="medium"]')!.click(); flushSync();
    expect(host.querySelector('[data-composer-effort="1"]')?.textContent?.trim()).toBe('Medium');

    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.textContent = 'Run check'; ed.dispatchEvent(new Event('input', { bubbles: true })); flushSync();
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); flushSync();
    expect(sent[0]).toMatchObject({ text: 'Run check', provider: 'codex', model: 'gpt-5.4-mini', effort: 'medium' });
    unmount(cDev);
  });

  it('opens ImageLightbox when clicking an attached image chip and preserves draft across task/decision transitions', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const previews: Array<{ src: string; alt: string }> = [];
    const comp = mount(BottomDockComposer, {
      target: host,
      props: {
        target: { kind: 'task', taskId: 42 },
        onpreviewimage: (img: { src: string; alt: string }) => previews.push(img),
      },
    }) as { insertInlineQuote: (q: { id: string; kind: 'image'; label: string; src: string }) => void };
    flushSync();

    comp.insertInlineQuote({ id: 'img-1', kind: 'image', label: 'Image 1', src: 'blob:preview-1' });
    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    ed.appendChild(document.createTextNode('check this shot'));
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    const chip = host.querySelector<HTMLElement>('.iq-chip[data-quote-kind="image"]')!;
    chip.querySelector<HTMLElement>('.iq-lbl')!.click();
    expect(previews).toEqual([{ src: 'blob:preview-1', alt: 'Image 1' }]);
    unmount(comp);

    // Remounting as decision for the same taskId recovers the exact unsent text & image chip
    const dec = mount(BottomDockComposer, {
      target: host,
      props: { target: { kind: 'decision', taskId: 42, question: 'Approve?' } },
    });
    flushSync();
    expect(host.querySelector('.dock-editor')?.textContent).toContain('check this shot');
    expect(host.querySelector('.iq-chip[data-quote-kind="image"]')).not.toBeNull();
    expect(host.querySelector('[data-draft-saved="1"]')?.textContent).toContain('Draft saved');
    unmount(dec);
  });

  it('shows Draft saved whisper when persisted, hides when empty/cleared/error, selects+copies+cuts+pastes chips across composers, keeps exact inline composedText order, and preserves caret on replacement', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const sent: ComposerSubmitPayload[] = [];
    const previews: Array<{ src: string; alt: string }> = [];
    const compA = mount(BottomDockComposer, {
      target: host,
      props: {
        target: { kind: 'project', slug: 'alpha' },
        onsubmit: (p: ComposerSubmitPayload) => sent.push(p),
        onpreviewimage: (img: { src: string; alt: string }) => previews.push(img),
      },
    }) as { insertInlineQuote: (q: { id: string; kind: 'text' | 'image'; label: string; text?: string; src?: string }) => void };
    flushSync();

    const hint = host.querySelector<HTMLElement>('.dock-draft-hint')!;
    expect(hint.getAttribute('data-draft-saved')).toBe('0');
    expect(hint.classList.contains('is-visible')).toBe(false);

    const edA = host.querySelector<HTMLDivElement>('.dock-editor')!;
    expect(edA.getAttribute('autocorrect')).toBe('off');

    // Type [Quote A] reply A [Quote B] reply B [Image 1] caption
    const typeAtEnd = (s: string): void => {
      const tn = document.createTextNode(s); edA.appendChild(tn);
      const cr = document.createRange(); cr.setStart(tn, s.length); cr.collapse(true);
      const cs = window.getSelection()!; cs.removeAllRanges(); cs.addRange(cr);
      edA.dispatchEvent(new Event('keyup', { bubbles: true }));
    };
    compA.insertInlineQuote({ id: 'qa', kind: 'text', label: 'Quote A', text: 'First quoted' });
    typeAtEnd('reply A ');
    compA.insertInlineQuote({ id: 'qb', kind: 'text', label: 'Quote B', text: 'Second quoted' });
    typeAtEnd('reply B ');
    const img = new File(['png-bytes'], 'shot.png', { type: 'image/png' });
    edA.dispatchEvent(Object.assign(new Event('paste', { bubbles: true, cancelable: true }), { clipboardData: { items: [], files: [img], getData: () => '' } }));
    typeAtEnd('caption');
    edA.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    expect(hint.getAttribute('data-draft-saved')).toBe('1');
    expect(hint.classList.contains('is-visible')).toBe(true);

    // Cmd+A selects all text + quotes + image chips
    Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true });
    edA.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', metaKey: true, bubbles: true, cancelable: true }));
    const sel = window.getSelection()!;
    expect(sel.isCollapsed).toBe(false);

    // Drag-selecting over an image chip must NOT trigger lightbox preview
    const imgLbl = edA.querySelector<HTMLElement>('.iq-chip[data-quote-kind="image"] .iq-lbl')!;
    imgLbl.click();
    expect(previews).toHaveLength(0);

    // Copy serializes text/plain, text/html, and application/x-hive-chips
    const store = new Map<string, string>();
    const makeClip = () => ({
      setData: (t: string, v: string) => { store.set(t, v); },
      getData: (t: string) => store.get(t) ?? '',
      items: [],
      files: [],
    });
    const copyEv = Object.assign(new Event('copy', { bubbles: true, cancelable: true }), { clipboardData: makeClip() });
    edA.dispatchEvent(copyEv);
    expect(copyEv.defaultPrevented).toBe(true);
    expect(store.get('text/plain')).toContain('> First quoted');
    expect(store.get('text/plain')).toContain('reply A');
    expect(store.get('text/html')).toContain('data-hive-quote=');
    expect(store.get('application/x-hive-chips')).toContain('Second quoted');

    // Cut removes content and hides Draft saved hint
    const cutEv = Object.assign(new Event('cut', { bubbles: true, cancelable: true }), { clipboardData: makeClip() });
    edA.dispatchEvent(cutEv);
    flushSync();
    expect(edA.querySelectorAll('.iq-chip')).toHaveLength(0);
    expect(hint.getAttribute('data-draft-saved')).toBe('0');
    unmount(compA);

    // Paste into a completely different composer (even when custom MIME is stripped, HTML fallback works!)
    store.delete('application/x-hive-chips');
    const compB = mount(BottomDockComposer, {
      target: host,
      props: { target: { kind: 'project', slug: 'beta' }, onsubmit: (p: ComposerSubmitPayload) => sent.push(p) },
    });
    flushSync();
    const edB = host.querySelector<HTMLDivElement>('.dock-editor')!;
    edB.dispatchEvent(Object.assign(new Event('paste', { bubbles: true, cancelable: true }), { clipboardData: makeClip() }));
    flushSync();
    expect([...edB.querySelectorAll<HTMLElement>('.iq-chip')].map((c) => c.dataset.quoteKind)).toEqual(['text', 'text', 'image']);
    expect(host.querySelector('[data-draft-saved="1"]')).not.toBeNull();

    // Submitting emits exact inline composedText order AND preserves attached File!
    edB.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    flushSync();
    expect(sent[0]?.composedText).toBe('> First quoted\nreply A\n> Second quoted\nreply B\nAttachment: __hive_att_0__\ncaption');
    expect(sent[0]?.attachments).toEqual([img]);
    expect(host.querySelector('[data-draft-saved="0"]')).not.toBeNull();

    // beforeinput insertReplacementText (youre -> you’re) keeps caret after 'e' (offset 6, never 5)
    edB.textContent = 'youre';
    const tr = document.createRange(); tr.setStart(edB.firstChild!, 0); tr.setEnd(edB.firstChild!, 5);
    const bi = new Event('beforeinput', { bubbles: true, cancelable: true }) as Event & { inputType: string; data: string; isComposing: boolean; getTargetRanges: () => Range[] };
    Object.assign(bi, { inputType: 'insertReplacementText', data: 'you’re', isComposing: false, getTargetRanges: () => [tr] });
    edB.dispatchEvent(bi);
    flushSync();
    expect(edB.textContent).toBe('you’re');
    expect(window.getSelection()?.getRangeAt(0).startOffset).toBe(6);

    // Draft saved stays 0 when localStorage.setItem throws (quota / blocked storage)
    const errSpy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('quota'); });
    edB.textContent = 'unsavable';
    edB.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(host.querySelector('[data-draft-saved="0"]')).not.toBeNull();
    errSpy.mockRestore();
    unmount(compB);
  });

  it('appends dragged/dropped and file-picker images at the end of typed text even when caret or selection is earlier', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      if (String(input).includes('/api/attachments') || String(input).includes('/api/files')) {
        return new Response(JSON.stringify({ id: 'att-1', path: '/api/files/drop-shot.png', url: '/api/files/drop-shot.png' }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const host = document.createElement('div');
    document.body.appendChild(host);
    const sent: ComposerSubmitPayload[] = [];
    const comp = mount(BottomDockComposer, {
      target: host,
      props: {
        target: { kind: 'project', slug: 'hive' },
        onsubmit: (p: ComposerSubmitPayload) => sent.push(p),
      },
    }) as { insertInlineQuote: (q: { id: string; kind: 'text'; label: string; text: string }) => void };
    flushSync();

    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    const form = host.querySelector<HTMLFormElement>('form.dock-box')!;
    const fileInput = host.querySelector<HTMLInputElement>('input[type="file"]')!;
    const textNode = document.createTextNode('Please fix the lightbox spacing');
    ed.appendChild(textNode);
    // Place caret at offset 0 (and capture via blur) to simulate dragging in while caret is at start
    const r0 = document.createRange();
    r0.setStart(textNode, 0);
    r0.collapse(true);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(r0);
    ed.dispatchEvent(new FocusEvent('blur', { bubbles: true }));
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    // Drag-and-drop two images while caret/savedRange is still at offset 0
    const dropped1 = new File(['png-1'], 'drop1.png', { type: 'image/png' });
    const dropped2 = new File(['png-2'], 'drop2.png', { type: 'image/png' });
    const dropEv = Object.assign(new Event('drop', { bubbles: true, cancelable: true }), {
      dataTransfer: { files: [dropped1, dropped2] },
    });
    form.dispatchEvent(dropEv);
    flushSync();

    // Visually in DOM: typed text appears strictly before both dropped image chips
    const childrenAfterDrop = [...ed.childNodes];
    const firstImgIdx = childrenAfterDrop.findIndex((n) => n.nodeType === 1 && (n as HTMLElement).classList.contains('iq-chip'));
    const textBeforeFirstImg = childrenAfterDrop.slice(0, firstImgIdx).map((n) => n.textContent ?? '').join('');
    expect(textBeforeFirstImg.trim()).toBe('Please fix the lightbox spacing');
    expect([...ed.querySelectorAll<HTMLElement>('.iq-chip')].map((c) => c.dataset.quoteKind)).toEqual(['image', 'image']);

    // Select a slice of the existing text and attach via file picker — must NOT delete text and must append at the end
    const midSel = document.createRange();
    midSel.setStart(textNode, 7);
    midSel.setEnd(textNode, 10);
    sel.removeAllRanges();
    sel.addRange(midSel);
    ed.dispatchEvent(new FocusEvent('blur', { bubbles: true }));
    const picked = new File(['png-3'], 'picked.png', { type: 'image/png' });
    Object.defineProperty(fileInput, 'files', { value: [picked], configurable: true });
    fileInput.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();

    const chips = [...ed.querySelectorAll<HTMLElement>('.iq-chip')];
    expect(chips.map((c) => c.dataset.quoteKind)).toEqual(['image', 'image', 'image']);
    const textIdx = ed.textContent!.indexOf('Please fix the lightbox spacing');
    expect(textIdx).toBe(0);
    expect(ed.textContent!.indexOf('Image 1')).toBeGreaterThan(textIdx);
    expect(ed.textContent!.indexOf('Image 2')).toBeGreaterThan(ed.textContent!.indexOf('Image 1'));
    expect(ed.textContent!.indexOf('Image 3')).toBeGreaterThan(ed.textContent!.indexOf('Image 2'));

    // Submitting BEFORE upload resolves emits text before all Attachment markers
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    flushSync();
    expect(sent[0]?.composedText).toBe('Please fix the lightbox spacing\nAttachment: __hive_att_0__\nAttachment: __hive_att_1__\nAttachment: __hive_att_2__');
    expect(sent[0]?.attachments).toEqual([dropped1, dropped2, picked]);

    // Also verify after uploadRawFile resolves with a server URL
    let resolveUpload!: (v: Response) => void;
    fetchSpy.mockImplementationOnce(() => new Promise<Response>((res) => { resolveUpload = res; }));
    const t2 = document.createTextNode('After upload text');
    ed.appendChild(t2);
    const rStart = document.createRange(); rStart.setStart(t2, 0); rStart.collapse(true);
    sel.removeAllRanges(); sel.addRange(rStart);
    ed.dispatchEvent(new FocusEvent('blur', { bubbles: true }));
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    form.dispatchEvent(Object.assign(new Event('drop', { bubbles: true, cancelable: true }), {
      dataTransfer: { files: [new File(['png-4'], 'uploaded.png', { type: 'image/png' })] },
    }));
    resolveUpload(new Response(JSON.stringify({ id: 'att-4', path: '/api/files/uploaded-4.png', url: '/api/files/uploaded-4.png' }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    await vi.waitFor(() => {
      expect(localStorage.getItem('hive:composer:draft:project:hive')).toContain('/api/files/uploaded-4.png');
    });
    flushSync();
    ed.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    flushSync();
    expect(sent[1]?.composedText).toBe('After upload text\nAttachment: /api/files/uploaded-4.png');
    unmount(comp);
  });

  it('strictly isolates drafts when switching projects even on pre-effect input, flushDrafts, voice transcript, and stale upload completion', async () => {
    let resolveHiveUpload!: (v: Response) => void;
    vi.spyOn(globalThis, 'fetch').mockImplementation((input) => {
      if (String(input).includes('/api/attachments') || String(input).includes('/api/files')) {
        return new Promise<Response>((res) => { resolveHiveUpload = res; });
      }
      return Promise.resolve(new Response(JSON.stringify({ ok: true, prompts: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    });

    const mockWin: BridgeHostWindow = { __hiveNativePlatform: 'mac' };
    const bridge = createHiveNativeBridge(mockWin);
    const store = createHiveStore();
    const rp = createRightPanelStore(localStorage);
    store.setStateForTest({
      projects: [
        { slug: 'hive', name: 'Hive', path: '/tmp/hive' },
        { slug: 'demo-app', name: 'Demo App', path: '/tmp/demo-app' },
      ],
      tasks: [],
      subagents: [],
      approvals: [],
    });
    store.openProject('hive');

    const host = document.createElement('div');
    document.body.appendChild(host);
    const app = mount(App, { target: host, props: { store, rp, nativeBridge: bridge, disablePolling: true } });
    flushSync();

    const ed = host.querySelector<HTMLDivElement>('.dock-editor')!;
    const form = host.querySelector<HTMLFormElement>('form.dock-box')!;
    ed.textContent = 'ImageLightbox draft strictly in hive';
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    // Start an in-flight upload in hive (assigns quote id q-1)
    form.dispatchEvent(Object.assign(new Event('drop', { bubbles: true, cancelable: true }), {
      dataTransfer: { files: [new File(['hive-img'], 'hive.png', { type: 'image/png' })] },
    }));
    // Also place savedRange on editorEl itself to ensure target switch clears it
    const rootRange = document.createRange();
    rootRange.setStart(ed, 0);
    rootRange.collapse(true);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(rootRange);
    ed.dispatchEvent(new FocusEvent('blur', { bubbles: true }));
    flushSync();

    expect(localStorage.getItem('hive:composer:draft:project:hive')).toContain('ImageLightbox draft strictly in hive');
    expect(host.querySelector('[data-draft-saved="1"]')).not.toBeNull();
    expect(localStorage.getItem('hive:composer:draft:project:demo-app')).toBeNull();

    // 1. Switch to demo-app WITHOUT flushSync, then immediately dispatch input & app:flushDrafts
    store.openProject('demo-app');
    ed.dispatchEvent(new Event('input', { bubbles: true }));
    mockWin.__hiveNativeEvent?.('app:flushDrafts', { reason: 'hide' });

    // demo-app MUST start empty, NEVER receive hive's text, and hive's draft stays untouched
    expect(ed.innerHTML).toBe('');
    expect(localStorage.getItem('hive:composer:draft:project:hive')).toContain('ImageLightbox draft strictly in hive');
    expect(localStorage.getItem('hive:composer:draft:project:demo-app')).toBeNull();
    flushSync();
    expect(host.querySelector('[data-draft-saved="0"]')).not.toBeNull();
    expect(ed.querySelectorAll('.iq-chip')).toHaveLength(0);

    // 2. Seed a conflicting quote id 'q-1' in demo-app and resolve hive's stale upload -> must NOT overwrite demo-app
    const demoSaved = { html: 'demo own <span class="iq-chip" contenteditable="false" data-quote-id="q-1" data-quote-kind="image"><span class="iq-lbl">Demo Img</span></span>', quotes: [{ id: 'q-1', kind: 'image', label: 'Demo Img', src: 'blob:demo-own' }] };
    localStorage.setItem('hive:composer:draft:project:demo-app', JSON.stringify(demoSaved));
    store.openProject('hive');
    flushSync();
    store.openProject('demo-app');
    flushSync();
    resolveHiveUpload?.(new Response(JSON.stringify({ id: 'hive-att', path: '/api/files/hive-leak.png', url: '/api/files/hive-leak.png' }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
    flushSync();
    expect(localStorage.getItem('hive:composer:draft:project:demo-app')).toContain('blob:demo-own');
    expect(localStorage.getItem('hive:composer:draft:project:demo-app')).not.toContain('hive-leak.png');

    // 3. Switch back to hive, clear demo-app's draft, then switch to demo-app WITHOUT flushSync and immediately fire voice:transcript
    store.openProject('hive');
    flushSync();
    localStorage.removeItem('hive:composer:draft:project:demo-app');
    store.openProject('demo-app');
    mockWin.__hiveNativeEvent?.('voice:transcript', { target: 'composer', text: 'Dictated in demo-app' });
    flushSync();
    expect(localStorage.getItem('hive:composer:draft:project:hive')).toContain('ImageLightbox draft strictly in hive');
    expect(localStorage.getItem('hive:composer:draft:project:hive')).not.toContain('Dictated in demo-app');
    expect(localStorage.getItem('hive:composer:draft:project:demo-app')).toContain('Dictated in demo-app');
    expect(localStorage.getItem('hive:composer:draft:project:demo-app')).not.toContain('ImageLightbox draft strictly in hive');
    expect(ed.textContent?.trim()).toBe('Dictated in demo-app');

    unmount(app);
  });
});
