<script lang="ts">
  import { fetchFilePreview } from '../../lib/api/client.js';
  import { hiveNative } from '../../lib/bridge.js';
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { FilePreviewResponse } from '../../lib/types/hive.js';
  import { highlightCodeLine, mergeFileWithInlineDiff } from '../../lib/utils/diff.js';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';

  let { path, projectSlug = '', taskId, commit, inlineDiff, initialLine, initialData = null, onquote }: { path: string; projectSlug?: string; taskId?: number; commit?: string; inlineDiff?: string; initialLine?: number; initialData?: FilePreviewResponse | null; onquote?: (q: InlineQuotePayload) => void } = $props();
  let data = $state<FilePreviewResponse | null>(null), loading = $state(false), error = $state(''), findQuery = $state(''), hunkIdx = $state(0);
  $effect(() => {
    if (initialData && initialData.path === path) { data = initialData; return; }
    let active = true; loading = true; error = '';
    (async () => {
      try { const r = await fetchFilePreview({ path, project: projectSlug, taskId, commit, workingTree: !taskId && !commit }); if (active) data = r; }
      catch (e) {
        const [local, ldiff] = await Promise.all([hiveNative.fs.localFileRead(path, projectSlug), hiveNative.fs.localGitDiff(path, projectSlug)]);
        if (active && local) data = { path, name: path.split('/').pop() || path, kind: 'code', content: local.content, diff: ldiff?.diff };
        else if (active) error = e instanceof Error ? e.message : 'Unable to load file.';
      } finally { if (active) loading = false; }
    })();
    return () => { active = false; };
  });
  const isMedia = $derived(data?.kind === 'image' || data?.kind === 'video' || data?.kind === 'audio');
  const merged = $derived(mergeFileWithInlineDiff(data?.content ?? '', inlineDiff || data?.diff || ''));
  const qLow = $derived(findQuery.trim().toLowerCase()), jumpLn = $derived(findQuery.trim().startsWith(':') ? Number(findQuery.trim().slice(1)) : (initialLine ?? 0));
  const diffRows = $derived(merged.lines.map((row, idx) => ({
    idx, row, isAdd: row.kind === 'add', isDel: row.kind === 'del', ln: row.kind === 'del' ? row.oldLn : row.newLn,
    hit: Boolean((qLow && !qLow.startsWith(':') && row.text.toLowerCase().includes(qLow)) || (jumpLn > 0 && row.newLn === jumpLn)),
  })));
  function stepHunk(delta: number): void {
    const n = merged.hunkRowIndices.length; if (!n) return;
    hunkIdx = (hunkIdx + delta + n) % n;
    const rowIdx = merged.hunkRowIndices[hunkIdx];
    if (rowIdx !== undefined) document.getElementById(`diff-row-${rowIdx}`)?.scrollIntoView({ block: 'center', behavior: 'smooth' });
  }
</script>
<div class="rp-body" data-full-file-viewer={path}>
  <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;padding:8px 12px;border-bottom:1px solid var(--line)">
    <span class="step-main"><FileTypeIcon {path} /><code class="step-path" title={path}>{path}</code></span>
    <span class="row-end tabular">
      {#if merged.added > 0}<span class="diff-add">+{merged.added}</span>{/if}{#if merged.removed > 0}<span class="diff-del">-{merged.removed}</span>{/if}
      {#if merged.hunkRowIndices.length > 0}<button type="button" class="btn ghost" onclick={() => stepHunk(-1)}>Prev</button><span class="faint">{hunkIdx + 1}/{merged.hunkRowIndices.length}</span><button type="button" class="btn ghost" onclick={() => stepHunk(1)}>Next</button>{/if}
    </span>
  </div>
  {#if !isMedia}
    <div style="padding:6px 12px;border-bottom:1px solid var(--line)"><input class="in-field" type="search" placeholder="Find in file or :line…" bind:value={findQuery} aria-label="Find in file" /></div>
  {/if}
  {#if loading && !data}<div class="rp-scroll muted">Loading file…</div>
  {:else if error && !merged.hasDiff}<div class="rp-scroll diff-del">{error}</div>
  {:else if data?.kind === 'image' && data.raw_url}<div class="rp-scroll"><img src={data.raw_url} alt={data.name} style="max-width:100%;border-radius:8px" /></div>
  {:else if data?.kind === 'video' && data.raw_url}<div class="rp-scroll"><!-- svelte-ignore a11y_media_has_caption --><video controls playsinline preload="metadata" src={data.raw_url} style="width:100%;max-height:70vh;border-radius:10px;background:#090b10;display:block"></video></div>
  {:else if data?.kind === 'audio' && data.raw_url}<div class="rp-scroll"><audio controls preload="metadata" src={data.raw_url} style="width:100%"></audio></div>
  {:else}
    <div class="code-scroll" data-inline-diff-lines="1">
      {#each diffRows as r (r.idx)}
        <div id={`diff-row-${r.idx}`} class={['code-line', r.isAdd && 'is-add', r.isDel && 'is-del', r.hit && 'is-hit']} data-diff-kind={r.row.kind}>
          <span class="code-ln tabular">{r.ln ?? ''}</span>
          <span class={['code-sig', r.isAdd && 'diff-add', r.isDel && 'diff-del']}>{r.isAdd ? '+' : r.isDel ? '-' : ''}</span>
          <code class="code-txt">{@html highlightCodeLine(r.row.text, path)}</code>
          {#if onquote && r.row.kind !== 'sep'}<button type="button" class="line-quote" onclick={() => onquote({ id: `fl-${path}-${r.ln ?? r.idx}`, kind: 'file-line', label: `${path.split('/').pop()}:${r.ln ?? 1}`, path, line: r.ln ?? 1, text: r.row.text.trim().slice(0, 140) })}>Quote</button>{/if}
        </div>
      {/each}
    </div>
  {/if}
</div>
