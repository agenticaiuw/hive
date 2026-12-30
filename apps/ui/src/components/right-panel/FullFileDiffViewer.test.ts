import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import FullFileDiffViewer from './FullFileDiffViewer.svelte';
import type { InlineQuotePayload } from '../../lib/types/composer.js';
import { formatHunkQuoteText, mergeFileWithInlineDiff, nearestHunkForFraction, parseDiffFileSummaries } from '../../lib/utils/diff.js';

const SAMPLE_CONTENT = [
  'import { boot } from "./boot";',
  'const alpha = 10;',
  'const beta = 2;',
  'const gamma = 3;',
  'const delta = 4;',
  'const epsilon = 5;',
  'const zeta = 60;',
  'const eta = 70;',
  'const theta = 8;',
  'export const ok = true;',
].join('\n') + '\n';

const SAMPLE_DIFF = [
  '@@ -1,4 +1,4 @@',
  ' import { boot } from "./boot";',
  '-const alpha = 1;',
  '+const alpha = 10;',
  ' const beta = 2;',
  '@@ -6,5 +6,5 @@',
  ' const epsilon = 5;',
  '-const zeta = 6;',
  '+const zeta = 60;',
  '+const eta = 70;',
  ' const theta = 8;',
].join('\n');

describe('FullFileDiffViewer (zero hover quote shift + Cursor-style diff hunk nav)', () => {
  beforeEach(() => {
    document.body.innerHTML = '';
    vi.restoreAllMocks();
  });

  it('merges hunks with full metadata, nearest-fraction lookup, and hunk quote formatting', () => {
    const merged = mergeFileWithInlineDiff(SAMPLE_CONTENT, SAMPLE_DIFF);
    expect(merged.hasDiff).toBe(true);
    expect(merged.added).toBe(3);
    expect(merged.removed).toBe(2);
    expect(merged.hunks).toHaveLength(2);
    expect(merged.hunks[0]).toMatchObject({ index: 0, line: 2, added: 1, removed: 1, preview: 'const alpha = 10;' });
    expect(merged.hunks[1]).toMatchObject({ index: 1, line: 7, added: 2, removed: 1, preview: 'const zeta = 60;' });
    expect(nearestHunkForFraction(0.1, merged.hunks, merged.lines.length)).toBe(0);
    expect(nearestHunkForFraction(0.85, merged.hunks, merged.lines.length)).toBe(1);
    const hq = formatHunkQuoteText(merged.lines, merged.hunks[1]!);
    expect(hq).toContain('- const zeta = 6;');
    expect(hq).toContain('+ const zeta = 60;');
    expect(hq).toContain('+ const eta = 70;');
  });

  it('eliminates hover Quote buttons and supports right-click Quote line, Quote diff hunk, Copy line, and Escape/scrim close', () => {
    const quotes: InlineQuotePayload[] = [];
    const host = document.createElement('div');
    document.body.appendChild(host);
    const comp = mount(FullFileDiffViewer, {
      target: host,
      props: { path: 'src/engine.ts', initialData: { path: 'src/engine.ts', name: 'engine.ts', kind: 'code', content: SAMPLE_CONTENT, diff: SAMPLE_DIFF }, onquote: (q: InlineQuotePayload) => quotes.push(q) },
    });
    flushSync();

    expect(host.querySelector('.line-quote')).toBeNull();
    expect(host.querySelector('select')).toBeNull();
    expect(host.querySelector('[data-selection-quote-pill]')).toBeNull();

    // Right-click a context line -> Quote line + Copy line, NO Quote diff hunk
    const ctxRow = host.querySelector<HTMLElement>('[data-diff-kind="ctx"]')!;
    ctxRow.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 50, clientY: 50 }));
    flushSync();
    expect(host.querySelector('[data-ctx-action="quote-line"]')).not.toBeNull();
    expect(host.querySelector('[data-ctx-action="quote-hunk"]')).toBeNull();
    expect(host.querySelector('[data-ctx-action="copy-line"]')).not.toBeNull();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    flushSync();
    expect(host.querySelector('[data-diff-context-menu]')).toBeNull();

    // Right-click a changed line -> Quote diff hunk works
    const addRow = host.querySelector<HTMLElement>('.code-line.is-add')!;
    addRow.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 64, clientY: 80 }));
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-ctx-action="quote-hunk"]')!.click();
    flushSync();
    expect(quotes).toHaveLength(1);
    expect(quotes[0]).toMatchObject({ kind: 'file-line', path: 'src/engine.ts', line: 2 });
    expect(quotes[0]?.text).toContain('- const alpha = 1;');
    expect(quotes[0]?.text).toContain('+ const alpha = 10;');
    expect(host.querySelector('[data-diff-context-menu]')).toBeNull();
    unmount(comp);
  });

  it('shows floating selection Quote pill and handles Cmd+E ONLY when text is selected inside the viewer', () => {
    const quotes: InlineQuotePayload[] = [];
    const host = document.createElement('div');
    document.body.appendChild(host);
    const comp = mount(FullFileDiffViewer, {
      target: host,
      props: { path: 'src/engine.ts', initialData: { path: 'src/engine.ts', name: 'engine.ts', kind: 'code', content: SAMPLE_CONTENT, diff: SAMPLE_DIFF }, onquote: (q: InlineQuotePayload) => quotes.push(q) },
    });
    flushSync();

    const codeEl = host.querySelector<HTMLElement>('.code-line.is-add .code-txt')!;
    const range = document.createRange();
    range.selectNodeContents(codeEl);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    host.querySelector<HTMLElement>('[data-inline-diff-lines]')!.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
    flushSync();

    expect(host.querySelector('[data-selection-quote-pill="1"]')).not.toBeNull();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'e', metaKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(quotes).toHaveLength(1);
    expect(quotes[0]).toMatchObject({ kind: 'file-line', path: 'src/engine.ts', line: 2 });
    expect(quotes[0]?.text).toContain('const alpha = 10;');
    expect(host.querySelector('[data-selection-quote-pill="1"]')).toBeNull();
    unmount(comp);
  });

  it('navigates hunks via 1/N picker popover, prev/next, overview ruler ticks, keyboard shortcuts, and initial auto-scroll', async () => {
    const scrolledRows: string[] = [];
    const scrollSpy = vi.fn(function (this: HTMLElement) { scrolledRows.push(this.dataset.rowIdx ?? ''); });
    HTMLElement.prototype.scrollIntoView = scrollSpy;

    const host = document.createElement('div');
    document.body.appendChild(host);
    const comp = mount(FullFileDiffViewer, {
      target: host,
      props: { path: 'src/engine.ts', initialData: { path: 'src/engine.ts', name: 'engine.ts', kind: 'code', content: SAMPLE_CONTENT, diff: SAMPLE_DIFF } },
    });
    flushSync();
    await Promise.resolve();
    flushSync();

    // Auto-jumped to first hunk (row index 1) and highlighted active hunk
    expect(scrolledRows[0]).toBe('1');
    const trigger = host.querySelector<HTMLButtonElement>('[data-hunk-picker-trigger="1"]')!;
    expect(trigger.textContent?.trim()).toBe('1 / 2');
    expect(host.querySelectorAll('[data-active-hunk="1"]').length).toBe(2);

    // Click 1 / 2 to open dark-mode hunk picker popover (no middle dots) and jump directly to hunk 2
    trigger.click();
    flushSync();
    const menu = host.querySelector<HTMLElement>('[data-hunk-picker-menu="1"]')!;
    expect(menu).not.toBeNull();
    expect(menu.textContent).not.toMatch(/[·•]/);
    expect(menu.textContent).toContain('L7');
    expect(menu.textContent).toContain('const zeta = 60;');
    host.querySelector<HTMLButtonElement>('[data-hunk-option="1"]')!.click();
    flushSync();
    expect(trigger.textContent?.trim()).toBe('2 / 2');
    expect(host.querySelector('[data-hunk-picker-menu="1"]')).toBeNull();
    expect(host.querySelectorAll('[data-active-hunk="1"]').length).toBe(3);

    // Overview ruler ticks jump directly back to hunk 1
    expect(host.querySelectorAll('[data-diff-tick]').length).toBe(2);
    host.querySelector<HTMLButtonElement>('[data-diff-tick="0"]')!.click();
    flushSync();
    expect(trigger.textContent?.trim()).toBe('1 / 2');

    // Keyboard shortcuts: F7 -> next, Shift+F7 -> prev, Alt+ArrowDown -> next, ignored inside search input
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F7', bubbles: true, cancelable: true }));
    flushSync();
    expect(trigger.textContent?.trim()).toBe('2 / 2');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F7', shiftKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(trigger.textContent?.trim()).toBe('1 / 2');

    const findInput = host.querySelector<HTMLInputElement>('input[type="search"]')!;
    findInput.focus();
    findInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(trigger.textContent?.trim()).toBe('1 / 2');

    findInput.blur();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(trigger.textContent?.trim()).toBe('2 / 2');

    // Prev/Next buttons wrap cleanly
    host.querySelector<HTMLButtonElement>('[data-hunk-next="1"]')!.click();
    flushSync();
    expect(trigger.textContent?.trim()).toBe('1 / 2');
    host.querySelector<HTMLButtonElement>('[data-hunk-prev="1"]')!.click();
    flushSync();
    expect(trigger.textContent?.trim()).toBe('2 / 2');

    unmount(comp);
  });

  it('parses exact untruncated totals from truncated and header-only diff sections and renders deleted/upgraded files cleanly', () => {
    const multi = [
      'diff --git a/scripts/check.sh b/scripts/check.sh',
      '--- a/scripts/check.sh',
      '+++ b/scripts/check.sh',
      '@@ -1,2 +1,2 @@',
      '-echo old',
      '+echo new',
      '... (file diff truncated: +449/-1226 lines total)',
      'diff --git a/retired/OldView.swift b/retired/OldView.swift',
      '... (file diff truncated: +0/-1497 lines total)',
    ].join('\n');
    const summaries = parseDiffFileSummaries(multi);
    expect(summaries).toHaveLength(2);
    expect(summaries[0]).toMatchObject({ path: 'scripts/check.sh', added: 449, removed: 1226 });
    expect(summaries[1]).toMatchObject({ path: 'retired/OldView.swift', added: 0, removed: 1497 });

    const spliced = mergeFileWithInlineDiff(SAMPLE_CONTENT, `${SAMPLE_DIFF}\n... (file diff truncated: +3/-2 lines total)\n`);
    expect(spliced.hasDiff).toBe(true);
    expect(spliced.lines.some((l) => l.text.includes('file diff truncated'))).toBe(false);

    const host = document.createElement('div');
    document.body.appendChild(host);
    const upgraded = mount(FullFileDiffViewer, {
      target: host,
      props: {
        path: 'src/engine.ts',
        inlineDiff: 'diff --git a/src/engine.ts b/src/engine.ts\n... (file diff truncated: +3/-2 lines total)\n',
        initialData: { path: 'src/engine.ts', name: 'engine.ts', kind: 'code', content: SAMPLE_CONTENT, diff: SAMPLE_DIFF },
      },
    });
    flushSync();
    expect(host.querySelectorAll('.code-line.is-add').length).toBe(3);
    unmount(upgraded);

    const deleted = mount(FullFileDiffViewer, {
      target: host,
      props: {
        path: 'retired/OldView.swift',
        inlineDiff: 'diff --git a/retired/OldView.swift b/retired/OldView.swift\n... (file diff truncated: +0/-1497 lines total)\n',
        initialData: { path: 'retired/OldView.swift', name: 'OldView.swift', kind: 'text', content: null, deleted: true, diff: '' },
      },
    });
    flushSync();
    expect(host.querySelector('[data-empty-diff-fallback="1"]')?.textContent).toContain('deleted');
    unmount(deleted);
  });

  it('toggles word wrap via button and Option+Z / Alt+Z, ignores search input, and persists across remounts', () => {
    localStorage.clear();
    const longLine = 'const longSentence = "' + 'word '.repeat(40) + '";';
    const host = document.createElement('div');
    document.body.appendChild(host);
    const first = mount(FullFileDiffViewer, {
      target: host,
      props: { path: 'src/long.ts', initialData: { path: 'src/long.ts', name: 'long.ts', kind: 'code', content: longLine, diff: '' } },
    });
    flushSync();

    const btn = host.querySelector<HTMLButtonElement>('[data-wrap-toggle="1"]')!;
    const scroller = host.querySelector<HTMLDivElement>('[data-inline-diff-lines="1"]')!;
    expect(btn.getAttribute('aria-pressed')).toBe('false');
    expect(scroller.classList.contains('is-wrap')).toBe(false);

    btn.click();
    flushSync();
    expect(btn.getAttribute('aria-pressed')).toBe('true');
    expect(scroller.classList.contains('is-wrap')).toBe(true);
    expect(localStorage.getItem('hive.rp.wordWrap')).toBe('1');

    const findInput = host.querySelector<HTMLInputElement>('input[type="search"]')!;
    findInput.focus();
    findInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'Ω', code: 'KeyZ', altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(scroller.classList.contains('is-wrap')).toBe(true);

    findInput.blur();
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Ω', code: 'KeyZ', altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    expect(scroller.classList.contains('is-wrap')).toBe(false);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', code: 'KeyZ', altKey: true, bubbles: true, cancelable: true }));
    flushSync();
    unmount(first);

    const second = mount(FullFileDiffViewer, {
      target: host,
      props: { path: 'src/long.ts', initialData: { path: 'src/long.ts', name: 'long.ts', kind: 'code', content: longLine, diff: '' } },
    });
    flushSync();
    expect(host.querySelector('[data-inline-diff-lines="1"]')?.classList.contains('is-wrap')).toBe(true);
    unmount(second);
    localStorage.clear();
  });
});
