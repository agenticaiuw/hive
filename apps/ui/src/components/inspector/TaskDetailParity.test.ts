import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { hiveNative } from '../../lib/bridge.js';
import { linkifyPlainText, renderRichMarkdown } from '../../lib/utils/format.js';
import ImageLightbox from '../shared/ImageLightbox.svelte';
import StructuredReviewCard from './StructuredReviewCard.svelte';
import TaskDetailView from './TaskDetailView.svelte';

const okJson = (data: unknown = { ok: true }) => new Response(JSON.stringify(data), { status: 200, headers: { 'Content-Type': 'application/json' } });

describe('Wave 2 Part A: Rich Markdown, Lightbox, StructuredReviewCard, and TaskDetailView Parity', () => {
  beforeEach(() => { document.body.innerHTML = ''; vi.restoreAllMocks(); });

  it('renders rich Markdown tables, native MathML without corrupting $100, auto-linked [R<id>], and file :line links', () => {
    const md = [
      'Enforced [R42] for $x^2 + y^2$ while keeping price $100 to $200 intact.',
      '',
      '$$\\frac{a}{b}$$',
      '',
      '| Metric | Value |',
      '| --- | --- |',
      '| Diff | `src/app.ts:42` |',
      '',
      'See src/index.ts:12, [notes.md](file:///workspace/docs/notes.md#L10-L20), and [Follow-up](hive://task/99).',
    ].join('\n');
    const html = renderRichMarkdown(md);
    expect(html).toContain('href="hive://rule/42"');
    expect(html).toContain('>R42</a>');
    expect(html).toContain('[');
    expect(html).toContain('<math xmlns="http://www.w3.org/1998/Math/MathML"');
    expect(html).toContain('<mfrac>');
    expect(html).toContain('$100 to $200');
    expect(html).toContain('<table class="md-table">');
    expect(html).toContain('data-hive-file="src/app.ts" data-hive-line="42"');
    expect(html).toContain('data-hive-file="src/index.ts" data-hive-line="12"');
    expect(html).toContain('data-hive-file="/workspace/docs/notes.md" data-hive-line="10"');
    expect(html).toContain('>notes.md</a>');
    expect(html).not.toContain('](file:///');
    expect(html).toContain('data-hive-href="hive://task/99"');
    expect(linkifyPlainText('Rule R7 in src/a.ts:9')).toContain('hive://rule/7');
  });

  it('supports ImageLightbox edge prev/next gallery arrows, keyboard navigation, backdrop close, Quote image, and zero zoom/Close button clutter', () => {
    const onclose = vi.fn(), onquote = vi.fn(), host = document.createElement('div'); document.body.appendChild(host);
    const items = [{ src: '/api/files/one.png', alt: 'First shot' }, { src: '/api/files/two.png', alt: 'Second shot' }];
    const lb = mount(ImageLightbox, { target: host, props: { image: items[0]!, images: items, onclose, onquote } });
    flushSync();
    const prevBtn = host.querySelector<HTMLButtonElement>('[data-lb-prev]')!, nextBtn = host.querySelector<HTMLButtonElement>('[data-lb-next]')!;
    expect(prevBtn.closest('.lb-frame')).toBeNull();
    expect(nextBtn.closest('.lb-frame')).toBeNull();
    expect(host.querySelector('[data-lb-fit]')).toBeNull();
    expect(host.querySelector('[data-lb-in]')).toBeNull();
    expect(host.querySelector('[data-lb-out]')).toBeNull();
    expect(host.querySelector('[data-lb-native]')).toBeNull();
    expect([...host.querySelectorAll('button')].some((b) => b.textContent?.trim() === 'Close')).toBe(false);
    expect(host.querySelector('[data-lb-count]')?.textContent?.trim()).toBe('1 / 2');
    nextBtn.click(); flushSync();
    expect(host.querySelector('[data-lb-count]')?.textContent?.trim()).toBe('2 / 2');
    expect(host.querySelector<HTMLImageElement>('.lb-img')?.getAttribute('src')).toBe('/api/files/two.png');
    prevBtn.click(); flushSync();
    expect(host.querySelector('[data-lb-count]')?.textContent?.trim()).toBe('1 / 2');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight' })); flushSync();
    expect(host.querySelector('[data-lb-count]')?.textContent?.trim()).toBe('2 / 2');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft' })); flushSync();
    expect(host.querySelector('[data-lb-count]')?.textContent?.trim()).toBe('1 / 2');
    host.querySelector<HTMLButtonElement>('[data-lb-quote]')!.click(); flushSync();
    expect(onquote).toHaveBeenCalledWith(items[0]);
    expect(onclose).toHaveBeenCalledTimes(1);
    const lbImg = host.querySelector<HTMLImageElement>('.lb-img')!;
    const foot = host.querySelector<HTMLElement>('[data-lb-foot="1"]')!;
    expect(foot.closest('.lb-frame')).toBeNull();
    expect(foot.closest('.lb-stage')).not.toBeNull();
    expect(lbImg.getAttribute('draggable')).toBe('false');
    expect(lbImg.style.cursor).toBe('default');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '+' })); flushSync();
    expect(Number(lbImg.getAttribute('data-lb-zoom'))).toBeGreaterThan(1.2);
    expect(lbImg.style.cursor).toBe('default');
    const frame = host.querySelector<HTMLElement>('.lb-frame')!;
    frame.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, button: 0, clientX: 100, clientY: 100 })); flushSync();
    expect(lbImg.getAttribute('data-lb-dragging')).toBe('1');
    expect(lbImg.style.cursor).toBe('grabbing');
    window.dispatchEvent(new Event('pointerup')); flushSync();
    expect(lbImg.getAttribute('data-lb-dragging')).toBe('0');
    expect(lbImg.style.cursor).toBe('default');
    frame.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, button: 0, clientX: 100, clientY: 100 })); flushSync();
    window.dispatchEvent(new Event('blur')); flushSync();
    expect(lbImg.getAttribute('data-lb-dragging')).toBe('0');
    expect(lbImg.style.cursor).toBe('default');
    host.querySelector<HTMLButtonElement>('.lb-scrim')!.click(); flushSync();
    expect(onclose).toHaveBeenCalledTimes(2);
    unmount(lb);
  });

  it('handles StructuredReviewCard with zero pre-selection, Recommended hints, explicit Approve recommended, validation, Park/Resume, error retry, and follow-up persistence', async () => {
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = String(input), body = typeof init?.body === 'string' ? JSON.parse(init.body) as Record<string, unknown> : undefined;
      calls.push({ url, body });
      if (url === '/api/accounts') return okJson({ accounts: [{ id: 'codex', label: 'Codex', signed_in: true }, { id: 'claude', label: 'Claude', signed_in: true }] });
      return okJson({ ok: true });
    });
    const host = document.createElement('div'); document.body.appendChild(host);
    const onpark = vi.fn(), onresume = vi.fn(), onsubmitted = vi.fn();
    const clarify = {
      question: 'Confirm release settings',
      fields: [
        { id: 'env', label: 'Target', kind: 'choice', options: ['staging', 'prod'], default: 'staging' },
        { id: 'tags', label: 'Tags', kind: 'multi', options: ['ui', 'api'], default: ['ui'] },
        { id: 'note', label: 'Release note', kind: 'text', default: '', required: true },
        { id: 'dry', label: 'Dry run', kind: 'toggle', default: true },
        { id: 'ok', label: 'Ready to ship', kind: 'confirm', default: false, required: true },
      ],
    };
    const c1 = mount(StructuredReviewCard, { target: host, props: { task: { id: 55, title: 'Ship', status: 'needs' }, clarify, onpark, onresume, onsubmitted } });
    flushSync();
    expect(host.querySelector('select')).toBeNull();
    // NEVER pre-select options, toggles, or confirmations before user clicks; show subtle Recommended badge instead
    expect(host.querySelectorAll('.sr-picked').length).toBe(0);
    expect(host.querySelectorAll('[aria-pressed="true"], [aria-checked="true"]').length).toBe(0);
    expect(host.querySelector('[data-field-opt="env:staging"] [data-recommended-badge="1"]')?.textContent).toBe('Recommended');
    expect(host.querySelector('[data-field-opt="tags:ui"] [data-recommended-badge="1"]')?.textContent).toBe('Recommended');
    expect(host.querySelector('[data-approve-recommended="1"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-submit-review="1"]')!.click(); flushSync();
    expect(host.querySelectorAll('[role="alert"]').length).toBe(2);
    expect(calls.some((c) => c.url === '/api/tasks/55/clarify')).toBe(false);

    const inp = host.querySelector<HTMLInputElement>('[data-field-input="note"]')!;
    inp.value = 'Wave 2 parity'; inp.dispatchEvent(new Event('input', { bubbles: true }));
    host.querySelector<HTMLButtonElement>('[data-field-opt="env:prod"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-field-opt="tags:api"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-field-toggle="dry"]')!.click();
    host.querySelector<HTMLButtonElement>('[data-field-toggle="ok"]')!.click(); flushSync();
    expect(host.querySelector('[data-reset-defaults="1"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-submit-review="1"]')!.click();
    await vi.waitFor(() => { expect(onsubmitted).toHaveBeenCalledWith(55); });
    const sub = calls.find((c) => c.url === '/api/tasks/55/clarify')!;
    expect(sub.body?.answers).toMatchObject({ env: 'prod', tags: 'api', note: 'Wave 2 parity', dry: 'true', ok: 'true' });
    unmount(c1);

    // Multi-field card with recommended defaults covering all required fields: ZERO pre-selected pills, explicit 1-click Approve recommended works
    const recClarify = { id: 9, question: 'Pick deploy mode', fields: [{ id: 'mode', label: 'Mode', kind: 'choice', options: [{ value: 'fast', label: 'Fast' }, { value: 'safe', label: 'Safe', recommended: true }], required: true }] };
    const cRec = mount(StructuredReviewCard, { target: host, props: { task: { id: 59, title: 'Deploy', status: 'needs' }, clarify: recClarify, onsubmitted } });
    flushSync();
    expect(host.querySelectorAll('.sr-picked').length).toBe(0);
    expect(host.querySelector('[data-field-opt="mode:safe"] [data-recommended-badge="1"]')?.textContent).toBe('Recommended');
    host.querySelector<HTMLButtonElement>('[data-approve-recommended="1"]')!.click();
    await vi.waitFor(() => { expect(calls.some((c) => c.url === '/api/tasks/59/clarify' && (c.body?.answers as Record<string, string>)?.mode === 'safe')).toBe(true); });
    unmount(cRec);

    // Simple options render neutral (never .primary pre-highlighted) with subtle Recommended badge; 1-click Park -> Resume
    const c2 = mount(StructuredReviewCard, { target: host, props: { task: { id: 56, title: 'Deferred', status: 'needs', need: 'Pick branch' }, clarify: { question: 'Pick branch', options: [{ label: 'main', recommended: true }, { label: 'dev' }] }, onpark, onresume } });
    flushSync();
    const optBtn = host.querySelector<HTMLButtonElement>('[data-clarify-option="main"]')!;
    expect(optBtn.classList.contains('primary')).toBe(false);
    expect(optBtn.querySelector('[data-recommended-badge="1"]')?.textContent).toBe('Recommended');
    host.querySelector<HTMLButtonElement>('[data-park-task="56"]')!.click();
    await vi.waitFor(() => { flushSync(); expect(onpark).toHaveBeenCalledWith(56); });
    expect(calls.some((c) => c.url === '/api/tasks/56/park')).toBe(true);
    expect(host.querySelector('[data-parked-bar="56"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-resume-task="56"]')!.click();
    await vi.waitFor(() => { flushSync(); expect(onresume).toHaveBeenCalledWith(56); });
    expect(calls.some((c) => c.url === '/api/tasks/56/resume')).toBe(true);
    unmount(c2);

    // TaskDetailView keeps open decision card intact even while status is working during a free-text follow-up
    const cFollowup = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 60, title: 'Review plan', status: 'working', clarify: recClarify },
        outcome: { id: 60, title: 'Review plan', status: 'working', outcome: 'Plan details', clarify: recClarify },
        devMode: false, now: 1_700_000_000_000, onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    expect(host.querySelector('[data-structured-review="60"]')).not.toBeNull();
    expect(host.querySelector('[data-followup-open-note="1"]')).toBeNull();
    unmount(cFollowup);

    // Park for later aligns inside .sr-acts, hideWhy suppresses duplicate summary line, and selecting an option quotes it inline instead of auto-submitting
    const optQuote = vi.fn();
    const cOptQuote = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 64, title: 'Updates layout', status: 'needs', clarify: { question: 'Pick layout', why: 'Duplicate summary text', options: [{ label: 'Option A', detail: 'Updates only while working' }, { label: 'Not now' }] } },
        outcome: { id: 64, title: 'Updates layout', status: 'needs', outcome: 'Full deliverable above', clarify: { question: 'Pick layout', why: 'Duplicate summary text', options: [{ label: 'Option A', detail: 'Updates only while working' }, { label: 'Not now' }] } },
        devMode: false, now: 1_700_000_000_000, onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: optQuote,
      },
    });
    flushSync();
    expect(host.querySelector('[data-structured-review="64"]')?.textContent).not.toContain('Duplicate summary text');
    expect(host.querySelector('[data-park-task="64"]')?.closest('.sr-acts')).not.toBeNull();
    expect(host.querySelector('[data-park-task="64"]')?.closest('.sr-head')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-clarify-option="Option A"]')!.click(); flushSync();
    expect(optQuote).toHaveBeenCalledWith(expect.objectContaining({ kind: 'decision', label: 'Option A', taskId: 64 }));
    expect(calls.some((c) => c.url === '/api/tasks/64/clarify')).toBe(false);
    unmount(cOptQuote);

    // Idle task renders 1-click Resume immediately; error card shows provider switch + Park for later
    const c3 = mount(StructuredReviewCard, { target: host, props: { task: { id: 57, title: 'Parked', status: 'idle' }, onresume } });
    flushSync();
    expect(host.querySelector('[data-resume-task="57"]')).not.toBeNull();
    unmount(c3);

    const c4 = mount(StructuredReviewCard, { target: host, props: { task: { id: 58, title: 'Quota err', status: 'needs', needs_is_error: true, why: 'Quota hit' }, isError: true, provider: 'codex', onpark, onresume } });
    await vi.waitFor(() => { flushSync(); expect(host.querySelector('[data-retry-provider="claude"]')).not.toBeNull(); });
    expect(host.querySelector('[data-park-task="58"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[data-retry-provider="claude"]')!.click();
    await vi.waitFor(() => { expect(calls.some((c) => c.url === '/api/tasks/58/config' && c.body?.provider === 'claude')).toBe(true); });
    unmount(c4);

    // "What to do instead" custom alternative works on options-only cards (Escape collapses, empty validates, sends custom:true + option_index:null)
    const cAlt = mount(StructuredReviewCard, { target: host, props: { task: { id: 61, title: 'Audit gaps', status: 'needs', need: 'What next?' }, clarify: { question: 'What next?', options: [{ label: 'Fix now', recommended: true }, { label: 'Not now' }] }, onsubmitted } });
    flushSync();
    const toggleBtn = host.querySelector<HTMLButtonElement>('[data-clarify-custom-toggle="1"]')!;
    expect(toggleBtn.textContent?.trim()).toBe('What to do instead');
    expect(host.querySelector('[data-clarify-custom-form="1"]')).toBeNull();
    toggleBtn.click(); flushSync();
    const altInp = host.querySelector<HTMLInputElement>('[data-clarify-custom-input="1"]')!;
    altInp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); flushSync();
    expect(host.querySelector('[data-clarify-custom-form="1"]')).toBeNull();
    toggleBtn.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-clarify-custom-submit="1"]')!.click(); flushSync();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain('what to do instead');
    const altInp2 = host.querySelector<HTMLInputElement>('[data-clarify-custom-input="1"]')!;
    altInp2.value = 'Document data lineage first'; altInp2.dispatchEvent(new Event('input', { bubbles: true }));
    host.querySelector<HTMLButtonElement>('[data-clarify-custom-submit="1"]')!.click();
    await vi.waitFor(() => { expect(calls.some((c) => c.url === '/api/tasks/61/clarify' && c.body?.custom === true && c.body?.option_index === null && c.body?.choice === 'Document data lineage first')).toBe(true); });
    unmount(cAlt);

    // Multi-field card also exposes "What to do instead" bypassing required fields; option-less needs card renders input open directly
    const cMultiAlt = mount(StructuredReviewCard, { target: host, props: { task: { id: 62, title: 'Deploy', status: 'needs' }, clarify: { question: 'Configure', fields: [{ id: 'token', label: 'Token', kind: 'text', required: true }] }, onsubmitted } });
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-clarify-custom-toggle="1"]')!.click(); flushSync();
    const mInp = host.querySelector<HTMLInputElement>('[data-clarify-custom-input="1"]')!;
    mInp.value = 'Skip deploy and archive branch'; mInp.dispatchEvent(new Event('input', { bubbles: true }));
    host.querySelector<HTMLButtonElement>('[data-clarify-custom-submit="1"]')!.click();
    await vi.waitFor(() => { expect(calls.some((c) => c.url === '/api/tasks/62/clarify' && c.body?.custom === true && c.body?.choice === 'Skip deploy and archive branch')).toBe(true); });
    unmount(cMultiAlt);

    const cBare = mount(StructuredReviewCard, { target: host, props: { task: { id: 63, title: 'Open Q', status: 'needs', need: 'How should we proceed?' }, onsubmitted } });
    flushSync();
    expect(host.querySelector('[data-clarify-custom-input="1"]')).not.toBeNull();
    unmount(cBare);
  });

  it('wires TaskDetailView rule/task link delegation, Listen/Mark done, selection-only Quote pill, collapsible sections, legacy outcome_html fallback, and same-project stepper', async () => {
    const fetchCalls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      fetchCalls.push({ url: String(input), body: typeof init?.body === 'string' ? JSON.parse(init.body) as Record<string, unknown> : undefined });
      return okJson({ ok: true });
    });
    const speakSpy = vi.spyOn(hiveNative.tts, 'speak').mockResolvedValue(undefined);
    const stopSpy = vi.spyOn(hiveNative.tts, 'stop').mockResolvedValue(undefined);
    const extSpy = vi.spyOn(hiveNative.fs, 'openExternal').mockResolvedValue(undefined);

    const oneditsettings = vi.fn(), onopentask = vi.fn(), onopenfile = vi.fn(), onquote = vi.fn(), onstep = vi.fn();
    const now = 1_700_000_600_000;
    const outcome = {
      id: 70, title: 'Parity deliverable', status: 'working', updated: now, quote: 'Implement Wave 2 Part A cleanly',
      outcome: 'Applied [R42] and linked [Next step](hive://task/99) plus src/foo.ts:18 and [Docs](https://example.com).',
      files: [{ path: 'src/foo.ts', added: 12, removed: 3, diff: '@@ -1 +1 @@\n-a\n+b' }],
      influences: [{ kind: 'rule' as const, id: 42, title: 'Obsidian dark', default_action: 'Light', changed_to: 'Dark' }],
      setting_controls: [{ key: 'autonomy_mode', title: 'Autonomy mode', target_value: 'high', undo_value: 'standard' }],
      depends_on: [88], depends_on_titles: ['Finish Wave 1'],
      outcome_history: [{ id: 1, rev: 1, at: now - 60_000, status: 'working', outcome: 'Draft v1' }, { id: 2, rev: 2, at: now, status: 'working', outcome: 'Current v2', is_current: true }],
    };
    const host = document.createElement('div'); document.body.appendChild(host);
    const props = {
      task: { id: 70, title: 'Parity deliverable', status: 'working', quote: 'Implement Wave 2 Part A cleanly' },
      outcome, devMode: false, now, stepper: { index: 0, total: 2, canPrev: false, canNext: true },
      onback: vi.fn(), onopenfile, onopeninspector: vi.fn(), oneditsettings, onlightbox: vi.fn(), onquote, onopentask, onstep,
    };
    const view = mount(TaskDetailView, { target: host, props }); flushSync();

    // ZERO native <details> in template chrome
    expect(host.querySelector('details')).toBeNull();
    // Click delegation: hive://rule/42 -> r:42, hive://task/99 -> 99, file:line -> openfile, https -> openExternal
    host.querySelector<HTMLAnchorElement>('a[data-hive-href="hive://rule/42"]')!.click();
    expect(oneditsettings).toHaveBeenCalledWith('r:42');
    host.querySelector<HTMLAnchorElement>('a[data-hive-href="hive://task/99"]')!.click();
    expect(onopentask).toHaveBeenCalledWith(99);
    host.querySelector<HTMLAnchorElement>('a[data-hive-file="src/foo.ts"]')!.click();
    expect(onopenfile).toHaveBeenCalledWith({ path: 'src/foo.ts', taskId: 70, line: 18 });
    host.querySelector<HTMLAnchorElement>('a[data-hive-external="1"]')!.click();
    expect(extSpy).toHaveBeenCalledWith('https://example.com');

    // InfluenceDrawer passes r:42 for rule items
    host.querySelector<HTMLButtonElement>('[data-influence-chip]')!.click(); flushSync();
    const editBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-influence-drawer] button')].find((b) => b.textContent?.includes('Edit in Settings'))!;
    editBtn.click();
    expect(oneditsettings).toHaveBeenLastCalledWith('r:42');

    // Listen toggle + Mark done
    const listenBtn = host.querySelector<HTMLButtonElement>('[data-listen-toggle="1"]')!;
    listenBtn.click(); flushSync();
    expect(speakSpy).toHaveBeenCalled();
    listenBtn.click(); flushSync();
    expect(stopSpy).toHaveBeenCalled();
    host.querySelector<HTMLButtonElement>('[data-mark-done="1"]')!.click();
    await vi.waitFor(() => { expect(fetchCalls.some((c) => c.url === '/api/tasks/70/end')).toBe(true); });

    // Strictly same-project stepper buttons & keyboard shortcuts
    expect(host.querySelector('[data-detail-stepper="1"]')?.textContent).toContain('1 / 2');
    expect(host.querySelector<HTMLButtonElement>('[data-detail-step-prev="1"]')!.disabled).toBe(true);
    host.querySelector<HTMLButtonElement>('[data-detail-step-next="1"]')!.click();
    expect(onstep).toHaveBeenCalledWith(1);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', altKey: true }));
    expect(onstep).toHaveBeenCalledTimes(1);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: ']', metaKey: true }));
    expect(onstep).toHaveBeenCalledTimes(2);

    // Selection-only floating Quote pill (absent before selection, shown ONLY on non-empty selection)
    expect(host.querySelector('[data-selection-quote-pill="1"]')).toBeNull();
    const rich = host.querySelector<HTMLElement>('.rich-md')!;
    const range = document.createRange(); range.selectNodeContents(rich);
    vi.spyOn(window, 'getSelection').mockReturnValue({ isCollapsed: false, rangeCount: 1, getRangeAt: () => range, toString: () => 'Applied R42', removeAllRanges: vi.fn() } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange')); flushSync();
    const pill = host.querySelector<HTMLButtonElement>('[data-selection-quote-pill="1"]')!;
    expect(pill.textContent).toContain('Quote');
    pill.click(); flushSync();
    expect(onquote).toHaveBeenCalledWith(expect.objectContaining({ kind: 'text', text: 'Applied R42', taskId: 70 }));
    expect(host.querySelector('[data-selection-quote-pill="1"]')).toBeNull();

    // Collapsible sections (collapsed by default -> expand cleanly; aggregate +added -removed visible BEFORE expanding)
    expect(host.querySelector<HTMLElement>('[data-code-changes-body="1"]')!.hidden).toBe(true);
    expect(host.querySelector('[data-code-changes-totals="1"]')?.textContent).toBe('+12-3');
    host.querySelector<HTMLButtonElement>('[data-code-changes-toggle="1"]')!.click(); flushSync();
    expect(host.querySelector<HTMLElement>('[data-code-changes-body="1"]')!.hidden).toBe(false);
    host.querySelector<HTMLButtonElement>('[data-open-edited-file="src/foo.ts"]')!.click();
    expect(onopenfile).toHaveBeenLastCalledWith({ path: 'src/foo.ts', taskId: 70, diff: '@@ -1 +1 @@\n-a\n+b' });

    // Option A Updates: open by default while working with compact age (no v1/v2); collapsible yet viewable when done
    expect(host.querySelector('[data-earlier-updates-toggle="1"]')?.textContent).toContain('Updates');
    const updRow1 = host.querySelector('[data-earlier-rev="1"]')!;
    expect(updRow1.textContent).toContain('Draft v1');
    expect(updRow1.querySelector('.td-upd-age')?.textContent?.trim()).toBe('1m');
    expect(Array.from(updRow1.children).map((el) => el.classList.contains('td-upd-age'))).toEqual([false, true]);
    // Duplicate revision matching current outcome is never shown in Updates, and done tasks keep Updates collapsible yet viewable
    unmount(view);
    const dedupView = mount(TaskDetailView, {
      target: host,
      props: {
        ...props,
        task: { id: 72, title: 'Restored report', status: 'done', completed_at: now - 37 * 60_000, updated: now },
        outcome: {
          id: 72, title: 'Restored report', status: 'done', completed_at: now - 37 * 60_000, updated: now, outcome: 'Empirical report body',
          outcome_history: [
            { id: 10, rev: 1, at: now - 37 * 60_000, status: 'needs', outcome: 'Empirical report body' },
            { id: 11, rev: 2, at: now - 31 * 60_000, status: 'dropped', outcome: 'Superseded note' },
          ],
        },
      },
    });
    flushSync();
    expect(host.querySelector('[data-task-time="1"]')?.textContent).toBe('37m ago');
    expect(host.querySelector('[data-earlier-rev="2"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-earlier-updates-toggle="1"]')!.click(); flushSync();
    expect(host.querySelector('[data-earlier-rev="1"]')).toBeNull();
    expect(host.querySelector('[data-earlier-rev="2"]')?.textContent).toContain('Superseded note');
    expect(host.querySelector('[data-earlier-rev="2"] .td-upd-age')?.textContent?.trim()).toBe('31m');
    unmount(dedupView);
    const view2 = mount(TaskDetailView, { target: host, props }); flushSync();

    expect(host.querySelector('[data-original-instruction-body="1"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-original-instruction-toggle="1"]')!.click(); flushSync();
    expect(host.querySelector('[data-original-instruction-body="1"]')?.textContent).toContain('Implement Wave 2 Part A cleanly');

    host.querySelector<HTMLButtonElement>('[data-setting-controls-toggle="1"]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-apply-setting="autonomy_mode"]')!.click();
    await vi.waitFor(() => { expect(fetchCalls.some((c) => c.url === '/api/settings/apply' && c.body?.key === 'autonomy_mode')).toBe(true); });

    host.querySelector<HTMLButtonElement>('[data-prereqs-toggle="1"]')!.click(); flushSync();
    host.querySelector<HTMLButtonElement>('[data-prereq-task="88"]')!.click();
    expect(onopentask).toHaveBeenCalledWith(88);
    unmount(view2);

    // Legacy outcome_html never renders an iframe or wires postMessage bridges; shows a plain fallback note when outcome Markdown is empty.
    onopentask.mockClear();
    oneditsettings.mockClear();
    onquote.mockClear();
    const fetchCountBeforeLegacy = fetchCalls.length;
    const htmlView = mount(TaskDetailView, {
      target: host,
      props: { ...props, outcome: { id: 71, title: 'Widget', status: 'done', outcome: '', outcome_html: '<div>hi</div>' }, task: { id: 71, title: 'Widget', status: 'done' } },
    });
    flushSync();
    expect(host.querySelector('iframe.outcome-frame')).toBeNull();
    expect(host.querySelector('iframe')).toBeNull();
    expect(host.querySelector('[data-legacy-html-fallback="1"]')?.textContent).toContain('Legacy HTML widget');
    window.dispatchEvent(new MessageEvent('message', { data: { type: 'hive:openNative', body: { target: 'hive://task/123' } } }));
    window.dispatchEvent(new MessageEvent('message', { data: { type: 'hive:applySetting', body: { key: 'dev_mode', value: true } } }));
    window.dispatchEvent(new MessageEvent('message', { data: { type: 'hive:pointPick', body: { label: 'Chart', selector: '.chart', text: 'Q4' } } }));
    window.dispatchEvent(new MessageEvent('message', { data: { type: 'hive:selection', body: { text: 'From iframe', rect: { left: 10, top: 60, width: 80, height: 18 } } } })); flushSync();
    expect(onopentask).not.toHaveBeenCalled();
    expect(oneditsettings).not.toHaveBeenCalled();
    expect(onquote).not.toHaveBeenCalled();
    expect(fetchCalls.length).toBe(fetchCountBeforeLegacy);
    expect(host.querySelector('[data-selection-quote-pill="1"]')).toBeNull();
    unmount(htmlView);

    // Empty-outcome open/working task renders full wrapping title + progress & original instruction inline (no dead "No summary recorded yet." box or duplicate drawer)
    const openView = mount(TaskDetailView, {
      target: host,
      props: {
        ...props,
        showInlineNav: false,
        task: { id: 72, title: 'Rebuild mobile task detail header cleanly', status: 'open', progress: 'Auditing mobile breakpoints', quote: 'Clean up the mobile header and show the full task context.' },
        outcome: { id: 72, title: 'Rebuild mobile task detail header cleanly', status: 'open', outcome: '', progress: 'Auditing mobile breakpoints', quote: 'Clean up the mobile header and show the full task context.' },
      },
    });
    flushSync();
    expect(host.querySelector('h1')?.classList.contains('trunc')).toBe(false);
    expect(host.querySelector('[data-detail-stepper="1"]')).toBeNull();
    expect(host.querySelector('[data-task-progress="1"]')?.textContent).toContain('Auditing mobile breakpoints');
    expect(host.querySelector('[data-inline-quote="1"]')?.textContent).toContain('Clean up the mobile header');
    expect(host.textContent).not.toContain('No summary recorded yet.');
    expect(host.querySelector('[data-original-instruction="1"]')).toBeNull();
    unmount(openView);

    // Timestamp-only `updated` bumps never trigger "New update available", and "View latest" only appears when pinned to an older revision
    const bannerProps = {
      ...props,
      task: { id: 73, title: 'Live working task', status: 'working', updated: now - 10_000 },
      outcome: {
        id: 73, title: 'Live working task', status: 'working', updated: now - 10_000, outcome: 'Initial progress text',
        outcome_history: [
          { id: 1, rev: 1, at: now - 60_000, status: 'working', outcome: 'Older draft' },
          { id: 2, rev: 2, at: now - 10_000, status: 'working', outcome: 'Initial progress text' },
        ],
      },
    };
    const bannerView = mount(TaskDetailView, { target: host, props: bannerProps });
    flushSync();
    expect(host.querySelector('[data-new-update-banner="1"]')).toBeNull();
    host.querySelector<HTMLButtonElement>('[data-earlier-updates-toggle="1"]')!.click(); flushSync();
    // Simulate heartbeat bumping updated with identical content — banner stays hidden
    unmount(bannerView);
    const bv2 = mount(TaskDetailView, { target: host, props: { ...bannerProps, task: { ...bannerProps.task, updated: now }, outcome: { ...bannerProps.outcome, updated: now } } });
    flushSync();
    expect(host.querySelector('[data-new-update-banner="1"]')).toBeNull();
    unmount(bv2);

    // Completed prerequisites (blocked_by: []) MUST hide the "Waiting on prerequisites" drawer even when depends_on_ids is populated
    const donePrereqsView = mount(TaskDetailView, {
      target: host,
      props: {
        ...props,
        task: { id: 74, title: 'Working after prereqs done', status: 'working' },
        outcome: { id: 74, title: 'Working after prereqs done', status: 'working', outcome: 'Running Stage 1', depends_on_ids: [5611, 5612], depends_on_titles: ['First done', 'Second done'], blocked_by: [] },
      },
    });
    flushSync();
    expect(host.querySelector('[data-prereqs="1"]')).toBeNull();
    unmount(donePrereqsView);

    // Duplicate quote equal to task title MUST NOT echo the title inside the outcome card
    const dupTitleView = mount(TaskDetailView, {
      target: host,
      props: {
        ...props,
        task: { id: 75, title: 'Consolidate Settings tabs', quote: 'Consolidate Settings tabs', status: 'working' },
        outcome: { id: 75, title: 'Consolidate Settings tabs', quote: 'Consolidate Settings tabs', status: 'working', outcome: '', progress: '', steps: [] },
      },
    });
    flushSync();
    expect(host.querySelector('[data-inline-quote="1"]')).toBeNull();
    expect(host.querySelector('[data-outcome-card="1"]')?.textContent).toContain('Working on your request…');
    unmount(dupTitleView);

    // ActivityTimeline displays compact relative age without "ago" when step.at is present
    const timeView = mount(TaskDetailView, {
      target: host,
      props: {
        ...props,
        now: 1_700_000_180_000,
        task: { id: 76, title: 'Live log ages', status: 'working' },
        outcome: { id: 76, title: 'Live log ages', status: 'working', outcome: 'Running checks', steps: [{ id: 1, at: 1_700_000_000_000, who: 'command', text: 'cargo test' }] },
      },
    });
    flushSync();
    expect(host.querySelector('[data-step-time="1"]')?.textContent?.trim()).toBe('3m');
    unmount(timeView);
  });

  it('linkifies file:line and multi-range inline code/prose references without false positives and opens the Right Panel viewer at the first line', () => {
    const md = [
      'Inline code: `file.rs:42`, `file.rs:1,21-42`, `file.svelte:15-16,169`, `system/server/hive/parking.rs:1,21-42`, `apps/ui/verify/deslop-dom.mjs:278`, `harness/cli/app_gen/ui.rs:15-16,169`, `src/app.ts:42:7`, `src/app.ts:L10-L20`, `src/app.ts:1, 21-42`, `src/app.ts:0`, and `src/bare.ts`.',
      'Plain prose: file.rs:42, file.rs:1,21-42, and file.svelte:15-16,169.',
      'Ignored: 17:03, `17:03`, `foo:bar`, `key:123`, `{"path":"a.rs:1"}`, `json`, https://example.com/file.rs:42, http://127.0.0.1:8790/apps/ui/a.ts:12, and `https://example.com/a.rs:42`.',
      '```rs',
      'system/server/hive/parking.rs:1,21-42',
      'file.rs:42',
      '```',
    ].join('\n');
    const html = renderRichMarkdown(md);
    const wrap = document.createElement('div');
    wrap.innerHTML = html;

    const links = [...wrap.querySelectorAll<HTMLAnchorElement>('a[data-hive-file]')].map((a) => ({
      path: a.dataset.hiveFile,
      line: a.dataset.hiveLine ?? null,
      text: a.textContent,
      inCode: Boolean(a.querySelector('code.md-code')),
    }));
    expect(links).toEqual([
      { path: 'file.rs', line: '42', text: 'file.rs:42', inCode: true },
      { path: 'file.rs', line: '1', text: 'file.rs:1,21-42', inCode: true },
      { path: 'file.svelte', line: '15', text: 'file.svelte:15-16,169', inCode: true },
      { path: 'system/server/hive/parking.rs', line: '1', text: 'system/server/hive/parking.rs:1,21-42', inCode: true },
      { path: 'apps/ui/verify/deslop-dom.mjs', line: '278', text: 'apps/ui/verify/deslop-dom.mjs:278', inCode: true },
      { path: 'harness/cli/app_gen/ui.rs', line: '15', text: 'harness/cli/app_gen/ui.rs:15-16,169', inCode: true },
      { path: 'src/app.ts', line: '42', text: 'src/app.ts:42:7', inCode: true },
      { path: 'src/app.ts', line: '10', text: 'src/app.ts:L10-L20', inCode: true },
      { path: 'src/app.ts', line: '1', text: 'src/app.ts:1, 21-42', inCode: true },
      { path: 'src/app.ts', line: null, text: 'src/app.ts:0', inCode: true },
      { path: 'src/bare.ts', line: null, text: 'src/bare.ts', inCode: true },
      { path: 'file.rs', line: '42', text: 'file.rs:42', inCode: false },
      { path: 'file.rs', line: '1', text: 'file.rs:1,21-42', inCode: false },
      { path: 'file.svelte', line: '15', text: 'file.svelte:15-16,169', inCode: false },
    ]);
    const pre = wrap.querySelector('pre.md-pre code');
    expect(pre?.querySelectorAll('a').length).toBe(0);
    expect(pre?.textContent).toContain('system/server/hive/parking.rs:1,21-42');

    const plain = linkifyPlainText('At 17:03 checked file.rs:1,21-42 and https://example.com/a.rs:42');
    expect(plain).toContain('data-hive-file="file.rs" data-hive-line="1"');
    expect(plain).not.toContain('17:03</a>');
    expect(plain).not.toContain('data-hive-file="a.rs"');

    const onopenfile = vi.fn(), host = document.createElement('div');
    document.body.appendChild(host);
    const view = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 81, title: 'File refs', status: 'done' },
        outcome: { id: 81, title: 'File refs', status: 'done', outcome: 'Updated `system/server/hive/parking.rs:1,21-42`, `harness/cli/app_gen/ui.rs:15-16,169`, and `apps/ui/verify/deslop-dom.mjs:278`.' },
        devMode: false, now: 1_700_000_000_000,
        onback: vi.fn(), onopenfile, onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    host.querySelector<HTMLElement>('a[data-hive-file="system/server/hive/parking.rs"] code')!.click();
    expect(onopenfile).toHaveBeenNthCalledWith(1, { path: 'system/server/hive/parking.rs', taskId: 81, line: 1 });
    host.querySelector<HTMLElement>('a[data-hive-file="harness/cli/app_gen/ui.rs"] code')!.click();
    expect(onopenfile).toHaveBeenNthCalledWith(2, { path: 'harness/cli/app_gen/ui.rs', taskId: 81, line: 15 });
    host.querySelector<HTMLElement>('a[data-hive-file="apps/ui/verify/deslop-dom.mjs"] code')!.click();
    expect(onopenfile).toHaveBeenNthCalledWith(3, { path: 'apps/ui/verify/deslop-dom.mjs', taskId: 81, line: 278 });
    unmount(view);
  });

  it('zooms ImageLightbox toward cursor position on wheel and double-click, and supports hover-to-quote on outcome thumbnails', () => {
    const host = document.createElement('div'); document.body.appendChild(host);
    const onclose = vi.fn(), onquote = vi.fn();
    const lb = mount(ImageLightbox, { target: host, props: { image: { src: '/api/files/zoom.png', alt: 'Zoom target' }, onclose, onquote } });
    flushSync();
    const lbImg = host.querySelector<HTMLImageElement>('.lb-img')!;
    const frame = host.querySelector<HTMLElement>('.lb-frame')!;
    const backdrop = host.querySelector<HTMLElement>('.lb-backdrop')!;
    // Image unscaled center at (300, 250)
    vi.spyOn(lbImg, 'getBoundingClientRect').mockReturnValue({ left: 100, top: 100, width: 400, height: 300, right: 500, bottom: 400, x: 100, y: 100, toJSON: () => ({}) });

    // Wheel zoom in at cursor (400, 300) -> offset (+100, +50) from center => panX < 0, panY < 0
    backdrop.dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: -200, clientX: 400, clientY: 300 }));
    flushSync();
    expect(Number(lbImg.getAttribute('data-lb-zoom'))).toBeGreaterThan(1.5);
    expect(lbImg.style.transform).toMatch(/translate3d\(-\d+(?:\.\d+)?px,\s*-\d+(?:\.\d+)?px,\s*0(?:px)?\)/);

    // Double-click resets back to 1x and (0, 0)
    frame.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, cancelable: true, clientX: 400, clientY: 300 }));
    flushSync();
    expect(lbImg.getAttribute('data-lb-zoom')).toBe('1.00');
    expect(lbImg.style.transform).toContain('translate3d(0px,0px,0)');

    // Double-click at (200, 200) -> offset (-100, -50) from center => zooms to 2x with positive panX, panY
    frame.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, cancelable: true, clientX: 200, clientY: 200 }));
    flushSync();
    expect(lbImg.getAttribute('data-lb-zoom')).toBe('2.00');
    expect(lbImg.style.transform).toContain('translate3d(100px,50px,0) scale(2)');
    unmount(lb);

    // Hover-to-quote on outcome image thumbnails in TaskDetailView
    const onlightbox = vi.fn(), onthumbQuote = vi.fn();
    const view = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 82, title: 'Visuals', status: 'done' },
        outcome: { id: 82, title: 'Visuals', status: 'done', outcome: 'Done.\n\n![Preview](/api/files/preview.png)' },
        devMode: false, now: 1_700_000_000_000,
        onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox, onquote: onthumbQuote,
      },
    });
    flushSync();
    const quoteBtn = host.querySelector<HTMLButtonElement>('[data-visual-quote="/api/files/preview.png"]')!;
    expect(quoteBtn.textContent?.trim()).toBe('Quote');
    quoteBtn.click(); flushSync();
    expect(onthumbQuote).toHaveBeenCalledTimes(1);
    expect(onthumbQuote.mock.calls[0]?.[0]).toMatchObject({ kind: 'image', label: 'Preview', src: '/api/files/preview.png' });
    expect(onlightbox).not.toHaveBeenCalled();

    host.querySelector<HTMLButtonElement>('.visual-thumb-btn')!.click(); flushSync();
    expect(onlightbox).toHaveBeenCalledTimes(1);
    unmount(view);
  });

  it('exposes Archive button in TaskDetailView header for done and open tasks', async () => {
    const host = document.createElement('div'); document.body.appendChild(host);
    const onarchive = vi.fn();
    const v1 = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 83, title: 'Finished item', status: 'done' },
        outcome: { id: 83, title: 'Finished item', status: 'done', outcome: 'Done body' },
        devMode: false, now: 1_700_000_000_000,
        onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(), onarchive,
      },
    });
    flushSync();
    host.querySelector<HTMLButtonElement>('[data-archive-task="1"]')!.click();
    expect(onarchive).toHaveBeenCalledWith(83);
    unmount(v1);
  });

  it('enables Mark unread on answered waiting cards while preserving Mark done/Answer, and deduplicates influence chip counts', async () => {
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      calls.push({ url: String(input), body: typeof init?.body === 'string' ? JSON.parse(init.body) as Record<string, unknown> : undefined });
      return okJson({ ok: true, reviewed_at: calls.at(-1)?.body?.reviewed ? 1_700_000_000_500 : 0 });
    });
    const host = document.createElement('div'); document.body.appendChild(host);

    // Answered waiting card (`status: 'needs'` with outcome body + clarify options) exposes Mark unread AND keeps Mark done + StructuredReviewCard.
    const vWaitAns = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 84, title: 'Review plan', status: 'needs', clarify: { question: 'Ship this?', options: [{ label: 'Approve', recommended: true }, { label: 'Revise' }] } },
        outcome: {
          id: 84, title: 'Review plan', status: 'needs', outcome: 'Full proposed plan ready for review.',
          clarify: { question: 'Ship this?', options: [{ label: 'Approve', recommended: true }, { label: 'Revise' }] },
          influences: [
            { kind: 'rule', id: 42, title: 'Rule A', default_action: 'Default', changed_to: 'Changed' },
            { kind: 'Rule' as 'rule', id: 42, title: 'Rule A duplicate', default_action: 'Default', changed_to: 'Changed' },
            { kind: 'memory', id: 7, title: 'Mem B', default_action: 'Default', changed_to: 'Changed' },
          ],
        },
        devMode: false, now: 1_700_000_000_000,
        onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    expect(host.querySelector('[data-mark-done="1"]')).not.toBeNull();
    expect(host.querySelector('[data-structured-review="84"]')).not.toBeNull();
    const unreadBtn = host.querySelector<HTMLButtonElement>('[data-mark-unread="1"]')!;
    expect(unreadBtn.textContent?.trim()).toBe('Mark unread');
    unreadBtn.click();
    await vi.waitFor(() => {
      flushSync();
      expect(calls.some((c) => c.url === '/api/tasks/84/review' && c.body?.reviewed === false)).toBe(true);
      expect(unreadBtn.textContent?.trim()).toBe('Mark read');
    });
    unreadBtn.click();
    await vi.waitFor(() => {
      flushSync();
      expect(calls.some((c) => c.url === '/api/tasks/84/review' && c.body?.reviewed === true)).toBe(true);
      expect(unreadBtn.textContent?.trim()).toBe('Mark unread');
    });

    // Influence chip count matches deduplicated InfluenceDrawer rows.
    const chip = host.querySelector<HTMLButtonElement>('[data-influence-chip="1"]')!;
    expect(chip.textContent?.trim()).toBe('Adjusted by 2 rules & memories');
    chip.click(); flushSync();
    expect(host.querySelectorAll('[data-influence-item]').length).toBe(2);
    unmount(vWaitAns);

    // Unanswered waiting card with empty outcome body hides Mark unread while preserving Mark done.
    const vWaitBare = mount(TaskDetailView, {
      target: host,
      props: {
        task: { id: 85, title: 'Need input', status: 'needs', need: 'Pick a target' },
        outcome: { id: 85, title: 'Need input', status: 'needs', outcome: '', need: 'Pick a target' },
        devMode: false, now: 1_700_000_000_000,
        onback: vi.fn(), onopenfile: vi.fn(), onopeninspector: vi.fn(), oneditsettings: vi.fn(), onlightbox: vi.fn(), onquote: vi.fn(),
      },
    });
    flushSync();
    expect(host.querySelector('[data-mark-done="1"]')).not.toBeNull();
    expect(host.querySelector('[data-mark-unread="1"]')).toBeNull();
    unmount(vWaitBare);
  });
});
