<script lang="ts">
  import { fetchFilePreview } from '../../lib/api/client.js';
  import { hiveNative } from '../../lib/bridge.js';
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { FilePreviewResponse } from '../../lib/types/hive.js';
  import { formatHunkQuoteText, highlightCodeLine, isTruncatedDiffText, mergeFileWithInlineDiff, nearestHunkForFraction } from '../../lib/utils/diff.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';

  let { path, projectSlug = '', taskId, commit, inlineDiff, initialLine, initialData = null, onquote }: { path: string; projectSlug?: string; taskId?: number; commit?: string; inlineDiff?: string; initialLine?: number; initialData?: FilePreviewResponse | null; onquote?: (q: InlineQuotePayload) => void } = $props();
  const WRAP_KEY = 'hive.rp.wordWrap';
  let data = $state<FilePreviewResponse | null>(null), loading = $state(false), error = $state(''), findQuery = $state(''), hunkIdx = $state(0);
  let wordWrap = $state(typeof localStorage !== 'undefined' ? (() => { try { return localStorage.getItem(WRAP_KEY) === '1'; } catch { return false; } })() : false);
  let hunkMenu = $state<{ right: number; top: number } | null>(null);
  const toggleWordWrap = (): void => { wordWrap = !wordWrap; try { localStorage.setItem(WRAP_KEY, wordWrap ? '1' : '0'); } catch {} };
  let ctxMenu = $state<{ x: number; y: number; rowIdx: number; line: number; text: string; hunkIndex: number } | null>(null);
  let selPill = $state<{ x: number; y: number; text: string; line: number } | null>(null), codeScrollEl = $state<HTMLDivElement | null>(null), lastAutoKey = '';

  $effect(() => {
    const curPath = path; hunkIdx = 0; hunkMenu = null; ctxMenu = null; selPill = null; lastAutoKey = '';
    if (initialData && initialData.path === curPath) { data = initialData; loading = false; error = ''; return; }
    let active = true; loading = true; error = '';
    (async () => {
      try { const r = await fetchFilePreview({ path: curPath, project: projectSlug, taskId, commit, workingTree: !taskId && !commit }); if (active) data = r; }
      catch (e) {
        const [local, ldiff] = await Promise.all([hiveNative.fs.localFileRead(curPath, projectSlug), hiveNative.fs.localGitDiff(curPath, projectSlug)]);
        if (active && local) data = { path: curPath, name: curPath.split('/').pop() || curPath, kind: 'code', content: local.content, diff: ldiff?.diff };
        else if (active) error = e instanceof Error ? e.message : 'Unable to load file.';
      } finally { if (active) loading = false; }
    })();
    return () => { active = false; };
  });

  const baseName = $derived(path.split('/').pop() || path), isMedia = $derived(data?.kind === 'image' || data?.kind === 'video' || data?.kind === 'audio');
  const effectiveDiff = $derived(!inlineDiff || (isTruncatedDiffText(inlineDiff) && data?.diff && !isTruncatedDiffText(data.diff)) ? (data?.diff || inlineDiff || '') : inlineDiff);
  const merged = $derived(mergeFileWithInlineDiff(data?.content ?? '', effectiveDiff));
  const safeHunkIdx = $derived(merged.hunks.length ? ((hunkIdx % merged.hunks.length) + merged.hunks.length) % merged.hunks.length : 0);
  const activeHunk = $derived(merged.hunks[safeHunkIdx] ?? null), qLow = $derived(findQuery.trim().toLowerCase());
  const jumpLn = $derived(findQuery.trim().startsWith(':') ? Number(findQuery.trim().slice(1)) : (initialLine ?? 0));
  const diffRows = $derived(merged.lines.map((row, idx) => ({
    idx, row, isAdd: row.kind === 'add', isDel: row.kind === 'del', ln: row.kind === 'del' ? row.oldLn : row.newLn,
    hunkIndex: merged.rowHunkIndex[idx] ?? -1, isActiveHunk: activeHunk !== null && idx >= activeHunk.startRowIdx && idx <= activeHunk.endRowIdx,
    hit: Boolean((qLow && !qLow.startsWith(':') && row.text.toLowerCase().includes(qLow)) || (jumpLn > 0 && row.newLn === jumpLn)),
  })));
  const rulerTicks = $derived(merged.hunks.map((h) => ({
    h, topPct: (h.startRowIdx / Math.max(1, merged.lines.length)) * 100, hPct: ((h.endRowIdx - h.startRowIdx + 1) / Math.max(1, merged.lines.length)) * 100,
  })));
  const scrollRow = (rowIdx: number, behavior: ScrollBehavior = 'smooth'): void => {
    const el = codeScrollEl?.querySelector<HTMLElement>(`[data-row-idx="${rowIdx}"]`) ?? document.getElementById(`diff-row-${rowIdx}`);
    if (!el) return;
    if (codeScrollEl && typeof codeScrollEl.scrollTo === 'function' && codeScrollEl.clientHeight > 0) {
      const top = Math.max(0, el.offsetTop - Math.max(0, (codeScrollEl.clientHeight - el.offsetHeight) / 2));
      codeScrollEl.scrollTo({ top, left: 0, behavior });
      return;
    }
    if (typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'center', inline: 'start', behavior });
  };
  function jumpToHunk(targetIdx: number, behavior: ScrollBehavior = 'smooth'): void {
    const n = merged.hunks.length; if (!n) return;
    hunkIdx = ((targetIdx % n) + n) % n; hunkMenu = null;
    const rowIdx = merged.hunks[hunkIdx]?.startRowIdx; if (rowIdx !== undefined) scrollRow(rowIdx, behavior);
  }
  const stepHunk = (d: number): void => jumpToHunk(safeHunkIdx + d, 'smooth');
  function toggleHunkMenu(e: MouseEvent): void {
    ctxMenu = null;
    if (hunkMenu) { hunkMenu = null; return; }
    const r = (e.currentTarget as HTMLElement | null)?.getBoundingClientRect();
    hunkMenu = { right: Math.max(8, Math.round(window.innerWidth - (r?.right ?? window.innerWidth - 12))), top: Math.max(8, Math.round((r?.bottom ?? 44) + 4)) };
  }
  $effect(() => {
    const count = merged.hunks.length, targetLine = initialLine ?? 0, key = `${path}|${count}|${targetLine}`;
    if (!codeScrollEl || lastAutoKey === key) return;
    if (targetLine > 0) { const hi = merged.lines.findIndex((r) => r.newLn === targetLine); if (hi >= 0) { lastAutoKey = key; queueMicrotask(() => scrollRow(hi, 'auto')); } return; }
    if (count > 0 && !findQuery.trim()) { lastAutoKey = key; queueMicrotask(() => jumpToHunk(0, 'auto')); }
  });
  function openRowMenu(e: MouseEvent, rowIdx: number, ln: number | null, text: string, hunkIndex: number): void {
    e.preventDefault(); hunkMenu = null; selPill = null;
    ctxMenu = { x: Math.min(Math.max(8, e.clientX), Math.max(8, window.innerWidth - 196)), y: Math.min(Math.max(8, e.clientY), Math.max(8, window.innerHeight - 132)), rowIdx, line: ln ?? 1, text, hunkIndex };
  }
  const quoteLine = (line: number, text: string, rowIdx: number): void => { onquote?.({ id: `fl-${path}-${line}-${rowIdx}-${Date.now()}`, kind: 'file-line', label: `${baseName}:${line}`, path, line, text: text.trim().slice(0, 140) }); ctxMenu = null; };
  function quoteHunk(hi: number): void {
    const h = merged.hunks[hi]; if (!h) return;
    const stat = [h.added > 0 ? `+${h.added}` : '', h.removed > 0 ? `-${h.removed}` : ''].filter(Boolean).join(' ');
    onquote?.({ id: `fh-${path}-${h.line}-${Date.now()}`, kind: 'file-line', label: `${baseName}:L${h.line}${stat ? ` ${stat}` : ''}`, path, line: h.line, text: formatHunkQuoteText(merged.lines, h) }); ctxMenu = null;
  }
  function inspectSelection(): { text: string; line: number; x: number; y: number } | null {
    if (!codeScrollEl || !onquote) return null;
    const sel = window.getSelection?.(); if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
    const range = sel.getRangeAt(0), text = sel.toString().trim(); if (!text || !codeScrollEl.contains(range.commonAncestorContainer)) return null;
    const node = range.startContainer.nodeType === 1 ? (range.startContainer as Element) : range.startContainer.parentElement;
    const line = Number(node?.closest<HTMLElement>('[data-row-idx]')?.dataset.lineNumber || '1') || 1;
    const rect = typeof range.getBoundingClientRect === 'function' ? range.getBoundingClientRect() : null, box = codeScrollEl.getBoundingClientRect();
    const cx = rect && rect.width > 0 ? rect.left + rect.width / 2 : box.left + 80, topY = rect && rect.height > 0 ? (rect.top > 44 ? rect.top - 34 : rect.bottom + 6) : box.top + 8;
    return { text: text.slice(0, 240), line, x: Math.min(Math.max(56, Math.round(cx)), Math.max(56, window.innerWidth - 64)), y: Math.max(8, Math.round(topY)) };
  }
  function commitSelectionQuote(): boolean {
    const info = selPill ?? inspectSelection(); if (!info || !onquote) return false;
    onquote({ id: `fs-${path}-${info.line}-${Date.now()}`, kind: 'file-line', label: `${baseName}:${info.line}`, path, line: info.line, text: info.text });
    window.getSelection?.()?.removeAllRanges(); selPill = null; return true;
  }
  function handleRulerClick(e: MouseEvent): void {
    const rect = (e.currentTarget as HTMLElement | null)?.getBoundingClientRect(); if (!rect || !merged.hunks.length) return;
    const hit = nearestHunkForFraction(rect.height > 0 ? (e.clientY - rect.top) / rect.height : 0, merged.hunks, merged.lines.length);
    if (hit >= 0) jumpToHunk(hit, 'smooth');
  }
  function handleWindowKeydown(e: KeyboardEvent): void {
    if (e.key === 'Escape' && (ctxMenu || hunkMenu || selPill)) { e.preventDefault(); ctxMenu = null; hunkMenu = null; selPill = null; return; }
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'e' && commitSelectionQuote()) { e.preventDefault(); e.stopImmediatePropagation(); return; }
    const el = e.target instanceof HTMLElement ? e.target : (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    const inEdit = Boolean(el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable));
    if (!isMedia && e.altKey && !e.metaKey && !e.ctrlKey && !e.shiftKey && !inEdit && (e.code === 'KeyZ' || e.key.toLowerCase() === 'z' || e.key === 'Ω')) { e.preventDefault(); toggleWordWrap(); return; }
    if (!merged.hunks.length) return;
    if (e.key === 'F7' && !e.metaKey && !e.ctrlKey && !e.altKey) { e.preventDefault(); stepHunk(e.shiftKey ? -1 : 1); return; }
    if (e.altKey && !e.metaKey && !e.ctrlKey && !e.shiftKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp') && !inEdit) { e.preventDefault(); stepHunk(e.key === 'ArrowDown' ? 1 : -1); }
  }
</script>
<svelte:window onkeydown={handleWindowKeydown} />
<div class="rp-body" data-full-file-viewer={path}>
  <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;padding:8px 12px;border-bottom:1px solid var(--line)">
    <span class="step-main"><FileTypeIcon {path} /><code class="step-path" title={path}>{path}</code></span>
    <span class="row-end tabular">
      {#if merged.added > 0}<span class="diff-add">+{merged.added}</span>{/if}{#if merged.removed > 0}<span class="diff-del">-{merged.removed}</span>{/if}
      {#if !isMedia}<button type="button" class={['icon-btn', wordWrap && 'active']} data-wrap-toggle="1" aria-pressed={wordWrap} aria-label="Toggle word wrap" title="Toggle word wrap (⌥Z)" onclick={toggleWordWrap}><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="3" y1="6" x2="21" y2="6"/><path d="M3 12h15a3 3 0 0 1 0 6h-4"/><polyline points="16 16 14 18 16 20"/><line x1="3" y1="18" x2="10" y2="18"/></svg></button>{/if}
      {#if merged.hunks.length > 0}
        <span class="hunk-nav">
          <button type="button" class="hunk-count tabular" data-hunk-picker-trigger="1" aria-haspopup="menu" aria-expanded={Boolean(hunkMenu)} title="Jump to diff hunk" onclick={toggleHunkMenu}><span>{safeHunkIdx + 1} / {merged.hunks.length}</span><ChevronIcon size={10} rotated={Boolean(hunkMenu)} /></button>
          <button type="button" class="hunk-step" data-hunk-prev="1" aria-label="Previous change" title="Previous change (⌥↑ or ⇧F7)" onclick={() => stepHunk(-1)}><svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="18 15 12 9 6 15"/></svg></button>
          <button type="button" class="hunk-step" data-hunk-next="1" aria-label="Next change" title="Next change (⌥↓ or F7)" onclick={() => stepHunk(1)}><svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"/></svg></button>
        </span>
      {/if}
    </span>
  </div>
  {#if !isMedia}<div style="padding:6px 12px;border-bottom:1px solid var(--line)"><input class="in-field" type="search" placeholder="Find in file or :line…" bind:value={findQuery} aria-label="Find in file" /></div>{/if}
  {#if loading && !data}<div class="rp-scroll muted">Loading file…</div>
  {:else if error && !merged.hasDiff}<div class="rp-scroll diff-del">{error}</div>
  {:else if data?.kind === 'image' && data.raw_url}<div class="rp-scroll"><img src={data.raw_url} alt={data.name} style="max-width:100%;border-radius:8px" /></div>
  {:else if data?.kind === 'video' && data.raw_url}<div class="rp-scroll"><!-- svelte-ignore a11y_media_has_caption --><video controls playsinline preload="metadata" src={data.raw_url} style="width:100%;max-height:70vh;border-radius:10px;background:#090b10;display:block"></video></div>
  {:else if data?.kind === 'audio' && data.raw_url}<div class="rp-scroll"><audio controls preload="metadata" src={data.raw_url} style="width:100%"></audio></div>
  {:else if diffRows.length === 0}<div class="rp-scroll muted" data-empty-diff-fallback="1">{data?.deleted ? 'File was deleted in this change.' : 'Diff preview unavailable for this file.'}</div>
  {:else}
    <div class="code-stage">
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class={['code-scroll', wordWrap && 'is-wrap']} bind:this={codeScrollEl} data-inline-diff-lines="1" data-word-wrap={wordWrap ? '1' : '0'} onmouseup={() => { selPill = inspectSelection(); }} onkeyup={() => { selPill = inspectSelection(); }} onscroll={() => { if (selPill) selPill = null; }}>
        {#each diffRows as r (r.idx)}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div id={`diff-row-${r.idx}`} data-row-idx={r.idx} data-line-number={r.ln ?? ''} data-diff-kind={r.row.kind} data-active-hunk={r.isActiveHunk ? '1' : undefined} class={['code-line', r.isAdd && 'is-add', r.isDel && 'is-del', r.isActiveHunk && 'is-active-hunk', r.hit && 'is-hit']} oncontextmenu={(e) => { if (r.row.kind !== 'sep') openRowMenu(e, r.idx, r.ln, r.row.text, r.hunkIndex); }}><span class="code-ln tabular">{r.ln ?? ''}</span><span class={['code-sig', r.isAdd && 'diff-add', r.isDel && 'diff-del']}>{r.isAdd ? '+' : r.isDel ? '-' : ''}</span><code class="code-txt">{@html highlightCodeLine(r.row.text, path)}</code></div>
        {/each}
      </div>
      {#if rulerTicks.length > 0}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <div class="diff-ruler" role="region" aria-label="Diff overview ruler" data-diff-ruler="1" title="Jump to diff hunk" onclick={handleRulerClick}>
          {#each rulerTicks as t (t.h.index)}
            <button type="button" class={['diff-tick', t.h.index === safeHunkIdx && 'active', t.h.added > 0 && t.h.removed > 0 ? 'tick-mix' : t.h.added > 0 ? 'tick-add' : 'tick-del']} data-diff-tick={t.h.index} aria-label={`Jump to change ${t.h.index + 1} at line ${t.h.line}`} style={`top:${t.topPct.toFixed(2)}%;height:max(4px,${t.hPct.toFixed(2)}%)`} onclick={(e) => { e.stopPropagation(); jumpToHunk(t.h.index, 'smooth'); }}>{#if t.h.added > 0 && t.h.removed > 0}<span class="tick-half-del"></span><span class="tick-half-add"></span>{/if}</button>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</div>
{#if hunkMenu}
  <button type="button" class="ctx-scrim" aria-label="Close hunk picker" onclick={() => { hunkMenu = null; }}></button>
  <div class="hunk-pop" role="menu" aria-label="Diff hunks" data-hunk-picker-menu="1" style={`right:${hunkMenu.right}px;top:${hunkMenu.top}px`}>
    {#each merged.hunks as h (h.index)}<button type="button" class={['hunk-opt', h.index === safeHunkIdx && 'active']} role="menuitem" data-hunk-option={h.index} onclick={() => jumpToHunk(h.index, 'smooth')}><span class="hunk-ln tabular">L{h.line}</span><span class="hunk-stat tabular">{#if h.added > 0}<span class="diff-add">+{h.added}</span>{/if}{#if h.removed > 0}<span class="diff-del">-{h.removed}</span>{/if}</span><code class="hunk-prev trunc">{h.preview || 'Changed lines'}</code></button>{/each}
  </div>
{/if}
{#if selPill && onquote}<button type="button" class="sel-quote-pill" data-selection-quote-pill="1" style={`left:${selPill.x}px;top:${selPill.y}px`} onmousedown={(e) => e.preventDefault()} onclick={() => { commitSelectionQuote(); }}><span>Quote</span><span class="sel-quote-kbd">⌘E</span></button>{/if}
{#if ctxMenu}
  <button type="button" class="ctx-scrim" aria-label="Close line menu" onclick={() => { ctxMenu = null; }}></button>
  <div class="ctx-menu" role="menu" aria-label="Line actions" data-diff-context-menu="1" style={`left:${Math.round(ctxMenu.x)}px;top:${Math.round(ctxMenu.y)}px`}>
    {#if onquote}<button type="button" class="ctx-item" role="menuitem" data-ctx-action="quote-line" onclick={() => quoteLine(ctxMenu!.line, ctxMenu!.text, ctxMenu!.rowIdx)}>Quote line</button>{#if ctxMenu.hunkIndex >= 0}<button type="button" class="ctx-item" role="menuitem" data-ctx-action="quote-hunk" onclick={() => quoteHunk(ctxMenu!.hunkIndex)}>Quote diff hunk</button>{/if}{/if}
    <button type="button" class="ctx-item" role="menuitem" data-ctx-action="copy-line" onclick={() => { void hiveNative.clipboard.writeText(ctxMenu!.text); ctxMenu = null; }}>Copy line</button>
  </div>
{/if}
