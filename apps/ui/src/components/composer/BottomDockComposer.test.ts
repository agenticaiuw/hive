import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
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
    unmount(dec);
  });
});
