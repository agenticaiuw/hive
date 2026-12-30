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

  it('hides raw #taskId in placeholder when devMode is off and renders distinct Model/Effort labels in devMode', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const cTask = mount(BottomDockComposer, { target: host, props: { target: { kind: 'task', taskId: 42 }, devMode: false } });
    flushSync();
    expect(host.querySelector('.dock-editor')?.getAttribute('data-placeholder')).toBe('Follow up on this task...');
    expect(host.querySelector('[data-composer-model="1"]')).toBeNull();
    unmount(cTask);

    const cDec = mount(BottomDockComposer, { target: host, props: { target: { kind: 'decision', taskId: 42, question: 'Ship?' }, devMode: false } });
    flushSync();
    expect(host.querySelector('.dock-editor')?.getAttribute('data-placeholder')).toBe('Reply to this decision...');
    unmount(cDec);

    const cDev = mount(BottomDockComposer, { target: host, props: { target: { kind: 'task', taskId: 42 }, devMode: true } });
    flushSync();
    expect(host.querySelector('.dock-editor')?.getAttribute('data-placeholder')).toBe('Follow up on #42...');
    expect(host.querySelector('[data-composer-model="1"]')?.textContent).toBe('Model: Auto');
    expect(host.querySelector('[data-composer-effort="1"]')?.textContent).toBe('Effort: Auto');
    unmount(cDev);
  });
});
